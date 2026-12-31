//! TV catalog. The media row keeps the stable playback identity and history.
//! A guide can be replaced or corrected without renaming any video.
mod identify;
pub mod provider;
use self::{
    identify::{identify, Hint, EXTRAS_SEASON, UNKNOWN_SEASON},
    provider::{Entry, Guide},
};
use crate::{db::*, normalized, online::tmdb, scan, title_match};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use simple_media_shared::Show;
use std::{collections::HashMap, thread, time::Duration};

// A box set may continue numbering folders after the original show ends,
// while the companion series starts over at S01. A season mismatch alone
// isn't enough to override an episode tag or a different DVD ordering.
fn check_collection(mut h: Hint, guide: &Guide) -> Hint {
    let Some((folder, other)) = h.companion.take() else {
        return h;
    };
    let title = normalized(&h.title);
    if title.is_empty()
        || other.split_whitespace().count() < 2
        || title_match::resembles(&guide.show.title, &other)
        || !guide.entries.iter().any(|e| e.season > 0)
        || guide
            .entries
            .iter()
            .any(|e| e.season >= folder || normalized(&e.name) == title)
    {
        return h;
    }
    h.episode_extra(folder, &other)
}

fn resolve(h: &Hint, guide: &Guide, duration: f64) -> Option<(Entry, i64)> {
    if h.season == EXTRAS_SEASON {
        return None;
    }
    // A unique name can disambiguate DVD, broadcast and zero-based numbering.
    let season = guide
        .entries
        .iter()
        .filter(|e| h.season == UNKNOWN_SEASON || e.season == h.season);
    let clean = normalized(&h.title);
    let named = || {
        let entries = season.clone().map(|e| (e.name.as_str(), e));
        title_match::unique_title(&h.title, entries)
    };
    if h.season == UNKNOWN_SEASON {
        return named().map(|e| (e.clone(), 0));
    }
    let exact = if clean.is_empty() { None } else { named() }.or_else(|| {
        // A guide can add a part number to an otherwise unique episode name.
        // Keep both parts ambiguous when they share a base title.
        if !h.tagged || clean.is_empty() {
            return None;
        }
        title_match::unique_title(
            &h.title,
            season.clone().map(|e| {
                let base = e
                    .name
                    .rsplit_once(" (")
                    .filter(|(_, part)| {
                        part.strip_suffix(')')
                            .is_some_and(|n| n.parse::<u16>().is_ok())
                    })
                    .map_or(e.name.as_str(), |(name, _)| name);
                (base, e)
            }),
        )
    });
    let mut ep = exact
        .or_else(|| {
            if !h.tagged && !h.title.is_empty() && !h.pilot {
                return None;
            }
            season
                .clone()
                .find(|e| e.number == if h.pilot { 1 } else { h.number })
        })?
        .clone();
    // Some guides already list a double-length premiere as one episode.
    // Do not append the following, unrelated episode to that video.
    let mut end = if ep.runtime >= 70 && duration >= 70. * 60. {
        0
    } else {
        h.through
    };
    if let Some(next) = season.clone().find(|e| e.number == ep.number + 1) {
        let base = ep
            .name
            .strip_suffix(" (1)")
            .filter(|&n| Some(n) == next.name.strip_suffix(" (2)"));
        if duration > 70. * 60. && base.is_some_and(|n| normalized(n) == clean) {
            end = next.number;
        }
        if end == next.number {
            ep.name = if let Some(n) = base {
                n.into()
            } else {
                format!("{} / {}", ep.name, next.name)
            };
            ep.summary = format!("{} {}", ep.summary, next.summary);
        }
    }
    Some((ep, end))
}

enum Identification {
    Pending,
    Guide,
    Manual,
}

fn save(
    db: &Db,
    id: i64,
    key: &str,
    entry: &Entry,
    through: i64,
    guide: &Guide,
    status: Identification,
) -> Result<()> {
    let manual = matches!(status, Identification::Manual);
    let verified = !matches!(status, Identification::Pending);
    let cover = guide.seasons.get(&entry.season).unwrap_or(&guide.poster);
    db.execute("INSERT INTO tv_episodes(media,series,season,number,through,title,summary,still,cover,verified,manual)
        VALUES(?,?,?,?,?,?,?,?,?,?,?)
        ON CONFLICT(media) DO UPDATE SET series=excluded.series,season=excluded.season,number=excluded.number,through=excluded.through,
        title=excluded.title,summary=excluded.summary,still=excluded.still,cover=excluded.cover,verified=excluded.verified,manual=excluded.manual
        WHERE tv_episodes.manual=0 OR excluded.manual=1",
        params![id,key,entry.season,entry.number,through,entry.name,entry.summary,entry.still,cover,verified,manual])?;
    Ok(())
}

fn assign(db: &Db, id: i64, key: &str, h: Hint, duration: f64, guide: &Guide) -> Result<()> {
    let (ep, through, verified) = if let Some((ep, end)) = resolve(&h, guide, duration) {
        (ep, end, true)
    } else {
        let mut season = h.season;
        if !guide.entries.is_empty() && season >= 0 && !h.tagged {
            season = UNKNOWN_SEASON
        }
        let name = match season {
            EXTRAS_SEASON => h.title,
            UNKNOWN_SEASON => format!("Unidentified episode {id}"),
            _ if h.pilot => "Pilot".into(),
            _ => format!("Episode {}", h.number),
        };
        (
            Entry {
                season,
                number: h.number,
                name,
                ..Default::default()
            },
            h.through,
            false,
        )
    };
    save(
        db,
        id,
        key,
        &ep,
        through,
        guide,
        if verified {
            Identification::Guide
        } else {
            Identification::Pending
        },
    )
}

type Video = (i64, String, String, f64);
fn video(row: &rusqlite::Row) -> rusqlite::Result<Video> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}
fn guide(db: &Db, key: &str) -> Result<Guide> {
    let json: Option<String> =
        db.query_row("SELECT guide FROM tv_shows WHERE key=?", [key], |r| {
            r.get(0)
        })?;
    match json {
        Some(s) => Ok(serde_json::from_str(&s)?),
        None => Ok(Guide::default()),
    }
}
pub fn index(db: &Db) -> Result<()> {
    // Recheck previously indexed files once, using only local names and
    // cached guides. Preserve the original series key and manual choices.
    let recheck = get(db, "tv_collection_version") != "1";
    let mut query = db.prepare(
        "SELECT m.id,r.name,m.relative,m.duration,e.series FROM media m
         JOIN roots r ON m.root=r.id LEFT JOIN tv_episodes e ON m.id=e.media
         WHERE kind='TV' AND (e.media IS NULL OR (? AND e.manual=0 AND e.season<>-1))",
    )?;
    let rows = query
        .query_map([recheck], |row| {
            Ok((video(row)?, row.get::<_, Option<String>>(4)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let tx = db.unchecked_transaction()?;
    let mut guides = HashMap::new();
    for ((id, root, name, duration), previous) in rows {
        let h = identify(&root, &name);
        let existing = previous.is_some();
        if existing && h.season != EXTRAS_SEASON && h.companion.is_none() {
            continue;
        }
        let key = previous.unwrap_or_else(|| format!("{}-{}", normalized(&h.show), h.year));
        if !guides.contains_key(&key) {
            tx.execute(
                "INSERT OR IGNORE INTO tv_shows(key,title,year) VALUES(?,?,?)",
                params![key, h.show, h.year],
            )?;
            guides.insert(key.clone(), guide(&tx, &key)?);
        }
        let guide = &guides[&key];
        let h = check_collection(h, guide);
        if existing && h.season != EXTRAS_SEASON {
            continue;
        }
        assign(&tx, id, &key, h, duration, guide)?;
        if existing {
            tx.execute("UPDATE media SET art_rev=art_rev+1 WHERE id=?", [id])?;
        } else if !guide.entries.is_empty() {
            tx.execute(
                "UPDATE media SET poster=?,backdrop=?,art_rev=art_rev+1 WHERE id=?",
                params![guide.poster, guide.background, id],
            )?;
        }
    }
    if recheck {
        set(&tx, "tv_collection_version", "1")?;
    }
    tx.execute("DELETE FROM tv_shows WHERE NOT EXISTS(SELECT 1 FROM tv_episodes WHERE series=tv_shows.key)",[])?;
    tx.commit()?;
    Ok(())
}

pub fn shows(db: &Db) -> Result<HashMap<String, Show>> {
    let mut q=db.prepare("SELECT key,title,year,json_extract(guide,'$.show') FROM tv_shows WHERE EXISTS(SELECT 1 FROM tv_episodes WHERE series=tv_shows.key)")?;
    let mut map = HashMap::new();
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let show = if let Some(s) = row.get::<_, Option<String>>(3)? {
            serde_json::from_str(&s)?
        } else {
            Show {
                title: row.get(1)?,
                year: row.get(2)?,
                ..Default::default()
            }
        };
        map.insert(row.get(0)?, show);
    }
    Ok(map)
}

fn series_videos(db: &Db, key: &str) -> Result<Vec<Video>> {
    let mut q = db.prepare(
        "SELECT m.id,r.name,m.relative,m.duration FROM tv_episodes e
        JOIN media m ON e.media=m.id JOIN roots r ON m.root=r.id WHERE e.series=?",
    )?;
    let rows = q.query_map([key], video)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn apply(db: &Db, key: &str, provider_id: i64, expected_source: Option<&str>) -> Result<()> {
    let videos = series_videos(db, key)?;
    ensure!(!videos.is_empty(), "Series unavailable");
    let dvd = videos.iter().any(|(_, root, name, _)| {
        identify(root, name).pilot || name.to_lowercase().contains("dvd order")
    });
    let g = provider::fetch(db, provider_id, dvd)?;
    store_guide(db, key, &g, expected_source)
}

fn store_guide(db: &Db, key: &str, g: &Guide, expected_source: Option<&str>) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    // A manual choice made during a download takes priority. An old provider
    // ID must never be interpreted as a TMDB series ID.
    let manual = expected_source.is_none();
    if manual {
        // Only a deliberate switch to another show invalidates episode choices.
        let previous = guide(&tx, key)?.show;
        if !previous.source.is_empty()
            && previous.source != g.show.source
            && (previous.year != g.show.year
                || normalized(&previous.title) != normalized(&g.show.title))
        {
            tx.execute("UPDATE tv_episodes SET manual=0 WHERE series=?", [key])?;
        }
    }
    if tx.execute(
        "UPDATE tv_shows SET title=?,year=?,guide=?,next_lookup=unixepoch()+604800
        WHERE key=? AND (? OR coalesce(json_extract(guide,'$.show.source'),'')=?)",
        params![
            g.show.title,
            g.show.year,
            serde_json::to_string(g)?,
            key,
            manual,
            expected_source
        ],
    )? == 0
    {
        return Ok(());
    }

    // A scan may have discovered more episodes while the guide downloaded.
    for (id, root, name, duration) in series_videos(&tx, key)? {
        let h = check_collection(identify(&root, &name), g);
        assign(&tx, id, key, h, duration, g)?;
    }
    tx.execute("UPDATE media SET poster=?,backdrop=?,art_rev=art_rev+1 WHERE id IN(SELECT media FROM tv_episodes WHERE series=?)",
        params![g.poster,g.background,key])?;
    tx.commit()?;
    Ok(())
}

pub fn choices(db: &Db, key: &str) -> Result<Value> {
    let g = guide(db, key)?;
    ensure!(!g.entries.is_empty(), "Identify this series first");
    Ok(json!(g
        .entries
        .iter()
        .map(|e| json!({"season":e.season,"number":e.number,"name":e.name}))
        .collect::<Vec<_>>()))
}
pub fn correct(db: &Db, id: i64, season: i64, number: i64) -> Result<()> {
    let key: String = db.query_row("SELECT series FROM tv_episodes WHERE media=?", [id], |r| {
        r.get(0)
    })?;
    let g = guide(db, &key)?;
    let ep = g
        .entries
        .iter()
        .find(|e| e.season == season && e.number == number)
        .context("Episode unavailable")?;
    save(db, id, &key, ep, 0, &g, Identification::Manual)?;
    db.execute("UPDATE media SET art_rev=art_rev+1 WHERE id=?", [id])?;
    Ok(())
}

fn series_hint(db: &Db, key: &str, title: &str, year: &str) -> Result<Option<String>> {
    // Use a small sample from the index, even when the drive is offline.
    // Conflicting episode prefixes are not reliable evidence for a series.
    let mut q = db.prepare(
        "SELECT m.relative FROM tv_episodes e JOIN media m ON m.id=e.media
         WHERE e.series=? AND e.season>=0 ORDER BY e.season,e.number LIMIT 8",
    )?;
    let mut hint: Option<String> = None;
    for path in q.query_map([key], |r| r.get::<_, String>(0))? {
        if let Some(name) = identify::filename_hint(title, year, &path?) {
            if hint
                .as_ref()
                .is_some_and(|prev| normalized(prev) != normalized(&name))
            {
                return Ok(None);
            }
            hint = Some(name);
        }
    }
    Ok(hint)
}

fn poll(db: &Db) -> Result<()> {
    // A later file in the same scan can supply a better series name or DVD order.
    if scan::playing()
        || scan::scanning()
        || get(db, "tvLookup") == "no"
        || get(db, "tmdb").is_empty()
    {
        return Ok(());
    }
    let next=db.query_row("SELECT key,title,year,json_extract(guide,'$.show.source') FROM tv_shows
         WHERE next_lookup<unixepoch() AND title<>'Unidentified series' ORDER BY next_lookup LIMIT 1",[],
         |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?))).optional()?;
    if let Some((key, title, year, source)) = next {
        db.execute(
            "UPDATE tv_shows SET next_lookup=unixepoch()+300 WHERE key=?",
            [&key],
        )?;
        let source = source.as_deref().unwrap_or_default();
        let id = if let Some(id) = provider::series_id(source) {
            id
        } else {
            let hint = if source.is_empty() {
                series_hint(db, &key, tmdb::search_title(&title), &year)?
            } else {
                None
            };
            let Some(id) = tmdb::Kind::Series.lookup(db, &title, &year, hint.as_deref())? else {
                db.execute(
                    "UPDATE tv_shows SET next_lookup=unixepoch()+86400 WHERE key=?",
                    [&key],
                )?;
                return Ok(());
            };
            id
        };
        apply(db, &key, id, Some(source))?;
    }
    Ok(())
}
pub fn worker() -> Result<()> {
    let db = open()?;
    loop {
        if let Err(e) = poll(&db) {
            eprintln!("TV metadata: {e:#}");
        }
        thread::sleep(Duration::from_secs(4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn guide_for(names: &[&str]) -> Guide {
        Guide {
            entries: names
                .iter()
                .enumerate()
                .map(|(i, &name)| Entry {
                    season: 1,
                    number: i as i64 + 1,
                    name: name.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn restarted_episode_tags_need_evidence_of_a_companion_series() {
        let mut g = guide_for(&["Sunrise", "Midday"]);
        g.show.title = "Star Station".into();
        let file = |name: &str| identify("TV", &format!("Star Station/Season 5 (2007)/{name}.mkv"));
        let bundled = || file("Deep Sky - S01 E01 & 02 - Sunset (1080p)");
        let h = check_collection(bundled(), &g);
        assert_eq!((h.season, h.number, h.through), (EXTRAS_SEASON, 5, 0));
        assert_eq!(h.title, "S01E01–02 · Sunset · Deep Sky");
        assert!(resolve(&h, &g, 3600.).is_none());
        for name in [
            "S01E01 - Sunset",
            "Star Station - S01E01 - Sunset",
            "Star Statoin - S01E01 - Sunset",
            "Deep Sky - S01E01 - Sunrise",
            "Deep Sky - S01E01",
            "SS - S01E01 - Sunset",
        ] {
            assert_eq!(check_collection(file(name), &g).season, 1, "{name}");
        }
        assert_eq!(check_collection(bundled(), &Guide::default()).season, 1);
        g.entries.push(Entry {
            season: 5,
            ..Default::default()
        });
        assert_eq!(check_collection(bundled(), &g).season, 1);
    }

    #[test]
    fn collection_repair_preserves_file_identity_and_manual_choices() -> Result<()> {
        let db = Db::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        db.execute_batch(
            "INSERT INTO roots(path,kind,name) VALUES('shows','TV','TV');
             INSERT INTO media(root,relative,title,year,stamp,pos,watched) VALUES
             (1,'Orbit/Season 1/Orbit S01E01 - Dawn.mkv','','','v1',0,0),
             (1,'Orbit/Season 5/Deep Sky S01E01 - Dusk.mkv','','','v1',42,1),
             (1,'Orbit/Crossovers/Deep Sky S01E02 - Midnight.mkv','','','v1',0,0),
             (1,'Orbit/Season 5/Deep Sky S01E02 - Noon.mkv','','','v1',0,0),
             (1,'Deep Sky/Season 1/Deep Sky S01E01 - Dusk.mkv','','','v1',0,0);",
        )?;
        index(&db)?;
        let mut g = guide_for(&["Dawn", "Light"]);
        g.show.title = "Orbit".into();
        let key = "orbit-";
        store_guide(&db, key, &g, Some(""))?;
        correct(&db, 4, 1, 2)?;
        // Recreate the old cached assignments, including an incorrect still.
        db.execute_batch(
            "UPDATE tv_episodes SET season=1,number=1,title='Dawn',still='wrong',verified=1
             WHERE media IN (2,3);
             DELETE FROM settings WHERE key='tv_collection_version';",
        )?;
        let check = || -> Result<()> {
            let all = items(&db, true)?;
            let item = |id| all.iter().find(|m| m.id == id).unwrap();
            let episode = |id| item(id).episode.as_ref().unwrap();
            assert_eq!(all.len(), 5);
            assert_eq!(item(1).title, "Dawn");
            assert_eq!(item(2).title, "S01E01 · Dusk · Deep Sky");
            assert_eq!(episode(2).series, key);
            assert_eq!(episode(2).season, EXTRAS_SEASON);
            assert!(!episode(2).verified && item(2).watched);
            assert_eq!(item(2).pos, 42.);
            assert_eq!(episode(3).season, EXTRAS_SEASON);
            assert_eq!(item(4).title, "Light");
            assert_eq!(episode(4).season, 1);
            assert_eq!(episode(5).series, "deepsky-");
            assert_eq!(episode(5).season, 1);
            Ok(())
        };
        index(&db)?;
        check()?;
        let writes = db.total_changes();
        index(&db)?;
        assert_eq!(db.total_changes(), writes);
        store_guide(&db, key, &g, Some(""))?;
        check()
    }

    #[test]
    fn guide_overrides_rip_names_and_offsets() {
        let g = guide_for(&["First Light", "Green Sky", "The Return"]);
        let match_file =
            |file: &str| resolve(&identify("TV", file), &g, 2500.).map(|(e, _)| (e.number, e.name));
        assert_eq!(
            match_file("Orbit/S01E02.blob.mkv"),
            Some((2, "Green Sky".into()))
        );
        assert_eq!(
            match_file("Orbit/00 Orbit First Light - Pilot Film 2003.mp4"),
            Some((1, "First Light".into()))
        );
        assert_eq!(
            match_file("Orbit/01 Orbit Green Sky - Episode 01 2003.mp4"),
            Some((2, "Green Sky".into()))
        );
        assert_eq!(
            match_file("Orbit/Season 1/The Return.mkv"),
            Some((3, "The Return".into()))
        );
        assert_eq!(match_file("Orbit/Extras/Episode 2.mkv"), None);
        assert_eq!(match_file("Orbit/abc902.mkv"), None);
    }

    #[test]
    fn ambiguous_names_only_fall_back_to_explicit_episode_numbers() {
        let guide = guide_for(&["Red Moon", "Red: Moon"]);
        for path in ["Orbit/Red.Moon.mkv", "Orbit/02.Red.Moon.mkv"] {
            assert!(resolve(&identify("TV", path), &guide, 1800.).is_none());
        }
        let h = identify("TV", "Orbit/S01E02.Red.Moon.mkv");
        assert_eq!(resolve(&h, &guide, 1800.).unwrap().0.number, 2);
    }

    #[test]
    fn merged_premiere_does_not_consume_the_following_episode() {
        let mut g = guide_for(&[
            "First Light",
            "Second Sunrise",
            "Third Day (1)",
            "Another Day (2)",
        ]);
        g.entries[0].runtime = 90;
        let h = identify(
            "TV",
            "Orbit/Orbit Season 01 Episode 01 & 02 - First Light.avi",
        );
        let (e, end) = resolve(&h, &g, 5400.).unwrap();
        assert_eq!((e.name.as_str(), end), ("First Light", 0));
        let h = identify("TV", "Orbit/Orbit Season 01 Episode 04 - Third Day.avi");
        assert_eq!(resolve(&h, &g, 2700.).unwrap().0.number, 3);
    }

    #[test]
    fn migration_preserves_corrections_history_and_newer_matches() -> Result<()> {
        let db = Db::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        db.execute_batch(
            "INSERT INTO roots(path,kind,name) VALUES('shows','TV','TV');
            INSERT INTO media(root,relative,title,year,stamp,pos,watched) VALUES
                (1,'Orbit/S01E01.mkv','','','v1',25,0),(1,'Orbit/S01E02.mkv','','','v1',0,1);",
        )?;
        index(&db)?;
        let key = "orbit-";
        let mut old = guide_for(&["Pilot", "Second", "Third"]);
        old.show.source = "https://www.tvmaze.com/shows/42/orbit".into();
        old.show.title = "Orbit".into();
        store_guide(&db, key, &old, Some(""))?;
        correct(&db, 1, 1, 3)?;
        let mut new = guide_for(&["Start", "Middle", "End"]);
        new.show.title = "Orbit".into();
        new.show.source = "https://www.themoviedb.org/tv/57".into();
        store_guide(&db, key, &new, Some(&old.show.source))?;
        store_guide(&db, key, &old, Some(""))?;
        assert_eq!(guide(&db, key)?.show.source, new.show.source);
        let first = items(&db, true)?.into_iter().find(|m| m.id == 1).unwrap();
        assert_eq!((first.pos, first.episode.unwrap().number), (25., 3));
        let second = items(&db, true)?.into_iter().find(|m| m.id == 2).unwrap();
        assert!(second.watched);
        assert_eq!(second.title, "Middle");
        Ok(())
    }

    #[test]
    fn double_feature_keeps_one_play_target() {
        let g = guide_for(&["Last Day (1)", "Last Day (2)"]);
        let h = identify("TV", "Orbit/Orbit.S01E01.Last.Day.1080p.mkv");
        let (title, end) = resolve(&h, &g, 5100.).unwrap();
        assert_eq!((title.name, end), ("Last Day".into(), 2));
        assert_eq!(resolve(&h, &g, 2550.).unwrap().1, 0);
    }

    #[test]
    fn only_consistent_tagged_episode_prefixes_can_supplement_a_show_folder() -> Result<()> {
        let db = Db::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        db.execute(
            "INSERT INTO roots(path,kind,name) VALUES('shows','TV','TV')",
            [],
        )?;
        let add = |file: &str| {
            db.execute(
                "INSERT INTO media(root,relative,title,year,stamp) VALUES(1,?,'','','v1')",
                [format!("Signal Rigde (2025)/{file}")],
            )
        };
        add("Season 1/Signal.Ridge.S01E01.Home.mkv")?;
        add("Season 1/Signal Ridge (2025) - 1x02 - Lost.mkv")?;
        add("Extras/Signal.Bridge.S01E03.Preview.mkv")?;
        add("Season 1/Signal.Bridge.1998.S01E04.mkv")?;
        index(&db)?;
        let hint = || series_hint(&db, "signalrigde-2025", "Signal Rigde", "2025");
        assert_eq!(hint()?.as_deref(), Some("Signal Ridge"));
        add("Season 1/Signal.Bridge.S01E05.mkv")?;
        index(&db)?;
        assert_eq!(hint()?, None);
        Ok(())
    }
}

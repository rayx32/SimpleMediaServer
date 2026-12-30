//! TV catalog. The media row keeps the stable playback identity and history.
//! A guide can be replaced or corrected without renaming any video.
mod identify;
pub mod provider;
use self::{
    identify::{identify, normalized, Hint, EXTRAS_SEASON, UNKNOWN_SEASON},
    provider::{Entry, Guide},
};
use crate::{db::*, scan};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use simple_media_shared::Show;
use std::{collections::HashMap, thread, time::Duration};

fn resolve(h: &Hint, guide: &Guide, duration: f64) -> Option<(Entry, i64)> {
    if h.season == EXTRAS_SEASON {
        return None;
    }
    if h.season == UNKNOWN_SEASON {
        let mut matches = guide
            .entries
            .iter()
            .filter(|e| normalized(&e.name) == normalized(&h.title));
        let single = matches.next()?;
        return matches.next().is_none().then(|| (single.clone(), 0));
    }
    let season = guide.entries.iter().filter(|e| e.season == h.season);
    let clean = normalized(&h.title);
    // A unique name can disambiguate DVD, broadcast and zero-based numbering.
    let mut named = season
        .clone()
        .filter(|e| !clean.is_empty() && normalized(&e.name) == clean);
    let exact = named.next().filter(|_| named.next().is_none());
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
    let mut end = h.through;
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
    let mut query=db.prepare("SELECT m.id,r.name,m.relative,m.duration FROM media m JOIN roots r ON m.root=r.id LEFT JOIN tv_episodes e ON m.id=e.media WHERE kind='TV' AND e.media IS NULL")?;
    let rows = query
        .query_map([], video)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let tx = db.unchecked_transaction()?;
    let mut guides = HashMap::new();
    for (id, root, name, duration) in rows {
        let h = identify(&root, &name);
        let key = format!("{}-{}", normalized(&h.show), h.year);
        if !guides.contains_key(&key) {
            tx.execute(
                "INSERT OR IGNORE INTO tv_shows(key,title,year) VALUES(?,?,?)",
                params![key, h.show, h.year],
            )?;
            guides.insert(key.clone(), guide(&tx, &key)?);
        }
        let guide = &guides[&key];
        assign(&tx, id, &key, h, duration, guide)?;
        if !guide.entries.is_empty() {
            tx.execute(
                "UPDATE media SET poster=?,backdrop=?,art_rev=art_rev+1 WHERE id=?",
                params![guide.poster, guide.background, id],
            )?;
        }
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

pub fn apply(db: &Db, key: &str, provider_id: i64, manual: bool) -> Result<()> {
    let mut q=db.prepare("SELECT m.id,r.name,m.relative,m.duration FROM tv_episodes e JOIN media m ON e.media=m.id JOIN roots r ON m.root=r.id WHERE e.series=?")?;
    let videos = q
        .query_map([key], video)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(!videos.is_empty(), "Series unavailable");
    let dvd = videos.iter().any(|(_, root, name, _)| {
        identify(root, name).pilot || name.to_lowercase().contains("dvd order")
    });
    let g = provider::fetch(provider_id, dvd)?;
    let tx = db.unchecked_transaction()?;
    if tx.execute("UPDATE tv_shows SET title=?,year=?,guide=?,next_lookup=unixepoch()+604800 WHERE key=? AND (guide IS NULL OR ? OR json_extract(guide,'$.show.source')=?)",
        params![g.show.title,g.show.year,serde_json::to_string(&g)?,key,manual,g.show.source])?==0{return Ok(())}
    if manual {
        tx.execute("UPDATE tv_episodes SET manual=0 WHERE series=?", [key])?;
    }
    // A scan may have discovered more episodes while the guide downloaded.
    let videos = q
        .query_map([key], video)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, root, name, duration) in videos {
        assign(&tx, id, key, identify(&root, &name), duration, &g)?;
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
fn poll(db: &Db) -> Result<()> {
    if scan::playing() || get(db, "tvLookup") == "no" {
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
        let id = match source
            .as_deref()
            .and_then(|url| url.split("/shows/").nth(1)?.split('/').next()?.parse().ok())
        {
            Some(id) => id,
            None => provider::lookup(&title, &year)?,
        };
        apply(db, &key, id, false)?;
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
    fn double_feature_keeps_one_play_target() {
        let g = guide_for(&["Last Day (1)", "Last Day (2)"]);
        let h = identify("TV", "Orbit/Orbit.S01E01.Last.Day.1080p.mkv");
        let (title, end) = resolve(&h, &g, 5100.).unwrap();
        assert_eq!((title.name, end), ("Last Day".into(), 2));
        assert_eq!(resolve(&h, &g, 2550.).unwrap().1, 0);
    }
}

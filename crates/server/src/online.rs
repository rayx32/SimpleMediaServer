mod artwork;
mod movies;
pub(crate) mod tmdb;

use crate::{db::*, movie_extras, scan, title_match};
use anyhow::{bail, ensure, Context, Result};
pub(crate) use artwork::cache_artwork;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{fs, thread, time::Duration};
use ureq::Agent;
use urlencoding::encode;
pub(crate) fn client() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(16)))
        .user_agent(concat!("SimpleMedia v", env!("CARGO_PKG_VERSION")))
        .max_redirects(0)
        .build()
        .into()
}
fn service_error(e: ureq::Error) -> anyhow::Error {
    anyhow::anyhow!(match e {
        ureq::Error::StatusCode(401 | 403) =>
            "Access denied. Check the API key and account settings.",
        ureq::Error::StatusCode(429 | 406) => "Provider limit reached. Try again later.",
        _ => "Provider unavailable. Check the connection and credentials.",
    })
}
fn art(id: i64, key: &str, name: &str, width: &str) -> Result<String> {
    let url = tmdb::image_url(key, width).context("No image")?;
    let file = format!("{name}-{id}.jpg");
    let dest = data().join("cache").join(&file);
    cache_artwork(&dest, &url)?;
    Ok(file)
}
pub fn apply(db: &Db, item: i64, id: i64, manual: bool) -> Result<()> {
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM movie_extras WHERE media=?)",
            [item],
            |r| r.get::<_, bool>(0)
        )?,
        "Choose the main movie to identify its extras"
    );
    let row = tmdb::get_json(db, &format!("movie/{id}"))?;
    let cover = art(
        id,
        row["poster_path"].as_str().unwrap_or(""),
        "cover",
        "w342",
    )
    .unwrap_or_default();
    let back = art(
        id,
        row["backdrop_path"].as_str().unwrap_or(""),
        "back",
        "w1280",
    )
    .unwrap_or_default();
    db.execute("UPDATE media SET title=?,overview=?,year=?,tmdb=?,poster=CASE WHEN poster LIKE 'local:%' THEN poster ELSE ? END,backdrop=?,art_rev=art_rev+1 WHERE id=? AND (tmdb=0 OR ?) AND id NOT IN (SELECT media FROM movie_extras)",
 params![text(&row,"title")?,row["overview"].as_str().unwrap_or(""),title_match::year(&row["release_date"]),id,cover,back,item,manual])?;
    Ok(())
}
// Keep previous guides available until a complete replacement is ready.
pub fn queue_tv_matches(db: &Db) -> Result<()> {
    db.execute("UPDATE tv_shows SET next_lookup=0
        WHERE (guide IS NULL OR json_extract(guide,'$.show.source') LIKE 'https://www.tvmaze.com/shows/%')
        AND next_lookup>0 AND title<>'Unidentified series'", [])?;
    Ok(())
}

pub fn retry_unmatched(db: &Db) -> Result<()> {
    const MOVIE_VERSION: &str = "1";
    let tx = db.unchecked_transaction()?;
    if get(&tx, "movie_match_version") != MOVIE_VERSION {
        tx.execute(
            "UPDATE media SET next_lookup=0 WHERE tmdb=0 AND next_lookup>0
             AND root IN (SELECT id FROM roots WHERE kind='Movies')
             AND id NOT IN (SELECT media FROM movie_extras)",
            [],
        )?;
        set(&tx, "movie_match_version", MOVIE_VERSION)?;
    }
    const TV_VERSION: &str = "2";
    if get(&tx, "tv_match_version") != TV_VERSION {
        queue_tv_matches(&tx)?;
        set(&tx, "tv_match_version", TV_VERSION)?;
    }
    tx.commit()?;
    Ok(())
}

pub fn worker() -> Result<()> {
    let db = open()?;
    loop {
        thread::sleep(Duration::from_secs(2));
        if get(&db, "tmdb").is_empty() || scan::playing() {
            continue;
        }
        if let Some(id) = movie_extras::next_lookup(&db)? {
            let result = tmdb::get_json(&db, &format!("movie/{id}/videos"))
                .and_then(|videos| movie_extras::apply_videos(&db, id, &videos));
            if let Err(e) = result {
                eprintln!("TMDB videos: {e}");
                db.execute("UPDATE movie_extras SET next_lookup=unixepoch()+300 WHERE movie IN (SELECT id FROM media WHERE tmdb=?)", [id])?;
            }
            continue;
        }
        let row = db
            .query_row(
                "SELECT m.id,m.title,m.year,m.relative FROM media m JOIN roots r ON r.id=m.root
             WHERE tmdb=0 AND kind='Movies' AND online=1 AND next_lookup<unixepoch()
               AND m.id NOT IN (SELECT media FROM movie_extras)
             ORDER BY next_lookup LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((item, name, year, relative)) = row {
            db.execute(
                "UPDATE media SET next_lookup=unixepoch()+86400 WHERE id=?",
                [item],
            )?;
            let result = movies::identify(&db, &name, &year, &relative).and_then(|id| {
                if let Some(id) = id {
                    apply(&db, item, id, false)?;
                }
                Ok(())
            });
            if let Err(e) = result {
                eprintln!("TMDB: {e}");
                db.execute(
                    "UPDATE media SET next_lookup=unixepoch()+300 WHERE id=?",
                    [item],
                )?;
                thread::sleep(Duration::from_secs(30))
            }
        }
    }
}

fn os(db: &Db, route: &str, body: Option<Value>, jwt: &str) -> Result<Value> {
    let key = get(db, "opensubs");
    ensure!(
        !key.is_empty(),
        "Set the OpenSubtitles API key in Settings."
    );
    let url = format!("https://api.opensubtitles.com/api/v1/{route}");
    let mut res = if let Some(body) = body {
        let mut req = client()
            .post(&url)
            .header("Api-Key", &key)
            .header("Accept", "application/json");
        if !jwt.is_empty() {
            req = req.header("Authorization", format!("Bearer {jwt}"))
        }
        req.send_json(body)
    } else {
        client()
            .get(&url)
            .header("Api-Key", &key)
            .header("Accept", "application/json")
            .call()
    }
    .map_err(service_error)?;
    Ok(res.body_mut().read_json()?)
}
fn login(db: &Db) -> Result<String> {
    let username = get(db, "username");
    let password = get(db, "password");
    if username.is_empty() && password.is_empty() {
        return Ok(String::new());
    }
    ensure!(
        !username.is_empty() && !password.is_empty(),
        "Enter both username and password"
    );
    text(
        &os(
            db,
            "login",
            Some(json!({"username":username,"password":password})),
            "",
        )?,
        "token",
    )
}
pub fn verify(db: &Db, which: &str) -> Result<()> {
    if which == "tmdb" {
        tmdb::get_json(db, "configuration")?;
    } else if login(db)?.is_empty() {
        os(db, "infos/languages", None, "")?;
    }
    Ok(())
}
pub fn subtitles(db: &Db, id: i64) -> Result<Value> {
    let (title, year, tid): (String, String, i64) =
        db.query_row("SELECT coalesce(s.title,x.title,m.title),CASE WHEN x.media IS NULL THEN m.year ELSE '' END,CASE WHEN x.media IS NULL THEN m.tmdb ELSE 0 END
            FROM media m LEFT JOIN tv_episodes e ON e.media=m.id LEFT JOIN tv_shows s ON s.key=e.series
            LEFT JOIN movie_extras x ON x.media=m.id WHERE m.id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    let mut lang = get(db, "language");
    if lang.is_empty() {
        lang = "en".into()
    }
    let episode = db
        .query_row(
            "SELECT season,number FROM tv_episodes WHERE media=? AND season>0 AND number>0",
            [id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let q = if let Some((season, num)) = episode {
        format!(
            "query={}&season_number={season}&episode_number={num}",
            encode(&title)
        )
    } else if tid > 0 {
        format!("tmdb_id={tid}")
    } else {
        format!(
            "query={}{}",
            encode(&title),
            if year.is_empty() {
                String::new()
            } else {
                format!("&year={year}")
            }
        )
    };
    let rows = os(db, &format!("subtitles?languages={lang}&{q}"), None, "")?;
    let mut choices = vec![];
    for row in rows["data"]
        .as_array()
        .context("No subtitle results")?
        .iter()
        .take(20)
    {
        let a = &row["attributes"];
        let f = &a["files"][0];
        if let Some(n) = f["file_id"].as_i64() {
            let name = f["file_name"]
                .as_str()
                .or_else(|| a["release"].as_str())
                .unwrap_or("Subtitles");
            choices.push(json!({"id":n,"name":format!("{} · {}{}",lang,name,if a["hearing_impaired"]==true{" · SDH"}else{""})}));
        }
    }
    Ok(Value::Array(choices))
}
pub fn subtitle_path(n: i64) -> std::path::PathBuf {
    data().join("cache").join(format!("sub-{n}.srt"))
}
pub fn cached(db: &Db, id: i64) -> Result<Vec<i64>> {
    let mut q = db.prepare(
        "SELECT file FROM tracks t JOIN media m ON t.media=m.id AND t.stamp=m.stamp WHERE media=?",
    )?;
    let rows = q
        .query_map([id], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter(|n| subtitle_path(*n).is_file())
        .collect())
}
pub fn download(db: &Db, id: i64, n: i64, name: &str) -> Result<()> {
    let dest = subtitle_path(n);
    if !dest.is_file() {
        let auth = login(db)?;
        let v = os(
            db,
            "download",
            Some(json!({"file_id":n,"sub_format":"srt"})),
            &auth,
        )?;
        let url = text(&v, "link")?;
        let host = url
            .strip_prefix("https://")
            .and_then(|s| s.split('/').next())
            .unwrap_or("");
        ensure!(
            host.ends_with(".opensubtitles.com")
                || host.ends_with(".opensubtitles.org")
                || host.ends_with(".opensubtitles.vip"),
            "Unrecognised download host"
        );
        let b = client()
            .get(&url)
            .call()
            .map_err(service_error)?
            .body_mut()
            .with_config()
            .limit(3_000_000)
            .read_to_vec()?;
        if !b.windows(3).any(|x| x == b"-->") || b.contains(&0) {
            bail!("Expected a plain SRT subtitle file")
        }
        let tmp = dest.with_extension(token());
        fs::write(&tmp, b)?;
        fs::rename(tmp, &dest)?;
    }
    db.execute("INSERT OR REPLACE INTO tracks(media,stamp,file,name) SELECT id,stamp,?,? FROM media WHERE id=?",params![n,name,id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrading_requeues_unmatched_titles_and_legacy_guides_once() -> Result<()> {
        let db = Db::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        db.execute_batch(
            "INSERT INTO roots(id,path,kind,name) VALUES (1,'a','Movies','Movies'),(2,'b','TV','TV');
             INSERT INTO media(id,root,relative,title,year,stamp,tmdb,next_lookup) VALUES
             (1,1,'film.mp4','Film','2024','v1',0,500),
             (2,1,'edited.mp4','Edited','2024','v1',10,500),
             (3,1,'Extras/clip.mp4','Clip','2024','v1',0,500),
             (4,2,'episode.mp4','Episode','2024','v1',0,500);
             INSERT INTO tv_shows(key,title,year,guide,next_lookup) VALUES
             ('found','Matched','2020','{\"show\":{\"source\":\"https://www.themoviedb.org/tv/37\"}}',500),
             ('old','Legacy','2019','{\"show\":{\"source\":\"https://www.tvmaze.com/shows/73/legacy\"}}',500),('missing','Missing','2021',NULL,500),
             ('unknown','Unidentified series','',NULL,500);
             INSERT INTO movie_extras(media,movie,title,category) VALUES(3,1,'Clip','Extra');",
        )?;
        retry_unmatched(&db)?;
        let due = || {
            db.query_row(
                "SELECT group_concat(id) FROM media WHERE next_lookup=0",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
        };
        let due_tv = || {
            db.query_row(
                "SELECT group_concat(key) FROM (SELECT key FROM tv_shows WHERE next_lookup=0 ORDER BY key)",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
        };
        assert_eq!(due()?.as_deref(), Some("1"));
        assert_eq!(due_tv()?.as_deref(), Some("missing,old"));
        db.execute("UPDATE media SET next_lookup=600 WHERE id=1", [])?;
        db.execute(
            "UPDATE tv_shows SET next_lookup=600 WHERE key IN ('missing','old')",
            [],
        )?;
        retry_unmatched(&db)?;
        assert_eq!(due()?, None);
        assert_eq!(due_tv()?, None);
        Ok(())
    }
}

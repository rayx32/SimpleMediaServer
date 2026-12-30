use crate::{db::*, scan};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{fs, thread, time::Duration};
use ureq::Agent;
use urlencoding::encode;
pub(crate) fn client() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(16)))
        .user_agent("SimpleMedia v0.1.0")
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
fn tmdb(db: &Db, route: &str) -> Result<Value> {
    let key = get(db, "tmdb");
    ensure!(!key.is_empty(), "Set your TMDB key in Online services");
    let url = format!("https://api.themoviedb.org/3/{route}");
    let req = client().get(&url);
    let req = if key.len() == 32 {
        req.query("api_key", &key)
    } else {
        req.header("Authorization", format!("Bearer {key}"))
    };
    Ok(req.call().map_err(service_error)?.body_mut().read_json()?)
}
pub fn search(db: &Db, name: &str, year: &str) -> Result<Value> {
    let result = tmdb(
        db,
        &format!("search/movie?query={}&year={}", encode(name), encode(year)),
    )?;
    Ok(Value::Array(result["results"].as_array().context("Invalid TMDB result")?.iter().take(12).map(|r|json!({"title":r["title"],"id":r["id"],"year":r["release_date"].as_str().unwrap_or("").get(..4).unwrap_or("")})).collect()))
}
fn art(id: i64, key: &str, name: &str, width: &str) -> Result<String> {
    ensure!(
        key.starts_with('/')
            && key[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.')
            && key.ends_with(".jpg"),
        "No image"
    );
    let file = format!("{name}-{id}.jpg");
    let dest = data().join("cache").join(&file);
    if !dest.exists() {
        let bytes = client()
            .get(format!("https://image.tmdb.org/t/p/{width}{key}"))
            .call()
            .map_err(service_error)?
            .body_mut()
            .with_config()
            .limit(6_000_000)
            .read_to_vec()?;
        ensure!(bytes.starts_with(&[255, 216, 255]), "Invalid artwork");
        let temp = dest.with_extension(token());
        fs::write(&temp, &bytes)?;
        fs::rename(temp, dest)?;
    }
    Ok(file)
}
pub fn apply(db: &Db, item: i64, id: i64, manual: bool) -> Result<()> {
    let row = tmdb(db, &format!("movie/{id}"))?;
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
    db.execute("UPDATE media SET title=?,overview=?,year=?,tmdb=?,poster=CASE WHEN poster LIKE 'local:%' THEN poster ELSE ? END,backdrop=?,art_rev=art_rev+1 WHERE id=? AND (tmdb=0 OR ?)",
 params![text(&row,"title")?,row["overview"].as_str().unwrap_or(""),row["release_date"].as_str().unwrap_or("").get(..4).unwrap_or(""),id,cover,back,item,manual])?;
    Ok(())
}
pub fn worker() -> Result<()> {
    let db = open()?;
    loop {
        thread::sleep(Duration::from_secs(2));
        if get(&db, "tmdb").is_empty() || scan::playing() {
            continue;
        }
        let row=db.query_row("SELECT m.id,m.title,m.year FROM media m JOIN roots r ON r.id=m.root WHERE tmdb=0 AND kind='Movies' AND online=1 AND next_lookup<unixepoch() ORDER BY next_lookup LIMIT 1",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()?;
        if let Some((item, name, year)) = row {
            db.execute(
                "UPDATE media SET next_lookup=unixepoch()+86400 WHERE id=?",
                [item],
            )?;
            let result = search(&db, &name, &year).and_then(|v| {
                let mut matching = v.as_array().unwrap().iter().filter(|m| {
                    m["title"].as_str().unwrap_or("").to_lowercase() == name.to_lowercase()
                        && (year.is_empty() || m["year"] == year)
                });
                if let Some(r) = matching.next() {
                    if matching.next().is_none() {
                        apply(
                            &db,
                            item,
                            r["id"].as_i64().context("Missing TMDB ID")?,
                            false,
                        )?
                    }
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
        tmdb(db, "configuration")?;
    } else if login(db)?.is_empty() {
        os(db, "infos/languages", None, "")?;
    }
    Ok(())
}
pub fn subtitles(db: &Db, id: i64) -> Result<Value> {
    let (title, year, tid): (String, String, i64) =
        db.query_row("SELECT coalesce(s.title,m.title),m.year,m.tmdb FROM media m LEFT JOIN tv_episodes e ON e.media=m.id LEFT JOIN tv_shows s ON s.key=e.series WHERE m.id=?", [id], |r| {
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

use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
pub use simple_media_shared::{data, path, Episode, MediaItem, SECRET_KEYS};
use std::{fs, time::Duration};

pub type Db = Connection;
pub fn init() -> Result<Db> {
    simple_media_shared::private_dir(&data())?;
    fs::create_dir_all(data().join("cache"))?;
    let db = open()?;
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(db)
}
pub fn open() -> Result<Db> {
    let db = Connection::open(data().join("library.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(db)
}
pub fn get(db: &Db, k: &str) -> String {
    db.query_row("SELECT val FROM settings WHERE key=?", [k], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
        .unwrap_or_default()
}
pub fn set(db: &Db, k: &str, v: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO settings(key,val) VALUES (?,?)",
        [k, v],
    )?;
    Ok(())
}
pub fn preferences(db: &Db) -> Value {
    let mut j = json!({"autostart":get(db,"autostart")!="no","language":get(db,"language"),
 "tvLookup":get(db,"tvLookup")!="no", "metadata":!get(db,"tmdb").is_empty(),"autoSubs":get(db,"autoSubs")=="yes"});
    for k in SECRET_KEYS {
        j[k] = json!(!get(db, k).is_empty());
    }
    j
}
pub fn settings(db: &Db, j: &Value) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    for k in SECRET_KEYS {
        if let Some(v) = j[k].as_str() {
            ensure!(
                v.len() < 3000 && !v.contains(['\n', '\r']),
                "Invalid credential"
            );
            set(&tx, k, v)?
        }
    }
    for k in ["autostart", "autoSubs", "tvLookup"] {
        if let Some(v) = j[k].as_bool() {
            set(&tx, k, if v { "yes" } else { "no" })?
        }
    }
    if let Some(v) = j["language"].as_str() {
        ensure!(
            (2..=5).contains(&v.len()) && v.chars().all(|c| c.is_ascii_alphabetic() || c == '-'),
            "Choose a language"
        );
        set(&tx, "language", v)?
    }
    tx.commit()?;
    Ok(())
}
pub fn token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|v| format!("{v:02x}")).collect()
}
pub fn text(v: &Value, k: &str) -> Result<String> {
    Ok(v[k].as_str().context("Missing selection")?.to_string())
}
pub fn items(db: &Db, local: bool) -> Result<Vec<MediaItem>> {
    let mut q = db.prepare(
        "SELECT m.id,coalesce(e.title,x.title,m.title),m.year,coalesce(e.summary,m.overview),m.duration,m.pos,m.watched,m.width,m.height,m.codec,m.online,
                m.poster<>'',m.backdrop<>'',m.root,CASE WHEN ? THEN m.relative END,
                kind,m.added,m.changed,m.art_rev,m.tmdb,e.series,e.season,e.number,e.through,e.verified,
                x.movie,coalesce(CASE WHEN x.checked_tmdb=parent.tmdb THEN x.tmdb_category END,x.category)
         FROM media m JOIN roots r ON m.root=r.id LEFT JOIN tv_episodes e ON e.media=m.id
         LEFT JOIN movie_extras x ON x.media=m.id LEFT JOIN media parent ON parent.id=x.movie
         WHERE (r.kind='Movies' AND (x.media IS NULL OR x.movie IS NOT NULL)) OR e.media IS NOT NULL
         ORDER BY coalesce(e.title,x.title,m.title) COLLATE NOCASE",
    )?;
    let list = q
        .query_map([local], |r| {
            let mut item = MediaItem {
                movie_extra: None,
                episode: if let Some(series) = r.get::<_, Option<String>>(20)? {
                    Some(Episode {
                        series,
                        season: r.get(21)?,
                        number: r.get(22)?,
                        through: r.get(23)?,
                        verified: r.get(24)?,
                    })
                } else {
                    None
                },
                id: r.get(0)?,
                title: r.get(1)?,
                year: r.get(2)?,
                overview: r.get(3)?,
                duration: r.get(4)?,
                pos: r.get(5)?,
                watched: r.get(6)?,
                width: r.get(7)?,
                height: r.get(8)?,
                codec: r.get(9)?,
                online: r.get(10)?,
                poster: r.get(11)?,
                backdrop: r.get(12)?,
                root: r.get(13)?,
                file: r.get(14)?,
                kind: r.get(15)?,
                added: r.get(16)?,
                changed: r.get(17)?,
                rev: r.get(18)?,
                tmdb: r.get(19)?,
            };
            // An old scan may have matched a bonus clip to an unrelated film.
            if let Some(movie) = r.get(25)? {
                item.movie_extra = Some(simple_media_shared::MovieExtra {
                    movie,
                    category: r.get(26)?,
                });
                item.kind = "Extras".into();
                item.tmdb = 0;
                item.year.clear();
                item.overview.clear();
                item.poster = false;
                item.backdrop = false;
            }
            Ok(item)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(list)
}
pub fn progress(
    db: &Db,
    id: i64,
    pos: f64,
    duration: f64,
    done: bool,
    session: &str,
) -> Result<()> {
    ensure!(pos.is_finite() && duration.is_finite(), "Invalid position");
    db.execute("UPDATE media SET pos=?1,watched=?2,changed=unixepoch(),duration=CASE WHEN ?3>0 THEN ?3 ELSE duration END WHERE id=?4 AND session=?5",params![if done{0.0}else{pos.max(0.)},done,duration,id,session])?;
    Ok(())
}

pub fn api_key(db: &Db) -> Result<String> {
    db.execute(
        "INSERT OR IGNORE INTO settings(key,val) VALUES ('api_key',?)",
        [token()],
    )?;
    let s = get(db, "api_key");
    ensure!(s.len() == 64, "Invalid API credential");
    Ok(s)
}

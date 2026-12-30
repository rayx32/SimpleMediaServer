use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub type Db = Connection;
pub fn data() -> PathBuf {
    env::var_os("SIMPLE_MEDIA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::data_local_dir()
                .expect("No home directory")
                .join("simple-media")
        })
}
pub fn init() -> Result<Db> {
    fs::create_dir_all(data())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(data())?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(data(), fs::Permissions::from_mode(0o700))?;
        }
    }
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
pub const SECRET_KEYS: [&str; 4] = ["tmdb", "opensubs", "username", "password"];
pub fn preferences(db: &Db) -> Value {
    let mut j = json!({"autostart":get(db,"autostart")!="no","language":get(db,"language"),
 "metadata":!get(db,"tmdb").is_empty(),"autoSubs":get(db,"autoSubs")=="yes"});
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
    for k in ["autostart", "autoSubs"] {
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
pub fn num(v: &Value) -> Result<i64> {
    v["id"].as_i64().context("Missing ID")
}
pub fn path(p: &Path) -> Result<&str> {
    p.to_str().context("Unsupported file name")
}
pub fn items(db: &Db) -> Result<Value> {
    let mut q=db.prepare("SELECT m.id,title,year,overview,duration,pos,watched,width,height,codec,online,poster<>'',backdrop<>'',m.root,relative,kind,added,changed,art_rev,tmdb FROM media m JOIN roots r ON m.root=r.id ORDER BY title COLLATE NOCASE")?;
    let list=q.query_map([],|r|Ok(json!({
 "id":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?,"year":r.get::<_,String>(2)?,"overview":r.get::<_,String>(3)?,
 "duration":r.get::<_,f64>(4)?,"pos":r.get::<_,f64>(5)?,"watched":r.get::<_,bool>(6)?,
 "width":r.get::<_,i64>(7)?,"height":r.get::<_,i64>(8)?,"codec":r.get::<_,String>(9)?,
 "online":r.get::<_,bool>(10)?,"poster":r.get::<_,bool>(11)?,"backdrop":r.get::<_,bool>(12)?,
 "root":r.get::<_,i64>(13)?,"file":r.get::<_,String>(14)?,"kind":r.get::<_,String>(15)?,
 "added":r.get::<_,i64>(16)?,"changed":r.get::<_,i64>(17)?,"rev":r.get::<_,i64>(18)?,"tmdb":r.get::<_,i64>(19)?
 })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Value::Array(list))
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

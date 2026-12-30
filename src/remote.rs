// The optional remote client uses an authenticated, loopback-only SSH forward.
// The local cache and credentials are isolated per forwarded port.
use crate::db::*;
use anyhow::{ensure, Context, Result};
use rusqlite::params;
use serde_json::{json, Value};
use std::{env, fs, time::Duration};
pub fn active() -> bool {
    env::var_os("SM_TUNNEL_PORT").is_some()
}
pub fn url(route: &str) -> Result<String> {
    let port = env::var("SM_TUNNEL_PORT")?.parse::<u16>()?;
    Ok(format!("http://127.0.0.1:{port}/v1/{route}"))
}
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .max_redirects(0)
        .build()
        .into()
}
pub fn auth(db: &Db) -> Result<String> {
    let key = get(db, "remote_token");
    ensure!(
        key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit()),
        "Enter the server token in Settings"
    );
    Ok(format!("Bearer {key}"))
}
pub fn push(db: &Db, id: i64) -> Result<()> {
    let value = db.query_row("SELECT pos,watched FROM media WHERE id=?", [id], |r| {
        Ok(json!({"pos":r.get::<_,f64>(0)?,"watched":r.get::<_,bool>(1)?}))
    })?;
    agent()
        .post(url(&format!("items/{id}/progress"))?)
        .header("Authorization", auth(db)?)
        .send_json(value)?;
    Ok(())
}
pub fn refresh(db: &Db) -> Result<Value> {
    let mut response = agent()
        .get(url("items")?)
        .header("Authorization", auth(db)?)
        .call()
        .context("Check the SSH connection and library token")?;
    let rows: Vec<Value> = response
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_json()?;
    let tx = db.unchecked_transaction()?;
    tx.execute("INSERT OR IGNORE INTO roots(id,volume,path,kind,name) VALUES(1,'remote','movies','Movies','Movies'),(2,'remote','tv','TV','TV')",[])?;
    tx.execute("UPDATE media SET online=0", [])?;
    for m in &rows {
        let id = num(m)?;
        let rev = m["rev"].as_i64().unwrap_or_default();
        let pic = |name: &str| {
            if m[name] == true {
                format!("remote-{id}-{rev}-{name}.jpg")
            } else {
                String::new()
            }
        };
        tx.execute("INSERT INTO media(id,root,relative,title,year,stamp,overview,tmdb,width,height,codec,pos,watched,online,duration,poster,backdrop,added,changed) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET codec=excluded.codec,width=excluded.width,height=excluded.height,stamp=excluded.stamp,title=excluded.title,year=excluded.year,tmdb=excluded.tmdb,overview=excluded.overview,poster=excluded.poster,backdrop=excluded.backdrop,pos=excluded.pos,watched=excluded.watched,online=excluded.online,duration=excluded.duration,changed=excluded.changed",
 params![id,if m["kind"]=="TV"{2}else{1},id.to_string(),m["title"].as_str().context("Invalid title")?,m["year"].as_str().context("Invalid year")?,format!("{id}-{rev}"),m["overview"].as_str().context("Invalid overview")?,m["tmdb"].as_i64().context("Invalid tmdb")?,m["width"].as_i64().context("Invalid width")?,m["height"].as_i64().context("Invalid height")?,m["codec"].as_str().context("Invalid codec")?,m["pos"].as_f64().context("Invalid pos")?,m["watched"].as_bool().context("Invalid watched")?,m["online"].as_bool().context("Invalid online")?,m["duration"].as_f64().context("Invalid duration")?,pic("poster"),pic("backdrop"),m["added"].as_i64().context("Invalid added")?,m["changed"].as_i64().context("Invalid changed")?])?;
    }
    tx.commit()?;
    let bearer = auth(db)?;
    std::thread::spawn(move || {
        for m in rows {
            for name in ["poster", "backdrop"] {
                if m[name] != true {
                    continue;
                }
                let id = m["id"].as_i64().unwrap_or(0);
                let rev = m["rev"].as_i64().unwrap_or_default();
                let file = data()
                    .join("cache")
                    .join(format!("remote-{id}-{rev}-{name}.jpg"));
                if file.exists() {
                    continue;
                }
                let Ok(uri) = url(&format!("items/{id}/{name}")) else {
                    continue;
                };
                if let Ok(mut r) = agent().get(uri).header("Authorization", &bearer).call() {
                    if let Ok(bytes) = r.body_mut().with_config().limit(6_000_000).read_to_vec() {
                        if bytes.starts_with(&[255, 216, 255]) {
                            let _ = fs::write(&file, bytes);
                            if let Ok(db) = open() {
                                let _ = db
                                    .execute("UPDATE media SET art_rev=art_rev+1 WHERE id=?", [id]);
                            }
                        }
                    }
                }
            }
        }
    });
    Ok(json!({"message":"Library refreshed"}))
}

//! Headless library, storage, metadata and streaming service.
mod commands;
mod db;
mod filename;
mod http;
mod movie_extras;
mod online;
mod scan;
mod sidecars;
mod storage;
mod title_match;
mod tv;

use anyhow::{ensure, Result};
use simple_media_shared::{data, local_token, port};
use std::{fs, thread};

fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Keep this lease alive for the lifetime of the hosting process. A second
/// local launcher reuses the running service instead of starting more workers.
pub fn start() -> Result<Option<fs::File>> {
    let db = db::init()?;
    let lock = fs::File::create(data().join("service.lock"))?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    // The pairing token is deliberately less privileged than this local key.
    let admin = match fs::read_to_string(local_token()) {
        Ok(key) => key,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = db::token();
            let tmp = data().join("local.token.tmp");
            fs::write(&tmp, &key)?;
            fs::rename(tmp, local_token())?;
            key
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(
        admin.len() == 64 && admin.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid local credential"
    );
    movie_extras::index(&db)?;
    tv::index(&db)?;
    online::retry_unmatched(&db)?;
    http::run(port()?, db::api_key(&db)?, admin)?;
    thread::spawn(|| {
        if let Err(e) = online::worker() {
            eprintln!("Metadata worker: {e}");
        }
    });
    thread::spawn(|| {
        if let Err(e) = scan::worker() {
            eprintln!("Library worker: {e}");
        }
    });
    thread::spawn(|| {
        if let Err(e) = tv::worker() {
            eprintln!("TV metadata worker: {e}");
        }
    });
    Ok(Some(lock))
}

pub fn cli(args: &[String]) -> Result<()> {
    let mode = args.first().map(String::as_str).unwrap_or("server");
    match mode {
        "version" | "--version" => {
            println!("Simple Media Server {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "server" => {
            let Some(_lease) = start()? else {
                return Ok(());
            };
            loop {
                thread::park()
            }
        }
        _ => {}
    }
    let conn = db::init()?;
    match mode {
        "enabled" => {
            if db::get(&conn, "autostart") == "no" { std::process::exit(1) }
            Ok(())
        }
        "mount-selected" => {
            for d in storage::drives(&conn)? {
                if d.auto && d.mount.is_empty() {
                    if let Err(e) = storage::drive_action(&conn, &d.uuid, "mount") {
                        eprintln!("{e}")
                    }
                }
            }
            scan::request(&conn)
        }
        "token" => {
            println!("{}", db::api_key(&conn)?);
            Ok(())
        }
        "scan" => scan::run(&conn, &storage::drives(&conn).unwrap_or_default()),
        _ => anyhow::bail!("Usage: simple-media-server [server | scan | token | enabled | mount-selected | version]"),
    }
}

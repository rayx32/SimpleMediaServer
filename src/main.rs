mod db;
mod online;
mod player;
mod remote;
mod scan;
mod server;
mod storage;
mod ui;
use anyhow::Result;
use std::{env, thread};
slint::include_modules!();

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("client");
    if mode == "version" {
        println!("Simple Media {} · Slint", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if mode == "bridge" {
        return player::bridge(&db::open()?, &args[1..]);
    }
    if mode == "remote" {
        let port = args
            .get(1)
            .ok_or_else(|| anyhow::anyhow!("Specify a forwarded loopback port"))?
            .parse::<u16>()?;
        env::set_var("SM_TUNNEL_PORT", port.to_string());
        env::set_var(
            "SIMPLE_MEDIA_HOME",
            db::data().join(format!("remote-{port}")),
        );
        let db = db::init()?;
        if args.iter().any(|v| v == "--pair") {
            let mut key = String::new();
            std::io::stdin().read_line(&mut key)?;
            db::set(&db, "remote_token", key.trim())?;
            remote::auth(&db)?;
        }
        return ui::run(db, !args.iter().any(|a| a == "--windowed"));
    }
    let conn = db::init()?;
    match mode {
        "enabled" => {
            if db::get(&conn, "autostart") == "no" {
                std::process::exit(1)
            }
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
        "server" | "client" | "--windowed" => {
            let lock = std::fs::File::create(db::data().join("service.lock"))?;
            if (mode == "server" || env::var_os("SIMPLE_MEDIA_MANAGED").is_none())
                && lock.try_lock().is_ok()
            {
                let port = env::var("SIMPLE_MEDIA_PORT")
                    .unwrap_or_else(|_| "8787".into())
                    .parse()?;
                if let Err(e) = server::run(port, db::api_key(&conn)?) {
                    eprintln!("Streaming API unavailable: {e}")
                }
                thread::spawn(|| {
                    if let Err(e) = online::worker() {
                        eprintln!("Metadata worker: {e}")
                    }
                });
                thread::spawn(|| {
                    if let Err(e) = scan::worker() {
                        eprintln!("Library worker: {e}")
                    }
                });
            } else if mode == "server" {
                return Ok(());
            }
            if mode == "server" {
                loop {
                    thread::park()
                }
            }
            let singleton = std::fs::File::create(db::data().join("client.lock"))?;
            if singleton.try_lock().is_err() {
                return Ok(());
            }
            ui::run(conn, !args.iter().any(|a| a == "--windowed"))
        }
        _ => anyhow::bail!(
            "Usage: simple-media [client [--windowed] | server | remote PORT | scan | enabled | token | version]"
        ),
    }
}

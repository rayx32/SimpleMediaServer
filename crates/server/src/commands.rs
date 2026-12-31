//! Application operations for both the standalone and embedded server.
use crate::online::tmdb::Kind;
use crate::{db::*, online, scan, sidecars, storage, tv};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use simple_media_shared::{Admin, Command, Drive, Library, Playback, Session};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

// PRAGMA data_version is comparable only on the same connection. Never
// hold this observer lock during a file scan, provider call or HTTP transfer.
pub struct Observer {
    db: Mutex<Db>,
    instance: u64,
}
impl Observer {
    pub fn new() -> Result<Self> {
        Ok(Self {
            db: Mutex::new(open()?),
            instance: rand::random(),
        })
    }
    fn revision(&self) -> Result<u64> {
        let version: u32 = self
            .db
            .lock()
            .unwrap()
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        Ok(self.instance.wrapping_add(version.into()))
    }
}

pub fn artwork(db: &Db, id: i64, kind: &str) -> Result<PathBuf> {
    ensure!(
        matches!(kind, "poster" | "backdrop" | "season" | "still"),
        "Unknown artwork type"
    );
    let key: String = match kind {
        "season" => db.query_row("SELECT cover FROM tv_episodes WHERE media=?", [id], |r| {
            r.get(0)
        })?,
        "still" => db.query_row("SELECT still FROM tv_episodes WHERE media=?", [id], |r| {
            r.get(0)
        })?,
        _ => db.query_row(&format!("SELECT {kind} FROM media WHERE id=?"), [id], |r| {
            r.get(0)
        })?,
    };
    if key.starts_with("https://") {
        return tv::provider::image(&key);
    }
    ensure!(!key.is_empty(), "No artwork");
    let file = if let Some(name) = key.strip_prefix("local:") {
        storage::file(db, id)?.with_file_name(Path::new(name).file_name().context("Invalid image")?)
    } else {
        ensure!(
            Path::new(&key).file_name().and_then(|n| n.to_str()) == Some(&key),
            "Invalid image"
        );
        data().join("cache").join(key)
    };
    ensure!(!file.is_symlink() && file.is_file(), "Image unavailable");
    Ok(file)
}

fn admin(db: &Db, op: Admin) -> Result<Value> {
    match op {
        Admin::Roots => return Ok(json!(storage::roots(db)?)),
        Admin::Drives => {
            // Exclude the OS block device path from the wire representation.
            let drives: Vec<_> = storage::drives(db)?
                .into_iter()
                .map(|d| Drive {
                    uuid: d.uuid,
                    label: d.label,
                    size: d.size,
                    auto: d.auto,
                    mount: d.mount,
                })
                .collect();
            return Ok(json!(drives));
        }
        Admin::Browse { path } => return storage::browse(db, &path),
        Admin::Drive { uuid, operation } => {
            storage::drive_action(db, &uuid, &operation)?;
            scan::request(db)?;
        }
        Admin::AddFolder { path, kind } => {
            storage::add(db, &path, &kind)?;
            scan::request(db)?;
        }
        Admin::RemoveFolder { id } => {
            db.execute("DELETE FROM roots WHERE id=?", [id])?;
            tv::index(db)?;
        }
        Admin::Scan => scan::request(db)?,
        Admin::NameMovie { id, title } => {
            ensure!(
                !title.trim().is_empty() && title.len() <= 512,
                "Enter a movie title"
            );
            db.execute("UPDATE media SET title=?,next_lookup=0 WHERE id=? AND root IN (SELECT id FROM roots WHERE kind='Movies') AND id NOT IN (SELECT media FROM movie_extras)",rusqlite::params![title.trim(),id])?;
        }
        Admin::ToggleWatched { id } => {
            db.execute("UPDATE media SET watched=1-watched,pos=0 WHERE id=?", [id])?;
        }
        Admin::Settings { values } => {
            settings(db, &values)?;
            if values.get("tmdb").is_some() {
                db.execute("UPDATE media SET next_lookup=0 WHERE tmdb=0", [])?;
            }
            if values.get("tmdb").is_some() || values["tvLookup"] == true {
                online::queue_tv_matches(db)?;
            }
            return Ok(preferences(db));
        }
        Admin::Verify { provider } => online::verify(db, &provider)?,
        Admin::FindShow { title } => return Kind::Series.search(db, &title),
        Admin::MatchShow {
            series,
            provider_id,
        } => tv::apply(db, &series, provider_id, None)?,
        Admin::Guide { series } => return tv::choices(db, &series),
        Admin::IdentifyEpisode { id, season, number } => tv::correct(db, id, season, number)?,
        Admin::Search { title } => return Kind::Movie.search(db, &title),
        Admin::Apply { id, tmdb } => online::apply(db, id, tmdb, true)?,
        Admin::Artwork { id, kind } => return Ok(json!(artwork(db, id, &kind)?)),
    }
    Ok(Value::Null)
}

fn validate(db: &Db, playback: &Session) -> Result<()> {
    let active: String =
        db.query_row("SELECT session FROM media WHERE id=?", [playback.id], |r| {
            r.get(0)
        })?;
    ensure!(
        !active.is_empty() && active == playback.session,
        "Old playback session"
    );
    Ok(())
}

pub fn handle(db: &Db, observer: &Observer, local: bool, cmd: Command) -> Result<String> {
    match cmd {
        Command::Admin(op) => {
            ensure!(local, "This operation requires the local client");
            return Ok(admin(db, op)?.to_string());
        }
        Command::Library { since } => {
            let revision = observer.revision()?;
            if since == Some(revision) {
                return Ok("null".into());
            }
            let snapshot = Library {
                revision,
                items: items(db, local)?,
                shows: tv::shows(db)?,
                status: if local {
                    get(db, "status")
                } else {
                    String::new()
                },
                preferences: if local { preferences(db) } else { Value::Null },
            };
            return Ok(serde_json::to_string(&snapshot)?);
        }
        Command::Play { id } => {
            let (file, root) = storage::file_with_root(db, id)?;
            let (title,position) = db.query_row(
                "SELECT coalesce(s.title || ' · ' || e.title,parent.title || ' · ' || x.title,m.title),CASE WHEN m.watched THEN 0.0 ELSE m.pos END
                FROM media m LEFT JOIN tv_episodes e ON e.media=m.id LEFT JOIN tv_shows s ON s.key=e.series
                LEFT JOIN movie_extras x ON x.media=m.id LEFT JOIN media parent ON parent.id=x.movie WHERE m.id=? AND m.online=1",
                [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let session = token();
            let play = Playback {
                title,
                position,
                sidecars: sidecars::list(&file, &root, &session, local),
                session,
                local_file: if local {
                    Some(path(&file)?.into())
                } else {
                    None
                },
                subtitles: online::cached(db, id)?,
                auto_subs: get(db, "autoSubs") == "yes",
            };
            db.execute(
                "UPDATE media SET session=? WHERE id=?",
                rusqlite::params![play.session, id],
            )?;
            scan::heartbeat(&play.session);
            return Ok(serde_json::to_string(&play)?);
        }
        Command::Save {
            playback,
            pos,
            duration,
            watched,
        } => {
            validate(db, &playback)?;
            progress(db, playback.id, pos, duration, watched, &playback.session)?;
            scan::heartbeat(&playback.session);
        }
        Command::Stop { playback } => {
            db.execute(
                "UPDATE media SET session='' WHERE id=? AND session=?",
                rusqlite::params![playback.id, playback.session],
            )?;
            scan::stop(&playback.session);
        }
        Command::FindSubtitles { playback } => {
            validate(db, &playback)?;
            return Ok(online::subtitles(db, playback.id)?.to_string());
        }
        Command::DownloadSubtitle {
            playback,
            file,
            name,
        } => {
            validate(db, &playback)?;
            ensure!(file > 0 && name.len() <= 2048, "Invalid subtitle");
            online::download(db, playback.id, file, &name)?;
        }
    }
    Ok("null".into())
}

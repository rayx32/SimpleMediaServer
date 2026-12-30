use crate::{
    db::*,
    storage::{self, Drive, Root},
};
use anyhow::{ensure, Result};
use regex::Regex;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::time::Instant;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock, Mutex,
    },
    thread,
    time::{Duration, SystemTime},
};
use walkdir::WalkDir;

pub static BUSY: AtomicBool = AtomicBool::new(false);
pub static STATUS: Mutex<String> = Mutex::new(String::new());
// Refresh on each progress heartbeat. Expiry lets the scanner recover if
// the player disappears without closing a session, including on another host.
static PLAYING: Mutex<Option<(String, Instant)>> = Mutex::new(None);
pub fn heartbeat(session: &str) {
    *PLAYING.lock().unwrap() = Some((session.to_owned(), Instant::now()));
}
pub fn stop(session: &str) {
    let mut active = PLAYING.lock().unwrap();
    if active.as_ref().is_some_and(|(s, _)| s == session) {
        *active = None;
    }
}
pub fn playing() -> bool {
    PLAYING
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(_, last)| last.elapsed() < Duration::from_secs(35))
}
fn status(t: String) {
    *STATUS.lock().unwrap() = t
}
fn title(s: &str) -> (String, String) {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\b((?:19|20)\d\d|2160p|1080p|720p|480p|bluray|webrip|web-dl|x26[45]|hevc)\b",
        )
        .unwrap()
    });
    let clean = s.replace(['.', '_'], " ");
    if let Some(m) = TAG.find_iter(&clean).find(|m| m.start() > 0) {
        let name = clean[..m.start()].trim_end_matches([' ', '(', '[', '-']);
        if !name.is_empty() {
            return (
                name.into(),
                if m.as_str().parse::<u16>().is_ok() {
                    m.as_str().into()
                } else {
                    String::new()
                },
            );
        }
    }
    (clean.trim().to_string(), String::new())
}
// Some libraries use a descriptive folder with a generic video name inside.
fn movie_title(relative: &Path) -> (String, String) {
    let stem = relative
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (label, year) = title(stem);
    let generic = matches!(
        label.to_ascii_lowercase().as_str(),
        "movie" | "video" | "main" | "film" | "title" | "feature"
    ) || (stem.len() >= 12 && stem.chars().all(|c| c.is_ascii_hexdigit()));
    if let Some(dir) = relative
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|s| s.to_str())
    {
        let folder = title(dir);
        if generic || (!folder.1.is_empty() && year.is_empty()) {
            return folder;
        }
    }
    if generic {
        ("Unidentified movie".into(), year)
    } else {
        (label, year)
    }
}

fn probe(p: &Path) -> Value {
    let mut command = if cfg!(target_os = "linux") {
        let mut c = Command::new("timeout");
        c.args(["25", "ffprobe"]);
        c
    } else {
        Command::new("ffprobe")
    };
    command
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
            "V:0",
            "-show_entries",
            "format=duration:stream=codec_name,width,height",
            "-of",
            "json",
        ])
        .arg(p)
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or(Value::Null)
}
fn index(db: &Db, root: &Root, base: &Path) -> Result<()> {
    let mut found = HashSet::new();
    let mut clean = true;
    let mut skipped = 0;
    for entry in WalkDir::new(base)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !e.file_name().to_string_lossy().starts_with('.'))
    {
        let Ok(e) = entry else {
            clean = false;
            continue;
        };
        let p = e.path();
        if !e.file_type().is_file()
            || !matches!(
                p.extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
                    .as_str(),
                "mkv"
                    | "mp4"
                    | "m4v"
                    | "avi"
                    | "mov"
                    | "webm"
                    | "m2ts"
                    | "ts"
                    | "mpg"
                    | "mpeg"
                    | "wmv"
                    | "flv"
            )
        {
            continue;
        }
        let Some(name) = p.strip_prefix(base)?.to_str() else {
            skipped += 1;
            continue;
        };
        found.insert(name.to_string());
        let Ok(meta) = e.metadata() else {
            clean = false;
            continue;
        };
        let stamp = format!(
            "{}-{}",
            meta.len(),
            meta.modified()?
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let prev: Option<(i64, String, bool)> = db
            .query_row(
                "SELECT id,stamp,online FROM media WHERE root=? AND relative=?",
                params![root.id, name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((id, old, online)) = prev {
            if stamp == old {
                if !online {
                    db.execute("UPDATE media SET online=1 WHERE id=?", [id])?;
                }
                continue;
            }
        }
        while playing() {
            thread::sleep(Duration::from_millis(600))
        }
        if !p.exists() {
            clean = false;
            continue;
        }
        let (label, year) = movie_title(Path::new(name));
        status(format!("Scanning · {label}"));
        let info = probe(p);
        let stream = &info["streams"][0];
        let duration = info["format"]["duration"]
            .as_str()
            .unwrap_or("0")
            .parse::<f64>()
            .unwrap_or_default();
        let cover = [
            p.with_extension("jpg"),
            p.with_file_name("poster.jpg"),
            p.with_file_name("folder.jpg"),
        ]
        .into_iter()
        .find(|c| c.is_file() && !c.is_symlink())
        .and_then(|c| {
            c.strip_prefix(base)
                .ok()
                .map(|s| format!("local:{}", s.display()))
        })
        .unwrap_or_default();
        db.execute("INSERT INTO media(root,relative,title,year,stamp,width,height,codec,duration,poster)
 VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(root,relative) DO UPDATE SET stamp=excluded.stamp,width=excluded.width,height=excluded.height,codec=excluded.codec,duration=excluded.duration,online=1,poster=CASE WHEN excluded.poster='' THEN poster ELSE excluded.poster END",
 params![root.id,name,label,year,stamp,stream["width"].as_i64().unwrap_or_default(),stream["height"].as_i64().unwrap_or_default(),stream["codec_name"].as_str().unwrap_or(""),duration,cover])?;
    }
    if clean && base.is_dir() {
        let mut q = db.prepare("SELECT id,relative FROM media WHERE root=? AND online=1")?;
        let prev = q
            .query_map([root.id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, p) in prev {
            if !found.contains(&p) {
                db.execute("UPDATE media SET online=0 WHERE id=?", [id])?;
            }
        }
    }
    ensure!(
        clean && skipped == 0,
        "Some files in {} could not be read",
        root.name
    );
    Ok(())
}
pub fn run(db: &Db, ds: &[Drive]) -> Result<()> {
    let mut errors = vec![];
    for r in storage::roots(db)? {
        match storage::location(&r, ds) {
            Ok(p) if p.is_dir() => {
                if let Err(e) = index(db, &r, &p) {
                    errors.push(e.to_string())
                }
            }
            _ => {
                db.execute(
                    "UPDATE media SET online=0 WHERE root=? AND online=1",
                    [r.id],
                )?;
                errors.push(format!("{} offline", r.name));
            }
        }
    }
    crate::tv::index(db)?;
    let msg = errors.join(" · ");
    set(db, "status", &msg)?;
    status(msg);
    Ok(())
}
pub fn worker() -> Result<()> {
    let db = open()?;
    let mut last = HashMap::new();
    let mut tick = 0;
    let mut mounts = String::new();
    loop {
        let due = tick == 0 || get(&db, "scan_requested") == "yes";
        if due {
            set(&db, "scan_requested", "no")?;
        }
        // Recheck mount changes promptly. lsblk also catches unmounted USB devices.
        let current = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        let mount_changed = mounts != current;
        mounts = current;
        if due || mount_changed || tick % 10 == 0 {
            let mut ds = storage::drives(&db).unwrap_or_default();
            for d in &ds {
                if d.auto && d.mount.is_empty() && !last.contains_key(&d.uuid) {
                    if let Err(e) = storage::drive_action(&db, &d.uuid, "mount") {
                        eprintln!("USB mount: {e}")
                    }
                }
            }
            if ds
                .iter()
                .any(|d| d.auto && d.mount.is_empty() && !last.contains_key(&d.uuid))
            {
                ds = storage::drives(&db).unwrap_or_default();
            }
            let now = ds
                .iter()
                .map(|d| (d.uuid.clone(), d.mount.clone()))
                .collect::<HashMap<_, _>>();
            if due || last != now || tick % 1800 == 0 {
                BUSY.store(true, Ordering::Relaxed);
                if let Err(e) = run(&db, &ds) {
                    status(e.to_string())
                }
                BUSY.store(false, Ordering::Relaxed);
            }
            last = now;
        }
        thread::sleep(Duration::from_secs(1));
        tick += 1;
    }
}
pub fn state() -> Value {
    json!({"scanning":BUSY.load(Ordering::Relaxed),"status":STATUS.lock().unwrap().clone(),"playing":playing()})
}
pub fn request(db: &Db) -> Result<()> {
    set(db, "scan_requested", "yes")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(
            title("The.Movie_(2022)_1080p"),
            ("The Movie".into(), "2022".into())
        );
        assert_eq!(title("1917 (2019)").0, "1917");
        assert_eq!(
            movie_title(Path::new("Moon Trip (2009)/video.mkv")),
            ("Moon Trip".into(), "2009".into())
        );
    }
}

use crate::{
    db::*,
    filename::movie_title,
    storage::{self, Drive, Root},
};
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use simple_media_shared::ScanStatus;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    process::Command,
    sync::{LazyLock, Mutex},
    thread,
    time::{Duration, Instant, SystemTime},
};
use walkdir::WalkDir;

static PROGRESS: LazyLock<Mutex<ScanStatus>> = LazyLock::new(Mutex::default);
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
pub fn scanning() -> bool {
    PROGRESS.lock().unwrap().scanning
}

pub fn state(db: &Db, local: bool) -> ScanStatus {
    let queued = get(db, "scan_requested") == "yes";
    let mut state = PROGRESS.lock().unwrap().clone();
    state.playing = playing();
    state.queued = queued;
    if !local {
        state.current.clear();
        state.folder.clear();
        if !state.status.is_empty() {
            state.status = "Some folders could not be scanned".into();
        }
    }
    if state.scanning {
        state.status = if state.paused {
            "Scan paused for playback".into()
        } else if state.current.is_empty() {
            "Scanning library".into()
        } else {
            format!("Scanning · {}", state.current)
        };
    }
    state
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
    let mut published = None::<Instant>;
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
        {
            let mut scan = PROGRESS.lock().unwrap();
            scan.checked += 1;
            scan.current = e.file_name().to_string_lossy().into_owned();
        }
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
        if let Some((id, ref old, online)) = prev {
            if &stamp == old {
                if !online {
                    db.execute("UPDATE media SET online=1 WHERE id=?", [id])?;
                }
                continue;
            }
        }
        while playing() {
            PROGRESS.lock().unwrap().paused = true;
            thread::sleep(Duration::from_millis(600))
        }
        PROGRESS.lock().unwrap().paused = false;
        if !p.exists() {
            clean = false;
            continue;
        }
        let (label, year) = movie_title(Path::new(name));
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
        let tx = db.unchecked_transaction()?;
        let id = tx.query_row(
            "INSERT INTO media(root,relative,title,year,stamp,width,height,codec,duration,poster)
             VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(root,relative) DO UPDATE SET
             stamp=excluded.stamp,width=excluded.width,height=excluded.height,codec=excluded.codec,
             duration=excluded.duration,online=1,
             poster=CASE WHEN excluded.poster='' THEN poster ELSE excluded.poster END
             RETURNING id",
            params![
                root.id,
                name,
                label,
                year,
                stamp,
                stream["width"].as_i64().unwrap_or_default(),
                stream["height"].as_i64().unwrap_or_default(),
                stream["codec_name"].as_str().unwrap_or(""),
                duration,
                cover
            ],
            |r| r.get(0),
        )?;
        if root.kind == "Movies" {
            crate::movie_extras::pending(&tx, id, Path::new(name))?;
        }
        tx.commit()?;
        if prev.is_none() {
            PROGRESS.lock().unwrap().added += 1;
            // Publish the first show immediately, then in small batches.
            // Use the same grouping and guide rules as the final pass.
            if root.kind == "TV"
                && published.is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
            {
                crate::tv::index(db)?;
                published = Some(Instant::now());
            }
        }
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
fn scan_folders(db: &Db, ds: &[Drive]) -> Result<String> {
    let mut errors = vec![];
    let roots = storage::roots(db)?;
    PROGRESS.lock().unwrap().folders = roots.len();
    for r in roots {
        {
            let mut scan = PROGRESS.lock().unwrap();
            scan.folder = r.name.clone();
            scan.current.clear();
        }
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
    {
        let mut scan = PROGRESS.lock().unwrap();
        scan.folder.clear();
        scan.current = "Grouping shows and movie extras".into();
    }
    crate::movie_extras::index(db)?;
    crate::tv::index(db)?;
    Ok(errors.join(" · "))
}

pub fn run(db: &Db, ds: &[Drive]) -> Result<()> {
    run_scan(db, ds, false)
}

fn run_scan(db: &Db, ds: &[Drive], requested: bool) -> Result<()> {
    *PROGRESS.lock().unwrap() = ScanStatus {
        scanning: true,
        ..Default::default()
    };
    // Become visible as running before consuming the queued flag. A request
    // submitted while walking the library stays queued for the next pass.
    let result = if requested {
        set(db, "scan_requested", "no")
    } else {
        Ok(())
    }
    .and_then(|_| scan_folders(db, ds));
    let msg = match &result {
        Ok(warnings) => warnings.clone(),
        Err(error) => error.to_string(),
    };
    {
        let mut scan = PROGRESS.lock().unwrap();
        scan.scanning = false;
        scan.finished = true;
        scan.paused = false;
        scan.current.clear();
        scan.folder.clear();
        scan.status.clone_from(&msg);
    }
    set(db, "status", &msg)?;
    result?;
    Ok(())
}
pub fn worker() -> Result<()> {
    let db = open()?;
    let mut last = HashMap::new();
    let mut tick = 0;
    let mut mounts = String::new();
    loop {
        let due = tick == 0 || get(&db, "scan_requested") == "yes";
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
                if let Err(e) = run_scan(&db, &ds, due) {
                    eprintln!("Library scan: {e}");
                }
            }
            last = now;
        }
        thread::sleep(Duration::from_secs(1));
        tick += 1;
    }
}
pub fn request(db: &Db) -> Result<()> {
    set(db, "scan_requested", "yes")
}

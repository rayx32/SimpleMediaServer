//! Look for subtitle files at play time, including on newly reconnected drives.
use crate::{db::Db, storage};
use anyhow::{ensure, Context, Result};
use regex::Regex;
use simple_media_shared::Sidecar;
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::LazyLock,
};

const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn subtitle_dir(name: &str) -> bool {
    let first = name
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or("");
    matches!(
        first.to_ascii_lowercase().as_str(),
        "sub" | "subs" | "subtitle" | "subtitles"
    )
}

fn normalized(name: &str) -> String {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn label(video: &str, short: &str, file: &Path) -> Option<String> {
    if file.file_name()?.to_str()?.starts_with('.') {
        return None;
    }
    let ext = file.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "srt" | "vtt" | "ass" | "ssa" | "sub") {
        return None;
    }
    let stem = normalized(file.file_stem()?.to_str()?);
    let suffix = stem
        .strip_prefix(video)
        .or_else(|| stem.strip_prefix(short))?;
    // Require a word boundary, including for numbered episodes and sequels.
    if !suffix.is_empty() && !suffix.starts_with(' ') {
        return None;
    }
    let suffix = suffix.trim();
    if suffix.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let format = ext.to_ascii_uppercase();
    Some(if suffix.is_empty() {
        format
    } else {
        format!("{suffix} · {format}")
    })
}

fn entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    // Unreadable subtitle folders must never prevent video playback.
    fs::read_dir(dir).into_iter().flatten().flatten()
}

fn candidates(video: &Path, root: &Path) -> Vec<(PathBuf, String)> {
    // Some boxed sets use "Episode 03 2002 Eng Subs 1080p [...]" for the
    // video and "Episode 03 2002 English.srt" for the corresponding subtitle.
    static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r" (?:[a-z]{2,3} subs? )?(?:480|720|1080|2160)p\b.*$").unwrap()
    });
    let Some(dir) = video.parent() else {
        return vec![];
    };
    let stem = normalized(&video.file_stem().unwrap_or_default().to_string_lossy());
    if stem.is_empty() {
        return vec![];
    }
    let short = RELEASE.replace(&stem, "");
    let mut files = vec![];
    let mut consider = |entry: fs::DirEntry| {
        let path = entry.path();
        if let Some(name) = label(&stem, &short, &path) {
            if entry.file_type().is_ok_and(|t| t.is_file())
                && entry
                    .metadata()
                    .is_ok_and(|m| (1..=MAX_BYTES).contains(&m.len()))
            {
                files.push((path, name));
            }
        }
    };
    // Look beside the video and in subtitle folders under its directory
    // or one level up. Never follow links or leave the selected library.
    for base in dir.ancestors().take(2).take_while(|p| p.starts_with(root)) {
        for entry in entries(base) {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if subtitle_dir(name) && entry.file_type().is_ok_and(|t| t.is_dir()) {
                entries(&entry.path()).for_each(&mut consider);
            } else if base == dir {
                consider(entry);
            }
        }
    }
    files.sort();
    files.dedup();
    files
}

// A lookup key, never a client-provided path or a mutable directory index.
fn key(session: &str, path: &Path) -> u64 {
    let mut hash = DefaultHasher::new();
    (session, path).hash(&mut hash);
    hash.finish()
}

pub fn list(video: &Path, root: &Path, session: &str, local: bool) -> Vec<Sidecar> {
    candidates(video, root)
        .into_iter()
        .map(|(path, label)| Sidecar {
            id: key(session, &path),
            label,
            local_file: local.then(|| path.to_string_lossy().into_owned()),
        })
        .collect()
}

pub fn open(db: &Db, id: i64, track: u64) -> Result<File> {
    let session: String = db.query_row(
        "SELECT session FROM media WHERE id=? AND session<>''",
        [id],
        |row| row.get(0),
    )?;
    let (video, root) = storage::file_with_root(db, id)?;
    let (path, _) = candidates(&video, &root)
        .into_iter()
        .find(|(path, _)| key(&session, path) == track)
        .context("Unknown subtitle")?;
    ensure!(path.canonicalize()? == path, "Invalid subtitle path");
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES,
        "Invalid subtitle"
    );
    Ok(file)
}

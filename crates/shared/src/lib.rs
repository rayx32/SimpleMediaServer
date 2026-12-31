//! Wire types and local connection discovery. Neither UI nor storage belongs here.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub const SECRET_KEYS: [&str; 4] = ["tmdb", "opensubs", "username", "password"];

pub fn port() -> Result<u16> {
    Ok(env::var("SIMPLE_MEDIA_PORT")
        .unwrap_or_else(|_| "8787".into())
        .parse()?)
}

pub fn data() -> PathBuf {
    env::var_os("SIMPLE_MEDIA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::data_local_dir()
                .expect("No home directory")
                .join("simple-media")
        })
}

pub fn private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

pub fn local_token() -> PathBuf {
    data().join("local.token")
}

pub fn path(p: &Path) -> Result<&str> {
    p.to_str().context("Unsupported file name")
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Drive {
    pub uuid: String,
    pub label: String,
    pub mount: String,
    pub auto: bool,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Root {
    pub id: i64,
    pub volume: String,
    pub path: String,
    pub name: String,
    pub kind: String,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Show {
    pub title: String,
    pub year: String,
    pub overview: String,
    pub genres: String,
    pub source: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct MovieExtra {
    pub movie: i64,
    pub category: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Episode {
    pub series: String,
    pub season: i64,
    pub number: i64,
    pub through: i64,
    pub verified: bool,
}

#[derive(Serialize, Deserialize, Default)]
pub struct MediaItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<Episode>,
    /// Main feature's media ID for a movie extra. Playback stays per file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub movie_extra: Option<MovieExtra>,
    pub id: i64,
    pub title: String,
    pub year: String,
    pub overview: String,
    pub duration: f64,
    pub pos: f64,
    pub watched: bool,
    pub width: i64,
    pub height: i64,
    pub codec: String,
    pub online: bool,
    pub poster: bool,
    pub backdrop: bool,
    pub root: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub kind: String,
    pub added: i64,
    pub changed: i64,
    pub rev: i64,
    pub tmdb: i64,
}

#[derive(Serialize, Deserialize)]
pub struct Library {
    pub revision: u64,
    pub items: Vec<MediaItem>,
    #[serde(default)]
    pub shows: std::collections::HashMap<String, Show>,
    pub status: String,
    pub preferences: Value,
}

/// Lightweight /v1/status response. Older servers only report the first
/// three fields. File and folder names are restricted to the local client.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ScanStatus {
    pub scanning: bool,
    pub playing: bool,
    pub status: String,
    pub queued: bool,
    pub paused: bool,
    pub finished: bool,
    pub folders: usize,
    pub folder: String,
    pub current: String,
    pub checked: usize,
    pub added: usize,
}

impl ScanStatus {
    pub fn active(&self) -> bool {
        self.scanning || self.queued
    }
}

#[derive(Serialize, Deserialize)]
pub struct Sidecar {
    pub id: u64,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_file: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Playback {
    pub session: String,
    pub title: String,
    pub position: f64,
    pub local_file: Option<String>,
    pub subtitles: Vec<i64>,
    #[serde(default)]
    pub sidecars: Vec<Sidecar>,
    pub auto_subs: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Session {
    pub id: i64,
    pub session: String,
}

/// Both paired and local clients can play media. Administration requires
/// a second, machine-local credential that is never exported by 'token'.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    Library {
        since: Option<u64>,
    },
    Play {
        id: i64,
    },
    Save {
        playback: Session,
        pos: f64,
        duration: f64,
        watched: bool,
    },
    Stop {
        playback: Session,
    },
    FindSubtitles {
        playback: Session,
    },
    DownloadSubtitle {
        playback: Session,
        file: i64,
        name: String,
    },
    Admin(Admin),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Admin {
    Roots,
    Drives,
    Browse { path: String },
    Drive { uuid: String, operation: String },
    AddFolder { path: String, kind: String },
    RemoveFolder { id: i64 },
    Scan,
    NameMovie { id: i64, title: String },
    ToggleWatched { id: i64 },
    Settings { values: Value },
    Verify { provider: String },
    Search { title: String },
    FindShow { title: String },
    MatchShow { series: String, provider_id: i64 },
    Guide { series: String },
    IdentifyEpisode { id: i64, season: i64, number: i64 },
    Apply { id: i64, tmdb: i64 },
    Artwork { id: i64, kind: String },
}

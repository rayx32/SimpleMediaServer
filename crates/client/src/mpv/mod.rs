//! Player discovery and on-demand setup shared by local and paired clients.
use anyhow::{Context, Result};
use std::{env, ffi::OsString, path::PathBuf};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(any(windows, target_os = "macos"))]
#[path = "portable.rs"]
mod platform;

pub use platform::description;

pub fn find() -> Result<Option<PathBuf>> {
    resolve(
        env::var_os("SIMPLE_MEDIA_MPV"),
        env::var_os("PATH"),
        platform::fallbacks(),
    )
}

fn resolve(
    configured: Option<OsString>,
    path: Option<OsString>,
    fallbacks: impl IntoIterator<Item = PathBuf>,
) -> Result<Option<PathBuf>> {
    // A broken explicit override should never cause a different player to be installed.
    if let Some(exe) = configured {
        return which::which(exe)
            .map(Some)
            .context("mpv not found. Check the path in SIMPLE_MEDIA_MPV.");
    }
    let name = if cfg!(windows) { "mpv.exe" } else { "mpv" };
    Ok(which::which_in_global(name, path)
        .ok()
        .and_then(|mut found| found.next())
        .or_else(|| fallbacks.into_iter().find_map(|exe| which::which(exe).ok())))
}

pub fn install() -> Result<PathBuf> {
    if let Some(path) = find()? {
        return Ok(path);
    }
    platform::install()?;
    find()?.context("Could not find mpv after installation. Set SIMPLE_MEDIA_MPV to its path.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_is_authoritative_and_missing_players_are_distinct() {
        let exe = env::current_exe().unwrap();
        let missing = exe.with_file_name("no-such-mpv");
        assert!(resolve(Some(missing.into()), None, [exe.clone()]).is_err());
        assert_eq!(
            resolve(Some(exe.clone().into()), None, []).unwrap(),
            Some(exe.clone())
        );
        assert_eq!(resolve(None, None, [exe.clone()]).unwrap(), Some(exe));
        assert_eq!(resolve(None, None, []).unwrap(), None);
    }
}

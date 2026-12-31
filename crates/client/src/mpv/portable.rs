//! Install a verified upstream build for the current user, without changing PATH.
use anyhow::{ensure, Context, Result};
use ring::digest::{digest, SHA256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[cfg(windows)]
const EXECUTABLE: &str = "mpv.exe";
#[cfg(target_os = "macos")]
const EXECUTABLE: &str = "mpv.app/Contents/MacOS/mpv";

fn directory() -> PathBuf {
    // Keep an installed player usable offline across Simple Media upgrades.
    simple_media_shared::data().join("tools/mpv")
}

pub fn fallbacks() -> Vec<PathBuf> {
    vec![
        #[cfg(target_os = "macos")]
        PathBuf::from("/opt/homebrew/bin/mpv"),
        #[cfg(target_os = "macos")]
        PathBuf::from("/Applications/mpv.app/Contents/MacOS/mpv"),
        directory().join(EXECUTABLE),
    ]
}

#[cfg(windows)]
fn system_tar() -> Result<PathBuf> {
    let root = std::env::var_os("SystemRoot").context("Missing Windows system folder")?;
    Ok(PathBuf::from(root).join("System32/tar.exe"))
}

pub fn description() -> Result<&'static str> {
    #[cfg(windows)]
    ensure!(
        cfg!(target_arch = "x86_64") && system_tar()?.is_file(),
        "Automatic setup requires Windows x64 with tar.exe. Install mpv manually."
    );
    #[cfg(target_os = "macos")]
    {
        let version = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()?;
        let major = std::str::from_utf8(&version.stdout)?
            .trim()
            .split('.')
            .next()
            .unwrap_or_default();
        ensure!(
            cfg!(target_arch = "aarch64") && major.parse::<u32>()? >= 15,
            "Automatic setup requires Apple Silicon and macOS 15 or newer. Install mpv manually."
        );
    }
    Ok("Download mpv from its GitHub release for this user. An internet connection is required.")
}

pub fn install() -> Result<()> {
    download_to(&directory())
}

fn download_to(destination: &Path) -> Result<()> {
    let bytes = ureq::get(env!("MPV_URL"))
        .config()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .call()
        .context("Could not download mpv. Check your internet connection.")?
        .body_mut()
        .with_config()
        .limit(80 * 1024 * 1024)
        .read_to_vec()
        .context("The mpv download did not finish.")?;
    unpack(&bytes, destination)
}

fn unpack(bytes: &[u8], destination: &Path) -> Result<()> {
    let hash: String = digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ensure!(
        hash == env!("MPV_SHA256"),
        "The mpv download failed verification."
    );
    let parent = destination
        .parent()
        .context("Missing installation folder")?;
    fs::create_dir_all(parent)?;
    let temp = tempfile::tempdir_in(parent)?;
    let stage = temp.path().join("player");
    fs::create_dir(&stage)?;
    fs::write(temp.path().join("mpv.zip"), bytes)?;
    // Both platforms ship bsdtar. The Mac ZIP contains a second archive with the app bundle.
    #[cfg(windows)]
    let tar = system_tar()?;
    #[cfg(target_os = "macos")]
    let tar = PathBuf::from("/usr/bin/tar");
    let extract = |archive: &str| -> Result<()> {
        let status = Command::new(&tar)
            .current_dir(temp.path())
            .args(["-xf", archive, "-C", "player"])
            .status()?;
        ensure!(status.success(), "Could not extract mpv.");
        Ok(())
    };
    extract("mpv.zip")?;
    #[cfg(target_os = "macos")]
    {
        extract("player/mpv.tar.gz")?;
        fs::remove_file(stage.join("mpv.tar.gz"))?;
    }
    let check = Command::new(stage.join(EXECUTABLE))
        .args(["--no-config", "--version"])
        .output()
        .context("Could not run the downloaded mpv.")?;
    ensure!(
        check.status.success(),
        "This mpv build could not run on your system."
    );
    fs::rename(stage, destination).context("Could not save mpv.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads the selected release on native Windows and macOS runners"]
    fn install_release_mpv() {
        description().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("Simple Media player");
        download_to(&destination).unwrap();
        assert!(destination.join(EXECUTABLE).is_file());
    }

    #[test]
    fn rejects_unverified_download_before_extraction() {
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("player");
        let error = unpack(b"bad download", &destination).unwrap_err();
        assert!(error.to_string().contains("verification"));
        assert!(!destination.exists());
    }
}

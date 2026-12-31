use anyhow::{bail, Context, Result};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

pub fn fallbacks() -> impl Iterator<Item = PathBuf> {
    // Application menus sometimes omit the user's bin directory from PATH.
    env::home_dir()
        .map(|home| home.join(".local/bin/mpv"))
        .into_iter()
        .chain([PathBuf::from("/usr/bin/mpv")])
}

const PKEXEC: &str = "/usr/bin/pkexec";
const PACKAGES: &[&[&str]] = &[
    &[
        "/usr/bin/apt-get",
        "install",
        "-y",
        "--no-install-recommends",
        "--no-remove",
        "mpv",
    ],
    &["/usr/bin/dnf", "install", "-y", "mpv"],
    &["/usr/bin/pacman", "-S", "--needed", "--noconfirm", "mpv"],
    &["/usr/bin/zypper", "--non-interactive", "install", "mpv"],
];

fn package() -> Result<&'static [&'static str]> {
    PACKAGES
        .iter()
        .copied()
        .find(|args| Path::new(PKEXEC).is_file() && Path::new(args[0]).is_file())
        .context("Install mpv with your package manager or set SIMPLE_MEDIA_MPV to its path.")
}

pub fn description() -> Result<&'static str> {
    package()?;
    Ok("Install mpv system-wide with your package manager. Administrator approval may be required.")
}

pub fn install() -> Result<()> {
    // Only fixed commands from the system directory can run with elevated privileges.
    let status = Command::new(PKEXEC)
        .arg("--disable-internal-agent")
        .args(package()?)
        .status()
        .context("Could not request permission to install mpv.")?;
    match status.code() {
        Some(0) => Ok(()),
        Some(126) => bail!("mpv installation cancelled."),
        Some(127) => bail!("Permission denied. Install mpv with your package manager."),
        _ => bail!("Could not install mpv. Check your connection and package manager."),
    }
}

//! Stage verified release files next to the installation. Never run a shell
//! installer, unpack arbitrary archive paths, or touch the library directory.
use super::github::{Asset, Release};
use anyhow::{bail, ensure, Context, Result};
use flate2::read::GzDecoder;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

const PROGRAMS: [&str; 3] = ["simple-media", "simple-media-client", "simple-media-server"];
const PI_PACKAGE: &str = "install-simple-media-pi.sh";

struct Program {
    name: &'static str,
    dest: PathBuf,
    modified: std::time::SystemTime,
}

impl Program {
    fn installed(name: &'static str, dest: PathBuf) -> Result<Self> {
        let meta = fs::symlink_metadata(&dest)?;
        ensure!(
            meta.is_file(),
            "Only regular executable files can be updated."
        );
        Ok(Self {
            name,
            dest,
            modified: meta.modified()?,
        })
    }

    fn staged(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}{}", self.name, env::consts::EXE_SUFFIX))
    }
}

enum Package {
    Archive(Asset, bool),
    Executables(Vec<Asset>),
    AppImage(Asset),
}

pub struct Offer {
    pub tag: String,
    pub size: u64,
    pub scope: &'static str,
    package: Package,
    programs: Vec<Program>,
}

impl Offer {
    pub(super) fn for_device(release: Release, remote: bool) -> Result<Self> {
        let exe = env::current_exe()?;
        let appimage = env::var_os("APPDIR")
            .filter(|dir| !dir.is_empty() && exe.starts_with(dir))
            .and_then(|_| env::var_os("APPIMAGE"))
            .map(PathBuf::from);
        Self::plan(
            release,
            remote,
            &exe,
            appimage,
            env::consts::OS,
            env::consts::ARCH,
        )
    }

    fn plan(
        release: Release,
        remote: bool,
        exe: &Path,
        appimage: Option<PathBuf>,
        os: &str,
        arch: &str,
    ) -> Result<Self> {
        let dir = exe
            .parent()
            .context("Cannot find the installation folder.")?;
        ensure!(
            !dir.join(".cargo-lock").exists() && !dir.join(".cargo-build-lock").exists(),
            "This is a development build. Update the source checkout and rebuild."
        );
        let mut programs = Vec::new();
        let package = if let (Some(dest), "linux", "x86_64") = (appimage, os, arch) {
            ensure!(
                dest.is_absolute() && dest.is_file(),
                "Cannot locate the running AppImage."
            );
            programs.push(Program::installed(PROGRAMS[0], dest)?);
            Package::AppImage(release.asset("simple-media-linux-x64.AppImage")?)
        } else {
            // A paired client may only replace the executable it was launched from.
            // SteamOS also uses the single combined Linux binary inside Distrobox.
            let suffix = if os != "windows" {
                ""
            } else if exe.ends_with("simple-media-windows-x64.exe")
                || exe.ends_with("simple-media-client-windows-x64.exe")
            {
                "-windows-x64.exe"
            } else {
                ".exe"
            };
            for name in PROGRAMS {
                let dest = dir.join(format!("{name}{suffix}"));
                if dest == exe || (!remote && dest.is_file()) {
                    programs.push(Program::installed(name, dest)?);
                }
            }
            ensure!(
                programs.iter().any(|p| p.dest == exe),
                "Unrecognized installation. Use the GitHub installer."
            );
            match (os, arch) {
                ("linux", "aarch64") => Package::Archive(release.asset(PI_PACKAGE)?, true),
                ("linux", "x86_64") => {
                    Package::Archive(release.asset("simple-media-linux-x64.tar.gz")?, false)
                }
                ("macos", "aarch64") => {
                    Package::Archive(release.asset("simple-media-macos-arm64.tar.gz")?, false)
                }
                ("windows", "x86_64") => Package::Executables(
                    programs
                        .iter()
                        .map(|p| release.asset(&format!("{}-windows-x64.exe", p.name)))
                        .collect::<Result<_>>()?,
                ),
                _ => bail!("No release package for this platform."),
            }
        };
        let scope = if remote {
            "Only this player will update. The remote server stays unchanged."
        } else if programs.iter().any(|p| p.name == "simple-media-server") {
            "The local player and server will update on their next start."
        } else {
            "This app will use the new version on its next launch."
        };
        let size = match &package {
            Package::Archive(a, _) | Package::AppImage(a) => a.size,
            Package::Executables(list) => list.iter().map(|a| a.size).sum(),
        };
        Ok(Self {
            tag: release.tag_name,
            package,
            programs,
            size,
            scope,
        })
    }

    pub fn prepare(self, mut progress: impl FnMut(u64) -> Result<()>) -> Result<Prepared> {
        let mut offset = 0;
        let tag = self.tag.clone();
        self.stage(|asset, file| {
            asset.download(&tag, file, |n| progress(offset + n))?;
            offset += asset.size;
            Ok(())
        })
    }

    fn stage(self, mut download: impl FnMut(&Asset, &mut File) -> Result<()>) -> Result<Prepared> {
        let dir = self.programs[0].dest.parent().unwrap();
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".simple-media-update.lock"))
            .context("The installation folder is read-only. Use the installer.")?;
        lock.try_lock()
            .context("An update is already in progress.")?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        builder.permissions(fs::Permissions::from_mode(0o700));
        let stage = builder.prefix(".simple-media-").tempdir_in(dir)?;
        let mut fetch = |asset: &Asset, path: PathBuf| -> Result<()> {
            let mut file = File::create_new(path)?;
            download(asset, &mut file)?;
            file.sync_all()?;
            Ok(())
        };
        match &self.package {
            Package::Archive(asset, pi) => {
                let path = stage.path().join("release");
                fetch(asset, path.clone())?;
                unpack(File::open(&path)?, *pi, stage.path(), &self.programs)?;
                fs::remove_file(path)?;
            }
            Package::AppImage(asset) => fetch(asset, self.programs[0].staged(stage.path()))?,
            Package::Executables(list) => {
                for (asset, program) in list.iter().zip(&self.programs) {
                    fetch(asset, program.staged(stage.path()))?;
                }
            }
        }
        for program in &self.programs {
            let new = program.staged(stage.path());
            #[cfg(unix)]
            {
                let mode = fs::metadata(&program.dest)?.permissions().mode() & 0o777;
                fs::set_permissions(&new, fs::Permissions::from_mode(mode | 0o700))?;
            }
            let mut probe = Command::new(new);
            if matches!(self.package, Package::AppImage(_)) {
                probe
                    .arg("--appimage-extract-and-run")
                    .env_remove("APPIMAGE")
                    .env_remove("APPDIR");
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                probe.creation_flags(0x08000000);
            }
            let output = probe
                .arg("version")
                .output()
                .context("Cannot start the downloaded program.")?;
            let expected = if program.name == "simple-media-server" {
                format!("Simple Media Server {}", &self.tag[1..])
            } else {
                format!("Simple Media {} · Slint", &self.tag[1..])
            };
            ensure!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).trim() == expected,
                "The downloaded program failed its version check."
            );
        }
        Ok(Prepared {
            _lock: lock,
            stage,
            programs: self.programs,
            tag: self.tag,
        })
    }
}

// The Pi installer is a script followed by line-wrapped base64 tar.gz data.
// Strip line endings in bounded chunks and decode only the embedded archive.
struct Lines(File);
impl Read for Lines {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let count = self.0.read(buf)?;
            if count == 0 {
                return Ok(0);
            }
            let mut n = 0;
            for i in 0..count {
                if !matches!(buf[i], b'\n' | b'\r') {
                    buf[n] = buf[i];
                    n += 1;
                }
            }
            if n > 0 {
                return Ok(n);
            }
        }
    }
}

fn unpack(mut file: File, pi: bool, dir: &Path, programs: &[Program]) -> Result<()> {
    let compressed: Box<dyn Read> = if pi {
        const MARKER: &[u8] = b"\n__SIMPLE_MEDIA_ARCHIVE__\n";
        let mut header = Vec::new();
        file.by_ref().take(8192).read_to_end(&mut header)?;
        let offset = header
            .windows(MARKER.len())
            .position(|w| w == MARKER)
            .context("Missing Pi archive.")?;
        file.seek(io::SeekFrom::Start((offset + MARKER.len()) as u64))?;
        Box::new(base64::read::DecoderReader::new(
            Lines(file),
            &base64::engine::general_purpose::STANDARD,
        ))
    } else {
        Box::new(file)
    };
    let mut archive = tar::Archive::new(GzDecoder::new(compressed).take(512 * 1024 * 1024));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let path = path.strip_prefix(".").unwrap_or(&path);
        let base = if pi { Path::new("bin") } else { Path::new("") };
        let Some(program) = programs.iter().find(|p| path == base.join(p.name)) else {
            continue;
        };
        ensure!(
            entry.header().entry_type().is_file()
                && (1..=128 * 1024 * 1024).contains(&entry.size()),
            "Invalid executable in release."
        );
        let mut output = File::create_new(program.staged(dir))?;
        ensure!(
            io::copy(&mut entry, &mut output)? == entry.size(),
            "Truncated program."
        );
        output.sync_all()?;
    }
    ensure!(
        programs.iter().all(|p| p.staged(dir).is_file()),
        "Incomplete release."
    );
    Ok(())
}

pub struct Prepared {
    _lock: File,
    stage: TempDir,
    programs: Vec<Program>,
    tag: String,
}

// The UI calls this between input events, never during playback. All downloads,
// decompression, hashing, syncing and version checks have already finished.
impl Prepared {
    pub fn apply(self) -> Result<String> {
        let mut backups = Vec::new();
        let result = (|| -> Result<()> {
            for program in &self.programs {
                let dest = &program.dest;
                let meta = fs::symlink_metadata(dest)?;
                ensure!(
                    meta.is_file() && meta.modified()? == program.modified,
                    "The installation changed. Check for updates again."
                );
                let backup = self.stage.path().join(format!("{}.old", program.name));
                // Unix can atomically replace a running executable. Windows
                // requires moving the running image out of the way first.
                #[cfg(unix)]
                fs::hard_link(dest, &backup)?;
                #[cfg(windows)]
                fs::rename(dest, &backup)?;
                backups.push((backup, dest));
                fs::rename(program.staged(self.stage.path()), dest)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            let mut restored = true;
            for (backup, dest) in backups.into_iter().rev() {
                restored &= fs::rename(backup, dest).is_ok();
            }
            if !restored {
                bail!(
                    "Could not restore all programs. Backups saved in {}",
                    self.stage.keep().display()
                );
            }
            return Err(error.context("Could not apply the update. Original programs restored."));
        }
        Ok(self.tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(names: &[&str]) -> Release {
        let assets=names.iter().map(|name|json!({
            "name":name,"size":123,"state":"uploaded","digest":format!("sha256:{}","a".repeat(64))
        })).collect::<Vec<_>>();
        serde_json::from_value(json!({
            "tag_name":"v1.0.0","draft":false,"prerelease":false,"assets":assets
        }))
        .unwrap()
    }

    #[test]
    fn chooses_installed_components_and_respects_remote_scope() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for name in PROGRAMS {
            fs::write(dir.path().join(name), "old")?;
        }
        let exe = dir.path().join("simple-media-client");
        let plan = |remote| {
            Offer::plan(
                release(&[PI_PACKAGE]),
                remote,
                &exe,
                None,
                "linux",
                "aarch64",
            )
        };
        assert_eq!(plan(false)?.programs.len(), 3);
        let paired = plan(true)?;
        assert_eq!(paired.programs.len(), 1);
        assert_eq!(paired.programs[0].dest, exe);
        assert!(Offer::plan(
            release(&[PI_PACKAGE]),
            false,
            &exe,
            None,
            "macos",
            "aarch64"
        )
        .is_err());
        let appimage = dir.path().join("TV.AppImage");
        fs::write(&appimage, "old")?;
        let app = Offer::plan(
            release(&["simple-media-linux-x64.AppImage"]),
            false,
            &exe,
            Some(appimage.clone()),
            "linux",
            "x86_64",
        )?;
        assert_eq!(app.programs[0].dest, appimage);
        let client = "simple-media-client-windows-x64.exe";
        let server = "simple-media-server-windows-x64.exe";
        let win = dir.path().join(client);
        fs::write(&win, "old")?;
        fs::write(dir.path().join(server), "old")?;
        let offer = Offer::plan(
            release(&[client, server]),
            false,
            &win,
            None,
            "windows",
            "x86_64",
        )?;
        assert_eq!(offer.size, 246);
        assert_eq!(offer.programs.len(), 2);
        fs::write(dir.path().join(".cargo-lock"), "")?;
        assert!(plan(false).is_err());
        Ok(())
    }

    #[cfg(unix)]
    fn package(pi: bool, version: &str) -> Result<Vec<u8>> {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use flate2::{write::GzEncoder, Compression};
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for name in PROGRAMS.into_iter().chain(["unrelated"]) {
            let label = if name == "simple-media-server" {
                format!("Server {version}")
            } else {
                format!("{version} · Slint")
            };
            let script =
                format!("#!/bin/sh\n[ \"$1\" = version ] || exit 1\necho 'Simple Media {label}'\n");
            let mut header = tar::Header::new_gnu();
            header.set_size(script.len() as u64);
            header.set_cksum();
            let path = if pi {
                format!("./bin/{name}")
            } else {
                name.to_string()
            };
            tar.append_data(&mut header, path, script.as_bytes())?;
        }
        let bytes = tar.into_inner()?.finish()?;
        if !pi {
            return Ok(bytes);
        }
        let mut installer = b"#!/bin/sh\nexit 17\n__SIMPLE_MEDIA_ARCHIVE__\n".to_vec();
        for chunk in STANDARD.encode(bytes).as_bytes().chunks(76) {
            installer.extend(chunk);
            installer.push(b'\n');
        }
        Ok(installer)
    }

    #[cfg(unix)]
    #[test]
    fn verifies_before_replacing_and_rolls_back_a_partial_failure() -> Result<()> {
        use crate::update::{Event, Status, Updates};
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("simple-media-client");
        let server = dir.path().join("simple-media-server");
        for file in [&exe, &server] {
            fs::write(file, "original")?;
        }
        let plan = |remote| {
            Offer::plan(
                release(&[PI_PACKAGE]),
                remote,
                &exe,
                None,
                "linux",
                "aarch64",
            )
        };
        let mut updates = Updates {
            status: Status::Available(plan(false)?),
            ..Updates::default()
        };
        updates.dismiss();
        updates.approve();
        assert!(updates.rx.is_none());
        let stage = |version: &str| {
            plan(false)?.stage(|_, file| Ok(file.write_all(&package(true, version)?)?))
        };
        assert!(stage("0.9.0").is_err());
        assert_eq!(fs::read(&exe)?, b"original");
        let prepared = stage("1.0.0")?;
        assert!(stage("1.0.0").is_err());
        assert!(!prepared.stage.path().join("unrelated").exists());
        fs::remove_file(prepared.stage.path().join("simple-media-server"))?;
        assert!(prepared.apply().is_err());
        for file in [&exe, &server] {
            assert_eq!(fs::read(file)?, b"original");
        }
        let prepared = stage("1.0.0")?;
        let (tx, rx) = std::sync::mpsc::channel();
        updates.rx = Some(rx);
        tx.send(Ok(Event::Progress(99)))?;
        tx.send(Ok(Event::Ready(prepared)))?;
        assert_eq!(fs::read(&exe)?, b"original");
        assert!(updates.poll());
        assert!(matches!(updates.status, Status::Installed(_)));
        assert!(fs::read_to_string(&exe)?.contains("1.0.0"));
        assert!(fs::read_to_string(&server)?.contains("Server 1.0.0"));
        assert!(!dir.path().join("simple-media").exists());
        fs::write(&server, "preserve")?;
        let linux = Offer::plan(
            release(&["simple-media-linux-x64.tar.gz"]),
            true,
            &exe,
            None,
            "linux",
            "x86_64",
        )?;
        linux
            .stage(|_, file| Ok(file.write_all(&package(false, "1.0.0")?)?))?
            .apply()?;
        assert_eq!(fs::read(&server)?, b"preserve");
        Ok(())
    }
}

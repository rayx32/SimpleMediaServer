use crate::{api::Api, pi};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use simple_media_shared::{path, Command as Op, MediaItem, Playback, Session};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command},
};

pub struct Player {
    session: ActiveSession,
    child: Child,
    ipc: PathBuf,
    retry: Option<Command>,
}
struct ActiveSession {
    api: Api,
    playback: Session,
    dir: PathBuf,
}
impl Drop for ActiveSession {
    fn drop(&mut self) {
        let _ = self.api.send::<()>(Op::Stop {
            playback: self.playback.clone(),
        });
        let _ = fs::remove_dir_all(&self.dir);
    }
}
// A 4K movie can have the letterbox bars cropped off (3840x1600).
// Keep mpv's built-in bars off the moving video too, including on a retry.
fn pi_4k_options(
    cmd: &mut Command,
    pi4: bool,
    wayland: bool,
    codec: &str,
    width: i64,
    height: i64,
) -> bool {
    cmd.env_remove("SM_PAUSED_CONTROLS");
    if !pi4 || (width < 3840 && height < 2160) {
        return false;
    }
    cmd.env("SM_PAUSED_CONTROLS", "1")
        .args(["--osd-on-seek=no", "--no-osd-bar"]);
    // Direct output has tighter requirements than the controls.
    wayland && codec == "hevc"
}

fn video_output(cmd: &mut Command, pi4: bool, wayland: bool, codec: &str) {
    cmd.env_remove("SM_PI4_DIRECT");
    if !pi4 {
        cmd.arg("--hwdec=auto");
        return;
    }
    // Safe default and retry path. Avoid importing the Pi's tiled buffers
    // into OpenGL, which can give a blue picture even with hwdec active.
    cmd.env("SM_PI4", "1")
        // Try other outputs if GL initialization fails. If none work, return
        // to the library instead of saving progress on audio-only playback.
        .args([
            "--vo=gpu,",
            "--gpu-api=opengl",
            "--gpu-dumb-mode=yes",
            "--stop-playback-on-init-failure=yes",
        ])
        // Use EGL in the current desktop session, never take over DRM/KMS.
        .arg(if wayland {
            "--gpu-context=wayland"
        } else {
            "--gpu-context=x11egl"
        })
        .arg(match codec {
            "h264" => "--hwdec=v4l2m2m-copy",
            "hevc" => "--hwdec=drm-copy",
            _ => "--hwdec=auto-copy",
        });
}

impl Player {
    pub fn start(api: &Api, item: &MediaItem, resume: bool, executable: &Path) -> Result<Self> {
        let id = item.id;
        let play: Playback = api.send(Op::Play { id })?;
        let sid = play.session;
        ensure!(
            sid.len() == 64 && sid.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid playback session"
        );
        let movie = if api.remote {
            api.url(&format!("files/{id}/stream"))
        } else {
            play.local_file.context("Media path unavailable")?
        };
        let title = play.title;
        let pos = play.position;
        let dir = env::temp_dir().join(format!("sm-{}", &sid[..16]));
        fs::create_dir(&dir)?;
        let session = ActiveSession {
            api: api.clone(),
            playback: Session {
                id,
                session: sid.clone(),
            },
            dir: dir.clone(),
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let ipc = if cfg!(windows) {
            PathBuf::from(format!(r"\\.\pipe\sm-{sid}"))
        } else {
            dir.join("control")
        };
        let script = dir.join("controls.lua");
        fs::write(&script, include_str!("controls.lua"))?;
        // mpv opens additional tracks only when selected. Remote playback uses
        // the same authenticated origin as the video, never a supplied URL.
        let sidecars: Vec<_> = play
            .sidecars
            .into_iter()
            .filter_map(|track| {
                let source = if api.remote {
                    api.url(&format!("items/{id}/sidecars/{}", track.id))
                } else {
                    track.local_file?
                };
                Some(json!({"path":source,"label":track.label}))
            })
            .collect();
        fs::write(dir.join("sidecars.json"), serde_json::to_vec(&sidecars)?)?;
        // An in-place update can unlink our executable. Keep mpv controls
        // talking to the same version until the viewer closes the client.
        let mut bridge = env::current_exe()?;
        if cfg!(target_os = "linux") && !bridge.is_file() {
            bridge = PathBuf::from(format!("/proc/{}/exe", std::process::id()));
        }
        let mut cmd = Command::new(executable);
        cmd.args([
            "--no-config",
            "--fullscreen",
            "--no-terminal",
            "--no-osc",
            "--no-ytdl",
            "--no-input-default-bindings",
            "--sub-auto=exact",
            "--no-load-scripts",
            "--no-resume-playback",
            "--no-save-position-on-quit",
        ])
        .arg(format!("--input-ipc-server={}", path(&ipc)?))
        .arg(format!("--script={}", path(&script)?))
        .arg(format!("--force-media-title={title}"))
        .arg(format!("--start={}", if resume { pos } else { 0. }))
        .env("SM_EXEC", bridge)
        .env("SM_MEDIA", id.to_string())
        .env("SM_SESSION", &sid)
        .env("SM_AUTOSUB", if play.auto_subs { "yes" } else { "no" })
        .env("SM_TRACK_DIR", &dir)
        .env_remove("SM_TUNNEL_PORT");
        let wayland = pi::wayland();
        video_output(&mut cmd, *pi::PI4, wayland, &item.codec);
        let direct = pi_4k_options(
            &mut cmd,
            *pi::PI4,
            wayland,
            &item.codec,
            item.width,
            item.height,
        ) && pi::automatic_4k(&api.home);
        if direct {
            // The startup hook can check mpv's version and output support
            // before selecting DMA-BUF, without a separate probe process.
            cmd.env("SM_PI4_DIRECT", "1");
        }
        for file in play.subtitles {
            if let Ok(p) = api.subtitle(id, file, &dir) {
                cmd.arg(format!("--sub-file={}", path(&p)?));
            }
        }
        if api.remote {
            cmd.env("SM_TUNNEL_PORT", api.port.to_string());
            let headers = dir.join("stream.conf");
            fs::write(
                &headers,
                format!("http-header-fields=\"Authorization: {}\"\n", api.auth()?),
            )?;
            cmd.arg(format!("--include={}", path(&headers)?));
        }
        cmd.arg("--").arg(movie);
        let child = cmd.spawn().context("Could not start mpv.")?;
        cmd.env_remove("SM_PI4_DIRECT");
        Ok(Self {
            child,
            ipc,
            session,
            retry: direct.then_some(cmd),
        })
    }
    pub fn action(&mut self, a: &str) -> Result<()> {
        #[cfg(unix)]
        let mut socket = std::os::unix::net::UnixStream::connect(&self.ipc)?;
        #[cfg(windows)]
        let mut socket = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.ipc)?;
        writeln!(
            socket,
            "{}",
            json!({"command":["script-message","sm-input",a]})
        )?;
        Ok(())
    }
    pub fn finished(&mut self) -> Result<Option<bool>> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        // A compositor can reject a particular format after the output
        // initialized. Retry once, retaining the original seek, credentials,
        // IPC socket, subtitle files and playback session. Never replay a
        // normal stop or a film that already started.
        if !status.success() && self.session.dir.join("direct-pending").is_file() {
            if let Some(mut command) = self.retry.take() {
                eprintln!("mpv could not start direct 4K output. Retrying with drm-copy.");
                self.child = command.spawn().context("Could not restart mpv.")?;
                return Ok(None);
            }
        }
        Ok(Some(status.success()))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.action("stop");
            for _ in 0..12 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if let Ok(Some(_)) = self.child.try_wait() {
                    break;
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
pub fn bridge(api: &Api, argv: &[String]) -> Result<()> {
    let id = env::var("SM_MEDIA")?.parse::<i64>()?;
    let playback = Session {
        id,
        session: env::var("SM_SESSION")?,
    };
    let arg = |idx| argv.get(idx).context("Missing argument");
    match arg(0)?.as_str() {
        "save" => api.send::<()>(Op::Save {
            playback,
            pos: arg(1)?.parse()?,
            duration: arg(2)?.parse()?,
            watched: arg(3)? == "true",
        })?,
        "find" => println!(
            "{}",
            api.send::<serde_json::Value>(Op::FindSubtitles { playback })?
        ),
        "get" => {
            let file = arg(1)?.parse()?;
            api.send::<()>(Op::DownloadSubtitle {
                playback,
                file,
                name: arg(2)?.clone(),
            })?;
            let dir =
                PathBuf::from(env::var_os("SM_TRACK_DIR").context("Missing playback folder")?);
            println!("{}", json!({"path":api.subtitle(id,file,&dir)?}));
        }
        _ => anyhow::bail!("Unknown player operation"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pi_4k_uses_paused_controls() {
        for (pi, width, height, expected) in [
            (true, 3840, 2160, true),
            (true, 3840, 1600, true),
            (true, 4096, 1716, true),
            (false, 3840, 2160, false),
            (true, 1920, 1080, false),
            (true, 2560, 1440, false),
            (true, 0, 0, false),
        ] {
            for codec in ["hevc", "h264", "av1", "vp9", ""] {
                for wayland in [true, false] {
                    let mut cmd = Command::new("mpv");
                    let direct = pi_4k_options(&mut cmd, pi, wayland, codec, width, height);
                    assert_eq!(direct, expected && wayland && codec == "hevc");
                    assert_eq!(
                        cmd.get_envs()
                            .any(|(key, v)| key == "SM_PAUSED_CONTROLS" && v == Some("1".as_ref())),
                        expected
                    );
                    assert_eq!(
                        cmd.get_args().any(|arg| arg == "--osd-on-seek=no"),
                        expected
                    );
                    assert_eq!(cmd.get_args().any(|arg| arg == "--no-osd-bar"), expected);
                }
            }
        }
    }

    #[test]
    fn pi_uses_one_decoder_per_codec_with_desktop_gl_output() {
        for (codec, hwdec) in [
            ("h264", "--hwdec=v4l2m2m-copy"),
            ("hevc", "--hwdec=drm-copy"),
            ("av1", "--hwdec=auto-copy"),
            ("", "--hwdec=auto-copy"),
        ] {
            for (wayland, context) in [
                (true, "--gpu-context=wayland"),
                (false, "--gpu-context=x11egl"),
            ] {
                let mut cmd = Command::new("mpv");
                video_output(&mut cmd, true, wayland, codec);
                assert_eq!(
                    cmd.get_args().collect::<Vec<_>>(),
                    [
                        "--vo=gpu,",
                        "--gpu-api=opengl",
                        "--gpu-dumb-mode=yes",
                        "--stop-playback-on-init-failure=yes",
                        context,
                        hwdec
                    ]
                );
            }
            let mut desktop = Command::new("mpv");
            video_output(&mut desktop, false, true, codec);
            assert_eq!(desktop.get_args().collect::<Vec<_>>(), ["--hwdec=auto"]);
        }
    }
}

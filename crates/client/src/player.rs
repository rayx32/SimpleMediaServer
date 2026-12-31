use crate::api::Api;
use anyhow::{ensure, Context, Result};
use serde_json::json;
use simple_media_shared::{path, Command as Op, Playback, Session};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command},
};

pub struct Player {
    _session: ActiveSession,
    child: Child,
    ipc: PathBuf,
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
impl Player {
    pub fn start(api: &Api, id: i64, resume: bool, executable: &Path) -> Result<Self> {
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
        let mut cmd = Command::new(executable);
        cmd.args([
            "--no-config",
            "--fullscreen",
            "--hwdec=auto",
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
        .env("SM_EXEC", env::current_exe()?)
        .env("SM_MEDIA", id.to_string())
        .env("SM_SESSION", &sid)
        .env("SM_AUTOSUB", if play.auto_subs { "yes" } else { "no" })
        .env("SM_TRACK_DIR", &dir)
        .env_remove("SM_TUNNEL_PORT");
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
        Ok(Self {
            child,
            ipc,
            _session: session,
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
        Ok(self.child.try_wait()?.map(|s| s.success()))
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

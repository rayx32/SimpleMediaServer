use crate::{db::*, online, remote, storage};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Child, Command},
};

pub struct Player {
    _lease: fs::File,
    child: Child,
    ipc: PathBuf,
    dir: PathBuf,
}
impl Player {
    pub fn start(db: &Db, id: i64, resume: bool) -> Result<Self> {
        let lease = fs::File::create(data().join("playing.lock"))?;
        lease.try_lock().context("Another movie is playing")?;
        let movie = if remote::active() {
            PathBuf::from(remote::url(&format!("files/{id}/stream"))?)
        } else {
            storage::file(db, id)?
        };
        let (title, pos, watched): (String, f64, bool) = db.query_row(
            "SELECT title,pos,watched FROM media WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let sid = token();
        let dir = env::temp_dir().join(format!("sm-{}", &sid[..16]));
        fs::create_dir(&dir)?;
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
        let mut cmd = Command::new(env::var_os("SIMPLE_MEDIA_MPV").unwrap_or_else(|| "mpv".into()));
        cmd.args([
            "--no-config",
            "--fullscreen",
            "--hwdec=auto",
            "--no-terminal",
            "--no-osc",
            "--no-ytdl",
            "--no-input-default-bindings",
            "--sub-auto=fuzzy",
            "--no-load-scripts",
            "--no-resume-playback",
            "--no-save-position-on-quit",
        ])
        .arg(format!("--input-ipc-server={}", path(&ipc)?))
        .arg(format!("--script={}", path(&script)?))
        .arg(format!("--force-media-title={title}"))
        .arg(format!(
            "--start={}",
            if resume && !watched { pos } else { 0. }
        ))
        .env("SM_EXEC", env::current_exe()?)
        .env("SM_MEDIA", id.to_string())
        .env("SM_SESSION", &sid)
        .env("SM_AUTOSUB", get(db, "autoSubs"))
        .env("SM_LANG", get(db, "language"));
        for (p, _) in online::cached(db, id)? {
            cmd.arg(format!("--sub-file={p}"));
        }
        if remote::active() {
            let headers = dir.join("stream.conf");
            fs::write(
                &headers,
                format!(
                    "http-header-fields=\"Authorization: {}\"\n",
                    remote::auth(db)?
                ),
            )?;
            cmd.arg(format!("--include={}", path(&headers)?));
        }
        cmd.arg("--").arg(movie);
        db.execute(
            "UPDATE media SET session=? WHERE id=?",
            rusqlite::params![sid, id],
        )?;
        let child = cmd
            .spawn()
            .context("Could not start mpv. Check that it is installed.")?;
        Ok(Self {
            child,
            ipc,
            dir,
            _lease: lease,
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
        let _ = fs::remove_dir_all(&self.dir);
    }
}
pub fn bridge(db: &Db, argv: &[String]) -> Result<()> {
    let id = env::var("SM_MEDIA")?.parse::<i64>()?;
    let sess = env::var("SM_SESSION")?;
    let active: String =
        db.query_row("SELECT session FROM media WHERE id=?", [id], |r| r.get(0))?;
    ensure!(active == sess && !active.is_empty(), "Old playback session");
    let arg = |idx| argv.get(idx).context("Missing argument");
    match arg(0)?.as_str() {
        "save" => {
            progress(
                db,
                id,
                arg(1)?.parse()?,
                arg(2)?.parse()?,
                arg(3)? == "true",
                &sess,
            )?;
            if remote::active() {
                let _ = remote::push(db, id);
            }
        }
        "find" => println!("{}", online::subtitles(db, id)?),
        "get" => println!(
            "{}",
            json!({"path":online::download(db,id,arg(1)?.parse()?,arg(2)?)?})
        ),
        _ => anyhow::bail!("Unknown player operation"),
    }
    Ok(())
}

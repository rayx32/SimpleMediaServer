//! A local client and a paired client use exactly the same transport. The
//! selected token determines which commands the server will accept.
use anyhow::{bail, ensure, Context, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;
use simple_media_shared::{
    data, local_token, port, private_dir, Admin, Command, Drive, Library, Root, ScanStatus,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub struct Update {
    pub library: Option<Library>,
    pub scan: Option<ScanStatus>,
}

#[derive(Clone)]
pub struct Api {
    pub remote: bool,
    pub home: PathBuf,
    pub port: u16,
    agent: ureq::Agent,
}
impl Api {
    pub fn new(tunnel: Option<u16>) -> Result<Self> {
        let port = match tunnel {
            Some(p) => p,
            None => port()?,
        };
        let home = if tunnel.is_some() {
            data().join(format!("remote-{port}"))
        } else {
            data().join("client")
        };
        private_dir(&home)?;
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(55)))
            .max_redirects(0)
            .build()
            .into();
        Ok(Self {
            remote: tunnel.is_some(),
            home,
            port,
            agent,
        })
    }
    pub fn url(&self, route: &str) -> String {
        format!("http://127.0.0.1:{}/v1/{route}", self.port)
    }
    fn key_path(&self) -> PathBuf {
        if self.remote {
            self.home.join("paired.token")
        } else {
            local_token()
        }
    }
    pub fn pair(&self, key: &str) -> Result<()> {
        ensure!(self.remote, "Pairing is for remote libraries only");
        ensure!(
            key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
            "Expected a 64-character library token"
        );
        fs::write(self.key_path(), key)?;
        Ok(())
    }
    pub fn auth(&self) -> Result<String> {
        let key = fs::read_to_string(self.key_path()).context(if self.remote {
            "Enter the library token in Settings"
        } else {
            "Start simple-media-server first"
        })?;
        ensure!(
            key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid library credential"
        );
        Ok(format!("Bearer {key}"))
    }
    pub fn send<T: DeserializeOwned>(&self, cmd: Command) -> Result<T> {
        let timeout = match &cmd {
            Command::FindSubtitles { .. }
            | Command::DownloadSubtitle { .. }
            | Command::Admin(
                Admin::Verify { .. }
                | Admin::Apply { .. }
                | Admin::Search { .. }
                | Admin::MatchShow { .. }
                | Admin::FindShow { .. }
                | Admin::Artwork { .. },
            ) => 55,
            Command::Save { .. } | Command::Stop { .. } => 2,
            _ => 8,
        };
        let mut res = self
            .agent
            .post(self.url("command"))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(timeout)))
            .build()
            .header("Authorization", self.auth()?)
            .send_json(&cmd)
            .context("Cannot reach the library service")?;
        if !res.status().is_success() {
            if res.status().as_u16() == 401 {
                bail!("Library token rejected")
            }
            let body: Value = res.body_mut().read_json().unwrap_or_default();
            bail!(
                "{}",
                body["error"].as_str().unwrap_or("Library request denied")
            );
        }
        Ok(res
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_json()?)
    }
    pub fn library(&self, since: Option<u64>) -> Result<Option<Library>> {
        self.send(Command::Library { since })
    }
    pub fn poll(&self, since: Option<u64>, watch_scan: bool) -> Result<Update> {
        // Progress can change while all the files checked so far are unchanged.
        // Read it first so a completed scan always has a fresh library snapshot.
        let status = || -> Result<ScanStatus> {
            Ok(serde_json::from_slice(
                &self.download("status", 64 * 1024)?,
            )?)
        };
        let mut scan = if watch_scan { Some(status()?) } else { None };
        let library = self.library(since)?;
        if !watch_scan && library.is_some() {
            // A scan may have started on the server without a client request.
            scan = status().ok();
        }
        Ok(Update { library, scan })
    }
    pub fn admin<T: DeserializeOwned>(&self, op: Admin) -> Result<T> {
        self.send(Command::Admin(op))
    }
    pub fn change(&self, op: Admin) -> Result<()> {
        self.admin(op)
    }
    pub fn roots(&self) -> Result<Vec<Root>> {
        self.admin(Admin::Roots)
    }
    pub fn drives(&self) -> Result<Vec<Drive>> {
        self.admin(Admin::Drives)
    }
    fn download(&self, route: &str, limit: u64) -> Result<Vec<u8>> {
        Ok(self
            .agent
            .get(self.url(route))
            .config()
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .header("Authorization", self.auth()?)
            .call()?
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()?)
    }
    pub fn subtitle(&self, id: i64, file: i64, dir: &Path) -> Result<PathBuf> {
        let dest = dir.join(format!("sub-{file}.srt"));
        if !dest.is_file() {
            let bytes = self.download(&format!("items/{id}/subtitles/{file}"), 3_000_000)?;
            ensure!(
                bytes.windows(3).any(|s| s == b"-->") && !bytes.contains(&0),
                "Invalid SRT"
            );
            fs::write(&dest, bytes)?;
        }
        Ok(dest)
    }
    pub fn art(&self, id: i64, revision: i64, kind: &str) -> Result<PathBuf> {
        if !self.remote {
            return self.admin(Admin::Artwork {
                id,
                kind: kind.into(),
            });
        }
        let dir = self.home.join("cache");
        fs::create_dir_all(&dir)?;
        let file = dir.join(format!("remote-{id}-{revision}-{kind}.jpg"));
        if !file.exists() {
            let bytes = self.download(&format!("items/{id}/{kind}"), 6_000_000)?;
            ensure!(bytes.starts_with(&[255, 216, 255]), "Invalid artwork");
            let tmp = file.with_extension("tmp");
            fs::write(&tmp, bytes)?;
            fs::rename(tmp, &file)?;
        }
        Ok(file)
    }
}

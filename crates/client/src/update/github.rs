//! Read public releases without sending a library credential to GitHub.
use anyhow::{bail, ensure, Context, Result};
use ring::digest::{self, SHA256};
use semver::Version;
use serde::Deserialize;
use std::{
    io::{Read, Write},
    time::Duration,
};

const REPOSITORY: &str = "rayx32/SimpleMediaServer";
const MAX_ASSET: u64 = 256 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct Release {
    pub tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Asset {
    name: String,
    state: String,
    pub size: u64,
    #[serde(default)]
    digest: Option<String>,
}

impl Release {
    pub fn newer_than(&self, installed: &str) -> Result<bool> {
        let version = self
            .tag_name
            .strip_prefix('v')
            .and_then(|v| Version::parse(v).ok())
            .context("Unrecognized release version on GitHub.")?;
        Ok(!self.draft
            && !self.prerelease
            && version.pre.is_empty()
            && version.build.is_empty()
            && version > Version::parse(installed)?)
    }

    pub fn asset(&self, name: &str) -> Result<Asset> {
        let mut matching = self.assets.iter().filter(|a| a.name == name);
        let asset = matching
            .next()
            .context("No release package for this device.")?;
        ensure!(
            matching.next().is_none()
                && asset.state == "uploaded"
                && (1..=MAX_ASSET).contains(&asset.size),
            "Invalid or incomplete GitHub release package."
        );
        asset.sha256()?;
        Ok(asset.clone())
    }
}

pub(super) fn latest() -> Result<Release> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let mut response = ureq::get(url.as_str())
        .config()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .header("User-Agent", "SimpleMediaServer")
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("Could not reach GitHub. Check your connection.")?;
    match response.status().as_u16() {
        200 => (),
        403 | 429 => bail!("GitHub request limit reached. Try again later."),
        404 => bail!("No published GitHub release found."),
        code => bail!("GitHub returned HTTP {code}. Try again later."),
    }
    response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .context("Could not read the GitHub release.")
}

fn download_host(location: &str) -> bool {
    location.starts_with("https://release-assets.githubusercontent.com/")
        || location.starts_with("https://objects.githubusercontent.com/")
}

impl Asset {
    fn sha256(&self) -> Result<&str> {
        self.digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("The release is missing a valid SHA-256 digest.")
    }

    pub fn download(
        &self,
        tag: &str,
        out: impl Write,
        progress: impl FnMut(u64) -> Result<()>,
    ) -> Result<()> {
        // The tag has passed semantic version parsing. Only exact package
        // names from our platform table can be selected.
        let mut url = format!(
            "https://github.com/{REPOSITORY}/releases/download/{tag}/{}",
            self.name
        );
        for _ in 0..=3 {
            let response = ureq::get(url.as_str())
                .config()
                .https_only(true)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(600)))
                .build()
                .header("User-Agent", "SimpleMediaServer")
                .call()
                .context("Could not download the release from GitHub.")?;
            if response.status().is_redirection() {
                let next = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .filter(|url| download_host(url))
                    .context("Unexpected GitHub download location.")?;
                url = next.to_owned();
                continue;
            }
            ensure!(
                response.status().as_u16() == 200,
                "GitHub download failed ({}).",
                response.status()
            );
            return self.verify(response.into_body().into_reader(), out, progress);
        }
        bail!("Too many redirects downloading the update.")
    }

    fn verify(
        &self,
        mut input: impl Read,
        mut out: impl Write,
        mut progress: impl FnMut(u64) -> Result<()>,
    ) -> Result<()> {
        let mut sha = digest::Context::new(&SHA256);
        let mut buf = [0; 65536];
        let mut received = 0;
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            received += n as u64;
            ensure!(received <= self.size, "Update exceeds the published size.");
            sha.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            progress(received)?;
        }
        let hash = sha
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        ensure!(
            received == self.size && hash.eq_ignore_ascii_case(self.sha256()?),
            "Update verification failed. Nothing was installed."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offers_only_new_stable_versions() {
        let mut release: Release = serde_json::from_value(json!({
            "tag_name":"v0.10.0","draft":false,"prerelease":false,"assets":[]
        }))
        .unwrap();
        assert!(release.newer_than("0.9.8").unwrap());
        assert!(!release.newer_than("0.10.0").unwrap());
        assert!(!release.newer_than("1.0.0").unwrap());
        release.draft = true;
        assert!(!release.newer_than("0.9.8").unwrap());
        release.draft = false;
        release.prerelease = true;
        assert!(!release.newer_than("0.9.8").unwrap());
        release.prerelease = false;
        release.tag_name = "v1.0.0-rc.1".into();
        assert!(!release.newer_than("0.9.8").unwrap());
        release.tag_name = "v1.0.0/path".into();
        assert!(release.newer_than("0.9.8").is_err());
    }

    #[test]
    fn requires_published_size_digest_and_exact_package() {
        let mut release: Release = serde_json::from_value(json!({
            "tag_name":"v1.0.0","draft":false,"prerelease":false,
            "assets":[{"name":"test","state":"uploaded","size":3,
            "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]
        }))
        .unwrap();
        assert!(release.asset("other").is_err());
        let asset = release.asset("test").unwrap();
        let mut result = Vec::new();
        asset
            .verify(&b"abc"[..], &mut result, |n| {
                assert_eq!(n, 3);
                Ok(())
            })
            .unwrap();
        assert_eq!(result, b"abc");
        for bad in ["abd", "ab", "abcd"] {
            assert!(asset
                .verify(bad.as_bytes(), std::io::sink(), |_| Ok(()))
                .is_err());
        }
        release.assets[0].digest = None;
        assert!(release.asset("test").is_err());
        assert!(download_host(
            "https://release-assets.githubusercontent.com/file"
        ));
        assert!(!download_host(
            "https://release-assets.githubusercontent.com.example.org/file"
        ));
        assert!(!download_host("http://objects.githubusercontent.com/file"));
    }
}

//! Providers validate their own image URLs and choose stable cache keys.
use crate::db::token;
use anyhow::{ensure, Result};
use std::{fs, path::Path};
use ureq::Body;

const MAX_BYTES: u64 = 6_000_000;

pub(crate) fn cache_artwork(dest: &Path, url: &str) -> Result<()> {
    cache(dest, || Ok(super::client().get(url).call()?.into_body()))
}

fn cache(dest: &Path, fetch: impl FnOnce() -> Result<Body>) -> Result<()> {
    if dest.is_file() {
        return Ok(());
    }
    let bytes = fetch()?.with_config().limit(MAX_BYTES).read_to_vec()?;
    ensure!(bytes.starts_with(&[255, 216, 255]), "Invalid artwork");
    let temp = dest.with_extension(token());
    if let Err(err) = fs::write(&temp, bytes).and_then(|_| fs::rename(&temp, dest)) {
        let _ = fs::remove_file(temp);
        // Another request may have finished caching the same image.
        if !dest.is_file() {
            return Err(err.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_before_publishing_and_reuses_cached_images() -> Result<()> {
        let dir = std::env::temp_dir().join(token());
        fs::create_dir(&dir)?;
        let dest = dir.join("cover.jpg");
        let mut oversized = vec![255; MAX_BYTES as usize + 1];
        oversized[1] = 216;
        for bytes in [b"not a jpeg".to_vec(), oversized] {
            assert!(cache(&dest, || Ok(Body::builder().data(bytes))).is_err());
            assert_eq!(fs::read_dir(&dir)?.count(), 0);
        }
        let jpeg = [255, 216, 255, 217];
        cache(&dest, || Ok(Body::builder().data(jpeg)))?;
        cache(&dest, || panic!("cache hit should not fetch"))?;
        assert_eq!(fs::read(&dest)?, jpeg);
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        fs::remove_file(&dest)?;
        fs::create_dir(&dest)?;
        assert!(cache(&dest, || Ok(Body::builder().data(jpeg))).is_err());
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}

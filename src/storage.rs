use crate::db::*;
use anyhow::{bail, ensure, Context, Result};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
#[derive(Clone, Default, serde::Serialize, Debug)]
pub struct Drive {
    pub uuid: String,
    pub label: String,
    device: String,
    pub mount: String,
    pub auto: bool,
    pub size: u64,
}
fn devices(nodes: &Value, usb: bool, out: &mut Vec<Drive>) {
    if let Some(items) = nodes.as_array() {
        for d in items {
            let external = usb || d["tran"] == "usb";
            let mounts = d["mountpoints"].as_array().cloned().unwrap_or_default();
            if mounts.iter().any(|m| {
                matches!(
                    m.as_str(),
                    Some("/" | "/boot" | "/boot/firmware" | "/home" | "/usr" | "/var")
                )
            }) {
                continue;
            }
            if external
                && (d["type"] == "part" || d["type"] == "disk")
                && d["fstype"].is_string()
                && d["fstype"] != "crypto_LUKS"
                && d["fstype"] != "swap"
            {
                if let Some(uuid) = d["uuid"].as_str().filter(|s| !s.is_empty()) {
                    out.push(Drive {
                        uuid: uuid.into(),
                        label: d["label"].as_str().unwrap_or("USB drive").to_string(),
                        device: d["path"].as_str().unwrap_or_default().into(),
                        mount: mounts.iter().find_map(|m| m.as_str()).unwrap_or("").into(),
                        size: d["size"].as_u64().unwrap_or_default(),
                        auto: false,
                    });
                }
            }
            devices(&d["children"], external, out)
        }
    }
}
pub fn drives(db: &Db) -> Result<Vec<Drive>> {
    if !cfg!(target_os = "linux") {
        return Ok(vec![]);
    }
    let raw = Command::new("lsblk")
        .args([
            "--json",
            "--bytes",
            "-o",
            "NAME,PATH,TYPE,FSTYPE,TRAN,UUID,LABEL,MOUNTPOINTS,SIZE",
        ])
        .output()?;
    ensure!(raw.status.success(), "Unable to list USB drives");
    let val: Value = serde_json::from_slice(&raw.stdout)?;
    let mut result = vec![];
    // Ignore an entire USB disk if any partition contains the operating system.
    for disk in val["blockdevices"]
        .as_array()
        .context("Invalid drive list")?
    {
        let mut list = vec![];
        devices(&json!([disk]), false, &mut list);
        let system = disk["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|part| {
                part["mountpoints"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|x| matches!(x.as_str(), Some("/" | "/boot/firmware" | "/boot" | "/home")))
            });
        if !system {
            result.extend(list)
        }
    }
    let mut seen = HashSet::new();
    let dup: HashSet<_> = result
        .iter()
        .filter_map(|d| (!seen.insert(d.uuid.clone())).then_some(d.uuid.clone()))
        .collect();
    result.retain(|d| !dup.contains(&d.uuid));
    for d in &mut result {
        d.auto = get(db, &format!("mount:{}", d.uuid)) == "yes";
    }
    Ok(result)
}
pub fn drive_action(db: &Db, id: &str, action: &str) -> Result<()> {
    let disk = drives(db)?
        .into_iter()
        .find(|v| v.uuid == id)
        .context("Drive is missing or has a duplicate ID")?;
    match action {
        "enable" | "disable" => {
            return set(
                db,
                &format!("mount:{id}"),
                if action == "enable" { "yes" } else { "no" },
            )
        }
        "mount" if !disk.mount.is_empty() => return Ok(()),
        "mount" | "unmount" => {}
        _ => bail!("Unknown drive action"),
    }
    let mut cmd = Command::new("udisksctl");
    cmd.args([action, "--no-user-interaction", "-b", &disk.device]);
    if action == "mount" {
        cmd.args(["-o", "ro,nosuid,nodev,noexec"]);
    }
    let output = cmd
        .output()
        .context("Install udisks2 to mount USB volumes")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}
#[derive(serde::Serialize, Clone)]
pub struct Root {
    pub id: i64,
    pub volume: String,
    pub path: String,
    pub name: String,
    pub kind: String,
}
pub fn roots(db: &Db) -> Result<Vec<Root>> {
    let mut q = db.prepare("SELECT id,volume,path,name,kind FROM roots ORDER BY name")?;
    let v = q
        .query_map([], |r| {
            Ok(Root {
                id: r.get(0)?,
                volume: r.get(1)?,
                path: r.get(2)?,
                name: r.get(3)?,
                kind: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
fn under(base: &Path, p: &Path) -> Result<PathBuf> {
    let base = base.canonicalize()?;
    let child = base.join(p).canonicalize()?;
    ensure!(child.starts_with(base), "Outside selected folder");
    Ok(child)
}
impl Root {
    pub fn location(&self, ds: &[Drive]) -> Result<PathBuf> {
        if self.volume.is_empty() {
            return Ok(PathBuf::from(&self.path).canonicalize()?);
        }
        let m = &ds
            .iter()
            .find(|d| d.uuid == self.volume && !d.mount.is_empty())
            .context("Drive is offline")?
            .mount;
        under(Path::new(m), Path::new(&self.path))
    }
}
pub fn file(db: &Db, id: i64) -> Result<PathBuf> {
    let (rid, name): (i64, String) =
        db.query_row("SELECT root,relative FROM media WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let root = roots(db)?
        .into_iter()
        .find(|v| v.id == rid)
        .context("Folder removed")?;
    let base = root
        .location(&drives(db).unwrap_or_default())
        .context("Library offline")?;
    let p = under(&base, Path::new(&name)).context("Movie unavailable")?;
    ensure!(p.is_file(), "Movie unavailable");
    Ok(p)
}
pub fn browse(db: &Db, name: &str) -> Result<Value> {
    let (base, mut children) = if name.is_empty() {
        let mut bases: Vec<PathBuf> = dirs::home_dir()
            .into_iter()
            .chain(dirs::video_dir())
            .collect();
        bases.extend(
            ["/media", "/mnt", "/run/media", "/Volumes"]
                .into_iter()
                .map(PathBuf::from),
        );
        if cfg!(windows) {
            bases.extend(('C'..='Z').map(|c| PathBuf::from(format!("{c}:/"))));
        }
        bases.extend(
            drives(db)
                .unwrap_or_default()
                .iter()
                .filter(|d| !d.mount.is_empty())
                .map(|d| PathBuf::from(&d.mount)),
        );
        (PathBuf::new(), bases)
    } else {
        let p = fs::canonicalize(name)?;
        let contents = fs::read_dir(&p)?
            .flatten()
            .filter(|e| {
                !e.file_name().to_string_lossy().starts_with('.')
                    && e.file_type().is_ok_and(|t| t.is_dir())
            })
            .map(|e| e.path())
            .collect();
        (p, contents)
    };
    children.retain(|p| p.is_dir());
    children.sort();
    children.dedup();
    Ok(json!({"path":base,"parent":base.parent(),"folders":children}))
}
pub fn add(db: &Db, name: &str, kind: &str) -> Result<()> {
    ensure!(matches!(kind, "Movies" | "TV"), "Unknown library type");
    let base = fs::canonicalize(name)?;
    ensure!(base.parent().is_some(), "Choose a media folder");
    fs::read_dir(&base)?;
    let ds = drives(db).unwrap_or_default();
    let mut rel = base.as_path();
    let mut volume = "";
    for d in &ds {
        if !d.mount.is_empty() {
            if let Ok(p) = base.strip_prefix(&d.mount) {
                rel = p;
                volume = &d.uuid;
                break;
            }
        }
    }
    for root in roots(db)? {
        if let Ok(p) = root.location(&ds) {
            ensure!(
                !p.starts_with(&base) && !base.starts_with(p),
                "A library already includes this folder, or one of its subfolders"
            )
        }
    }
    db.execute(
        "INSERT INTO roots(volume,path,name,kind) VALUES(?,?,?,?)",
        params![
            volume,
            path(rel)?,
            base.file_name()
                .context("Folder required")?
                .to_string_lossy(),
            kind
        ],
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usb_children() {
        let mut ds = vec![];
        devices(
            &json!([{"tran":"usb","type":"disk","children":[{"type":"part","path":"/dev/sda1","fstype":"ext4","uuid":"abc","mountpoints":[null]}]},{"type":"part","uuid":"no","fstype":"ext4"}]),
            false,
            &mut ds,
        );
        assert_eq!(ds.len(), 1);
        assert_eq!(ds[0].uuid, "abc");
        assert!(ds[0].mount.is_empty())
    }
}

// Authenticated loopback API. For a second machine, forward only this port over SSH.
use crate::{db::*, scan, storage};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::Arc,
    thread,
};
use tiny_http::{Header, Method, Request, Response, ResponseBox, Server, StatusCode};
fn header(name: &str, v: impl ToString) -> Header {
    Header::from_bytes(name.as_bytes(), v.to_string().as_bytes()).unwrap()
}
fn reply(code: u16, s: impl ToString) -> ResponseBox {
    Response::from_string(s.to_string())
        .with_status_code(code)
        .with_header(header("Content-Type", "application/json"))
        .boxed()
}
fn field<'a>(req: &'a Request, key: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(key))
        .map(|h| h.value.as_str())
}
fn range(raw: &str, n: u64) -> Option<(u64, u64)> {
    if n == 0 {
        return None;
    }
    let (start, end) = raw.strip_prefix("bytes=")?.split_once('-')?;
    let (a, b) = if start.is_empty() {
        (n.saturating_sub(end.parse::<u64>().ok()?), n - 1)
    } else {
        (
            start.parse::<u64>().ok()?,
            if end.is_empty() {
                n - 1
            } else {
                end.parse::<u64>().ok()?.min(n - 1)
            },
        )
    };
    (a <= b && a < n).then_some((a, b))
}
fn stream(req: &Request, db: &Db, id: i64) -> Result<ResponseBox> {
    let path = storage::file(db, id)?;
    let mime = match path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
        .as_str()
    {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "ts" => "video/mp2t",
        _ => "application/octet-stream",
    };
    let mut f = File::open(path)?;
    let n = f.metadata()?.len();
    let mut headers = vec![
        header("Accept-Ranges", "bytes"),
        header("Content-Type", mime),
    ];
    let (status, len) =
        if let Some(raw) = field(req, "Range").filter(|_| req.method() == &Method::Get) {
            let Some((from, to)) = range(raw, n) else {
                return Ok(Response::empty(416)
                    .with_header(header("Content-Range", format!("bytes */{n}")))
                    .boxed());
            };
            f.seek(SeekFrom::Start(from))?;
            headers.push(header("Content-Range", format!("bytes {from}-{to}/{n}")));
            (206, to - from + 1)
        } else {
            (200, n)
        };
    Ok(Response::new(
        StatusCode(status),
        headers,
        f.take(len),
        Some(usize::try_from(len)?),
        None,
    )
    .with_chunked_threshold(usize::MAX)
    .boxed())
}
fn route(req: &mut Request, key: &str) -> Result<ResponseBox> {
    if field(req, "Authorization") != Some(key) {
        return Ok(reply(401, "{}"));
    }
    let db = open()?;
    let url = req.url().to_owned();
    let parts = url.trim_matches('/').split('/').collect::<Vec<_>>();
    match (req.method(), parts.as_slice()) {
        (&Method::Get, ["v1", "items"]) => {
            let mut list = items(&db)?;
            for item in list.as_array_mut().unwrap() {
                item.as_object_mut().unwrap().remove("file");
            }
            Ok(reply(200, list))
        }
        (&Method::Get, ["v1", "status"]) => Ok(reply(200, scan::state())),
        (&Method::Get | &Method::Head, ["v1", "files", id, "stream"]) => {
            stream(req, &db, id.parse()?)
        }
        (&Method::Get, ["v1", "items", id, which @ ("poster" | "backdrop")]) => {
            let id = id.parse::<i64>()?;
            let key: String = db.query_row(
                &format!("SELECT {which} FROM media WHERE id=?"),
                [id],
                |r| r.get(0),
            )?;
            ensure!(!key.is_empty(), "No artwork");
            let p = if let Some(name) = key.strip_prefix("local:") {
                let file = storage::file(&db, id)?;
                let name = std::path::Path::new(name).file_name().unwrap_or_default();
                let p = file.with_file_name(name);
                ensure!(!p.is_symlink(), "Invalid image");
                p
            } else {
                data().join("cache").join(key)
            };
            Ok(Response::from_file(File::open(p)?)
                .with_header(header("Content-Type", "image/jpeg"))
                .boxed())
        }
        (&Method::Post, ["v1", "items", id, "progress"]) => {
            let id = id.parse::<i64>()?;
            let body: Value = serde_json::from_reader(req.as_reader().take(2048))?;
            let pos = body["pos"].as_f64().unwrap_or(0.);
            let watched = body["watched"] == true;
            ensure!(pos >= 0., "Invalid position");
            db.execute("UPDATE media SET pos=CASE WHEN ? THEN 0 ELSE ? END, watched=?,changed=unixepoch() WHERE id=?",rusqlite::params![watched,pos,watched,id])?;
            Ok(reply(200, json!({"ok":true})))
        }
        _ => Ok(reply(404, "{}")),
    }
}
pub fn run(port: u16, key: String) -> Result<()> {
    let listener = Arc::new(Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!("{e}"))?);
    for _ in 0..4 {
        let server = listener.clone();
        let bearer = format!("Bearer {key}");
        thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let res = route(&mut req, &bearer).unwrap_or_else(|_| reply(404, "{}"));
                let _ = req.respond(res.with_header(header("Cache-Control", "private, no-store")));
            }
        });
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        assert_eq!(range("bytes=3-7", 8), Some((3, 7)));
        assert_eq!(range("bytes=4-", 8), Some((4, 7)));
        assert_eq!(range("bytes=6-12", 8), Some((6, 7)));
        assert_eq!(range("bytes=-3", 8), Some((5, 7)));
        assert_eq!(range("bytes=-99", 8), Some((0, 7)));
        for raw in ["bytes=9-", "bytes=-0", "bytes=5-4", "bytes=0-2,4-5", "x=a"] {
            assert_eq!(range(raw, 8), None)
        }
    }
}

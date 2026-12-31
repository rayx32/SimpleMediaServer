// Authenticated loopback API. For a second machine, forward only this port over SSH.
use crate::{commands, db::*, online, scan, sidecars, storage};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use simple_media_shared::Command;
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
struct Service {
    local: String,
    paired: String,
    observer: commands::Observer,
}
fn route(req: &mut Request, service: &Service) -> Result<ResponseBox> {
    let auth = field(req, "Authorization");
    let local = auth == Some(&service.local);
    if !local && auth != Some(&service.paired) {
        return Ok(reply(401, "{}"));
    }
    let db = open()?;
    let url = req.url().to_owned();
    let parts = url.trim_matches('/').split('/').collect::<Vec<_>>();
    match (req.method(), parts.as_slice()) {
        (&Method::Post, ["v1", "command"]) => {
            let mut body = vec![];
            req.as_reader().take(65537).read_to_end(&mut body)?;
            if body.len() > 65536 {
                return Ok(reply(413, "{}"));
            }
            let Ok(cmd) = serde_json::from_slice::<Command>(&body) else {
                return Ok(reply(400, "{}"));
            };
            if !local && matches!(cmd, Command::Admin(_)) {
                return Ok(reply(403, "{}"));
            }
            match commands::handle(&db, &service.observer, local, cmd) {
                Ok(body) => Ok(Response::from_string(body)
                    .with_header(header("Content-Type", "application/json"))
                    .boxed()),
                Err(e) => Ok(reply(
                    400,
                    json!({"error":if local {e.to_string()} else {"Library request failed".into()}}),
                )),
            }
        }
        (&Method::Get, ["v1", "items"]) => Ok(reply(200, json!(items(&db, false)?))),
        (&Method::Get, ["v1", "status"]) => Ok(reply(200, json!(scan::state(&db, local)))),
        (&Method::Get | &Method::Head, ["v1", "files", id, "stream"]) => {
            stream(req, &db, id.parse()?)
        }
        (
            &Method::Get,
            ["v1", "items", id, which @ ("poster" | "backdrop" | "season" | "still")],
        ) => Ok(
            Response::from_file(File::open(commands::artwork(&db, id.parse()?, which)?)?)
                .with_header(header("Content-Type", "image/jpeg"))
                .boxed(),
        ),
        (&Method::Get | &Method::Head, ["v1", "items", id, "sidecars", track]) => {
            let file = sidecars::open(&db, id.parse()?, track.parse()?)?;
            Ok(Response::from_file(file)
                .with_header(header("Content-Type", "application/octet-stream"))
                .boxed())
        }
        (&Method::Get, ["v1", "items", id, "subtitles", file]) => {
            let n: i64 = file.parse()?;
            ensure!(
                online::cached(&db, id.parse()?)?.contains(&n),
                "Unknown track"
            );
            Ok(Response::from_file(File::open(online::subtitle_path(n))?)
                .with_header(header("Content-Type", "application/x-subrip"))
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
pub fn run(port: u16, key: String, admin: String) -> Result<()> {
    let service = Arc::new(Service {
        local: format!("Bearer {admin}"),
        paired: format!("Bearer {key}"),
        observer: commands::Observer::new()?,
    });
    let listener = Arc::new(Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!("{e}"))?);
    for _ in 0..4 {
        let server = listener.clone();
        let service = service.clone();
        thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let res = route(&mut req, &service).unwrap_or_else(|_| reply(404, "{}"));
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

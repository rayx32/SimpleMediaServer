//! Public TVmaze metadata. Store the guide locally so browsing stays offline.
use super::identify::normalized;
use crate::{db::*, online};
use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use simple_media_shared::Show;
use std::{collections::BTreeMap, fs, path::PathBuf, sync::LazyLock};

#[derive(Serialize, Deserialize, Default)]
pub struct Guide {
    pub show: Show,
    pub poster: String,
    pub background: String,
    pub seasons: BTreeMap<i64, String>,
    pub entries: Vec<Entry>,
}
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Entry {
    pub season: i64,
    pub number: i64,
    pub name: String,
    pub summary: String,
    pub still: String,
}

fn get(route: &str) -> Result<Value> {
    Ok(online::client()
        .get(format!("https://api.tvmaze.com/{route}"))
        .call()
        .context("TVmaze unavailable")?
        .body_mut()
        .with_config()
        .limit(12_000_000)
        .read_json()?)
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn plain(v: &Value) -> String {
    static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new("<[^>]+>").unwrap());
    TAGS.replace_all(field(v, "summary"), " ")
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn year(v: &Value) -> &str {
    field(v, "premiered").get(..4).unwrap_or_default()
}

pub fn search(title: &str) -> Result<Value> {
    ensure!(!title.trim().is_empty(), "Enter a series title");
    let rows = get(&format!("search/shows?q={}", urlencoding::encode(title)))?;
    Ok(Value::Array(
        rows.as_array()
            .context("Invalid TV search")?
            .iter()
            .map(|v| {
                let s = &v["show"];
                json!({"id":s["id"],"title":s["name"],"year":year(s)})
            })
            .collect(),
    ))
}
pub fn lookup(title: &str, start: &str) -> Result<i64> {
    let hits = search(title)?;
    let mut hits = hits.as_array().unwrap().iter().filter(|v| {
        normalized(field(v, "title")) == normalized(title)
            && (start.is_empty() || start == field(v, "year"))
    });
    let id = hits
        .next()
        .and_then(|v| v["id"].as_i64())
        .context("No exact series match")?;
    ensure!(hits.next().is_none(), "Ambiguous series");
    Ok(id)
}
fn entry(v: &Value) -> Option<Entry> {
    Some(Entry {
        season: v["season"].as_i64()?,
        number: v["number"].as_i64()?,
        name: v["name"].as_str()?.into(),
        summary: plain(v),
        still: field(&v["image"], "original").into(),
    })
}
pub fn fetch(id: i64, dvd: bool) -> Result<Guide> {
    let sh = get(&format!("shows/{id}"))?;
    let raw = get(&format!("shows/{id}/episodes"))?;
    let rows = raw.as_array().context("Episode guide missing")?;
    let mut entries: Vec<Entry> = rows.iter().filter_map(entry).collect();
    ensure!(!entries.is_empty(), "No episodes in the guide");
    // Prefer a matching home-video sequence when the source has a pilot 00.
    if dvd {
        let lists = get(&format!("shows/{id}/alternatelists"))?;
        if let Some(list) = lists
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| v["dvd_release"] == true)
            .and_then(|v| v["id"].as_i64())
        {
            let ordered = get(&format!("alternatelists/{list}/alternateepisodes"))?;
            let mut alternate = vec![];
            for v in ordered.as_array().into_iter().flatten() {
                let Some(mut e) = entry(v) else { continue };
                let original = field(&v["_links"]["episodes"][0], "href")
                    .rsplit('/')
                    .next()
                    .and_then(|n| n.parse::<i64>().ok());
                if let Some(source) = rows.iter().find(|r| r["id"].as_i64() == original) {
                    e.summary = plain(source);
                    e.still = field(&source["image"], "original").into();
                }
                alternate.push(e);
            }
            if alternate.len() == entries.len() {
                entries = alternate;
            }
        }
    }
    let images = get(&format!("shows/{id}/images")).unwrap_or_default();
    let background = images
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["type"] == "background")
        .map(|v| &v["resolutions"]["original"])
        .min_by_key(|v| (v["width"].as_i64().unwrap_or(0) - 1920).abs())
        .map(|v| field(v, "url"))
        .unwrap_or_default()
        .to_owned();
    let seasons = get(&format!("shows/{id}/seasons")).unwrap_or_default();
    let seasons = seasons
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let url = s["image"]["medium"].as_str()?;
            Some((s["number"].as_i64()?, url.into()))
        })
        .collect();
    let genres = sh["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("   ·   ");
    Ok(Guide {
        show: Show {
            title: text(&sh, "name")?,
            year: year(&sh).into(),
            overview: plain(&sh),
            genres,
            source: text(&sh, "url")?,
        },
        poster: field(&sh["image"], "medium").into(),
        background,
        seasons,
        entries,
    })
}

pub fn image(url: &str) -> Result<PathBuf> {
    let key = url
        .strip_prefix("https://static.tvmaze.com/uploads/images/")
        .context("Missing TV artwork")?;
    ensure!(
        key.ends_with(".jpg")
            && key.len() < 160
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "/_.".contains(c)),
        "Unexpected artwork key"
    );
    let dest = data()
        .join("cache")
        .join(format!("tv-{}", key.replace('/', "-")));
    if !dest.is_file() {
        let body = online::client()
            .get(url)
            .call()?
            .body_mut()
            .with_config()
            .limit(6_000_000)
            .read_to_vec()?;
        ensure!(body.starts_with(&[255, 216, 255]), "Invalid artwork");
        let temp = dest.with_extension(token());
        fs::write(&temp, body)?;
        if let Err(err) = fs::rename(&temp, &dest) {
            let _ = fs::remove_file(temp);
            if !dest.is_file() {
                return Err(err.into());
            }
        }
    }
    Ok(dest)
}

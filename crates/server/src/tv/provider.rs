//! TMDB series, episode guides and DVD order. Keep the stored guide readable offline.
use crate::{
    db::*,
    online::{self, tmdb},
    title_match,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use simple_media_shared::Show;
use std::{collections::BTreeMap, path::PathBuf};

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
    #[serde(default)]
    pub runtime: i64,
}

const SOURCE: &str = "https://www.themoviedb.org/tv/";
pub fn series_id(source: &str) -> Option<i64> {
    source.strip_prefix(SOURCE)?.parse().ok()
}

fn art(row: &Value, field: &str, width: &str) -> String {
    row[field]
        .as_str()
        .and_then(|path| tmdb::image_url(path, width))
        .unwrap_or_default()
}

fn entry(row: &Value, season: i64, number: i64) -> Result<Entry> {
    Ok(Entry {
        season,
        number,
        name: text(row, "name")?,
        summary: row["overview"].as_str().unwrap_or_default().into(),
        still: art(row, "still_path", "w500"),
        runtime: row["runtime"].as_i64().unwrap_or_default(),
    })
}

fn dvd_entries(data: &Value) -> Result<Vec<Entry>> {
    let mut entries = vec![];
    for group in data["groups"].as_array().context("Missing DVD groups")? {
        let season = group["order"].as_i64().context("Missing DVD season")?;
        for row in group["episodes"]
            .as_array()
            .context("Missing DVD episodes")?
        {
            // TMDB's order within each group starts at zero.
            let number = row["order"].as_i64().context("Missing DVD number")? + 1;
            entries.push(entry(row, season, number)?);
        }
    }
    Ok(entries)
}

pub fn fetch(db: &Db, id: i64, dvd: bool) -> Result<Guide> {
    fetch_with(id, dvd, |route| tmdb::get_json(db, route))
}

fn fetch_with(id: i64, dvd: bool, mut get: impl FnMut(&str) -> Result<Value>) -> Result<Guide> {
    let route = format!("tv/{id}");
    let show = if dvd {
        get(&format!("{route}?append_to_response=episode_groups"))?
    } else {
        get(&route)?
    };
    ensure!(show["id"] == id, "Unexpected TMDB series");
    let mut seasons = BTreeMap::new();
    let mut numbers = Vec::new();
    for season in show["seasons"]
        .as_array()
        .context("Missing series seasons")?
    {
        let n = season["season_number"]
            .as_i64()
            .context("Missing season number")?;
        if season["episode_count"] == 0 {
            continue;
        }
        numbers.push((n, season["episode_count"].as_u64().unwrap_or(1)));
        let poster = art(season, "poster_path", "w342");
        if !poster.is_empty() {
            seasons.insert(n, poster);
        }
    }
    let mut entries = vec![];
    if dvd {
        // Type 3 is a DVD release. Some move unaired specials into a regular season.
        if let Some(group) = show["episode_groups"]["results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|g| g["type"] == 3)
            .and_then(|g| g["id"].as_str())
        {
            ensure!(
                !group.is_empty() && group.bytes().all(|b| b.is_ascii_alphanumeric()),
                "Invalid episode group"
            );
            let ordered = dvd_entries(&get(&format!("tv/episode_group/{group}"))?)?;
            let regular = ordered.iter().filter(|e| e.season > 0).count();
            if regular > 0
                && regular >= show["number_of_episodes"].as_u64().unwrap_or_default() as usize
            {
                entries = ordered;
            }
        }
    }
    if entries.is_empty() {
        // Batch seasons to limit requests and peak memory on the Pi. Never
        // replace a working guide with a partial response.
        for batch in numbers.chunks(8) {
            let paths = batch
                .iter()
                .map(|(n, _)| format!("season/{n}"))
                .collect::<Vec<_>>();
            let data = get(&format!("{route}?append_to_response={}", paths.join(",")))?;
            for (&(season, expected), path) in batch.iter().zip(paths) {
                let episodes = data[&path]["episodes"]
                    .as_array()
                    .context("Missing TMDB season")?;
                ensure!(episodes.len() as u64 >= expected, "Incomplete TMDB season");
                for row in episodes {
                    let number = row["episode_number"]
                        .as_i64()
                        .context("Missing TMDB episode number")?;
                    entries.push(entry(row, season, number)?);
                }
            }
        }
    }
    ensure!(!entries.is_empty(), "No episodes in the guide");
    entries.sort_by_key(|e| (e.season == 0, e.season, e.number));
    let genres = show["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["name"].as_str())
        .collect::<Vec<_>>()
        .join("   ·   ");
    Ok(Guide {
        show: Show {
            title: text(&show, "name")?,
            year: title_match::year(&show["first_air_date"]).into(),
            overview: show["overview"].as_str().unwrap_or_default().into(),
            genres,
            source: format!("{SOURCE}{id}"),
        },
        poster: art(&show, "poster_path", "w342"),
        background: art(&show, "backdrop_path", "w1280"),
        seasons,
        entries,
    })
}

pub fn image(url: &str) -> Result<PathBuf> {
    let cache = data().join("cache");
    if let Some(key) = url.strip_prefix("https://static.tvmaze.com/uploads/images/") {
        // Older guides can still display their saved JPEGs without contacting TVmaze.
        ensure!(
            key.len() < 160
                && key.ends_with(".jpg")
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/_.".contains(c)),
            "Unexpected artwork key"
        );
        let path = cache.join(format!("tv-{}", key.replace('/', "-")));
        ensure!(path.is_file() && !path.is_symlink(), "Artwork not cached");
        return Ok(path);
    }
    let (width, file) = url
        .strip_prefix("https://image.tmdb.org/t/p/")
        .and_then(|p| p.split_once('/'))
        .context("Unknown TV artwork")?;
    ensure!(
        matches!(width, "w342" | "w500" | "w1280")
            && tmdb::image_url(&format!("/{file}"), width).as_deref() == Some(url),
        "Unexpected artwork key"
    );
    let dest = cache.join(format!("tmdb-{width}-{file}"));
    online::cache_artwork(&dest, url)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fetches_specials_and_regular_seasons_with_separate_artwork() -> Result<()> {
        let guide = fetch_with(42, false, |route| {
            Ok(match route {
                "tv/42" => json!({"id":42,"name":"Orbit","first_air_date":"2025-03-01",
                "genres":[{"name":"Drama"}],"poster_path":"/poster.jpg","backdrop_path":"/sky.jpg",
                "seasons":[{"season_number":0},{"season_number":1,"poster_path":"/season.jpg"},
                {"season_number":2,"episode_count":0}]}),
                "tv/42?append_to_response=season/0,season/1" => json!({
                    "season/0":{"episodes":[{"name":"Pilot","episode_number":1}]},
                    "season/1":{"episodes":[{"episode_number":2,"name":"Home","overview":"A return.","still_path":"/home.jpg","runtime":45}]}
                }),
                _ => panic!("unexpected request {route}"),
            })
        })?;
        assert_eq!(series_id(&guide.show.source), Some(42));
        assert_eq!(series_id("https://www.tvmaze.com/shows/42/orbit"), None);
        assert_eq!(guide.show.year, "2025");
        assert_eq!(guide.show.genres, "Drama");
        assert!(guide.poster.ends_with("/w342/poster.jpg"));
        assert!(guide.background.ends_with("/w1280/sky.jpg"));
        assert!(guide.seasons[&1].ends_with("/w342/season.jpg"));
        let ep = &guide.entries[0];
        assert_eq!((ep.season, ep.number, ep.runtime), (1, 2, 45));
        assert_eq!(ep.summary, "A return.");
        assert!(ep.still.ends_with("/w500/home.jpg"));
        assert_eq!(guide.entries[1].season, 0);
        Ok(())
    }

    #[test]
    fn dvd_order_includes_unaired_episodes_and_numbers_from_one() -> Result<()> {
        let guide = fetch_with(42, true, |route| {
            Ok(match route {
                "tv/42?append_to_response=episode_groups" => {
                    json!({"id":42,"name":"Orbit","seasons":[{"season_number":1}],
                "number_of_episodes":1,"episode_groups":{"results":[{"type":2,"id":"skip"},{"type":3,"id":"dvd"}]}})
                }
                "tv/episode_group/dvd" => json!({"groups":[{"order":1,"episodes":[
                {"order":1,"name":"Journey","episode_number":1},{"order":0,"name":"Pilot","episode_number":9}]}]}),
                _ => panic!("unexpected request {route}"),
            })
        })?;
        let ep = &guide.entries[0];
        assert_eq!((ep.name.as_str(), ep.season, ep.number), ("Pilot", 1, 1));
        assert_eq!(guide.entries[1].number, 2);
        Ok(())
    }

    #[test]
    fn refuses_partial_guides_and_untrusted_artwork() {
        let result = fetch_with(42, false, |route| {
            Ok(if route == "tv/42" {
                json!({"id":42,"name":"Orbit","seasons":[{"season_number":1},{"season_number":2}]})
            } else {
                json!({"season/1":{"episodes":[{"episode_number":1,"name":"Pilot"}]}})
            })
        });
        assert!(result.is_err());
        for url in [
            "https://image.tmdb.org/t/p/w342/../file.jpg",
            "https://image.tmdb.org/t/p/other/file.jpg",
            "https://example.org/file.jpg",
        ] {
            assert!(image(url).is_err());
        }
    }
}

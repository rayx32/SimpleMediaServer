//! TMDB transport, search and artwork shared by movies and TV.
use super::{client, service_error};
use crate::{db::*, normalized, title_match};
use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use urlencoding::encode;

pub(crate) fn get_json(db: &Db, route: &str) -> Result<Value> {
    let key = get(db, "tmdb");
    ensure!(!key.is_empty(), "Set your TMDB key in Online services");
    let url = format!("https://api.themoviedb.org/3/{route}");
    let req = client().get(&url);
    let req = if key.len() == 32 {
        req.query("api_key", &key)
    } else {
        req.header("Authorization", format!("Bearer {key}"))
    };
    Ok(req
        .call()
        .map_err(service_error)?
        .body_mut()
        .with_config()
        .limit(12_000_000)
        .read_json()?)
}

pub(crate) fn image_url(path: &str, width: &str) -> Option<String> {
    let key = path.strip_prefix('/')?;
    (key.ends_with(".jpg")
        && key.len() < 128
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
    .then(|| format!("https://image.tmdb.org/t/p/{width}{path}"))
}

// Only trim packaging from the search text. The on-disk path and the series
// key used to group episodes stay stable across upgrades and later scans.
pub(crate) fn search_title(title: &str) -> &str {
    static BOX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)[\s-]+(?:(?:deluxe|complete)\s+)?(?:(?:dvd|blu[ -]?ray)\s+)?",
            r"box\s*set(?:\s*(?:\+|and|&)\s*extras)?$"
        ))
        .unwrap()
    });
    let title = title.trim();
    BOX.find(title)
        .map_or(title, |m| title[..m.start()].trim_end())
}

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Movie,
    Series,
}

impl Kind {
    fn route(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Series => "tv",
        }
    }

    fn candidate(self, row: &Value) -> Value {
        let (title, original, date) = match self {
            Self::Movie => ("title", "original_title", "release_date"),
            Self::Series => ("name", "original_name", "first_air_date"),
        };
        let mut hit = title_match::candidate(&row["id"], &row[title], &row[date]);
        hit["original_title"] = row[original].clone();
        hit
    }

    fn candidates(self, db: &Db, name: &str, year: &str) -> Result<Vec<Value>> {
        let mut route = format!("search/{}?query={}", self.route(), encode(name));
        if !year.is_empty() {
            let param = match self {
                Self::Movie => "year",
                Self::Series => "first_air_date_year",
            };
            route.push_str(&format!("&{param}={}", encode(year)));
        }
        let response = get_json(db, &route)?;
        Ok(response["results"]
            .as_array()
            .context("Invalid TMDB result")?
            .iter()
            .map(|row| self.candidate(row))
            .collect())
    }

    pub(crate) fn search(self, db: &Db, title: &str) -> Result<Value> {
        let label = match self {
            Self::Movie => "movie",
            Self::Series => "series",
        };
        let mut hits =
            title_match::suggestions(search_title(title), label, |q| self.candidates(db, q, ""))?;
        if matches!(self, Self::Movie) {
            hits.truncate(12);
        }
        Ok(Value::Array(hits))
    }

    pub(crate) fn lookup(
        self,
        db: &Db,
        title: &str,
        year: &str,
        hint: Option<&str>,
    ) -> Result<Option<i64>> {
        let title = search_title(title);
        let mut original = Vec::new();
        let key = normalized(title);
        let result = title_match::lookup(title, year, hint, |query, date| {
            let hits = self.candidates(db, query, date)?;
            // An exact title tie is ambiguous even if just one candidate
            // repeats the same name in its list of alternative titles.
            if query == title
                && !hits.iter().any(|row| {
                    ["title", "original_title"]
                        .iter()
                        .any(|&field| row[field].as_str().is_some_and(|t| normalized(t) == key))
                })
            {
                original = hits
                    .iter()
                    .filter(|r| date.is_empty() || r["year"] == date)
                    .filter_map(|r| r["id"].as_i64())
                    .collect();
            }
            Ok(hits)
        })?;
        // TMDB searches aliases but only returns the display and original
        // names. Verify exact aliases on a small, unambiguous shortlist.
        if result.is_some() || original.len() > 3 {
            return Ok(result);
        }
        let field = match self {
            Self::Movie => "titles",
            Self::Series => "results",
        };
        unique_alias(title, &original, |id| {
            let data = get_json(db, &format!("{}/{id}/alternative_titles", self.route()))?;
            Ok(data[field]
                .as_array()
                .context("Missing TMDB alternative titles")?
                .iter()
                .filter_map(|v| v["title"].as_str().map(str::to_owned))
                .collect())
        })
    }
}

fn unique_alias(
    title: &str,
    ids: &[i64],
    mut aliases: impl FnMut(i64) -> Result<Vec<String>>,
) -> Result<Option<i64>> {
    let key = normalized(title);
    let mut found = None;
    for &id in ids {
        if aliases(id)?.iter().any(|name| normalized(name) == key) {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(id);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_kinds_keep_original_titles_and_dates() {
        let movie = Kind::Movie.candidate(&json!({"id":42,"title":"The Moon","original_title":"La Lune","release_date":"2025-01-01"}));
        let series = Kind::Series.candidate(&json!({"id":42,"name":"The Moon","original_name":"La Lune","first_air_date":"2025-01-01"}));
        assert_eq!(
            movie,
            json!({"id":42,"title":"The Moon","original_title":"La Lune","year":"2025"})
        );
        assert_eq!(movie, series);
    }

    #[test]
    fn aliases_must_be_exact_and_unique() -> Result<()> {
        let aliases = |id| {
            Ok(if id == 2 {
                vec![
                    "Orbit: The Original Series".into(),
                    "Orbit - The Original Series".into(),
                ]
            } else {
                vec!["Orbit Revisited".into()]
            })
        };
        assert_eq!(
            unique_alias("Orbit The Original Series", &[1, 2], aliases)?,
            Some(2)
        );
        assert_eq!(unique_alias("Orbit The Original", &[1, 2], aliases)?, None);
        assert_eq!(unique_alias("Orbit Revisited", &[1, 3], aliases)?, None);
        assert_eq!(
            search_title("Orbit 9 Deluxe DVD Boxset + Extras"),
            "Orbit 9"
        );
        assert_eq!(search_title("The Box Set Mystery"), "The Box Set Mystery");
        Ok(())
    }
}

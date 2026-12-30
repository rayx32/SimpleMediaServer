//! Folder and tag hints are used for identification, never as raw UI labels.
use regex::Regex;
use std::{path::Path, sync::LazyLock};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)(?:^|[ ._\-\[])s?(\d{1,2})[ ._-]*(?:e|x)(\d{1,3})(?:[- ]?e(\d{1,3}))?\b")
});
static SEASON: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:season|series|s)[ ._-]*(\d{1,2})\b"));
static NAME_END: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:complete(?: series)?|season \d+|s\d{1,2}\b|(?:19|20)\d\d|(?:2160|1080|720|480)p|blu[ -]?ray|web[ -]?dl|hdtv|dvdrip|hevc|[xh]26[45])\b",
    )
});
static YEAR: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:19|20)\d\d\b"));
static LEADING: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:episode[ ._-]*|ep?[ ._-]*)?(\d{1,3})(?:\b|_)"));
static TRAILING: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)\s+-\s+(?:episode\s*\d+|pilot film)\b.*$"));
static EXTRAS: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)^(?:featurettes?|extras?|bonus(?: features)?|deleted scenes|behind the scenes)$")
});

pub const EXTRAS_SEASON: i64 = -1;
pub const UNKNOWN_SEASON: i64 = -2;

pub struct Hint {
    pub show: String,
    pub year: String,
    pub season: i64,
    pub number: i64,
    pub through: i64,
    pub title: String,
    pub tagged: bool,
    pub pilot: bool,
}

pub fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || "-_[]().".contains(c))
}
fn clean(s: &str) -> String {
    let raw = s.replace(['.', '_'], " ");
    let end = NAME_END
        .find(&raw)
        .filter(|m| m.start() > 0)
        .map_or(raw.len(), |m| m.start());
    trim(&raw[..end])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn identify(root: &str, relative: &str) -> Hint {
    let path = Path::new(relative);
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['.', '_'], " ");
    let folders: Vec<_> = path
        .parent()
        .into_iter()
        .flat_map(Path::iter)
        .filter_map(|s| s.to_str())
        .collect();
    let first = folders.first().copied().unwrap_or("");
    let tag = TAG.captures(&stem);
    let folder_season = folders
        .iter()
        .chain(std::iter::once(&root))
        .find_map(|v| SEASON.captures(v)?.get(1)?.as_str().parse::<i64>().ok());
    let extra = folders.iter().any(|v| EXTRAS.is_match(v));
    let prefix = tag
        .as_ref()
        .map(|m| trim(&stem[..m.get(0).unwrap().start()]))
        .unwrap_or("");
    let source = if !first.is_empty() && !SEASON.is_match(first) && !EXTRAS.is_match(first) {
        first
    } else if !prefix.is_empty()
        && (first.is_empty()
            || matches!(
                normalized(root).as_str(),
                "tv" | "tvshows" | "shows" | "series"
            ))
    {
        prefix
    } else {
        root
    };
    let mut show = clean(source);
    if show.is_empty()
        || matches!(
            normalized(&show).as_str(),
            "tv" | "shows" | "tvshows" | "series"
        )
    {
        show = if !prefix.is_empty() {
            clean(prefix)
        } else {
            "Unidentified series".into()
        };
    }
    let year = YEAR
        .find(source)
        .or_else(|| YEAR.find(prefix))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let mut season = folder_season.unwrap_or(1);
    let mut number = 0;
    let mut through = 0;
    let mut pilot = false;
    let name;
    if extra {
        number = season;
        season = EXTRAS_SEASON;
        let label = trim(&stem);
        let parent = folders.last().copied().unwrap_or("");
        name = if !SEASON.is_match(parent) && !EXTRAS.is_match(parent) {
            format!("{parent} · {label}")
        } else if label.starts_with("Disc ") {
            format!("Deleted scenes · {label}")
        } else {
            label.into()
        };
    } else if let Some(m) = &tag {
        season = m[1].parse().unwrap_or(season);
        number = m[2].parse().unwrap_or(0);
        through = m.get(3).and_then(|n| n.as_str().parse().ok()).unwrap_or(0);
        name = clean(&stem[m.get(0).unwrap().end()..]);
    } else {
        let mut rest = trim(&stem);
        if let Some(m) = LEADING.captures(rest) {
            number = m[1].parse().unwrap_or(0);
            pilot = number == 0 && rest.to_lowercase().contains("pilot");
            rest = trim(&rest[m.get(0).unwrap().end()..]);
        }
        if rest
            .get(..show.len())
            .is_some_and(|v| v.eq_ignore_ascii_case(&show))
        {
            rest = trim(&rest[show.len()..]);
        }
        if let Some(m) = LEADING.captures(rest) {
            number = m[1].parse().unwrap_or(number);
            rest = trim(&rest[m.get(0).unwrap().end()..]);
        }
        if number == 0 && !pilot {
            season = UNKNOWN_SEASON;
        }
        name = clean(&TRAILING.replace(rest, ""));
    }
    Hint {
        show,
        year,
        season,
        number,
        through,
        title: name,
        tagged: tag.is_some(),
        pilot,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn episode_hints() {
        let h=identify("TV","Sky Way (2001) Season 1-10/Season 2/Sky Way (2001) - S02E03 - Return (1080p BluRay).mkv");
        assert_eq!(
            (h.show, h.year, h.season, h.number, h.title),
            ("Sky Way".into(), "2001".into(), 2, 3, "Return".into())
        );
        let h=identify("TV","Orbit Complete Series - 2002-2003/00 Orbit First Light - Pilot Film 2002 Eng Subs 1080p.mp4");
        assert!(h.pilot);
        assert_eq!(h.title, "First Light");
        let h = identify(
            "TV",
            "Orbit Complete Series - 2002/03 Orbit Red Moon - Episode 03 2002.mp4",
        );
        assert_eq!((h.show, h.title), ("Orbit".into(), "Red Moon".into()));
        assert_eq!(
            identify("TV", "Orbit/Featurettes/Season 2/Episode 1.mkv").season,
            EXTRAS_SEASON
        );
        assert_eq!(
            identify("TV", "Orbit/Season 3/unknown.mkv").season,
            UNKNOWN_SEASON
        );
        let h = identify("TV", "The.Show.S04E08.Release.mkv");
        assert_eq!((h.show, h.season, h.number), ("The Show".into(), 4, 8));
    }
}

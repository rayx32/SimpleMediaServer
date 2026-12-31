//! Folder and tag hints are used for identification, never as raw UI labels.
use crate::{
    filename::{self, EXTRA_FOLDERS, YEAR},
    normalized, title_match,
};
use regex::Regex;
use std::{path::Path, sync::LazyLock};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:^|[ ._\-\[])(?:s(?:eason[ ._-]*)?)?(\d{1,2})[ ._-]*",
        r"(?:e(?:pisode[ ._-]*)?|x)(\d{1,3})(?:(?:[- ]?e|\s*&\s*)(\d{1,3}))?\b"
    ))
});
static SEASON: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:season|series|s)[ ._-]*(\d{1,2})\b"));
static NAME_END: LazyLock<Regex> = LazyLock::new(|| {
    filename::release_tags(&format!(
        r"complete(?: series)?|season \d+|s\d{{1,2}}|{}",
        YEAR.as_str()
    ))
});
static LEADING: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(?:episode[ ._-]*|ep?[ ._-]*)?(\d{1,3})(?:\b|_)"));
static TRAILING: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)\s+-\s+(?:episode\s*\d+|pilot film)\b.*$"));
static EXTRAS: LazyLock<Regex> = LazyLock::new(|| {
    let names = EXTRA_FOLDERS
        .iter()
        .map(|(name, _)| regex::escape(name))
        .collect::<Vec<_>>();
    regex(&format!("(?i)^(?:{})$", names.join("|")))
});
// These names have meaning inside a collection, never as the show itself.
static COLLECTION: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^(?:[a-z0-9]{1,2}\.\s*)?(?:crossovers?|movies?|shorts?)",
        r"(?:\s*\((?:19|20)\d\d(?:[-–]\d{2,4})?\))?$"
    ))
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
    /// A later folder season containing a differently named series whose
    /// episode tags restart at an earlier season. Check the guide before use.
    pub companion: Option<(i64, String)>,
}

impl Hint {
    pub fn episode_extra(mut self, folder: i64, other: &str) -> Self {
        let mut tag = format!("S{:02}E{:02}", self.season, self.number);
        if self.through > self.number {
            tag.push_str(&format!("–{:02}", self.through));
        }
        self.title = [tag.as_str(), &self.title, other]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        self.season = EXTRAS_SEASON;
        self.number = folder;
        self.through = 0;
        self
    }
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || "-_[]().".contains(c))
}
fn clean(s: &str) -> String {
    let raw = filename::separators(s);
    let end = NAME_END
        .find(&raw)
        .filter(|m| m.start() > 0)
        .map_or(raw.len(), |m| m.start());
    filename::compact(trim(&raw[..end]))
}
fn stem(path: &Path) -> String {
    filename::separators(&path.file_stem().unwrap_or_default().to_string_lossy())
}

fn generic_root(name: &str) -> bool {
    matches!(
        normalized(name).as_str(),
        "tv" | "tvshows" | "shows" | "series"
    )
}

// A show folder may be abbreviated. Only consider the portion before a
// recognised episode tag, never the episode name or the enclosing path.
pub fn filename_hint(title: &str, year: &str, relative: &str) -> Option<String> {
    let stem = stem(Path::new(relative));
    let prefix = trim(&stem[..TAG.find(&stem)?.start()]);
    let date = YEAR.find(prefix).map_or("", |m| m.as_str());
    title_match::alternate(title, year, clean(prefix), date)
}

pub fn identify(root: &str, relative: &str) -> Hint {
    let path = Path::new(relative);
    let stem = stem(path);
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
    let collection = !extra && folders.iter().skip(1).any(|v| COLLECTION.is_match(v));
    let prefix = tag
        .as_ref()
        .map(|m| trim(&stem[..m.get(0).unwrap().start()]))
        .unwrap_or("");
    let source = if !first.is_empty() && !SEASON.is_match(first) && !EXTRAS.is_match(first) {
        first
    } else if !prefix.is_empty() && (first.is_empty() || generic_root(root)) {
        prefix
    } else {
        root
    };
    let mut show = clean(source);
    if show.is_empty() || generic_root(&show) {
        show = if !prefix.is_empty() {
            clean(prefix)
        } else {
            "Unidentified series".into()
        };
    }
    let year = YEAR
        .find(source)
        .or_else(|| YEAR.find(prefix).filter(|_| !collection))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default();
    let mut season = folder_season.unwrap_or(1);
    let mut number = 0;
    let mut through = 0;
    let mut pilot = false;
    let mut companion = None;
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
    } else if collection && tag.is_none() {
        number = folder_season.unwrap_or(0);
        season = EXTRAS_SEASON;
        name = filename::title(&stem).0;
    } else if let Some(m) = &tag {
        season = m[1].parse().unwrap_or(season);
        number = m[2].parse().unwrap_or(0);
        through = m.get(3).and_then(|n| n.as_str().parse().ok()).unwrap_or(0);
        name = clean(&stem[m.get(0).unwrap().end()..]);
        if let Some(folder) = folder_season.filter(|&n| !collection && n > season && season > 0) {
            let other = clean(prefix);
            if !other.is_empty() && !title_match::resembles(&show, &other) {
                companion = Some((folder, other));
            }
        }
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
    let hint = Hint {
        show,
        year,
        season,
        number,
        through,
        title: name,
        tagged: tag.is_some(),
        pilot,
        companion,
    };
    if collection && tag.is_some() {
        // Drop a list ordinal such as "2. " without stripping a numeric show name.
        let other = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split_once(". "))
            .filter(|(n, _)| n.parse::<u16>().is_ok())
            .and_then(|(n, _)| prefix.strip_prefix(n))
            .map_or(prefix, str::trim_start);
        hint.episode_extra(folder_season.unwrap_or(0), &clean(other))
    } else {
        hint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_release_tags_preserve_movie_and_series_boundaries() {
        for tag in [
            "1080p", "Blu-Ray", "WEB.DL", "HDTV", "DVDRip", "hevc", "x265",
        ] {
            let name = format!("Moon__Trip.{tag}.Group");
            assert_eq!(clean(&name), "Moon Trip");
            assert_eq!(filename::title(&name).0, "Moon Trip");
        }
        assert_eq!(clean("Orbit.Remux"), "Orbit Remux");
        assert_eq!(filename::title("Orbit.Remux").0, "Orbit");
        assert_eq!(clean("Orbit.Season.1"), "Orbit");
        assert_eq!(filename::title("Orbit.Season.1").0, "Orbit Season 1");
        let show = identify("TV", "Orbit (2001-2005)/S01E01.mkv");
        assert_eq!(show.year, "2001");
        assert_eq!(filename::title("Orbit (2001-2005)").1, "2005");
    }

    #[test]
    fn only_literal_tv_bonus_folders_override_episode_tags() {
        for folder in [
            "Featurettes",
            "EXTRAS",
            "Bonus Features",
            "Behind the Scenes",
            "Deleted Scenes",
        ] {
            let h = identify("TV", &format!("Orbit/Season 2/{folder}/Disc 1/S02E03.mkv"));
            assert_eq!((h.season, h.number), (EXTRAS_SEASON, 2));
            assert_eq!(h.title, "Disc 1 · S02E03");
        }
        for file in [
            "Behind_the_Scenes/S02E03",
            "Trailers/S02E03",
            "S02E03-trailer",
            "Extras (2020)/S02E03",
        ] {
            let h = identify("TV", &format!("Orbit/{file}.mkv"));
            assert_eq!((h.season, h.number), (2, 3));
        }
    }

    #[test]
    fn only_nested_collection_folders_override_tags() {
        let guest = identify(
            "TV",
            "Orbit/e. Crossovers (2001-05)/Disc 1/2. Deep Sky (2003) - S01 E08 - Shadows (2004 - 480p).mp4",
        );
        assert_eq!((guest.season, guest.number), (EXTRAS_SEASON, 0));
        assert_eq!(guest.title, "S01E08 · Shadows · Deep Sky");
        assert_eq!((guest.show.as_str(), guest.year.as_str()), ("Orbit", ""));
        for folder in [
            "Movies (1993-98)",
            "d. Movie (2000)",
            "Shorts",
            "f. Short (2014)",
        ] {
            let h = identify(
                "TV",
                &format!("Orbit/{folder}/Last Day (2000 - 1080p BluRay).mkv"),
            );
            assert_eq!((h.season, h.number), (EXTRAS_SEASON, 0));
            assert_eq!(h.title, "Last Day");
        }
        for file in [
            "Crossovers (2001)/Season 1/S01E08",
            "Orbit/Season 1/Crossovers S01E08",
            "Orbit/Short Stories/S01E08",
            "Orbit/Movie Night/S01E08",
        ] {
            let h = identify("TV", &format!("{file}.mkv"));
            assert_eq!((h.season, h.number), (1, 8));
        }
    }

    #[test]
    fn episode_hints() {
        let h = identify(
            "TV",
            "Orbit 9/Season 1/Orbit O9 Season 01 Episode 01 & 02 - Sunrise.avi",
        );
        assert!(h.tagged);
        assert_eq!(
            (h.season, h.number, h.through, h.title.as_str()),
            (1, 1, 2, "Sunrise")
        );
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

//! Pieces of a release name shared by the movie scanner and TV identification.
//! Each scanner still decides which year to use and where a title ends.
use regex::Regex;
use std::{path::Path, sync::LazyLock};

pub static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:19|20)\d\d\b").unwrap());

pub fn release_tags(additional: &str) -> Regex {
    const COMMON: &str =
        r"(?:2160|1080|720|480)p|blu[ -]?ray|web[ -]?dl|hdtv|dvdrip|hevc|[xh]26[45]";
    Regex::new(&format!(r"(?i)\b(?:{COMMON}|{additional})\b")).unwrap()
}

pub fn separators(name: &str) -> String {
    name.replace(['.', '_'], " ")
}

pub fn compact(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

// TV uses these literal folder names. Movies also allow punctuation,
// filename suffixes and additional types of bonus material.
pub const EXTRA_FOLDERS: &[(&str, &str)] = &[
    ("extra", "Extra"),
    ("extras", "Extra"),
    ("bonus", "Extra"),
    ("bonus features", "Extra"),
    ("featurette", "Featurette"),
    ("featurettes", "Featurette"),
    ("deleted scenes", "Deleted scene"),
    ("behind the scenes", "Behind the scenes"),
];

pub fn title(s: &str) -> (String, String) {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        release_tags(concat!(
            r"576p|4k|uhd|web[ -]?rip|(?:bd|br|hd)rip|[xh][ -]26[45]|remux|10bit|hdr(?:10)?|",
            r"(?:extended|special|remastered)\s+edition|(?:director'?s|theatrical)\s+cut"
        ))
    });
    let clean = compact(&separators(s));
    let end = TAG
        .find_iter(&clean)
        .find(|m| m.start() > 0)
        .map_or(clean.len(), |m| m.start());
    // The title can itself contain a year, e.g. "Blade Runner 2049 (2017)".
    let year = YEAR
        .find_iter(&clean[..end])
        .filter(|m| m.start() > 0)
        .last();
    let label = clean[..year.map_or(end, |m| m.start())].trim_end_matches([' ', '(', '[', '-']);
    if label.is_empty() {
        return (clean, String::new());
    }
    (label.into(), year.map_or("", |m| m.as_str()).into())
}
// Some libraries use a descriptive folder with a generic video name inside.
pub fn movie_title(relative: &Path) -> (String, String) {
    let stem = relative
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (label, year) = title(stem);
    let generic = matches!(
        label.to_ascii_lowercase().as_str(),
        "movie" | "video" | "main" | "film" | "title" | "feature"
    ) || (stem.len() >= 12 && stem.chars().all(|c| c.is_ascii_hexdigit()));
    if let Some(dir) = relative
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|s| s.to_str())
    {
        let folder = title(dir);
        if generic || (!folder.1.is_empty() && year.is_empty()) {
            return folder;
        }
    }
    if generic {
        ("Unidentified movie".into(), year)
    } else {
        (label, year)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(
            title("The.Movie_(2022)_1080p"),
            ("The Movie".into(), "2022".into())
        );
        assert_eq!(title("1917 (2019)").0, "1917");
        assert_eq!(
            title("Blade.Runner.2049.(2017).UHD"),
            ("Blade Runner 2049".into(), "2017".into())
        );
        for suffix in [
            "DIRECTOR'S.CUT",
            "Extended Edition",
            "Blu-Ray",
            "Web DL",
            "H.264",
            "BDRip",
        ] {
            assert_eq!(title(&format!("Moon__Trip.{suffix}.1080p")).0, "Moon Trip");
        }
        assert_eq!(
            movie_title(Path::new("Moon Trip (2009)/video.mkv")),
            ("Moon Trip".into(), "2009".into())
        );
    }
}

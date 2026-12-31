//! Movie-specific filename and folder hints.
use super::tmdb::Kind;
use crate::{db::Db, filename, title_match};
use anyhow::Result;
use std::path::Path;

fn folder_hint(relative: &Path, title: &str, year: &str) -> Option<String> {
    let (folder, date) = filename::title(relative.parent()?.file_name()?.to_str()?);
    title_match::alternate(title, year, folder, &date)
}

fn lookup(
    title: &str,
    year: &str,
    relative: &Path,
    search: impl FnOnce(&str, &str, Option<&str>) -> Result<Option<i64>>,
) -> Result<Option<i64>> {
    // Re-clean old release labels without overriding a user-edited title.
    let (scanned, date) = filename::movie_title(relative);
    let (title, year, folder) = if title == scanned || filename::title(title).0 == scanned {
        let year = if year.is_empty() { date.as_str() } else { year };
        (
            scanned.as_str(),
            year,
            folder_hint(relative, &scanned, year),
        )
    } else {
        (title, year, None)
    };
    if title == "Unidentified movie" {
        return Ok(None);
    }
    search(title, year, folder.as_deref())
}

pub(super) fn identify(db: &Db, title: &str, year: &str, relative: &str) -> Result<Option<i64>> {
    lookup(title, year, Path::new(relative), |name, year, hint| {
        Kind::Movie.lookup(db, name, year, hint)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn hit(id: i64, title: &str, year: &str) -> Value {
        title_match::candidate(&json!(id), &json!(title), &json!(year))
    }

    #[test]
    fn folder_can_supply_a_missing_word_without_changing_part_or_year() -> Result<()> {
        let path =
            Path::new("Orbit The Night Returns Part 2 (2025)/Orbit.The.Night.Part.2.2025.mkv");
        let hits = vec![
            hit(1, "Orbit: The Night Returns", "2025"),
            hit(2, "Orbit: The Night Returns, Part 2", "2025"),
        ];
        let name = "Orbit The Night Part 2";
        assert_eq!(
            title_match::lookup(name, "2025", None, |_, _| Ok(hits.clone()))?,
            None
        );
        assert_eq!(
            lookup(name, "2025", path, |name, year, hint| title_match::lookup(
                name,
                year,
                hint,
                |_, _| Ok(hits.clone())
            ))?,
            Some(2)
        );
        assert_eq!(
            lookup("New user title", "2025", path, |name, year, hint| {
                title_match::lookup(name, year, hint, |_, _| Ok(hits.clone()))
            })?,
            None
        );
        assert_eq!(folder_hint(path, name, "2001"), None);
        assert_eq!(folder_hint(path, "Orbit The Night Part 1", "2025"), None);
        Ok(())
    }

    #[test]
    fn retry_uses_only_a_clean_similar_folder_and_merges_duplicate_ids() -> Result<()> {
        let path = Path::new("Movies/Signal Ridge (2024) [BluRay]/Signal.Ridgge.2024.mkv");
        let mut calls = vec![];
        let id = lookup("Signal Ridgge", "2024", path, |title, year, hint| {
            title_match::lookup(title, year, hint, |name, _| {
                calls.push(name.to_owned());
                Ok(if name == "Signal Ridge" {
                    vec![
                        hit(1, "Signal Ridge", "2024"),
                        hit(2, "Signal Town", "2024"),
                    ]
                } else {
                    vec![hit(2, "Signal Town", "2024")]
                })
            })
        })?;
        assert_eq!(calls, ["Signal Ridgge", "Signal Ridge"]);
        assert_eq!(id, Some(1));
        Ok(())
    }
}

//! Common title matching for TMDB movies and series. Searches supply
//! candidates. Local filenames, folders and episode tags stay with each scanner.
use crate::normalized;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use strsim::normalized_damerau_levenshtein;

pub fn year(date: &Value) -> &str {
    date.as_str().and_then(|s| s.get(..4)).unwrap_or_default()
}

// The same result shape feeds automatic matching and the manual picker.
pub fn candidate(id: &Value, title: &Value, date: &Value) -> Value {
    json!({"id": id, "title": title, "year": year(date)})
}

/// Within a known movie or series, only a unique normalized title is evidence.
/// Keep these matches separate from fuzzy provider searches.
pub fn unique_title<'a, T>(title: &str, entries: impl Iterator<Item = (&'a str, T)>) -> Option<T> {
    let key = normalized(title);
    let mut matches = entries.filter(|(name, _)| normalized(name) == key);
    let (_, first) = matches.next()?;
    matches.next().is_none().then_some(first)
}

// Preserve sequel numbers even when the rest of two long titles is identical.
fn key(title: &str) -> String {
    let lower = title.to_lowercase();
    let mut numbered = false;
    let mut key = String::new();
    let mut words = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .peekable();
    while let Some(word) = words.next() {
        // A trailing digit may be spelled out in a title. Keep the digit
        // in the key so different sequels can never match by similarity.
        let number = numbered || (!key.is_empty() && words.peek().is_none());
        let part = match word {
            "pt" | "part" => "part",
            "vol" | "volume" => "volume",
            "i" if numbered => "1",
            "v" if numbered => "5",
            "x" if numbered => "10",
            "one" if number => "1",
            "two" if number => "2",
            "three" if number => "3",
            "four" if number => "4",
            "five" if number => "5",
            "six" if number => "6",
            "seven" if number => "7",
            "eight" if number => "8",
            "nine" if number => "9",
            "ten" if number => "10",
            "ii" => "2",
            "iii" => "3",
            "iv" => "4",
            "vi" => "6",
            "vii" => "7",
            "viii" => "8",
            "ix" => "9",
            _ => word,
        };
        numbered = matches!(part, "part" | "volume" | "chapter" | "episode");
        key.push_str(part);
    }
    key
}

fn similarity(a: &str, b: &str) -> f64 {
    if a == b && !a.is_empty() {
        return 1.0;
    }
    fn numbers(s: &str) -> impl Iterator<Item = &str> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|n| !n.is_empty())
    }
    if a.chars().count().min(b.chars().count()) < 6 || numbers(a).ne(numbers(b)) {
        return 0.;
    }
    normalized_damerau_levenshtein(a, b)
}

// Apply the same tolerance to alternate release names and to deciding
// whether a box set contains a differently named series.
fn local_match(title: &str, other: &str, allow_exact: bool) -> bool {
    let score = similarity(&key(title), &key(other));
    score >= 0.70 && (allow_exact || score < 1.0)
}

pub fn resembles(title: &str, other: &str) -> bool {
    local_match(title, other, true)
}

// Only use another local title if it agrees on numbers and year, and
// resembles the primary name without being the same search all over again.
pub fn alternate(title: &str, year: &str, other: String, date: &str) -> Option<String> {
    if !date.is_empty() && !year.is_empty() && date != year {
        return None;
    }
    local_match(title, &other, false).then_some(other)
}

// A typo can cause a provider to return no candidates at all. Only shorten the
// search request. Always compare the response against the full title.
fn prefix(title: &str) -> Option<&str> {
    let n = title.chars().count();
    if n < 7 {
        return None;
    }
    let end = title.char_indices().nth(n.div_ceil(2))?.0;
    let prefix = title[..end].trim_end();
    let words = title[..end].rsplit_once(' ').map(|(s, _)| s.trim_end());
    let query = words.filter(|s| s.chars().count() >= 5).unwrap_or(prefix);
    (normalized(query).chars().count() >= 4).then_some(query)
}

fn score(row: &Value, names: &[String]) -> f64 {
    let mut best: f64 = 0.0;
    for title in [row["title"].as_str(), row["original_title"].as_str()]
        .into_iter()
        .flatten()
    {
        let candidate = key(title);
        for name in names {
            best = best.max(similarity(name, &candidate));
        }
    }
    best
}

fn choose(hits: &[Value], names: &[String], year: &str) -> Option<i64> {
    let mut best = None;
    let mut first = 0.0;
    let mut second: f64 = 0.0;
    for row in hits {
        let Some(id) = row["id"].as_i64() else {
            continue;
        };
        if !year.is_empty() && row["year"] != year {
            continue;
        }
        let score = score(row, names);
        if score > first {
            second = first;
            first = score;
            best = Some(id);
        } else {
            second = second.max(score);
        }
    }
    // A unique exact match wins. Fuzzy matches need a clear lead, and
    // stronger evidence when we cannot use a year to exclude remakes.
    let threshold = if year.is_empty() { 0.90 } else { 0.86 };
    if (first == 1.0 && second < first) || (first >= threshold && first - second >= 0.06) {
        best
    } else {
        None
    }
}

/// Search at most twice and compare both sets of results with the full titles.
pub fn lookup(
    title: &str,
    year: &str,
    alternate: Option<&str>,
    mut search: impl FnMut(&str, &str) -> Result<Vec<Value>>,
) -> Result<Option<i64>> {
    let mut names = vec![key(title)];
    if names[0].is_empty() {
        return Ok(None);
    }
    if let Some(name) = alternate {
        names.push(key(name));
    }
    let mut hits = search(title, year)?;
    if let Some(id) = choose(&hits, &names, year) {
        return Ok(Some(id));
    }
    if let Some(query) = alternate.or_else(|| prefix(title)) {
        for row in search(query, year)? {
            if !hits.iter().any(|hit| hit["id"] == row["id"]) {
                hits.push(row);
            }
        }
    }
    Ok(choose(&hits, &names, year))
}

/// Manual identification keeps the provider's order for the original search.
/// Rank broader results against what the user actually typed.
pub fn suggestions(
    title: &str,
    kind: &str,
    mut search: impl FnMut(&str) -> Result<Vec<Value>>,
) -> Result<Vec<Value>> {
    let title = title.trim();
    ensure!(!normalized(title).is_empty(), "Enter a {kind} title");
    let mut hits = search(title)?;
    if hits.is_empty() {
        if let Some(query) = prefix(title) {
            hits = search(query)?;
            let names = [key(title)];
            hits.sort_by_cached_key(|r| std::cmp::Reverse((score(r, &names) * 1000.) as u16));
        }
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hit(id: i64, title: &str, year: &str) -> Value {
        candidate(&json!(id), &json!(title), &json!(year))
    }

    #[test]
    fn unique_titles_ignore_punctuation_but_never_guess() {
        let entries = [("Red Moon", 1), ("Red: Moon", 2), ("First Light", 3)];
        assert_eq!(unique_title("red.moon", entries.into_iter()), None);
        assert_eq!(unique_title("First Ligth", entries.into_iter()), None);
        assert_eq!(unique_title("First-Light", entries.into_iter()), Some(3));
    }

    #[test]
    fn manual_search_validates_before_contacting_either_provider() -> Result<()> {
        for kind in ["series", "movie"] {
            let err = suggestions(" . - ", kind, |_| unreachable!()).unwrap_err();
            assert_eq!(err.to_string(), format!("Enter a {kind} title"));
            let hits = suggestions("  Orbit   ", kind, |q| {
                assert_eq!(q, "Orbit");
                Ok(vec![hit(1, q, "2001-08-12"), hit(2, q, "")])
            })?;
            assert_eq!(hits[0], json!({"id":1,"title":"Orbit","year":"2001"}));
            assert_eq!(hits[1]["year"], "");
        }
        Ok(())
    }

    #[test]
    fn exact_punctuation_and_original_titles_beat_fuzzy_matches() {
        let mut hits = vec![
            hit(1, "Orbit: Part 2 – Home", "2025"),
            hit(2, "Orbit Part 2: Home", "1998"),
            hit(3, "Orbit Part II Hope", "2025"),
        ];
        let names = [key("Orbit - Part Two Home")];
        assert_eq!(choose(&hits, &names, "2025"), Some(1));
        assert_eq!(choose(&hits, &names, ""), None);
        assert_eq!(choose(&hits, &names, "2009"), None);
        hits[0]["original_title"] = json!("Le retour à la maison");
        assert_eq!(
            choose(&hits, &[key("Le Retour à la Maison")], "2025"),
            Some(1)
        );
    }

    #[test]
    fn rejects_sequel_conflicts_short_guesses_and_close_calls() {
        assert_eq!(key("Orbit: Station Nine"), key("Orbit Station 9"));
        assert_ne!(key("Orbit: Station Eight"), key("Orbit Station 9"));
        let hits = [hit(1, "The Long Journey Part One", "2025")];
        for title in [
            "The Long Journey Part Two",
            "The Long Journey",
            "The Long Journey Part III",
        ] {
            assert_eq!(choose(&hits, &[key(title)], "2025"), None);
        }
        assert_eq!(
            choose(&[hit(2, "Moon", "2025")], &[key("Mood")], "2025"),
            None
        );
        let hits = [
            hit(1, "Over the Silent Mountain", "2025"),
            hit(2, "Over the Silent Mountains", "2025"),
        ];
        assert_eq!(
            choose(&hits, &[key("Over the Silnet Mountain")], "2025"),
            None
        );
    }

    #[test]
    fn retries_an_empty_search_but_scores_the_full_title() -> Result<()> {
        let mut calls = vec![];
        let id = lookup("Oppenhiemer", "2023", None, |query, year| {
            calls.push(query.to_owned());
            assert_eq!(year, "2023");
            Ok(if query == "Oppenh" {
                vec![
                    hit(1, "Oppenheim House", "2023"),
                    hit(2, "Oppenheimer", "2023"),
                ]
            } else {
                vec![]
            })
        })?;
        assert_eq!(id, Some(2));
        assert_eq!(calls, ["Oppenhiemer", "Oppenh"]);
        assert_eq!(
            choose(&[hit(1, "Oppenheimer", "2023")], &[key("Oppenhiemer")], ""),
            Some(1)
        );
        Ok(())
    }

    #[test]
    fn manual_retry_ranks_by_full_title_and_preserves_original_results() -> Result<()> {
        let hits = vec![
            hit(1, "Signal Station", "2004"),
            hit(2, "Signal Ridge", "2020"),
        ];
        let results = suggestions("Signal Riged", "movie", |query| {
            Ok(if query == "Signal" {
                hits.clone()
            } else {
                vec![]
            })
        })?;
        assert_eq!(results[0]["id"], 2);
        assert_eq!(suggestions("Signal", "series", |_| Ok(hits.clone()))?, hits);
        Ok(())
    }
}

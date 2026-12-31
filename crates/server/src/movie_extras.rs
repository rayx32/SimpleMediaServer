//! Group local bonus videos by library and movie directory. File IDs, watch
//! history and any earlier movie matches stay intact if a link changes.
use crate::{db::Db, filename::EXTRA_FOLDERS, normalized, title_match};
use anyhow::{Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::{collections::HashMap, path::Path, sync::LazyLock};

fn category(label: &str) -> Option<&'static str> {
    static CATEGORIES: LazyLock<HashMap<String, &str>> = LazyLock::new(|| {
        EXTRA_FOLDERS
            .iter()
            .copied()
            .chain([
                ("bonus material", "Extra"),
                ("special features", "Extra"),
                ("deleted", "Deleted scene"),
                ("deleted scene", "Deleted scene"),
                ("making of", "Behind the scenes"),
                ("trailer", "Trailer"),
                ("trailers", "Trailer"),
                ("interview", "Interview"),
                ("interviews", "Interview"),
                ("bloopers", "Bloopers"),
                ("gag reel", "Bloopers"),
                ("outtakes", "Outtake"),
                ("sample", "Sample"),
                ("samples", "Sample"),
            ])
            .map(|(name, label)| (normalized(name), label))
            .collect()
    });
    CATEGORIES.get(&normalized(label)).copied()
}

struct Hint<'a> {
    folder: &'a Path,
    name: &'a str,
    category: &'static str,
}

fn identify(path: &Path) -> Option<Hint<'_>> {
    let dir = path.parent()?;
    let stem = path.file_stem()?.to_str()?;
    // The outermost bonus folder identifies the owner even with nested discs.
    let mut folder = None;
    for ancestor in dir.ancestors() {
        if let Some(kind) = ancestor.file_name().and_then(|v| category(v.to_str()?)) {
            folder = Some((ancestor.parent()?, kind));
        }
    }
    // Also accept explicit sibling tags such as "Orbit-trailer" and
    // "Casting-featurette", without matching words in ordinary movie titles.
    let suffix = stem
        .rmatch_indices(['-', '.', '_'])
        .take(3)
        .find_map(|(i, separator)| {
            let kind = category(&stem[i + 1..])?;
            // Periods in a title like "The.Interview" aren't explicit tags.
            if separator != "-" && !matches!(kind, "Sample" | "Trailer" | "Featurette") {
                return None;
            }
            Some((stem[..i].trim(), kind))
        });
    let (name, kind) = match (folder, suffix) {
        (_, Some(tag)) => tag,
        (Some((_, kind)), None) => (stem, kind),
        (None, None) if !dir.as_os_str().is_empty() => ("", category(stem)?),
        _ => return None,
    };
    Some(Hint {
        folder: folder.map_or(dir, |(p, _)| p),
        name,
        category: kind,
    })
}

// Reserve new candidates in the same transaction as the media insert. This
// prevents transient movie cards and TMDB searches while ffprobe is running.
pub fn pending(db: &Db, id: i64, path: &Path) -> Result<()> {
    if identify(path).is_some() {
        db.execute(
            "INSERT OR IGNORE INTO movie_extras(media,title,category) VALUES(?,'','')",
            [id],
        )?;
    }
    Ok(())
}

struct File {
    id: i64,
    root: i64,
    relative: String,
    online: bool,
    video: bool,
    linked: bool,
}
impl File {
    fn stem(&self) -> &str {
        Path::new(&self.relative)
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
    }
}

fn owner<'a>(movies: &[&'a File], name: &str) -> Option<&'a File> {
    if let [only] = movies {
        return Some(*only);
    }
    // Multiple films can share a directory. Match an explicit filename,
    // or the sole remaining online file after a replacement.
    let key = normalized(name);
    let mut exact = movies
        .iter()
        .copied()
        .filter(|m| normalized(m.stem()) == key);
    if let Some(first) = exact.next() {
        return exact.next().is_none().then_some(first);
    }
    let mut online = movies.iter().copied().filter(|m| m.online);
    let first = online.next()?;
    online.next().is_none().then_some(first)
}

pub fn index(db: &Db) -> Result<()> {
    let mut q = db.prepare(
        "SELECT m.id,m.root,m.relative,m.online,m.codec<>'',x.media IS NOT NULL
         FROM media m JOIN roots r ON r.id=m.root LEFT JOIN movie_extras x ON x.media=m.id
         WHERE r.kind='Movies'",
    )?;
    let files = q
        .query_map([], |r| {
            Ok(File {
                id: r.get(0)?,
                root: r.get(1)?,
                relative: r.get(2)?,
                online: r.get(3)?,
                video: r.get(4)?,
                linked: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut movies = HashMap::<_, Vec<_>>::new();
    let mut extras = vec![];
    for file in &files {
        let path = Path::new(&file.relative);
        if let Some(hint) = identify(path) {
            extras.push((file, hint));
        } else {
            movies
                .entry((file.root, path.parent().unwrap()))
                .or_default()
                .push(file);
        }
    }
    let tx = db.unchecked_transaction()?;
    for (file, hint) in extras {
        let parent = movies
            .get(&(file.root, hint.folder))
            .and_then(|ms| owner(ms, hint.name));
        let invalid_sample = hint.category == "Sample" && !file.video;
        if parent.is_none() && !invalid_sample {
            // Never hide a playable file or guess between unrelated movies.
            if file.linked {
                tx.execute("DELETE FROM movie_extras WHERE media=?", [file.id])?;
            }
            continue;
        }
        let movie = parent.filter(|_| !invalid_sample);
        let title = if hint.name.is_empty()
            || movie.is_some_and(|m| normalized(m.stem()) == normalized(hint.name))
        {
            hint.category.to_string()
        } else {
            let label = hint.name.replace('_', " ");
            if label.contains(' ') {
                label
            } else {
                label.replace('.', " ")
            }
        };
        tx.execute(
            "INSERT INTO movie_extras(media,movie,title,category) VALUES(?,?,?,?)
             ON CONFLICT(media) DO UPDATE SET movie=excluded.movie,title=excluded.title,category=excluded.category,
             checked_tmdb=0,tmdb_category=NULL,next_lookup=0
             WHERE movie IS NOT excluded.movie OR title<>excluded.title OR category<>excluded.category",
            params![file.id, movie.map(|m| m.id), title, hint.category])?;
    }
    tx.commit()?;
    Ok(())
}

// One provider request per film with new extras. A correction to the
// parent film's TMDB match also invalidates its clips' cached categories.
pub fn next_lookup(db: &Db) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT m.tmdb FROM movie_extras x JOIN media m ON m.id=x.movie
         WHERE m.online=1 AND m.tmdb>0 AND m.tmdb<>x.checked_tmdb AND x.next_lookup<unixepoch()
         LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn apply_videos(db: &Db, tmdb: i64, videos: &Value) -> Result<()> {
    let entries = videos["results"]
        .as_array()
        .context("Invalid TMDB video list")?;
    let tx = db.unchecked_transaction()?;
    let mut q = tx.prepare(
        "SELECT x.media,x.title FROM movie_extras x JOIN media m ON m.id=x.movie WHERE m.tmdb=?",
    )?;
    let extras = q
        .query_map([tmdb], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    for (id, title) in extras {
        let named = entries
            .iter()
            .filter_map(|v| Some((v["name"].as_str()?, v)));
        let kind = title_match::unique_title(&title, named)
            .and_then(|v| v["type"].as_str())
            .filter(|s| !s.is_empty());
        tx.execute(
            "UPDATE movie_extras SET checked_tmdb=?,tmdb_category=?,next_lookup=0 WHERE media=?",
            params![tmdb, kind, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::items;
    use serde_json::json;

    #[test]
    fn movie_bonus_folders_allow_punctuation_and_nested_discs() {
        for (folder, kind) in [
            ("Bonus.Features", "Extra"),
            ("Behind_the_Scenes", "Behind the scenes"),
            ("Trailers", "Trailer"),
        ] {
            let path = format!("Orbit/{folder}/Disc 1/Cast.mkv");
            let hint = identify(Path::new(&path)).unwrap();
            assert_eq!(hint.folder, Path::new("Orbit"));
            assert_eq!((hint.category, hint.name), (kind, "Cast"));
        }
        assert!(identify(Path::new("Orbit/The.Interview.mkv")).is_none());
    }

    fn database() -> Db {
        let db = Db::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
            INSERT INTO roots(id,path,kind,name) VALUES
            (1,'a','Movies','Movies'),(2,'b','Movies','Archive'),(3,'c','TV','TV');",
        )
        .unwrap();
        db
    }

    fn add(db: &Db, root: i64, relative: &str) -> i64 {
        db.execute("INSERT INTO media(root,relative,title,year,stamp,codec) VALUES(?,?,'Old title','2025','same','h264')",
                   params![root, relative]).unwrap();
        db.last_insert_rowid()
    }

    #[test]
    fn links_existing_files_with_stable_ids_even_when_offline() -> Result<()> {
        let db = database();
        let clip = add(
            &db,
            1,
            "Set/Orbit (2025)/FEATURETTES/Disc 1/To Go... or Stay.mkv",
        );
        let film = add(&db, 1, "Set/Orbit (2025)/movie.mkv");
        let other = add(&db, 2, "Set/Orbit (2025)/movie.mkv");
        let trailer = add(&db, 2, "Set/Orbit (2025)/movie-trailer.mp4");
        add(&db, 3, "Set/Orbit (2025)/Featurettes/TV clip.mkv");
        db.execute("UPDATE media SET online=0", [])?;
        db.execute(
            "UPDATE media SET pos=12,tmdb=999,overview='Wrong',poster='wrong.jpg' WHERE id=?",
            [clip],
        )?;
        index(&db)?;
        index(&db)?;
        let list = items(&db, false)?;
        assert_eq!(list.len(), 4);
        let video = list.iter().find(|m| m.id == clip).unwrap();
        let extra = video.movie_extra.as_ref().unwrap();
        assert_eq!(extra.movie, film);
        assert_eq!(extra.category, "Featurette");
        assert_eq!(video.title, "To Go... or Stay");
        assert!(
            !video.online && video.file.is_none() && video.overview.is_empty() && !video.poster
        );
        assert_eq!((video.pos, video.tmdb), (12.0, 0));
        let video = list.iter().find(|m| m.id == trailer).unwrap();
        assert_eq!(video.movie_extra.as_ref().unwrap().movie, other);
        assert_eq!(video.title, "Trailer");
        db.execute("DELETE FROM roots WHERE id=1", [])?;
        assert_eq!(
            db.query_row("SELECT count(*) FROM movie_extras", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        Ok(())
    }

    #[test]
    fn explicit_tags_disambiguate_shared_folders_but_other_movies_stay_visible() -> Result<()> {
        let db = database();
        let orbit = add(&db, 1, "Orbit.mkv");
        add(&db, 1, "The.Interview.mp4");
        add(&db, 1, "Extras (2021)/Extras (2021).mkv");
        let trailer = add(&db, 1, "Orbit-trailer.mkv");
        let orphan = add(&db, 1, "Deleted Scenes/Intro.mkv");
        pending(&db, trailer, Path::new("Orbit-trailer.mkv"))?;
        assert!(!items(&db, true)?.iter().any(|m| m.id == trailer));
        index(&db)?;
        let list = items(&db, true)?;
        assert_eq!(list.iter().filter(|m| m.movie_extra.is_some()).count(), 1);
        assert_eq!(
            list.iter()
                .find(|m| m.id == trailer)
                .unwrap()
                .movie_extra
                .as_ref()
                .unwrap()
                .movie,
            orbit
        );
        assert!(list
            .iter()
            .any(|m| m.id == orphan && m.movie_extra.is_none()));
        Ok(())
    }

    #[test]
    fn tmdb_categories_are_optional_and_follow_the_current_film_match() -> Result<()> {
        let db = database();
        let film = add(&db, 1, "Orbit/Orbit.mkv");
        add(&db, 1, "Orbit/Extras/First.Light.mkv");
        add(&db, 1, "Orbit/Behind_the_Scenes/Unlisted.mkv");
        add(&db, 1, "Orbit/Interview/Cast.mkv");
        index(&db)?;
        assert_eq!(next_lookup(&db)?, None);
        db.execute("UPDATE media SET tmdb=42 WHERE id=?", [film])?;
        assert_eq!(next_lookup(&db)?, Some(42));
        apply_videos(
            &db,
            42,
            &json!({"results":[
                {"name":"First: Light","type":"Featurette"},
                {"name":"Cast","type":"Trailer"},{"name":"Cast","type":"Clip"},
                {"name":"Only online","type":"Trailer"}
            ]}),
        )?;
        index(&db)?;
        assert_eq!(next_lookup(&db)?, None);
        let categories = || -> Result<HashMap<String, String>> {
            Ok(items(&db, true)?
                .into_iter()
                .filter_map(|m| Some((m.title, m.movie_extra?.category)))
                .collect())
        };
        let clips = categories()?;
        assert_eq!(clips.len(), 3);
        assert_eq!(clips["First Light"], "Featurette");
        assert_eq!(clips["Cast"], "Interview");
        assert_eq!(clips["Unlisted"], "Behind the scenes");
        db.execute("UPDATE media SET tmdb=43 WHERE id=?", [film])?;
        assert_eq!(categories()?["First Light"], "Extra");
        assert_eq!(next_lookup(&db)?, Some(43));
        Ok(())
    }
}

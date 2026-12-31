//! Scan progress is transient. Title counts come from the same snapshot as
//! Home so extras, offline files and pending online matches aren't new titles.
use crate::labels::count;
use simple_media_shared::{MediaItem, ScanStatus, Show};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

pub enum ScanMenu {
    Libraries,
    Folder(i64),
}

#[derive(Default)]
pub struct Folder {
    videos: usize,
    movies: usize,
    shows: Vec<String>,
    guides: usize,
}

impl Folder {
    pub fn label(&self, kind: &str) -> String {
        if kind == "TV" {
            format!(
                "TV   ·   {}   ·   {}",
                count(self.shows.len(), "show"),
                count(self.guides, "guide")
            )
        } else {
            format!("Movies   ·   {}", count(self.movies, "title"))
        }
    }

    pub fn details(&self) -> String {
        if self.shows.is_empty() {
            return format!(
                "{} available   ·   {}",
                count(self.videos, "video"),
                count(self.movies, "movie")
            );
        }
        let limit = self.shows.len().min(8);
        let mut names = self.shows[..limit].join("   ·   ");
        if self.shows.len() > limit {
            names.push_str(&format!("   ·   {} more", self.shows.len() - limit));
        }
        format!(
            "{} available   ·   {}   ·   {} with episode guides\n{}",
            count(self.videos, "video"),
            count(self.shows.len(), "show"),
            self.guides,
            names
        )
    }
}

#[derive(Default)]
pub struct Scan {
    pub state: ScanStatus,
    pub folders: HashMap<i64, Folder>,
    movies: usize,
    shows: usize,
    until: Option<Instant>,
}

impl Scan {
    pub fn catalog(&mut self, items: &[MediaItem], shows: &HashMap<String, Show>) {
        self.folders.clear();
        self.movies = 0;
        let mut series = HashSet::new();
        let mut by_folder = HashSet::new();
        for item in items.iter().filter(|m| m.online) {
            let folder = self.folders.entry(item.root).or_default();
            folder.videos += 1;
            if let Some(e) = &item.episode {
                series.insert(&e.series);
                if by_folder.insert((item.root, &e.series)) {
                    let show = shows.get(&e.series);
                    folder
                        .shows
                        .push(show.map_or(&item.title, |s| &s.title).clone());
                    if show.is_some_and(|s| !s.source.is_empty()) {
                        folder.guides += 1;
                    }
                }
            } else if item.kind == "Movies" && item.movie_extra.is_none() {
                self.movies += 1;
                folder.movies += 1;
            }
        }
        self.shows = series.len();
        for folder in self.folders.values_mut() {
            folder.shows.sort_unstable();
        }
    }

    pub fn requested(&mut self) {
        self.state.queued = true;
        self.until = None;
    }

    pub fn update(&mut self, next: ScanStatus) {
        if next.active() {
            self.until = None;
        } else if self.state.active() {
            self.until = Some(Instant::now() + Duration::from_secs(9));
        }
        self.state = next;
    }

    pub fn expire(&mut self) -> bool {
        if self.until.is_some_and(|end| end <= Instant::now()) {
            self.until = None;
            return true;
        }
        false
    }

    fn titles(&self) -> String {
        format!(
            "{}   ·   {}",
            count(self.shows, "show"),
            count(self.movies, "movie")
        )
    }

    pub fn summary(&self, fallback: &str) -> String {
        let s = &self.state;
        if s.active() {
            return format!(
                "{} available   ·   New titles appear on Home as the scan runs.",
                self.titles()
            );
        }
        if s.finished {
            let result = if !s.status.is_empty() {
                s.status.clone()
            } else if s.folders == 0 {
                return "No folders to scan. Choose Add folder to start a library.".into();
            } else if s.checked == 0 {
                return "No supported videos found. Check your folders and drives.".into();
            } else {
                self.titles()
            };
            return format!(
                "Last scan   ·   {} checked   ·   {} new   ·   {result}",
                count(s.checked, "file"),
                s.added
            );
        }
        if fallback.is_empty() {
            "Choose a folder to manage it.".into()
        } else {
            fallback.into()
        }
    }

    pub fn banner(&self) -> Option<(String, String)> {
        let s = &self.state;
        if s.scanning {
            let action = if s.paused {
                "Paused for playback"
            } else {
                "Scanning"
            };
            let heading = format!(
                "{action}   ·   {} checked   ·   {} new   ·   {}",
                count(s.checked, "file"),
                s.added,
                self.titles()
            );
            let detail = match (s.folder.is_empty(), s.current.is_empty()) {
                (false, false) => format!("{}   /   {}", s.folder, s.current),
                (false, true) => format!("Checking {}", s.folder),
                (true, false) => s.current.clone(),
                _ => s.status.clone(),
            };
            return Some((heading, detail));
        }
        if s.queued {
            return Some((
                "Scan queued".into(),
                "Checking all library folders shortly".into(),
            ));
        }
        self.until?;
        let detail = if !s.status.is_empty() {
            s.status.clone()
        } else if s.finished && s.checked == 0 {
            self.summary("")
        } else {
            format!("{} checked   ·   {} new", count(s.checked, "file"), s.added)
        };
        let action = if s.status.is_empty() {
            "Scan complete"
        } else {
            "Scan warning"
        };
        Some((format!("{action}   ·   {}", self.titles()), detail))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_media_shared::{Episode, MovieExtra};

    #[test]
    fn counts_online_titles_separately_from_files_and_guides() {
        let episode = |series: &str, root, season| MediaItem {
            online: true,
            root,
            kind: "TV".into(),
            episode: Some(Episode {
                series: series.into(),
                season,
                number: 1,
                through: 0,
                verified: false,
            }),
            ..Default::default()
        };
        let items = [
            episode("one", 1, 1),
            episode("one", 1, -1),
            episode("one", 2, 2),
            episode("two", 1, 1),
            MediaItem {
                online: false,
                ..episode("other", 1, 1)
            },
            MediaItem {
                online: true,
                root: 3,
                kind: "Movies".into(),
                ..Default::default()
            },
            MediaItem {
                online: true,
                root: 3,
                kind: "Extras".into(),
                movie_extra: Some(MovieExtra {
                    movie: 1,
                    category: "Trailer".into(),
                }),
                ..Default::default()
            },
        ];
        let shows = HashMap::from([
            (
                "one".into(),
                Show {
                    title: "Orbit".into(),
                    source: "https://www.themoviedb.org/tv/42".into(),
                    ..Default::default()
                },
            ),
            (
                "two".into(),
                Show {
                    title: "First Light".into(),
                    ..Default::default()
                },
            ),
        ]);
        let mut scan = Scan::default();
        scan.catalog(&items, &shows);
        assert_eq!(scan.titles(), "2 shows   ·   1 movie");
        let tv = &scan.folders[&1];
        assert_eq!(tv.shows, ["First Light", "Orbit"]);
        assert_eq!((tv.guides, tv.videos), (1, 3));
        assert_eq!(scan.folders[&3].videos, 2);
        scan.catalog(&[], &shows);
        assert_eq!(scan.titles(), "0 shows   ·   0 movies");
        assert!(scan.folders.is_empty());
    }

    #[test]
    fn progress_and_results_outlive_the_request() {
        let mut scan = Scan::default();
        assert!(scan.banner().is_none());
        scan.requested();
        assert!(scan.banner().unwrap().0.contains("queued"));
        scan.update(ScanStatus {
            scanning: true,
            folder: "Shows".into(),
            current: "Orbit.mkv".into(),
            checked: 15,
            added: 2,
            ..Default::default()
        });
        let (heading, detail) = scan.banner().unwrap();
        assert!(heading.contains("15 files checked") && heading.contains("2 new"));
        assert_eq!(detail, "Shows   /   Orbit.mkv");
        scan.update(ScanStatus {
            finished: true,
            folders: 1,
            checked: 15,
            added: 2,
            ..Default::default()
        });
        assert!(scan.banner().unwrap().0.contains("complete"));
        scan.until = Some(Instant::now());
        assert!(scan.expire());
        assert!(scan.banner().is_none());
        assert!(scan.summary("").contains("15 files checked"));
        scan.requested();
        scan.update(ScanStatus {
            finished: true,
            ..Default::default()
        });
        assert!(scan.banner().unwrap().1.contains("No folders"));
        scan.state.folders = 1;
        assert!(scan.summary("").contains("No supported videos"));
        scan.state.status = "TV offline".into();
        assert!(scan.summary("").contains("TV offline"));
    }
}

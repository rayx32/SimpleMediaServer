//! Home shelves contain titles. Guides list a show's seasons or a movie's extras.
//! All indices refer to the current library snapshot, with progress per video.
use simple_media_shared::{Episode, MediaItem, Show};
use std::collections::{HashMap, HashSet};

pub const PAGE: usize = 7;
pub const GRID_COLUMNS: usize = 4;
pub const GRID_PAGE: usize = GRID_COLUMNS * 3;
const HOME_LIMIT: usize = 20;

pub fn episode_count(episode: &Episode) -> usize {
    1 + (episode.through - episode.number).max(0) as usize
}

pub fn show<'a>(item: &MediaItem, shows: &'a HashMap<String, Show>) -> Option<&'a Show> {
    shows.get(&item.episode.as_ref()?.series)
}

pub fn title<'a>(item: &'a MediaItem, show: Option<&'a Show>) -> &'a str {
    show.map_or(&item.title, |s| &s.title)
}

fn order(n: i64) -> (bool, i64) {
    (n <= 0, n.abs())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Recent,
    Movies,
    Tv,
    Search,
}
pub struct Shelf {
    pub section: Section,
    pub items: Vec<usize>,
    pub cursor: usize,
}
impl Shelf {
    pub fn columns(&self) -> usize {
        match self.section {
            Section::Movies | Section::Tv => 7,
            Section::Recent => 4,
            Section::Search => 2,
        }
    }
    pub fn preview(&self) -> &[usize] {
        if self.section == Section::Search {
            &self.items
        } else {
            &self.items[..self.items.len().min(HOME_LIMIT)]
        }
    }
    pub fn has_more(&self) -> bool {
        self.preview().len() < self.items.len()
    }
    pub fn current(&self) -> Option<usize> {
        self.items.get(self.cursor).copied()
    }
    pub fn start(&self, columns: usize) -> usize {
        self.cursor / columns * columns
    }
    // Stay within the Home preview, even when Browse all has more titles.
    pub fn next_page(&self) -> &[usize] {
        let items = self.preview();
        let columns = self.columns();
        let start = (self.start(columns) + columns).min(items.len());
        &items[start..(start + columns).min(items.len())]
    }
}

pub struct Home {
    pub shelves: Vec<Shelf>,
    pub active: usize,
    // The grid can move past the preview without losing the Home selection.
    pub grid_cursor: Option<usize>,
    pub seasons: HashMap<String, usize>,
    pub episode_counts: HashMap<String, usize>,
    pub extra_counts: HashMap<i64, usize>,
    pub covers: HashMap<String, usize>,
}
impl Home {
    pub fn build(all: &[MediaItem], shows: &HashMap<String, Show>, search: &str) -> Self {
        let mut movies = vec![];
        let mut tv = HashMap::new();
        let mut seasons = HashMap::<&str, HashSet<i64>>::new();
        let mut recent = vec![];
        let mut episode_counts = HashMap::<&str, usize>::new();
        let mut extra_counts = HashMap::new();
        let sort_title = |m: &MediaItem| title(m, show(m, shows)).to_lowercase();
        for (i, item) in all.iter().enumerate() {
            if let Some(extra) = &item.movie_extra {
                *extra_counts.entry(extra.movie).or_default() += 1;
                continue;
            }
            if let Some(e) = &item.episode {
                if e.season > 0 {
                    seasons.entry(&e.series).or_default().insert(e.season);
                    *episode_counts.entry(&e.series).or_default() += episode_count(e);
                }
                let cover = tv.entry(&e.series).or_insert(i);
                let prev = &all[*cover];
                let old = prev.episode.as_ref().unwrap();
                if (!item.online, order(e.season), e.number, item.id)
                    < (!prev.online, order(old.season), old.number, prev.id)
                {
                    *cover = i;
                }
            } else if item.kind == "Movies" {
                movies.push(i);
            } else {
                continue;
            }
            // Only playback writes changed. A scan or manual watched flag doesn't count.
            if item.changed > 0 {
                recent.push(i);
            }
        }
        let sort = |items: &mut Vec<usize>| {
            items.sort_by_cached_key(|&i| {
                (!all[i].online, sort_title(&all[i]), &all[i].year, all[i].id)
            })
        };
        let mut series = tv.values().copied().collect::<Vec<_>>();
        let shelf = |section, items| Shelf {
            section,
            items,
            cursor: 0,
        };
        let shelves = if search.is_empty() {
            recent.sort_by_key(|&i| std::cmp::Reverse((all[i].changed, all[i].id)));
            let mut seen = HashSet::new();
            recent.retain(|&i| {
                all[i]
                    .episode
                    .as_ref()
                    .is_none_or(|e| seen.insert(&e.series))
            });
            sort(&mut movies);
            sort(&mut series);
            vec![
                shelf(Section::Recent, recent),
                shelf(Section::Movies, movies),
                shelf(Section::Tv, series),
            ]
        } else {
            let query = search.to_lowercase();
            movies.extend(series);
            movies.retain(|&i| sort_title(&all[i]).contains(&query));
            sort(&mut movies);
            vec![shelf(Section::Search, movies)]
        };
        let active = shelves
            .iter()
            .position(|s| !s.items.is_empty())
            .unwrap_or(if search.is_empty() { 1 } else { 0 });
        Self {
            shelves,
            active,
            grid_cursor: None,
            extra_counts,
            episode_counts: episode_counts
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            seasons: seasons
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.len()))
                .collect(),
            covers: tv.into_iter().map(|(k, v)| (k.clone(), v)).collect(),
        }
    }
    pub fn columns(&self) -> usize {
        if self.grid_cursor.is_some() {
            return GRID_COLUMNS;
        }
        self.shelves[self.active].columns()
    }
    pub fn current(&self) -> Option<usize> {
        let shelf = &self.shelves[self.active];
        shelf
            .items
            .get(self.grid_cursor.unwrap_or(shelf.cursor))
            .copied()
    }
    pub fn browse_all(&mut self) {
        let shelf = &self.shelves[self.active];
        if shelf.has_more() {
            self.grid_cursor = Some(shelf.cursor);
        }
    }
    pub fn move_grid(&mut self, action: &str) {
        let Some(i) = self.grid_cursor else { return };
        let last = self.shelves[self.active].items.len() - 1;
        self.grid_cursor = Some(match action {
            "up" => i.saturating_sub(GRID_COLUMNS),
            "down" => (i + GRID_COLUMNS).min(last),
            "left" => i.saturating_sub(1),
            "right" => (i + 1).min(last),
            "prev" => i.saturating_sub(GRID_PAGE),
            "next" => (i + GRID_PAGE).min(last),
            _ => i,
        });
    }
    // Keep each shelf's position when a scan or playback changes the sort order.
    pub fn restore(&mut self, all: &[MediaItem], old: &Home, before: &[MediaItem]) {
        for (r, shelf) in self.shelves.iter_mut().enumerate() {
            let Some(i) = old.shelves[r].current() else {
                continue;
            };
            let same = |i: usize, j: usize| match (&before[i].episode, &all[j].episode) {
                (Some(a), Some(b)) => a.series == b.series,
                _ => before[i].id == all[j].id,
            };
            if let Some(pos) = shelf.preview().iter().position(|&j| same(i, j)) {
                shelf.cursor = pos;
            }
            if r == old.active && !shelf.items.is_empty() {
                self.active = r;
                if let Some(cursor) = old.grid_cursor {
                    let item = old.shelves[r].items[cursor];
                    self.grid_cursor = Some(
                        shelf
                            .items
                            .iter()
                            .position(|&j| same(item, j))
                            .unwrap_or(cursor.min(shelf.items.len() - 1)),
                    );
                }
            }
        }
    }
    pub fn vertical(&mut self, down: bool) -> bool {
        let next = if down {
            (self.active + 1..self.shelves.len()).find(|&r| !self.shelves[r].items.is_empty())
        } else {
            (0..self.active)
                .rev()
                .find(|&r| !self.shelves[r].items.is_empty())
        };
        if let Some(r) = next {
            self.active = r;
        }
        next.is_some()
    }
    pub fn horizontal(&mut self, action: &str) {
        let columns = self.columns();
        let shelf = &mut self.shelves[self.active];
        let n = shelf.preview().len();
        if n == 0 {
            return;
        }
        shelf.cursor = match action {
            "prev" => shelf.cursor.saturating_sub(columns),
            "next" => (shelf.cursor + columns).min(n - 1),
            "right" => (shelf.cursor + 1) % n,
            _ => (shelf.cursor + n - 1) % n,
        };
    }
}

pub struct Season {
    pub number: i64,
    pub items: Vec<usize>,
    pub cursor: usize,
}

// Both a list's cursor and the initial season follow the most recently played
// video. Equal timestamps use the same tie break as the Recently Played shelf.
fn last_played(all: &[MediaItem], items: impl Iterator<Item = usize>) -> usize {
    items
        .enumerate()
        .filter(|&(_, i)| all[i].changed > 0)
        .max_by_key(|&(_, i)| (all[i].changed, all[i].id))
        .map_or(0, |(pos, _)| pos)
}

pub enum GuideSource {
    Series(String),
    Movie { id: i64, index: usize },
}
pub struct Guide {
    pub source: GuideSource,
    pub seasons: Vec<Season>,
    pub active: usize,
}
impl Guide {
    pub fn extras(all: &[MediaItem], movie: i64) -> Option<Self> {
        let index = all.iter().position(|m| m.id == movie)?;
        Self::build(all, GuideSource::Movie { id: movie, index })
    }

    pub fn open(all: &[MediaItem], series: &str) -> Option<Self> {
        Self::build(all, GuideSource::Series(series.into()))
    }

    fn build(all: &[MediaItem], source: GuideSource) -> Option<Self> {
        let mut groups = HashMap::<i64, Vec<usize>>::new();
        for (i, m) in all.iter().enumerate() {
            let number = match &source {
                GuideSource::Movie { id, .. } => m
                    .movie_extra
                    .as_ref()
                    .filter(|x| x.movie == *id)
                    .map(|_| -1),
                GuideSource::Series(series) => m
                    .episode
                    .as_ref()
                    .filter(|e| &e.series == series)
                    .map(|e| e.season),
            };
            if let Some(n) = number {
                groups.entry(n).or_default().push(i);
            }
        }
        if groups.is_empty() {
            return None;
        }
        let mut seasons = Vec::with_capacity(groups.len());
        for (number, mut items) in groups {
            match &source {
                GuideSource::Movie { .. } => items.sort_by_cached_key(|&i| {
                    (!all[i].online, all[i].title.to_lowercase(), all[i].id)
                }),
                GuideSource::Series(_) => items.sort_by_key(|&i| {
                    let m = &all[i];
                    (m.episode.as_ref().unwrap().number, &m.title, m.id)
                }),
            }
            let cursor = last_played(all, items.iter().copied());
            seasons.push(Season {
                number,
                items,
                cursor,
            });
        }
        // Without history, prefer regular seasons ahead of bonus content.
        seasons.sort_by_key(|s| order(s.number));
        let active = last_played(all, seasons.iter().map(|s| s.items[s.cursor]));
        Some(Self {
            source,
            seasons,
            active,
        })
    }
    pub fn season(&self) -> &Season {
        &self.seasons[self.active]
    }
    pub fn current(&self) -> usize {
        let s = self.season();
        s.items[s.cursor]
    }
    pub fn select(&mut self, pos: usize) {
        let s = &mut self.seasons[self.active];
        s.cursor = pos.min(s.items.len() - 1);
    }
    pub fn change(&mut self, right: bool) {
        let n = self.seasons.len();
        self.active = (self.active + if right { 1 } else { n - 1 }) % n;
    }
    pub fn refresh(&self, all: &[MediaItem], selected_id: i64) -> Option<Self> {
        let mut guide = match &self.source {
            GuideSource::Series(series) => Self::open(all, series)?,
            GuideSource::Movie { id, .. } => Self::extras(all, *id)?,
        };
        for (i, s) in guide.seasons.iter_mut().enumerate() {
            if let Some(pos) = s.items.iter().position(|&j| all[j].id == selected_id) {
                guide.active = i;
                s.cursor = pos;
                break;
            }
            if s.number == self.season().number {
                guide.active = i;
            }
        }
        Some(guide)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn episode(series: &str, season: i64, number: i64, changed: i64) -> MediaItem {
        MediaItem {
            id: season * 100 + number,
            kind: "TV".into(),
            online: true,
            changed,
            episode: Some(Episode {
                series: series.into(),
                season,
                number,
                through: 0,
                verified: true,
            }),
            ..Default::default()
        }
    }
    fn movie(id: i64, changed: i64) -> MediaItem {
        MediaItem {
            id,
            title: format!("Movie {id}"),
            kind: "Movies".into(),
            changed,
            online: true,
            ..Default::default()
        }
    }
    #[test]
    fn extras_belong_to_one_movie_and_keep_the_selection_after_refresh() {
        let clip = |id, parent, changed| MediaItem {
            movie_extra: Some(simple_media_shared::MovieExtra {
                movie: parent,
                category: "Featurette".into(),
            }),
            title: format!("Bonus {id}"),
            ..movie(id, changed)
        };
        let mut items = [
            movie(1, 10),
            clip(4, 1, 24),
            clip(3, 1, 0),
            movie(2, 0),
            clip(5, 2, 99),
        ];
        let home = Home::build(&items, &HashMap::new(), "");
        assert_eq!(home.shelves[0].items, [0]);
        assert_eq!(home.shelves[1].items, [0, 3]);
        assert_eq!(home.extra_counts[&1], 2);
        assert!(Home::build(&items, &HashMap::new(), "Bonus")
            .current()
            .is_none());
        let mut guide = Guide::extras(&items, 1).unwrap();
        assert_eq!(guide.season().items, [2, 1]);
        assert_eq!(guide.current(), 1);
        guide.select(0);
        let selected = items[guide.current()].id;
        items.rotate_left(1);
        let next = guide.refresh(&items, selected).unwrap();
        assert_eq!(items[next.current()].id, selected);
        assert!(matches!(
            next.source,
            GuideSource::Movie { id: 1, index: 4 }
        ));
        assert!(guide.refresh(&items[..4], selected).is_none());
    }

    #[test]
    fn tv_extras_keep_their_own_history_and_can_be_the_last_played_video() {
        let mut items = [
            episode("a", 1, 1, 21),
            episode("a", -1, 2, 32),
            episode("a", -1, 1, 0),
        ];
        let home = Home::build(&items, &HashMap::new(), "");
        assert_eq!(home.shelves[0].items, [1]);
        assert_eq!(home.shelves[2].items, [0]);
        assert_eq!(home.episode_counts["a"], 1);
        let mut guide = Guide::open(&items, "a").unwrap();
        assert_eq!(guide.current(), 1);
        assert_eq!(guide.season().items, [2, 1]);
        guide.select(0);
        let selected = items[guide.current()].id;
        items.rotate_right(1);
        let restored = guide.refresh(&items, selected).unwrap();
        assert_eq!(items[restored.current()].id, selected);
        assert_eq!(restored.season().number, -1);
    }

    #[test]
    fn first_visit_opens_first_episode_and_keeps_extras_separate() {
        let items = [
            episode("a", 10, 1, 0),
            episode("a", 1, 2, 0),
            episode("a", -1, 1, 0),
            episode("a", 1, 1, 0),
            episode("a", 0, 1, 0),
        ];
        let mut guide = Guide::open(&items, "a").unwrap();
        assert_eq!(guide.season().number, 1);
        assert_eq!(guide.season().items, [3, 1]);
        assert_eq!(guide.current(), 3);
        guide.change(true);
        assert_eq!(guide.season().number, 10);
        guide.change(true);
        assert_eq!(guide.season().number, 0);
        guide.change(true);
        assert_eq!(guide.season().number, -1);
        assert_eq!(Guide::open(&items[0..1], "a").unwrap().season().number, 10);
    }
    #[test]
    fn newest_play_wins_even_when_completed_and_other_shows_are_newer() {
        let mut items = [
            episode("a", 1, 1, 0),
            episode("a", 3, 2, 24),
            episode("a", 3, 1, 12),
            episode("a", 8, 4, 16),
            episode("b", 6, 2, 99),
        ];
        items[1].watched = true;
        items[0].added = 200;
        let mut guide = Guide::open(&items, "a").unwrap();
        assert_eq!(guide.season().number, 3);
        assert_eq!(guide.current(), 1);
        guide.change(true);
        assert_eq!(guide.season().number, 8);
        let refreshed = guide.refresh(&items, items[guide.current()].id).unwrap();
        assert_eq!(refreshed.season().number, 8);
        assert_eq!(Guide::open(&items, "a").unwrap().season().number, 3);
    }
    #[test]
    fn shelves_group_by_series_and_search_uses_the_show_title() {
        let mut items = [
            episode("a", 2, 4, 50),
            episode("a", 1, 1, 20),
            movie(9, 75),
            movie(10, 0),
        ];
        items[3].added = 300;
        items[3].watched = true;
        let shows = HashMap::from([(
            "a".into(),
            Show {
                title: "Orbit".into(),
                ..Default::default()
            },
        )]);
        let home = Home::build(&items, &shows, "");
        assert_eq!(home.shelves[0].items, [2, 0]);
        assert_eq!(home.shelves[1].items, [3, 2]);
        assert_eq!(home.shelves[2].items, [1]);
        assert_eq!(home.seasons["a"], 2);
        let search = Home::build(&items, &shows, "orB");
        assert_eq!(search.shelves.len(), 1);
        assert_eq!(search.current(), Some(1));
    }
    #[test]
    fn home_pages_follow_the_cursor_and_stop_at_the_preview_limit() {
        for section in [Section::Movies, Section::Tv, Section::Recent] {
            let mut shelf = Shelf {
                section,
                items: (0..25).collect(),
                cursor: 0,
            };
            let n = shelf.columns();
            shelf.cursor = n - 1;
            assert_eq!(shelf.next_page(), &shelf.items[n..2 * n]);
            shelf.cursor = 2 * n - 1;
            assert_eq!(
                shelf.next_page(),
                &shelf.items[2 * n..(3 * n).min(HOME_LIMIT)]
            );
            shelf.cursor = HOME_LIMIT - 1;
            assert!(shelf.next_page().is_empty());
            shelf.items.truncate(n + 1);
            shelf.cursor = 0;
            assert_eq!(shelf.next_page(), &[n]);
            shelf.items.clear();
            assert!(shelf.next_page().is_empty());
        }
    }
    #[test]
    fn large_shelves_have_a_limited_preview_and_an_independent_grid() {
        let items = (1..=100).map(|id| movie(id, id)).collect::<Vec<_>>();
        let mut home = Home::build(&items, &HashMap::new(), "");
        assert_eq!(home.shelves[0].preview().len(), 20);
        assert_eq!(home.shelves[1].preview().len(), 20);
        assert!(home.shelves[1].has_more());
        home.horizontal("left");
        assert_eq!(home.current(), Some(80));
        home.browse_all();
        for _ in 0..8 {
            home.move_grid("next");
        }
        assert_eq!(home.current(), Some(0));
        let mut refreshed = Home::build(&items, &HashMap::new(), "");
        refreshed.restore(&items, &home, &items);
        assert_eq!(refreshed.grid_cursor, Some(99));
        refreshed.grid_cursor = None;
        assert_eq!(refreshed.current(), Some(80));
        assert_eq!(
            Home::build(&items, &HashMap::new(), "movie").shelves[0]
                .preview()
                .len(),
            100
        );
        let limited = Home::build(&items[..20], &HashMap::new(), "");
        assert!(!limited.shelves[1].has_more());
    }
    #[test]
    fn skip_empty_rows_and_keep_focus_across_reordering() {
        let items = [episode("a", 1, 1, 0), episode("b", 1, 1, 0)];
        let mut home = Home::build(&items, &HashMap::new(), "");
        assert_eq!(home.active, 2);
        assert!(!home.vertical(false));
        home.horizontal("right");
        let pick = home.current().unwrap();
        let updated = [episode("b", 1, 1, 2), episode("a", 1, 1, 1)];
        let mut next = Home::build(&updated, &HashMap::new(), "");
        next.restore(&updated, &home, &items);
        assert_eq!(next.current(), Some(1 - pick));
        assert!(next.vertical(false));
        assert_eq!(next.active, 0);
        assert!(next.vertical(true));
        assert_eq!(next.active, 2);
    }
}

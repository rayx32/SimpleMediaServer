use crate::catalog::{self, Guide, GuideSource, Home, Section, GRID_COLUMNS, GRID_PAGE, PAGE};
use crate::{
    api::{Api, Update},
    art::{Artwork, ArtworkState},
    labels::{self, clock, count, episode_label, progress, season_label},
    mpv, pi,
    player::Player,
    scan::{Scan, ScanMenu},
    update::{Status, Updates, VERSION},
    Rail, Theatre, Tile,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use simple_media_shared::{Admin, Library, MediaItem, Show, SECRET_KEYS};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::collections::HashMap;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
type Row = (String, String, &'static str, String);
fn row(name: impl ToString, detail: impl ToString, op: &'static str, val: impl ToString) -> Row {
    (name.to_string(), detail.to_string(), op, val.to_string())
}
fn switch(v: bool) -> &'static str {
    if v {
        "On"
    } else {
        "Off"
    }
}
// Keep the original library identity with the results, even if a refresh
// changes the current selection before an asynchronous search finishes.
enum MatchTarget {
    Movie(i64),
    Series(String),
}

impl MatchTarget {
    fn for_item(item: &MediaItem) -> Self {
        match &item.episode {
            Some(e) => Self::Series(e.series.clone()),
            None => Self::Movie(item.id),
        }
    }

    fn search(&self, title: String) -> Admin {
        match self {
            Self::Movie(_) => Admin::Search { title },
            Self::Series(_) => Admin::FindShow { title },
        }
    }

    fn apply(&self, provider_id: i64) -> (Admin, &'static str) {
        match self {
            Self::Movie(id) => (
                Admin::Apply {
                    id: *id,
                    tmdb: provider_id,
                },
                "Artwork and description updated",
            ),
            Self::Series(series) => (
                Admin::MatchShow {
                    series: series.clone(),
                    provider_id,
                },
                "Series and episode guide updated",
            ),
        }
    }
}

enum TaskResult {
    Matches(MatchTarget, Vec<Value>),
    Message(&'static str),
    MpvInstalled(Result<PathBuf>),
}

struct Menu {
    update: bool,
    match_target: Option<MatchTarget>,
    play_after_install: Option<(i64, bool)>,
    scan: Option<ScanMenu>,
    title: String,
    desc: String,
    rows: Vec<Row>,
    synopsis: String,
    i: usize,
}
impl Menu {
    fn page_size(&self) -> usize {
        if self.rows.len() == 7 && self.scan.is_none() && self.synopsis.is_empty() {
            7
        } else {
            6
        }
    }
}

struct Entry {
    key: String,
    title: String,
    value: Vec<char>,
    cursor: usize,
    shift: bool,
    sym: bool,
    hide: bool,
    selected: usize,
}
impl Entry {
    const MAX_CHARS: usize = 2500;

    fn keys(&self) -> Vec<String> {
        let mut labels: Vec<String> = (if self.sym {
            r##"1234567890!@#$%^&*()[]{}<>:;?+~|=,./-_'"\`\abcdefghi"##
        } else {
            "1234567890qwertyuiopasdfghjkl;zxcvbnm,.@-_:/+=!?*#"
        })
        .chars()
        .take(50)
        .map(|c| {
            if self.shift {
                c.to_ascii_uppercase()
            } else {
                c
            }
            .to_string()
        })
        .collect();
        labels.extend(
            [
                "Shift",
                "#+=",
                "Space",
                "‹",
                "›",
                "Delete",
                "Clear",
                if self.hide { "Show" } else { "Hide" },
                "Cancel",
                "Done",
            ]
            .map(str::to_string),
        );
        labels
    }
    fn insert(&mut self, s: &str) {
        for c in s
            .chars()
            .filter(|ch| !ch.is_control() && !('\u{e000}'..='\u{f8ff}').contains(ch))
        {
            if self.value.len() < Self::MAX_CHARS {
                self.value.insert(self.cursor, c);
                self.cursor += 1
            }
        }
    }
    fn paste(&mut self, text: &str) -> Result<()> {
        // A trailing line ending is common when copying a token from a file.
        // Preserve spaces in passwords and never insert part of a credential.
        let text = text.trim_end_matches(['\r', '\n']);
        ensure!(!text.is_empty(), "No text available to paste");
        ensure!(
            !text.chars().any(char::is_control),
            "Paste one line at a time"
        );
        let n = text.chars().count();
        ensure!(
            self.value.len() + n <= Self::MAX_CHARS,
            "Text is too long for this field"
        );
        self.value.splice(self.cursor..self.cursor, text.chars());
        self.cursor += n;
        Ok(())
    }
    fn delete(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.value.remove(self.cursor);
        }
    }
}
fn empty(label: &str, detail: &str) -> Tile {
    Tile {
        label: label.into(),
        detail: detail.into(),
        ..Default::default()
    }
}
fn page(n: usize, cap: usize) -> usize {
    n / cap * cap
}

// Replacing a whole model invalidates Slint's repeated items, including
// cached card textures. Update just the rows whose contents changed.
fn update_rows<T: Clone + PartialEq + 'static>(model: ModelRc<T>, rows: Vec<T>) -> ModelRc<T> {
    if model.row_count() != rows.len() {
        return ModelRc::new(VecModel::from(rows));
    }
    for (index, row) in rows.into_iter().enumerate() {
        if model.row_data(index).as_ref() != Some(&row) {
            model.set_row_data(index, row);
        }
    }
    model
}

fn update_cards(previous: Option<Rail>, rail: &mut Rail, cards: Vec<Tile>) {
    // A slide still holds the outgoing page. Only update a page in place
    // when it is the same shelf and the same range of cards.
    let model = previous
        .filter(|r| r.section == rail.section && r.start == rail.start && r.columns == rail.columns)
        .map(|r| r.cards)
        .unwrap_or_default();
    rail.cards = update_rows(model, cards);
}

fn strval<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
struct Ui {
    api: Api,
    artwork: Artwork,
    preferences: Value,
    status: String,
    scan: Scan,
    updates: Updates,
    polling: Option<mpsc::Receiver<Result<Update>>>,
    all: Vec<MediaItem>,
    shows: HashMap<String, Show>,
    home: Home,
    guide: Option<Guide>,
    search: String,
    focus: i32,
    stack: Vec<Menu>,
    entry: Option<Entry>,
    player: Option<Player>,
    #[cfg(target_os = "linux")]
    refresh_limit: Option<Box<pi::refresh::Limit>>,
    note: String,
    until: Instant,
    mode: &'static str,
    changed: Option<u64>,
    last_poll: Instant,
    pending: Option<mpsc::Receiver<Result<TaskResult>>>,
    pad: Option<gilrs::Gilrs>,
    repeat: Option<(&'static str, Instant)>,
    last_wheel: Option<(SharedString, Instant)>,
    axis: [i8; 3],
}
impl Ui {
    fn info(&mut self, t: impl ToString) {
        self.note = t.to_string();
        self.until = Instant::now() + Duration::from_secs(5)
    }
    fn menu(&mut self, t: &str, d: &str, rows: Vec<Row>) {
        self.stack.push(Menu {
            update: false,
            match_target: None,
            play_after_install: None,
            scan: None,
            title: t.into(),
            desc: d.into(),
            rows,
            synopsis: String::new(),
            i: 0,
        })
    }
    fn edit(&mut self, key: &str, title: &str, value: &str, hide: bool) {
        self.entry = Some(Entry {
            key: key.into(),
            title: title.into(),
            value: value.chars().collect(),
            cursor: value.chars().count(),
            shift: false,
            sym: false,
            hide,
            selected: 0,
        });
    }
    fn back(&mut self) {
        if self.entry.take().is_some() {
            return;
        }
        if let Some(menu) = self.stack.pop() {
            if menu.update {
                self.updates.dismiss();
            }
            return;
        }
        if self.guide.take().is_some() || self.home.grid_cursor.take().is_some() {
            self.focus_card();
        } else if !self.search.is_empty() {
            self.search_for(String::new());
        } else {
            self.focus = -10;
        }
    }
    fn focus_card(&mut self) {
        self.focus = if let Some(guide) = &self.guide {
            (guide.season().cursor % PAGE) as i32
        } else if let Some(cursor) = self.home.grid_cursor {
            (cursor % GRID_PAGE) as i32
        } else {
            (self.home.shelves[self.home.active].cursor % self.home.columns()) as i32
        };
    }
    fn search_for(&mut self, query: String) {
        self.guide = None;
        self.search = query;
        self.home = Home::build(&self.all, &self.shows, &self.search);
        self.focus_card();
    }
    fn open_selection(&mut self) -> Result<()> {
        if let Some(e) = self.current().and_then(|m| m.episode.as_ref()) {
            self.guide = Guide::open(&self.all, &e.series);
            self.focus_card();
            return Ok(());
        }
        self.launch(true)
    }
    fn season_menu(&mut self) {
        let Some(guide) = &self.guide else { return };
        let GuideSource::Series(series) = &guide.source else {
            return;
        };
        let active = guide.active;
        let rows = guide
            .seasons
            .iter()
            .map(|s| {
                let total = s
                    .items
                    .iter()
                    .map(|&i| catalog::episode_count(self.all[i].episode.as_ref().unwrap()))
                    .sum();
                row(
                    season_label(s.number),
                    count(total, if s.number < 0 { "video" } else { "episode" }),
                    "season",
                    s.number,
                )
            })
            .collect();
        let show = self
            .shows
            .get(series)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        self.menu("Choose season", &show, rows);
        self.stack.last_mut().unwrap().i = active;
    }
    fn current(&self) -> Option<&MediaItem> {
        let i = match &self.guide {
            Some(g) => g.current(),
            None => self.home.current()?,
        };
        self.all.get(i)
    }
    fn reload(&mut self) -> Result<()> {
        self.polling = None;
        let update = self.api.poll(None, false)?;
        if let Some(scan) = update.scan {
            self.scan.update(scan);
        }
        if let Some(snapshot) = update.library {
            self.apply(snapshot);
        }
        Ok(())
    }
    fn scan_menu(&self) -> bool {
        self.stack.last().is_some_and(|m| m.scan.is_some())
    }
    fn scan_requested(&mut self) {
        self.scan.requested();
        self.polling = None;
        self.refresh(false);
    }
    fn refresh(&mut self, force: bool) {
        if !force && self.polling.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.polling = Some(rx);
        let api = self.api.clone();
        let since = if force { None } else { self.changed };
        let watch = self.scan.state.active() || self.scan_menu();
        self.last_poll = Instant::now();
        thread::spawn(move || {
            let _ = tx.send(api.poll(since, watch));
        });
    }
    fn apply(&mut self, snapshot: Library) {
        let mut home = Home::build(&snapshot.items, &snapshot.shows, &self.search);
        home.restore(&snapshot.items, &self.home, &self.all);
        self.home = home;
        if let Some(guide) = &self.guide {
            self.guide = guide.refresh(&snapshot.items, self.all[guide.current()].id);
            if self.guide.is_none() {
                self.focus_card();
            }
        }
        self.changed = Some(snapshot.revision);
        self.scan.catalog(&snapshot.items, &snapshot.shows);
        self.all = snapshot.items;
        self.shows = snapshot.shows;
        self.preferences = snapshot.preferences;
        self.status = snapshot.status;
        self.artwork.retry_missing();
        if self.focus >= 0 || self.focus <= -20 {
            self.focus_card();
        }
    }
    fn cover<'a>(&'a self, m: &'a MediaItem) -> &'a MediaItem {
        // Every episode in a series uses the same show artwork.
        m.episode
            .as_ref()
            .and_then(|e| self.home.covers.get(&e.series))
            .map_or(m, |&i| &self.all[i])
    }
    fn art(&self, m: &MediaItem) -> ArtworkState {
        let m = self.cover(m);
        let key = if m.backdrop {
            "backdrop"
        } else if m.poster {
            "poster"
        } else {
            return ArtworkState::Missing;
        };
        self.artwork.load(m.id, m.rev, key)
    }
    fn render_scan(&self, w: &Theatre) {
        let (heading, detail) = if self.stack.is_empty() || self.scan_menu() {
            self.scan.banner().unwrap_or_default()
        } else {
            Default::default()
        };
        w.set_scan_heading(heading.into());
        w.set_scan_detail(detail.into());
    }
    fn render(&self, w: &Theatre) {
        self.render_scan(w);
        w.set_note(if self.until > Instant::now() {
            self.note.clone().into()
        } else {
            SharedString::new()
        });
        w.set_pointer(self.mode == "mouse");
        let mut tiles = vec![];
        if let Some(e) = &self.entry {
            w.set_screen("typing".into());
            w.set_heading(e.title.clone().into());
            let paste = if cfg!(target_os = "macos") {
                "Command+V"
            } else {
                "Ctrl+V"
            };
            w.set_meta(format!("Type, paste with {paste}, or use the on-screen keyboard. Press Enter or select Done to save.").into());
            let mut shown = e
                .value
                .iter()
                .map(|&c| if e.hide { '•' } else { c })
                .collect::<Vec<_>>();
            shown.insert(e.cursor, '│');
            let start = e.cursor.saturating_sub(45);
            w.set_entry(shown.iter().skip(start).take(60).collect::<String>().into());
            w.set_focus_index(e.selected as i32);
            tiles = e.keys().iter().map(|l| empty(l, "")).collect();
            w.set_footer("A   Enter key       X   Delete       Y   Shift       LB / RB   Cursor       Menu   Save       B   Cancel".into());
        } else if let Some(p) = self.stack.last() {
            w.set_screen("menu".into());
            w.set_heading(p.title.clone().into());
            let mut summary = p.synopsis.clone();
            let mut desc = p.desc.clone();
            match p.scan {
                Some(ScanMenu::Libraries) => desc = self.scan.summary(&self.status),
                Some(ScanMenu::Folder(id)) => {
                    summary = self.scan.folders.get(&id).map_or_else(
                        || {
                            if self.scan.state.active() {
                                "Checking for videos…".into()
                            } else {
                                "No videos available. Check the folder and drive.".into()
                            }
                        },
                        |folder| folder.details(),
                    );
                }
                None => {}
            }
            w.set_summary(summary.into());
            w.set_meta(desc.into());
            w.set_focus_index((p.i % p.page_size()) as i32);
            tiles = p
                .rows
                .iter()
                .skip(page(p.i, p.page_size()))
                .take(p.page_size())
                .map(|r| {
                    if r.2 == "updates" {
                        return empty(&r.0, &self.updates.detail());
                    }
                    if r.2 == "folder" {
                        let label =
                            r.3.parse::<i64>()
                                .ok()
                                .and_then(|id| self.scan.folders.get(&id))
                                .map_or_else(
                                    || format!("{}   ·   0 available", r.1),
                                    |f| f.label(&r.1),
                                );
                        return empty(&r.0, &label);
                    }
                    empty(&r.0, &r.1)
                })
                .collect();
            w.set_footer(
                format!(
                    "{}     ·     {} / {}",
                    if self.mode == "pad" {
                        "A   Select      B   Back      LB / RB   Page"
                    } else {
                        "Enter   Select      Esc   Back      PgUp / PgDn   Page"
                    },
                    p.i + 1,
                    p.rows.len()
                )
                .into(),
            );
        } else {
            tiles = self.render_library(w);
        }
        w.set_tiles(update_rows(w.get_tiles(), tiles));
    }
    fn render_library(&self, w: &Theatre) -> Vec<Tile> {
        w.set_focus_index(self.focus);
        w.set_gamepad(self.mode == "pad");
        let grid = self.home.grid_cursor;
        let featured = grid.is_none() && self.search.is_empty();
        if featured || self.guide.is_some() {
            // Keep the outgoing picture until the selected title has resolved.
            // Other artwork finishing in the background must not clear it.
            let feature = match self.guide.as_ref().map(|g| &g.source) {
                Some(GuideSource::Movie { index, .. }) => Some(&self.all[*index]),
                _ => self.current(),
            };
            match feature.map_or(ArtworkState::Missing, |m| self.art(m)) {
                ArtworkState::Ready(image) => w.set_backdrop(image),
                ArtworkState::Missing => w.set_backdrop(Default::default()),
                ArtworkState::Loading => {}
            }
        }
        if let Some(guide) = &self.guide {
            return self.render_guide(w, guide);
        }
        // Never carry a previous show's still into a newly opened guide.
        w.set_still(Default::default());
        w.set_screen("home".into());
        w.set_searching(!self.search.is_empty());
        w.set_grid(grid.is_some());
        let active = self.home.active;
        let shelves = &self.home.shelves;
        if featured {
            self.render_feature(w, shelves[active].section == Section::Recent);
        }
        // Home keeps one page per nonempty shelf. Search and Browse all use
        // a single rail without changing the stored Home scroll position.
        let previous = w.get_rails();
        let rails = shelves
            .iter()
            .enumerate()
            .filter(|(i, shelf)| *i == active || (featured && !shelf.items.is_empty()))
            .enumerate()
            .map(|(row, (i, _))| self.render_rail(i, grid, featured, previous.row_data(row)))
            .collect::<Vec<_>>();
        if featured {
            let row = rails
                .iter()
                .position(|rail| rail.section == active as i32)
                .unwrap_or_default();
            w.set_active_row(row as i32);
            // Prepare one local image at a time, only after visible requests.
            // Paging itself reuses the same cache and never waits for decoding.
            if !self.api.remote {
                let shelf = &shelves[active];
                let recent = shelf.section == Section::Recent;
                for &i in shelf.next_page() {
                    if !self.artwork.idle() {
                        break;
                    }
                    self.card_picture(&self.all[i], recent, !recent);
                }
            }
        }
        w.set_rails(update_rows(previous, rails));
        w.set_empty_action(
            if self.home.current().is_some() {
                ""
            } else if !self.search.is_empty() {
                "Search again"
            } else if self.api.remote {
                "Remote settings"
            } else {
                "Add folder"
            }
            .into(),
        );
        vec![]
    }
    fn render_rail(
        &self,
        index: usize,
        grid: Option<usize>,
        featured: bool,
        previous: Option<Rail>,
    ) -> Rail {
        let shelf = &self.home.shelves[index];
        let columns = if grid.is_some() {
            GRID_COLUMNS
        } else {
            shelf.columns()
        };
        let recent = shelf.section == Section::Recent;
        let label = match shelf.section {
            Section::Recent => "Recently Played".to_string(),
            Section::Movies => "Movies".to_string(),
            Section::Tv => "TV".to_string(),
            Section::Search if shelf.items.is_empty() => {
                format!("No matches for “{}”", self.search)
            }
            Section::Search => format!("Results for “{}”", self.search),
        };
        let (items, start, limit) = match grid {
            Some(i) => (&shelf.items[..], page(i, GRID_PAGE), GRID_PAGE),
            None => (shelf.preview(), shelf.start(columns), columns),
        };
        let cards = items
            .iter()
            .skip(start)
            .take(limit)
            .map(|&i| self.card(&self.all[i], recent, featured && !recent))
            .collect::<Vec<_>>();
        let mut rail = Rail {
            label: label.into(),
            section: index as i32,
            columns: columns as i32,
            total: items.len() as i32,
            full_count: shelf.items.len() as i32,
            start: start as i32,
            cursor: grid.unwrap_or(shelf.cursor) as i32,
            cards: Default::default(),
        };
        update_cards(previous, &mut rail, cards);
        rail
    }
    fn render_feature(&self, w: &Theatre, recent: bool) {
        let Some(m) = self.current() else {
            w.set_heading("Your library".into());
            w.set_meta("".into());
            w.set_summary(
                if self.scan.state.active() {
                    "Movies and shows will appear here as the scan finds them."
                } else if self.scan.state.finished && self.scan.state.folders > 0 {
                    "No videos available. Check the scan result in Settings → Libraries."
                } else if self.api.remote {
                    "Connect to your server to see your movies and shows."
                } else {
                    "Add a movie or TV folder to start building your library."
                }
                .into(),
            );
            return;
        };
        let text = labels::home(
            &self.home,
            m,
            catalog::show(m, &self.shows),
            recent,
            labels::Layout::Feature,
        );
        w.set_heading(text.title.into());
        w.set_summary(text.summary.into());
        w.set_meta(text.details.into());
    }
    fn card_picture(&self, m: &MediaItem, recent: bool, poster: bool) -> Option<slint::Image> {
        let cover = self.cover(m);
        if poster && cover.poster {
            self.artwork.load(cover.id, cover.rev, "poster").image()
        } else if recent && m.episode.as_ref().is_some_and(|e| e.verified) {
            self.artwork
                .load(m.id, m.rev, "still")
                .image()
                .or_else(|| self.art(m).image())
        } else {
            self.art(m).image()
        }
    }
    fn card(&self, m: &MediaItem, recent: bool, poster: bool) -> Tile {
        let text = labels::home(
            &self.home,
            m,
            catalog::show(m, &self.shows),
            recent,
            labels::Layout::Card,
        );
        let pic = self.card_picture(m, recent, poster);
        Tile {
            label: text.title.into(),
            detail: text.details.into(),
            progress: if recent || m.episode.is_none() {
                progress(m)
            } else {
                0.
            },
            artwork: pic.is_some(),
            picture: pic.unwrap_or_default(),
            offline: !m.online,
            ..Default::default()
        }
    }
    fn render_guide(&self, w: &Theatre, guide: &Guide) -> Vec<Tile> {
        let season = guide.season();
        let m = &self.all[guide.current()];
        let (screen, heading) = match &guide.source {
            GuideSource::Series(series) => (
                "episodes",
                self.shows.get(series).map_or("TV", |s| s.title.as_str()),
            ),
            GuideSource::Movie { index, .. } => ("extras", self.all[*index].title.as_str()),
        };
        w.set_screen(screen.into());
        w.set_section(heading.into());
        w.set_season(season_label(season.number).into());
        w.set_counter(format!("{}  /  {}", season.cursor + 1, season.items.len()).into());
        let still = if m.episode.as_ref().is_some_and(|e| e.verified) {
            self.artwork.load(m.id, m.rev, "still")
        } else {
            ArtworkState::Missing
        };
        match still {
            ArtworkState::Ready(image) => w.set_still(image),
            ArtworkState::Missing => w.set_still(Default::default()),
            ArtworkState::Loading => {}
        }
        w.set_heading(m.title.clone().into());
        w.set_meta(labels::guide(m, season.number).into());
        w.set_summary(m.overview.clone().into());
        w.set_primary(if !m.online {
            "Check drive".into()
        } else if m.pos >= 1. {
            format!("Resume {}", clock(m.pos)).into()
        } else {
            "Play".into()
        });
        let seasons = if m.episode.is_some() {
            "       ← →   Season"
        } else {
            ""
        };
        w.set_footer(if self.mode=="pad" {
            format!("A   Play / Resume{seasons}       View   Options       B   Back       LB / RB   Page")
        } else {
            format!("Enter   Play / Resume{seasons}       I   Options       Esc   Back       PgUp / PgDn   Page")
        }.into());
        season
            .items
            .iter()
            .enumerate()
            .skip(page(season.cursor, PAGE))
            .take(PAGE)
            .map(|(pos, &i)| {
                let item = &self.all[i];
                let detail = if !item.online {
                    "Offline".into()
                } else if item.watched {
                    "Watched".into()
                } else {
                    labels::duration(item).unwrap_or_default()
                };
                Tile {
                    label: item.title.clone().into(),
                    detail: detail.into(),
                    number: item
                        .episode
                        .as_ref()
                        .map_or_else(|| format!("{:02}", pos + 1), episode_label)
                        .into(),
                    progress: progress(item),
                    ..Default::default()
                }
            })
            .collect()
    }
    fn update_menu(&mut self) {
        if self.stack.last().is_some_and(|m| m.update) {
            self.stack.pop();
        }
        let mut rows = vec![row("Back", "", "back", "")];
        let mut summary = String::new();
        let title = match &self.updates.status {
            Status::Idle => return,
            Status::Checking => "Checking GitHub…".into(),
            Status::Current => "You’re up to date".into(),
            Status::Available(offer) => {
                summary = format!("{} Installation waits until playback ends.", offer.scope);
                rows = vec![
                    row("Not now", "", "back", ""),
                    row(
                        "Download and install",
                        format!("{:.1} MB", offer.size as f64 / 1_000_000.0),
                        "approve-update",
                        "",
                    ),
                ];
                format!("Update to {}?", offer.tag)
            }
            Status::Downloading(_) => {
                summary = "Keep Simple Media open while you browse or watch a video.".into();
                rows = vec![row("Keep browsing", "", "back", "")];
                self.updates.detail()
            }
            Status::Installed(_) => {
                summary =
                    "You can keep watching. The new version starts on your next launch.".into();
                self.updates.detail()
            }
            Status::Failed(reason) => {
                summary = reason.clone();
                rows.push(row("Try again", "", "updates", ""));
                "Couldn’t update Simple Media".into()
            }
        };
        self.menu(
            &title,
            &format!("Simple Media  ·  Running v{VERSION}  ·  GitHub Releases"),
            rows,
        );
        let menu = self.stack.last_mut().unwrap();
        menu.update = true;
        menu.synopsis = summary;
    }

    // Own the mode for the whole client session, including transitions
    // between the library, mpv and any decoder retry.
    fn apply_refresh_limit(&mut self) {
        #[cfg(target_os = "linux")]
        if *pi::PI4 && pi::wayland() {
            if !pi::limit_refresh(&self.api.home) {
                self.refresh_limit = None;
            } else if self.refresh_limit.is_none() {
                self.refresh_limit = pi::refresh::Limit::start();
            }
        }
    }

    fn controls(&mut self) {
        let mut rows = vec![
            row("A / Enter · Select or pause", "B / Esc · Back", "back", ""),
            row("View / I · Title options", "Y / Slash · Search", "back", ""),
            row("X / G · Browse all", "Over 20 titles", "back", ""),
            row(
                "Left / Right · Switch season",
                "A / Enter · Play",
                "back",
                "",
            ),
            row("During playback · X / S", "Subtitles", "back", ""),
            row("During playback · Y / A", "Audio tracks", "back", ""),
            row("Menu / F1 · Settings", "F11 · Full screen", "back", ""),
            row("LB / RB · Page", "D-pad · Navigate", "back", ""),
        ];
        if *pi::PI4 && pi::wayland() {
            let mode = if pi::automatic_4k(&self.api.home) {
                "Automatic"
            } else {
                "Compatibility"
            };
            rows.insert(0, row("4K HEVC output", mode, "4k-output", ""));
            let refresh = if pi::limit_refresh(&self.api.home) {
                "Limit to 60 Hz"
            } else {
                "Desktop rate"
            };
            rows.insert(1, row("App refresh rate", refresh, "app-refresh", ""));
            self.menu(
                "Playback & controls",
                "The refresh rate applies while Simple Media is open. Pause 4K video to show controls.",
                rows,
            );
        } else {
            self.menu("Controls", "Press B or Escape to return", rows);
        }
    }

    fn settings(&mut self) {
        let check = row("Check for updates", "", "updates", "");
        if self.api.remote {
            self.menu(
                "Remote library",
                "Connected through a local SSH forward",
                vec![
                    row("Refresh library", "Sync", "remote", ""),
                    row("Library token", "Replace", "pair", ""),
                    row("Playback & controls", "Inputs and shortcuts", "help", ""),
                    check,
                    row("Exit to desktop", "", "quit", ""),
                ],
            );
            return;
        }
        let on = self.preferences["autostart"] != false;
        self.menu(
            "Settings",
            "Simple Media    /    This device",
            vec![
                row("Start client on boot", switch(on), "toggle", "autostart"),
                row("Libraries", "Folders and scans", "library", ""),
                row("USB drives", "Mount and disconnect", "drives", ""),
                row("Online services", "Artwork and subtitles", "providers", ""),
                row("Playback & controls", "Inputs and shortcuts", "help", ""),
                check,
                row("Exit and power", "›", "power", ""),
            ],
        )
    }
    fn library(&mut self) -> Result<()> {
        let mut rows = vec![
            row("Add folder", "＋", "browse", ""),
            row("Scan for changes", "All folders", "scan", ""),
        ];
        for r in self.api.roots()? {
            rows.push(row(r.name, r.kind, "folder", r.id))
        }
        self.menu("Libraries", "", rows);
        self.stack.last_mut().unwrap().scan = Some(ScanMenu::Libraries);
        self.refresh(false);
        Ok(())
    }
    fn drives(&mut self) -> Result<()> {
        let mut rows = vec![];
        for d in self.api.drives()? {
            rows.push(row(
                format!(
                    "{}  ·  {:.0} GB  ·  {}",
                    d.label,
                    d.size as f64 / 1e9,
                    d.uuid.chars().take(6).collect::<String>()
                ),
                if d.mount.is_empty() {
                    "Not mounted"
                } else {
                    "Mounted"
                },
                "disk",
                d.uuid,
            ))
        }
        rows.push(row("Refresh drive list", "↻", "refresh", ""));
        self.menu(
            "USB drives",
            "Connect an external drive. Each volume has its own startup preference.",
            rows,
        );
        Ok(())
    }
    fn disk(&mut self, id: &str) -> Result<()> {
        let d = self
            .api
            .drives()?
            .into_iter()
            .find(|d| d.uuid == id)
            .context("Drive disconnected")?;
        let mut rows = vec![row("Mount at startup", switch(d.auto), "auto", id)];
        if d.mount.is_empty() {
            rows.push(row("Mount now", "Read only", "mount", id))
        } else {
            rows.push(row("Add a folder from this drive", "›", "browse", &d.mount));
            rows.push(row("Unmount volume", "Disconnect safely", "unmount", id))
        }
        self.menu(&d.label, &d.uuid, rows);
        Ok(())
    }
    fn browse(&mut self, dir: &str) -> Result<()> {
        let v: Value = self.api.admin(Admin::Browse { path: dir.into() })?;
        let mut rows = vec![];
        if !dir.is_empty() {
            rows.push(row("Use this folder", "✓", "use", strval(&v, "path")))
        } else {
            rows.push(row("Browse USB drives", "Mount or choose", "drives", ""));
            rows.push(row("Enter folder path", "Keyboard", "type", "path"))
        }
        for p in v["folders"].as_array().unwrap() {
            let s = p.as_str().unwrap_or("");
            rows.push(row(
                if dir.is_empty() {
                    s
                } else {
                    std::path::Path::new(s)
                        .file_name()
                        .and_then(|x| x.to_str())
                        .unwrap_or(s)
                },
                "›",
                "browse",
                s,
            ))
        }
        self.menu(
            "Add folder",
            if dir.is_empty() {
                "Select a location on this device"
            } else {
                dir
            },
            rows,
        );
        Ok(())
    }
    fn providers(&mut self) {
        let pref = &self.preferences;
        let key = |name: &str| {
            if pref[name] == true {
                "Saved · Replace"
            } else {
                "Set up"
            }
        };
        let lang = strval(pref, "language");
        self.menu(
            "Online services",
            "Enter credentials once. Stored on this device in the private library database.",
            vec![
                row(
                    "TV guides and artwork from TMDB",
                    switch(pref["tvLookup"] == true),
                    "toggle",
                    "tvLookup",
                ),
                row("TMDB API key or read token", key("tmdb"), "type", "tmdb"),
                row("OpenSubtitles API key", key("opensubs"), "type", "opensubs"),
                row(
                    "OpenSubtitles username",
                    key("username"),
                    "type",
                    "username",
                ),
                row(
                    "OpenSubtitles password",
                    key("password"),
                    "type",
                    "password",
                ),
                row(
                    "Subtitle language",
                    if lang.is_empty() { "en" } else { lang },
                    "language",
                    "",
                ),
                row(
                    "Auto-download a single match",
                    switch(pref["autoSubs"] == true),
                    "toggle",
                    "autoSubs",
                ),
                row("Test TMDB connection", "›", "test", "tmdb"),
                row("Test OpenSubtitles", "›", "test", "opensubs"),
                row("Credits", "Data providers", "credits", ""),
            ],
        )
    }
    fn options(&mut self) -> Result<()> {
        let Some(m) = self.current() else {
            return Ok(());
        };
        let id = m.id;
        let mut options = Vec::new();
        if self.guide.is_none() {
            if let Some(e) = &m.episode {
                let show = self
                    .shows
                    .get(&e.series)
                    .cloned()
                    .context("Series unavailable")?;
                if !self.api.remote {
                    options.push(row("Identify series", "TMDB", "type", "match"));
                }
                options.push(row("Back", "", "back", ""));
                let source = if show.source.is_empty()
                    && !self.api.remote
                    && self.preferences["tmdb"] == false
                {
                    "Set a TMDB key in Settings → Online services to get episode guides."
                } else if show.source.is_empty() {
                    "Series information unavailable"
                } else {
                    &show.source
                };
                self.menu(&show.title, source, options);
                self.stack.last_mut().unwrap().synopsis = show.overview;
                return Ok(());
            }
        }
        let pos = m.pos;
        if pos >= 1.0 {
            options.push(row("Resume", clock(pos), "resume", id))
        }
        options.push(row("Play from beginning", "▶", "restart", id));
        if let Some(&n) = self.home.extra_counts.get(&id) {
            options.push(row("Extras", count(n, "video"), "extras", id));
        }
        let subtitle = if self.api.remote {
            options.push(row("Refresh library", "Sync", "remote", ""));
            "Network stream".to_string()
        } else {
            if let Some(e) = &m.episode {
                options.push(row(
                    "Choose correct episode",
                    "Episode guide",
                    "identify",
                    e.series.clone(),
                ));
            } else if m.movie_extra.is_none() {
                options.push(row("Find artwork and synopsis", "TMDB", "type", "match"));
                options.push(row(
                    "Edit movie title",
                    "On this server",
                    "type",
                    "movie_title",
                ));
            }
            options.push(row(
                if m.watched {
                    "Mark unwatched"
                } else {
                    "Mark watched"
                },
                "",
                "watched",
                id,
            ));
            if let Some(e) = &m.episode {
                format!(
                    "{}    ·    {}",
                    self.shows
                        .get(&e.series)
                        .map(|s| s.title.as_str())
                        .unwrap_or("TV"),
                    season_label(e.season)
                )
            } else if let Some(extra) = &m.movie_extra {
                extra.category.clone()
            } else {
                m.year.clone()
            }
        };
        let synopsis = m.overview.clone();
        self.menu(&m.title.clone(), &subtitle, options);
        self.stack.last_mut().unwrap().synopsis = synopsis;
        Ok(())
    }
    fn launch(&mut self, resume: bool) -> Result<()> {
        let Some(m) = self.current() else {
            if !self.search.is_empty() {
                self.edit("search", "Search", &self.search.clone(), false);
                return Ok(());
            }
            if self.api.remote {
                self.settings();
                return Ok(());
            }
            return self.browse("");
        };
        if !m.online {
            if self.api.remote {
                self.settings();
                return Ok(());
            }
            return self.drives();
        }
        if let Some(executable) = mpv::find()? {
            return self.play(m.id, resume, &executable);
        }
        let op = if resume {
            "install-resume"
        } else {
            "install-restart"
        };
        self.menu(
            "Playback needs mpv",
            mpv::description()?,
            vec![
                row("Install and play", "On this device", op, m.id),
                row("Cancel", "", "back", ""),
            ],
        );
        Ok(())
    }
    fn play(&mut self, id: i64, resume: bool, executable: &Path) -> Result<()> {
        // Installation can finish after the user has moved to another title.
        let item = self
            .all
            .iter()
            .find(|m| m.id == id)
            .context("Video no longer in library")?;
        self.player = Some(Player::start(&self.api, item, resume, executable)?);
        self.stack.clear();
        self.info("Starting playback…");
        Ok(())
    }
    fn task(
        &mut self,
        job: impl FnOnce(&Api) -> Result<TaskResult> + Send + 'static,
    ) -> Result<()> {
        ensure!(self.pending.is_none(), "Working on the previous request…");
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.info("Working…");
        let api = self.api.clone();
        thread::spawn(move || {
            let _ = tx.send(job(&api));
        });
        Ok(())
    }
    fn choose(&mut self) -> Result<()> {
        let Some(p) = self.stack.last() else {
            return Ok(());
        };
        let (label, _, op, s) = p.rows[p.i].clone();
        match op {
            "updates" => {
                self.updates.check(self.api.remote);
                self.update_menu();
            }
            "approve-update" => {
                self.updates.approve();
                self.update_menu();
            }
            "pair" => self.edit("pair", "Library token", "", true),
            "remote" => {
                self.stack.clear();
                self.refresh(true);
            }
            "toggle" => {
                let yes = self.preferences[&s] == true;
                self.preferences = self.api.admin(Admin::Settings {
                    values: json!({(&s):!yes}),
                })?;
                self.polling = None;
                let menu = self.stack.last_mut().unwrap();
                menu.rows[menu.i].1 = switch(!yes).into();
                self.info(if s == "autostart" {
                    if yes {
                        "Client startup disabled. Your library service stays on."
                    } else {
                        "Client startup enabled for the next sign-in."
                    }
                } else {
                    "Saved"
                });
            }
            "library" => self.library()?,
            "drives" => self.drives()?,
            "refresh" => {
                self.stack.pop();
                self.drives()?
            }
            "disk" => self.disk(&s)?,
            "mount" | "auto" | "unmount" => {
                let action = if op == "auto" {
                    if self.api.drives()?.iter().any(|d| d.uuid == s && d.auto) {
                        "disable"
                    } else {
                        "enable"
                    }
                } else {
                    op
                };
                self.api.change(Admin::Drive {
                    uuid: s.clone(),
                    operation: action.into(),
                })?;
                self.stack.pop();
                self.stack.pop();
                self.drives()?;
                self.disk(&s)?;
                if op == "unmount" {
                    self.info("Unmounted. Check other volumes before unplugging.")
                }
            }
            "providers" => self.providers(),
            "browse" => self.browse(&s)?,
            "use" => self.menu(
                "Library type",
                &s,
                vec![
                    row("Movies", "Save and scan", "movies", &s),
                    row("TV shows", "Save and scan", "tv", &s),
                ],
            ),
            "movies" | "tv" => {
                self.api.change(Admin::AddFolder {
                    path: s,
                    kind: if op == "tv" { "TV" } else { "Movies" }.into(),
                })?;
                self.stack.clear();
                self.search_for(String::new());
                self.scan_requested();
            }
            "scan" => {
                self.api.change(Admin::Scan)?;
                self.scan_requested();
            }
            "folder" => {
                let r = self
                    .api
                    .roots()?
                    .into_iter()
                    .find(|r| r.id.to_string() == s)
                    .context("Folder unavailable")?;
                self.menu(
                    &label,
                    &r.path,
                    vec![
                        row("Scan for changes", "All folders", "scan", ""),
                        row("Remove folder", "Keep files on disk", "confirm", s),
                    ],
                );
                self.stack.last_mut().unwrap().scan = Some(ScanMenu::Folder(r.id));
            }
            "confirm" => self.menu(
                "Remove from library?",
                "The original files stay on disk. Watch history for this folder will be removed.",
                vec![
                    row("Cancel", "", "back", ""),
                    row("Remove from library", "", "remove", s),
                ],
            ),
            "remove" => {
                self.api.change(Admin::RemoveFolder { id: s.parse()? })?;
                self.stack.truncate(self.stack.len().saturating_sub(3));
                self.library()?;
                self.reload()?;
            }
            "extras" => {
                let guide = Guide::extras(&self.all, s.parse()?).context("Extras unavailable")?;
                self.stack.pop();
                self.guide = Some(guide);
                self.focus_card();
            }
            "season" => {
                let number = s.parse::<i64>()?;
                let guide = self.guide.as_mut().context("Show unavailable")?;
                guide.active = guide
                    .seasons
                    .iter()
                    .position(|s| s.number == number)
                    .context("Season unavailable")?;
                self.stack.pop();
                self.focus_card();
            }
            "identify" => {
                let id = self.current().context("Episode unavailable")?.id;
                let guide: Vec<Value> = self.api.admin(Admin::Guide { series: s })?;
                let rows = guide
                    .iter()
                    .map(|v| {
                        row(
                            strval(v, "name"),
                            format!("S{}  ·  E{}", v["season"], v["number"]),
                            "setepisode",
                            format!("{id}/{}/{}", v["season"], v["number"]),
                        )
                    })
                    .collect();
                self.menu(
                    "Choose episode",
                    "Select the official title for this video.",
                    rows,
                );
            }
            "setepisode" => {
                let mut parts = s.split('/');
                let mut next =
                    || -> Result<i64> { Ok(parts.next().context("Missing episode")?.parse()?) };
                let id = next()?;
                let season = next()?;
                let number = next()?;
                self.api
                    .change(Admin::IdentifyEpisode { id, season, number })?;
                self.stack.clear();
                self.reload()?;
            }
            "resume" => self.launch(true)?,
            "restart" => self.launch(false)?,
            "install-resume" | "install-restart" => {
                let id = s.parse()?;
                self.task(|_| Ok(TaskResult::MpvInstalled(mpv::install())))?;
                self.note.clear();
                self.stack.pop();
                self.menu(
                    "Installing mpv…",
                    "Playback will start when mpv is ready.",
                    vec![row(
                        "Keep browsing",
                        "Finish setup without playing",
                        "back",
                        "",
                    )],
                );
                // Leaving this menu also drops the request to play the original title.
                self.stack.last_mut().unwrap().play_after_install =
                    Some((id, op == "install-resume"));
            }
            "watched" => {
                self.api.change(Admin::ToggleWatched { id: s.parse()? })?;
                self.stack.pop();
                self.reload()?
            }
            "type" => {
                let val = if s == "match" || s == "movie_title" {
                    self.current()
                        .map(|m| catalog::title(m, catalog::show(m, &self.shows)).to_owned())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                self.edit(&s, &label, &val, SECRET_KEYS.contains(&s.as_str()))
            }
            "language" => self.menu(
                "Subtitle language",
                "Language used for online searches",
                [
                    ("English", "en"),
                    ("Spanish", "es"),
                    ("French", "fr"),
                    ("German", "de"),
                    ("Italian", "it"),
                    ("Portuguese", "pt"),
                    ("Dutch", "nl"),
                    ("Japanese", "ja"),
                    ("Hindi", "hi"),
                    ("Sinhala", "si"),
                    ("Chinese", "zh-cn"),
                    ("Korean", "ko"),
                    ("Tamil", "ta"),
                ]
                .into_iter()
                .map(|(name, k)| row(name, k, "lang", k))
                .collect(),
            ),
            "lang" => {
                self.preferences = self.api.admin(Admin::Settings {
                    values: json!({"language":s}),
                })?;
                self.polling = None;
                self.stack.pop();
                self.stack.pop();
                self.providers();
            }
            "test" => self.task(move |api| {
                api.change(Admin::Verify { provider: s })?;
                Ok(TaskResult::Message("Connection successful"))
            })?,
            "apply" => {
                let target = p.match_target.as_ref().context("No match")?;
                let (command, message) = target.apply(s.parse()?);
                self.task(move |api| {
                    api.change(command)?;
                    Ok(TaskResult::Message(message))
                })?;
                self.stack.clear();
            }
            "power" => self.menu(
                "Exit and power",
                "Exit this client or control the whole device.",
                vec![
                    row("Exit to desktop", "", "quit", ""),
                    row("Restart device", "", "askpower", "reboot"),
                    row("Shut down", "", "askpower", "poweroff"),
                ],
            ),
            "askpower" => self.menu(
                "Are you sure?",
                "This affects the whole device.",
                vec![
                    row("Cancel", "", "back", ""),
                    row(label, "Confirm", "shutdown", s),
                ],
            ),
            "shutdown" => {
                ensure!(
                    std::process::Command::new("systemctl")
                        .arg(s)
                        .status()?
                        .success(),
                    "Power action denied by the OS"
                )
            }
            "quit" => slint::quit_event_loop()?,
            "help" => self.controls(),
            "4k-output" | "app-refresh" => {
                let selected = p.i;
                if op == "4k-output" {
                    pi::toggle_4k(&self.api.home)?;
                    self.info(
                        "Choose Compatibility if the picture is blank or the colours look wrong.",
                    );
                } else {
                    pi::toggle_refresh(&self.api.home)?;
                    self.apply_refresh_limit();
                    self.info(if pi::limit_refresh(&self.api.home) {
                        "Up to 60 Hz while the app is open, if supported."
                    } else {
                        "Using the desktop refresh rate."
                    });
                }
                self.stack.pop();
                self.controls();
                self.stack.last_mut().unwrap().i = selected;
            }
            "credits" => {
                let mut credits = vec![
                    row("TMDB", "Movie and TV metadata", "back", ""),
                    row("OpenSubtitles", "Subtitle downloads", "back", ""),
                    row("Slint", "User interface", "back", ""),
                    row("mpv", "Video playback", "back", ""),
                    row(
                        "Inter · The Inter Project Authors",
                        "SIL OFL 1.1",
                        "back",
                        "",
                    ),
                ];
                if self
                    .shows
                    .values()
                    .any(|s| s.source.starts_with("https://www.tvmaze.com/"))
                {
                    credits.push(row("TVmaze · CC BY-SA", "Legacy cached guides", "back", ""));
                }
                self.menu(
                    "Credits",
                    "This product uses the TMDB API but is not endorsed or certified by TMDB.",
                    credits,
                )
            }
            _ => self.back(),
        }
        Ok(())
    }
    fn save_entry(&mut self) -> Result<()> {
        let Some(e) = self.entry.take() else {
            return Ok(());
        };
        let input = e.value.into_iter().collect::<String>();
        match e.key.as_str() {
            "search" => self.search_for(input.trim().into()),
            "pair" => {
                self.api.pair(input.trim())?;
                self.stack.clear();
                self.refresh(true);
            }
            "path" => self.browse(input.trim())?,
            "movie_title" => {
                let id = self.current().context("Title unavailable")?.id;
                self.api.change(Admin::NameMovie { id, title: input })?;
                self.stack.clear();
                self.reload()?;
            }
            "match" => {
                let target = MatchTarget::for_item(self.current().context("Title unavailable")?);
                self.task(move |api| {
                    let hits = api.admin(target.search(input))?;
                    Ok(TaskResult::Matches(target, hits))
                })?;
            }
            _ => {
                let value = if e.key == "password" {
                    &input
                } else {
                    input.trim()
                };
                self.preferences = self.api.admin(Admin::Settings {
                    values: json!({(e.key):value}),
                })?;
                self.polling = None;
                self.stack.pop();
                self.providers();
                self.info(if value.is_empty() {
                    "Credential removed"
                } else {
                    "Saved on this device"
                })
            }
        }
        Ok(())
    }
    fn edit_action(&mut self, a: &str) -> Result<()> {
        let e = self.entry.as_mut().unwrap();
        match a {
            "right" => e.selected = (e.selected + 1) % 60,
            "left" => e.selected = (e.selected + 59) % 60,
            "down" => e.selected = (e.selected + 10) % 60,
            "up" => e.selected = (e.selected + 50) % 60,
            "back" => self.entry = None,
            "prev" => e.cursor = e.cursor.saturating_sub(1),
            "next" => e.cursor = (e.cursor + 1).min(e.value.len()),
            "delete" | "play" => e.delete(),
            "search" => e.shift = !e.shift,
            "menu" | "save" => self.save_entry()?,
            "ok" => match e.selected {
                50 => e.shift = !e.shift,
                51 => e.sym = !e.sym,
                52 => e.insert(" "),
                53 => e.cursor = e.cursor.saturating_sub(1),
                54 => e.cursor = (e.cursor + 1).min(e.value.len()),
                55 => e.delete(),
                56 => {
                    e.value.clear();
                    e.cursor = 0
                }
                57 => e.hide = !e.hide,
                58 => self.entry = None,
                59 => self.save_entry()?,
                i => e.insert(&e.keys()[i]),
            },
            _ => {}
        }
        Ok(())
    }
    fn act(&mut self, a: &str) -> Result<()> {
        self.note.clear();
        if a == "quit" {
            slint::quit_event_loop()?;
            return Ok(());
        }
        if self.entry.is_some() {
            return self.edit_action(a);
        }
        if a == "back" || a == "delete" {
            self.back();
            return Ok(());
        }
        if a == "menu" {
            self.stack.clear();
            self.settings();
            return Ok(());
        }
        if let Some(p) = self.stack.last_mut() {
            let len = p.rows.len();
            match a {
                "ok" => self.choose()?,
                "up" | "left" => p.i = (p.i + len - 1) % len,
                "down" | "right" => p.i = (p.i + 1) % len,
                "prev" => p.i = p.i.saturating_sub(p.page_size()),
                "next" => p.i = (p.i + p.page_size()).min(len - 1),
                _ => {}
            }
            return Ok(());
        }
        if a == "search" {
            self.edit("search", "Search", &self.search.clone(), false);
            return Ok(());
        }
        if a == "options" {
            return self.options();
        }
        if let Some(g) = &mut self.guide {
            let pos = g.season().cursor;
            match a {
                "ok" if self.focus == -3 => {
                    self.season_menu();
                    return Ok(());
                }
                "ok" if self.focus == -2 => return self.options(),
                "ok" | "play" => return self.launch(true),
                "left" | "right" if matches!(g.source, GuideSource::Series(_)) => {
                    g.change(a == "right")
                }
                "up" if pos == 0 && matches!(g.source, GuideSource::Series(_)) => {
                    self.focus = -3;
                    return Ok(());
                }
                "up" => g.select(pos.saturating_sub(1)),
                "down" if self.focus == -3 => g.select(0),
                "down" => g.select(pos + 1),
                "prev" => g.select(pos.saturating_sub(PAGE)),
                "next" => g.select(pos + PAGE),
                _ => return Ok(()),
            }
            self.focus_card();
            return Ok(());
        }
        let header = matches!(self.focus, -10 | -11);
        let browse = self.focus <= -20;
        let shelf = &self.home.shelves[self.home.active];
        let more = self.home.grid_cursor.is_none() && shelf.has_more();
        match a {
            "ok" if self.focus == -10 => self.edit("search", "Search", &self.search.clone(), false),
            "ok" if self.focus == -11 => self.settings(),
            "browse" | "play" if more && (a == "browse" || self.mode == "pad") => {
                self.home.browse_all();
                self.focus_card();
            }
            "ok" if browse => {
                self.home.browse_all();
                self.focus_card();
            }
            "ok" | "play" => self.open_selection()?,
            "up" if header => {}
            "down" if header => self.focus_card(),
            "left" | "right" if header => {
                self.focus = if self.focus == -10 { -11 } else { -10 };
            }
            "up" if self.home.grid_cursor.is_some_and(|i| i < GRID_COLUMNS) => self.focus = -10,
            "up" | "down" | "left" | "right" | "prev" | "next"
                if self.home.grid_cursor.is_some() =>
            {
                self.home.move_grid(a);
                self.focus_card();
            }
            "up" | "down" => {
                if self.home.vertical(a == "down") || a == "down" {
                    self.focus_card();
                } else {
                    self.focus = -10;
                }
            }
            "left" | "right" if browse => {
                let pos = if a == "left" {
                    shelf.preview().len() - 1
                } else {
                    0
                };
                self.home.shelves[self.home.active].cursor = pos;
                self.focus_card();
            }
            "left" | "right"
                if more
                    && ((a == "left" && shelf.cursor == 0)
                        || (a == "right" && shelf.cursor + 1 == shelf.preview().len())) =>
            {
                self.focus = -20 - self.home.active as i32;
            }
            "left" | "right" | "prev" | "next" => {
                self.home.horizontal(a);
                self.focus_card();
            }
            _ => {}
        }
        Ok(())
    }
    fn click(&mut self, i: i32, fire: bool) -> Result<()> {
        if self.player.is_some() {
            return Ok(());
        }
        self.mode = "mouse";
        if i == -100 {
            return Ok(());
        }
        if let Some(e) = self.entry.as_mut() {
            e.selected = i as usize;
        } else if let Some(p) = self.stack.last_mut() {
            p.i = (page(p.i, p.page_size()) + i as usize).min(p.rows.len() - 1);
        } else if i <= -20 {
            let r = (-20 - i) as usize;
            if !self.home.shelves.get(r).is_some_and(|s| s.has_more()) {
                return Ok(());
            }
            self.home.active = r;
            self.focus = i;
        } else if i < 0 {
            self.focus = i;
        } else if let Some(guide) = &mut self.guide {
            guide.select(page(guide.season().cursor, PAGE) + i as usize);
            self.focus_card();
        } else if let Some(cursor) = self.home.grid_cursor {
            let pos = page(cursor, GRID_PAGE) + i as usize;
            if pos >= self.home.shelves[self.home.active].items.len() {
                return Ok(());
            }
            self.home.grid_cursor = Some(pos);
            self.focus_card();
        } else {
            let columns = self.home.columns();
            let shelf = &mut self.home.shelves[self.home.active];
            let pos = shelf.start(columns) + i as usize;
            if pos >= shelf.preview().len() && !shelf.items.is_empty() {
                return Ok(());
            }
            shelf.cursor = pos;
            self.focus_card();
        }
        if fire {
            self.act("ok")?
        }
        Ok(())
    }
    fn update(&mut self, w: &Theatre, r: Result<()>) {
        if let Err(e) = r {
            self.info(format!("{e:#}"))
        }
        self.render(w)
    }
    fn home_page(&self) -> Option<usize> {
        if !self.stack.is_empty()
            || self.guide.is_some()
            || self.entry.is_some()
            || !self.search.is_empty()
            || self.home.grid_cursor.is_some()
        {
            return None;
        }
        let shelf = &self.home.shelves[self.home.active];
        Some(shelf.start(shelf.columns()))
    }
    fn input(&mut self, w: &Theatre, a: &str, mode: &'static str) {
        self.mode = mode;
        if let Some(pl) = &mut self.player {
            let _ = pl.action(a);
            return;
        }
        if a == "fullscreen" && self.player.is_none() {
            w.window().set_fullscreen(!w.window().is_fullscreen());
            return;
        }
        let previous = self.home_page();
        let result = if a == "ok" && mode == "key" && self.entry.is_some() {
            self.act("save")
        } else {
            self.act(a)
        };
        // Capture the displayed cards before render replaces the rail models.
        // Only a navigation command should start a slide, never a library refresh.
        if let (Some(from), Some(to)) = (previous, self.home_page()) {
            if from != to {
                match a {
                    "right" | "next" => w.invoke_slide_page(1),
                    "left" | "prev" => w.invoke_slide_page(-1),
                    _ => {}
                }
            }
        }
        self.update(w, result)
    }
    fn result(&mut self, result: TaskResult) -> Result<()> {
        match result {
            TaskResult::Matches(target, hits) => {
                ensure!(!hits.is_empty(), "No matches. Try a shorter title.");
                let rows = hits
                    .iter()
                    .map(|hit| {
                        row(
                            strval(hit, "title"),
                            strval(hit, "year"),
                            "apply",
                            &hit["id"],
                        )
                    })
                    .collect();
                self.menu("Choose a match", "Download artwork and description", rows);
                self.stack.last_mut().unwrap().match_target = Some(target);
                self.note.clear();
            }
            TaskResult::Message(message) => {
                self.info(message);
                self.reload()?;
            }
            TaskResult::MpvInstalled(installed) => {
                if let Some((id, resume)) = self.stack.last().and_then(|m| m.play_after_install) {
                    self.stack.pop();
                    self.play(id, resume, &installed?)?;
                } else {
                    installed?;
                    self.info("mpv is ready for playback.");
                }
            }
        }
        Ok(())
    }
    fn controller(&mut self, w: &Theatre) {
        use gilrs::{Axis, Button::*, EventType::*};
        while let Some(ev) = self.pad.as_mut().and_then(|p| p.next_event()) {
            let a = match ev.event {
                Connected => {
                    self.info("Controller connected");
                    self.mode = "pad";
                    self.render(w);
                    continue;
                }
                Disconnected => {
                    self.repeat = None;
                    self.axis = [0; 3];
                    "disconnect"
                }
                ButtonPressed(b, _) => match b {
                    South => "ok",
                    East => "back",
                    West => "play",
                    North => "search",
                    Start => "menu",
                    Select => "options",
                    LeftTrigger => "prev",
                    RightTrigger => "next",
                    DPadLeft => "left",
                    DPadRight => "right",
                    DPadUp => "up",
                    DPadDown => "down",
                    _ => continue,
                },
                ButtonReleased(_, _) => {
                    self.repeat = None;
                    continue;
                }
                AxisChanged(ax, v, _) => {
                    let (i, neg, pos) = match ax {
                        Axis::LeftStickX => (0, "left", "right"),
                        Axis::LeftStickY => (1, "down", "up"),
                        Axis::RightStickY => (2, "softer", "louder"),
                        _ => continue,
                    };
                    let sign = if v.abs() < 0.56 {
                        0
                    } else if v > 0. {
                        1
                    } else {
                        -1
                    };
                    if sign == self.axis[i] {
                        continue;
                    }
                    self.axis[i] = sign;
                    if sign == 0 {
                        self.repeat = None;
                        continue;
                    }
                    if sign > 0 {
                        pos
                    } else {
                        neg
                    }
                }
                _ => continue,
            };
            if matches!(a, "left" | "right" | "down" | "up" | "louder" | "softer") {
                self.repeat = Some((a, Instant::now() + Duration::from_millis(410)))
            }
            self.input(w, a, "pad");
            if a == "disconnect" {
                self.info("Controller disconnected");
                self.render(w);
            }
        }
        if let Some((a, due)) = self.repeat {
            if Instant::now() > due {
                self.repeat = Some((a, Instant::now() + Duration::from_millis(165)));
                self.input(w, a, "pad");
            }
        }
    }
    fn tick(&mut self, w: &Theatre) -> Result<()> {
        self.controller(w);
        if let Some(ref mut pl) = self.player {
            if let Some(ok) = pl.finished()? {
                self.player = None;
                self.note.clear();
                self.reload()?;
                if !ok {
                    self.info("Playback failed. Check the drive, file and decoder.")
                }
                self.render(w);
            }
            return Ok(());
        }
        if self.updates.poll() {
            if self.stack.last().is_some_and(|m| m.update) {
                self.update_menu();
                self.render(w);
            } else if self.entry.is_none() {
                if !matches!(self.updates.status, Status::Downloading(_)) {
                    self.info(format!(
                        "{}  ·  Settings → Check for updates",
                        self.updates.detail()
                    ));
                    self.render(w);
                } else if self
                    .stack
                    .last()
                    .is_some_and(|m| m.rows.iter().any(|r| r.2 == "updates"))
                {
                    self.render(w);
                }
            }
        }
        if let Some(done) = self.pending.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.pending = None;
            self.result(done?)?;
            self.render(w)
        }
        if !self.note.is_empty() && Instant::now() > self.until {
            self.note.clear();
            w.set_note("".into())
        }
        if let Some(result) = self.polling.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.polling = None;
            let update = result?;
            let was_active = self.scan.state.active();
            let changed = update.scan.as_ref().is_some_and(|s| s != &self.scan.state);
            if let Some(scan) = update.scan {
                self.scan.update(scan);
            }
            if let Some(snapshot) = update.library {
                self.apply(snapshot);
                self.render(w);
            } else if changed && (was_active != self.scan.state.active() || self.scan_menu()) {
                self.render(w);
            } else if changed {
                self.render_scan(w);
            }
        }
        if self.scan.expire() {
            self.render_scan(w);
        }
        if self.artwork.poll() {
            self.render(w);
        }
        let interval = if self.api.remote {
            5000
        } else if self.scan.state.queued {
            400
        } else {
            1400
        };
        if self.last_poll.elapsed() > Duration::from_millis(interval)
            && (self.stack.is_empty() || self.scan_menu())
            && self.entry.is_none()
            && self.api.auth().is_ok()
        {
            self.refresh(false)
        }
        Ok(())
    }
}
pub fn run(api: Api, fullscreen: bool) -> Result<()> {
    pi::select_renderer()?;
    let w = Theatre::new().map_err(|e| anyhow::anyhow!("{e}"))?;
    pi::report_renderer(w.window());
    let mut app = Ui {
        artwork: Artwork::new(api.clone()),
        api,
        preferences: Value::Null,
        status: String::new(),
        scan: Scan::default(),
        updates: Updates::default(),
        polling: None,
        all: Vec::new(),
        shows: HashMap::new(),
        home: Home::build(&[], &HashMap::new(), ""),
        guide: None,
        search: String::new(),
        focus: 0,
        stack: Vec::new(),
        entry: None,
        player: None,
        #[cfg(target_os = "linux")]
        refresh_limit: None,
        note: String::new(),
        until: Instant::now(),
        mode: "key",
        changed: None,
        last_poll: Instant::now(),
        pending: None,
        pad: gilrs::Gilrs::new().ok(),
        repeat: None,
        last_wheel: None,
        axis: [0; 3],
    };
    if app.pad.as_ref().is_some_and(|p| p.gamepads().count() > 0) {
        app.mode = "pad"
    }
    if app.api.remote {
        if app.api.auth().is_err() {
            app.edit("pair", "Library token", "", true)
        } else {
            app.refresh(true);
        }
    } else {
        // Wait for an authenticated library response on desktop sign-in.
        // A listening socket alone cannot tell us whether the service is ready.
        let deadline = Instant::now() + Duration::from_secs(4);
        while let Err(err) = app.reload() {
            if Instant::now() >= deadline {
                return Err(err.context("Start simple-media-server before the local client"));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    app.apply_refresh_limit();
    app.render(&w);
    let shared = Rc::new(RefCell::new(app));
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_action(move |key| {
        if let Some(w) = weak.upgrade() {
            state.borrow_mut().input(&w, key.as_str(), "key")
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_wheel(move |direction| {
        if let Some(w) = weak.upgrade() {
            let mut u = state.borrow_mut();
            // Coalesce trackpad bursts, but let a reversal interrupt the slide.
            if u.last_wheel.as_ref().is_some_and(|(previous, when)| {
                previous == &direction && when.elapsed() < Duration::from_millis(220)
            }) {
                return;
            }
            u.focus_card();
            u.input(&w, direction.as_str(), "mouse");
            u.last_wheel = Some((direction, Instant::now()));
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_pasted(move |text| {
        if let Some(w) = weak.upgrade() {
            let mut u = state.borrow_mut();
            if let Some(entry) = u.entry.as_mut() {
                let result = entry.paste(&text);
                u.note.clear();
                u.update(&w, result);
            }
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_typed(move |s| {
        if let Some(w) = weak.upgrade() {
            let mut u = state.borrow_mut();
            if let Some(e) = u.entry.as_mut() {
                e.insert(&s);
                u.render(&w)
            } else {
                let a = match s.as_str() {
                    // Some window managers leave keyboard focus on Slint during playback.
                    "s" | "S" if u.player.is_some() => "subs",
                    "a" | "A" if u.player.is_some() => "audio",
                    " " if u.player.is_some() => "toggle-pause",
                    " " => "play",
                    "/" => "search",
                    "i" | "I" => "options",
                    "g" | "G" => "browse",
                    "s" | "S" => "menu",
                    _ => return,
                };
                u.input(&w, a, "key")
            }
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_hit(move |i| {
        if let Some(w) = weak.upgrade() {
            let mut u = state.borrow_mut();
            let r = u.click(i, true);
            u.update(&w, r)
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_switch_shelf(move |index| {
        if let Some(w) = weak.upgrade() {
            let mut u = state.borrow_mut();
            let index = index as usize;
            if u.home
                .shelves
                .get(index)
                .is_some_and(|s| !s.items.is_empty())
            {
                u.home.active = index;
                u.mode = "mouse";
                u.focus_card();
                u.render(&w);
            }
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_page_shelf(move |next| {
        if let Some(w) = weak.upgrade() {
            let mut u = state.borrow_mut();
            let single_step = u.home.grid_cursor.is_none()
                && u.home.shelves[u.home.active].preview().len() <= u.home.columns();
            let action = match (single_step, next) {
                (true, true) => "right",
                (true, false) => "left",
                (false, true) => "next",
                (false, false) => "prev",
            };
            u.focus_card();
            u.input(&w, action, "mouse");
        }
    });
    let state = shared.clone();
    let weak = w.as_weak();
    w.on_hover(move |i| {
        if let Some(w) = weak.upgrade() {
            w.set_pointer(true);
            if i == -100 {
                return;
            }
            if i != w.get_focus_index() {
                let mut u = state.borrow_mut();
                let r = u.click(i, false);
                u.update(&w, r)
            }
        }
    });
    let timer = Timer::default();
    let weak = w.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(28), move || {
        if let Some(w) = weak.upgrade() {
            let mut u = shared.borrow_mut();
            if let Err(e) = u.tick(&w) {
                u.info(e);
                u.render(&w)
            }
        }
    });
    w.window().set_fullscreen(fullscreen);
    w.run().map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_updates_reuse_the_page_but_leave_sliding_pages_intact() {
        let mut rail = Rail {
            columns: 2,
            ..Default::default()
        };
        let cards = || vec![empty("First", ""), empty("Second", "")];
        update_cards(None, &mut rail, cards());
        let page = rail.cards.clone();
        rail.cursor = 1;
        update_cards(Some(rail.clone()), &mut rail, cards());
        assert_eq!(rail.cards, page);

        let mut changed = cards();
        changed[1].progress = 0.5;
        update_cards(Some(rail.clone()), &mut rail, changed);
        assert_eq!(page.row_data(1).unwrap().progress, 0.5);

        let previous = rail.clone();
        rail.start = 2;
        update_cards(
            Some(previous),
            &mut rail,
            vec![empty("Third", ""), empty("Fourth", "")],
        );
        assert_ne!(rail.cards, page);
        assert_eq!(page.row_data(0).unwrap().label, "First");
        assert_eq!(rail.cards.row_data(0).unwrap().label, "Third");
    }

    #[test]
    fn manual_matches_use_the_original_movie_or_series() {
        let mut item = MediaItem {
            id: 11,
            ..Default::default()
        };
        let movie = MatchTarget::for_item(&item);
        item.episode = Some(simple_media_shared::Episode {
            series: "orbit-2002".into(),
            season: 1,
            number: 3,
            through: 0,
            verified: false,
        });
        let series = MatchTarget::for_item(&item);
        assert!(matches!(movie.search("Orbit".into()), Admin::Search {title} if title == "Orbit"));
        assert!(
            matches!(series.search("Orbit".into()), Admin::FindShow {title} if title == "Orbit")
        );
        assert!(matches!(
            movie.apply(52).0,
            Admin::Apply { id: 11, tmdb: 52 }
        ));
        assert!(
            matches!(series.apply(63).0, Admin::MatchShow {series, provider_id: 63} if series == "orbit-2002")
        );
    }

    #[test]
    fn gamepad_keyboard() {
        let mut e = Entry {
            key: "password".into(),
            title: "Password".into(),
            value: vec![],
            cursor: 0,
            shift: false,
            sym: false,
            hide: true,
            selected: 0,
        };
        let mut text = String::new();
        for sym in [false, true] {
            for shift in [false, true] {
                e.sym = sym;
                e.shift = shift;
                let keys = e.keys();
                assert_eq!(keys.len(), 60);
                assert_eq!(keys[59], "Done");
                text.push_str(&keys[..50].join(""));
            }
        }
        for c in '!'..='~' {
            assert!(text.contains(c), "missing {c}")
        }
        e.insert("abc");
        e.cursor = 2;
        e.delete();
        e.insert("Z");
        assert_eq!(e.value.iter().collect::<String>(), "aZc");
    }
}

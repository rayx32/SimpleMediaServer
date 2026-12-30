use crate::catalog::{self, Guide, Home, Section, GRID_COLUMNS, GRID_PAGE, PAGE};
use crate::{api::Api, art::Artwork, player::Player, Rail, Theatre, Tile};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use simple_media_shared::Show;
use simple_media_shared::{Admin, Library, MediaItem, SECRET_KEYS};
use slint::{ComponentHandle, Image, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::collections::HashMap;
use std::{
    cell::RefCell,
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
fn progress(m: &MediaItem) -> f32 {
    (m.pos / m.duration.max(1.)).clamp(0., 1.) as f32
}
fn clock(s: f64) -> String {
    let n = s as i64;
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}
struct Menu {
    title: String,
    desc: String,
    rows: Vec<Row>,
    synopsis: String,
    i: usize,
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
fn strval<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
struct Ui {
    api: Api,
    artwork: Artwork,
    preferences: Value,
    status: String,
    polling: Option<mpsc::Receiver<Result<Option<Library>>>>,
    all: Vec<MediaItem>,
    shows: HashMap<String, Show>,
    home: Home,
    guide: Option<Guide>,
    search: String,
    focus: i32,
    stack: Vec<Menu>,
    entry: Option<Entry>,
    player: Option<Player>,
    note: String,
    until: Instant,
    mode: &'static str,
    changed: Option<u64>,
    last_poll: Instant,
    pending: Option<mpsc::Receiver<Result<Value>>>,
    pad: Option<gilrs::Gilrs>,
    repeat: Option<(&'static str, Instant)>,
    axis: [i8; 3],
}
impl Ui {
    fn info(&mut self, t: impl ToString) {
        self.note = t.to_string();
        self.until = Instant::now() + Duration::from_secs(5)
    }
    fn menu(&mut self, t: &str, d: &str, rows: Vec<Row>) {
        self.stack.push(Menu {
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
        if self.stack.pop().is_some() {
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
        let active = guide.active;
        let rows = guide
            .seasons
            .iter()
            .map(|s| {
                let count = s
                    .items
                    .iter()
                    .map(|&i| {
                        let e = self.all[i].episode.as_ref().unwrap();
                        1 + (e.through - e.number).max(0) as usize
                    })
                    .sum();
                row(
                    catalog::season_label(s.number),
                    catalog::count(count, if s.number < 0 { "video" } else { "episode" }),
                    "season",
                    s.number,
                )
            })
            .collect();
        let show = self
            .shows
            .get(&guide.series)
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
        if let Some(snapshot) = self.api.library(None)? {
            self.apply(snapshot);
        }
        Ok(())
    }
    fn refresh(&mut self, force: bool) {
        if !force && self.polling.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.polling = Some(rx);
        let api = self.api.clone();
        let since = if force { None } else { self.changed };
        self.last_poll = Instant::now();
        thread::spawn(move || {
            let _ = tx.send(api.library(since));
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
    fn art(&self, m: &MediaItem) -> Option<Image> {
        let m = self.cover(m);
        let key = if m.backdrop {
            "backdrop"
        } else if m.poster {
            "poster"
        } else {
            return None;
        };
        self.artwork.image(m.id, m.rev, key)
    }
    fn render(&self, w: &Theatre) {
        w.set_note(if self.until > Instant::now() {
            self.note.clone().into()
        } else {
            SharedString::new()
        });
        w.set_pointer(self.mode == "mouse");
        w.set_has_art(false);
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
            w.set_summary(p.synopsis.clone().into());
            w.set_meta(p.desc.clone().into());
            w.set_focus_index((p.i % 6) as i32);
            tiles = p
                .rows
                .iter()
                .skip(page(p.i, 6))
                .take(6)
                .map(|r| empty(&r.0, &r.1))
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
        w.set_tiles(ModelRc::new(VecModel::from(tiles)));
    }
    fn render_library(&self, w: &Theatre) -> Vec<Tile> {
        w.set_focus_index(self.focus);
        w.set_gamepad(self.mode == "pad");
        if let Some(guide) = &self.guide {
            return self.render_episodes(w, guide);
        }
        w.set_screen("home".into());
        w.set_searching(!self.search.is_empty());
        let grid = self.home.grid_cursor;
        w.set_grid(grid.is_some());
        let columns = self.home.columns();
        w.set_columns(columns as i32);
        let shelf = &self.home.shelves[self.home.active];
        let recent = shelf.section == Section::Recent;
        let featured = grid.is_none() && self.search.is_empty();
        if featured {
            self.render_feature(w, recent);
            w.set_section_counts(ModelRc::new(VecModel::from(
                self.home
                    .shelves
                    .iter()
                    .map(|s| s.items.len() as i32)
                    .collect::<Vec<_>>(),
            )));
        }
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
        w.set_rail(Rail {
            label: label.into(),
            section: self.home.active as i32,
            total: items.len() as i32,
            full_count: shelf.items.len() as i32,
            start: start as i32,
            cursor: grid.unwrap_or(shelf.cursor) as i32,
            cards: ModelRc::new(VecModel::from(cards)),
        });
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
    fn render_feature(&self, w: &Theatre, recent: bool) {
        let Some(m) = self.current() else {
            w.set_heading("Your library".into());
            w.set_meta("".into());
            w.set_summary(
                if self.api.remote {
                    "Connect to your server to see your movies and shows."
                } else {
                    "Add a movie or TV folder to start building your library."
                }
                .into(),
            );
            return;
        };
        if let Some(image) = self.art(m) {
            w.set_backdrop(image);
            w.set_has_art(true);
        }
        let mut heading = &m.title;
        let mut summary = &m.overview;
        let mut meta = vec![];
        if let Some(episode) = &m.episode {
            if let Some(show) = self.shows.get(&episode.series) {
                heading = &show.title;
                if recent {
                    meta.push(if episode.season < 0 {
                        catalog::season_label(episode.season)
                    } else {
                        format!("S{} E{}", episode.season, catalog::episode_label(episode))
                    });
                    meta.push(m.title.clone());
                    if summary.is_empty() {
                        summary = &show.overview;
                    }
                } else {
                    summary = &show.overview;
                    meta.push(show.year.clone());
                    if let Some(&n) = self.home.seasons.get(&episode.series) {
                        meta.push(catalog::count(n, "season"));
                    }
                    if let Some(&n) = self.home.episode_counts.get(&episode.series) {
                        meta.push(catalog::count(n, "episode"));
                    }
                    meta.push(show.genres.clone());
                }
            }
        } else {
            meta.push(m.year.clone());
            if m.duration > 0. {
                meta.push(format!("{} min", (m.duration / 60.).round() as u32));
            }
            if m.height > 0 {
                meta.push(if m.width >= 3800 {
                    "4K".into()
                } else {
                    format!("{}p", m.height)
                });
            }
        }
        if !m.online {
            meta.push("Offline".into());
        } else if (recent || m.episode.is_none()) && m.pos >= 1. {
            meta.push(format!("Resume at {}", clock(m.pos)));
        }
        meta.retain(|s| !s.is_empty());
        w.set_heading(heading.as_str().into());
        w.set_summary(summary.as_str().into());
        w.set_meta(meta.join("   ·   ").into());
    }
    fn card(&self, m: &MediaItem, recent: bool, poster: bool) -> Tile {
        let mut label = m.title.clone();
        let mut details = vec![];
        if let Some(e) = &m.episode {
            if let Some(show) = self.shows.get(&e.series) {
                label = show.title.clone();
                if !recent {
                    details.push(show.year.clone());
                }
            }
            if recent {
                details.push(if e.season < 0 {
                    catalog::season_label(e.season)
                } else {
                    format!("S{} E{}", e.season, catalog::episode_label(e))
                });
                details.push(m.title.clone());
            } else if let Some(&n) = self.home.seasons.get(&e.series) {
                details.push(catalog::count(n, "season"));
            }
        } else {
            details.push(m.year.clone());
            if m.duration > 0. {
                details.push(format!("{} min", (m.duration / 60.).round() as u32));
            }
        }
        details.retain(|s| !s.is_empty());
        let cover = self.cover(m);
        let pic = if poster && cover.poster {
            self.artwork.image(cover.id, cover.rev, "poster")
        } else if recent && m.episode.as_ref().is_some_and(|e| e.verified) {
            self.artwork
                .image(m.id, m.rev, "still")
                .or_else(|| self.art(m))
        } else {
            self.art(m)
        };
        Tile {
            label: label.into(),
            detail: details.join("  ·  ").into(),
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
    fn render_episodes(&self, w: &Theatre, guide: &Guide) -> Vec<Tile> {
        let season = guide.season();
        let m = &self.all[guide.current()];
        let e = m.episode.as_ref().unwrap();
        w.set_screen("episodes".into());
        w.set_section(
            self.shows
                .get(&guide.series)
                .map_or("TV", |s| &s.title)
                .into(),
        );
        w.set_season(catalog::season_label(season.number).into());
        w.set_counter(format!("{}  /  {}", season.cursor + 1, season.items.len()).into());
        w.set_has_still(false);
        if let Some(img) = self.art(m) {
            w.set_backdrop(img);
            w.set_has_art(true)
        }
        if e.verified {
            if let Some(img) = self.artwork.image(m.id, m.rev, "still") {
                w.set_still(img);
                w.set_has_still(true);
            }
        }
        let mut labels = vec![if e.season >= 0 {
            format!("Episode {}", catalog::episode_label(e))
        } else {
            catalog::season_label(e.season)
        }];
        if m.duration > 0. {
            labels.push(format!("{} min", (m.duration / 60.).round() as u32));
        }
        if m.height > 0 {
            labels.push(if m.width >= 3800 {
                "4K".into()
            } else {
                format!("{}p", m.height)
            })
        }
        if m.watched {
            labels.push("Watched".into())
        }
        if !m.online {
            labels.push("Offline".into())
        }
        w.set_heading(m.title.clone().into());
        w.set_meta(labels.join("   ·   ").into());
        w.set_summary(m.overview.clone().into());
        w.set_primary(if !m.online {
            "Check drive".into()
        } else if m.pos >= 1. {
            format!("Resume {}", clock(m.pos)).into()
        } else {
            "Play".into()
        });
        w.set_footer(if self.mode=="pad" {
            "A   Play / Resume       ← →   Season       View   Options       B   Back       LB / RB   Page"
        } else {
            "Enter   Play / Resume       ← →   Season       I   Options       Esc   Back       PgUp / PgDn   Page"
        }.into());
        season
            .items
            .iter()
            .skip(page(season.cursor, PAGE))
            .take(PAGE)
            .map(|&i| {
                let item = &self.all[i];
                let detail = if !item.online {
                    "Offline".into()
                } else if item.watched {
                    "Watched".into()
                } else if item.duration > 0. {
                    format!("{} min", (item.duration / 60.).round() as u32)
                } else {
                    String::new()
                };
                Tile {
                    label: item.title.clone().into(),
                    detail: detail.into(),
                    number: catalog::episode_label(item.episode.as_ref().unwrap()).into(),
                    progress: progress(item),
                    ..Default::default()
                }
            })
            .collect()
    }
    fn settings(&mut self) {
        if self.api.remote {
            self.menu(
                "Remote library",
                "Connected through a local SSH forward",
                vec![
                    row("Refresh library", "Sync", "remote", ""),
                    row("Library token", "Replace", "pair", ""),
                    row("Playback & controls", "Inputs and shortcuts", "help", ""),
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
        let status = self.status.clone();
        self.menu(
            "Libraries",
            if status.is_empty() {
                "Choose a folder to manage it."
            } else {
                &status
            },
            rows,
        );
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
                    "TV guides and artwork",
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
                    options.push(row("Identify series", "TVmaze", "type", "showmatch"));
                }
                options.push(row("Back", "", "back", ""));
                let source = if show.source.is_empty() {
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
        let subtitle = if self.api.remote {
            options.push(row("Refresh library", "Sync", "remote", ""));
            "Network stream".to_string()
        } else {
            if let Some(e) = &m.episode {
                options.push(row(
                    "Choose correct episode",
                    "TVmaze",
                    "identify",
                    e.series.clone(),
                ));
            } else {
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
                    catalog::season_label(e.season)
                )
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
        self.player = Some(Player::start(&self.api, m.id, resume)?);
        self.stack.clear();
        self.info("Starting playback…");
        Ok(())
    }
    fn task(&mut self, job: impl FnOnce(&Api) -> Result<Value> + Send + 'static) -> Result<()> {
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
                self.info("Folder added. Scanning in the background…");
            }
            "scan" => {
                self.api.change(Admin::Scan)?;
                self.info("Scan queued");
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
                        row("Scan library", "Rescan", "scan", ""),
                        row("Remove folder", "Keep files on disk", "confirm", s),
                    ],
                )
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
            "applyshow" => {
                let (key, id) = s.rsplit_once('/').context("No match")?;
                let series = key.to_string();
                let provider_id = id.parse()?;
                self.task(move |api| {
                    api.change(Admin::MatchShow {
                        series,
                        provider_id,
                    })?;
                    Ok(json!({"message":"Series and episode guide updated"}))
                })?;
                self.stack.clear();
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
            "watched" => {
                self.api.change(Admin::ToggleWatched { id: s.parse()? })?;
                self.stack.pop();
                self.reload()?
            }
            "type" => {
                let val = if s == "showmatch" {
                    self.current()
                        .and_then(|m| m.episode.as_ref())
                        .and_then(|e| self.shows.get(&e.series))
                        .map(|s| s.title.clone())
                        .unwrap_or_default()
                } else if s == "match" || s == "movie_title" {
                    self.current().map(|m| m.title.clone()).unwrap_or_default()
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
                Ok(json!({"message":"Connection successful"}))
            })?,
            "apply" => {
                let (a, b) = s.split_once('/').context("No match")?;
                let id = a.parse::<i64>()?;
                let tid = b.parse::<i64>()?;
                self.task(move |api| {
                    api.change(Admin::Apply { id, tmdb: tid })?;
                    Ok(json!({"message":"Artwork and description updated"}))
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
            "help" => self.menu(
                "Controls",
                "Press B or Escape to return",
                vec![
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
                ],
            ),
            "credits" => self.menu(
                "Credits",
                "This product uses the TMDB API but is not endorsed or certified by TMDB.",
                vec![
                    row("TMDB", "Movie metadata", "back", ""),
                    row("TVmaze · CC BY-SA", "www.tvmaze.com", "back", ""),
                    row("OpenSubtitles", "Subtitle downloads", "back", ""),
                    row("Slint", "User interface", "back", ""),
                    row("mpv", "Video playback", "back", ""),
                    row(
                        "Inter · The Inter Project Authors",
                        "SIL OFL 1.1",
                        "back",
                        "",
                    ),
                ],
            ),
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
            "showmatch" => {
                let key = self
                    .current()
                    .and_then(|m| m.episode.as_ref())
                    .context("No series")?
                    .series
                    .clone();
                self.task(move|api|Ok(json!({"series":key,"matches":api.admin::<Value>(Admin::FindShow{title:input})?})))?;
            }
            "match" => {
                let id = self.current().context("Title unavailable")?.id;
                self.task(move |api| {
                    Ok(json!({"id":id,"matches":api.admin::<Value>(Admin::Search{title:input})?}))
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
                "prev" => p.i = p.i.saturating_sub(6),
                "next" => p.i = (p.i + 6).min(len - 1),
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
                "left" | "right" => g.change(a == "right"),
                "up" if pos == 0 => {
                    self.focus = -3;
                    return Ok(());
                }
                "up" => g.select(pos - 1),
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
            p.i = (page(p.i, 6) + i as usize).min(p.rows.len() - 1);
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
        let result = if a == "ok" && mode == "key" && self.entry.is_some() {
            self.act("save")
        } else {
            self.act(a)
        };
        self.update(w, result)
    }
    fn result(&mut self, v: Value) -> Result<()> {
        if let Some(matches) = v["matches"].as_array() {
            ensure!(!matches.is_empty(), "No matches. Try a shorter title.");
            let show = v["series"].as_str();
            let rows = matches
                .iter()
                .map(|item| {
                    row(
                        strval(item, "title"),
                        strval(item, "year"),
                        if show.is_some() { "applyshow" } else { "apply" },
                        if let Some(k) = show {
                            format!("{k}/{}", item["id"])
                        } else {
                            format!("{}/{}", v["id"], item["id"])
                        },
                    )
                })
                .collect();
            self.menu("Choose a match", "Download artwork and description", rows);
            self.note.clear()
        } else {
            self.info(strval(&v, "message"));
            self.reload()?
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
            if let Some(snapshot) = result? {
                self.apply(snapshot);
                self.render(w);
            }
        }
        if self.artwork.poll() {
            self.render(w);
        }
        if self.last_poll.elapsed()
            > Duration::from_millis(if self.api.remote { 5000 } else { 1400 })
            && self.stack.is_empty()
            && self.entry.is_none()
            && self.api.auth().is_ok()
        {
            self.refresh(false)
        }
        Ok(())
    }
}
pub fn run(api: Api, fullscreen: bool) -> Result<()> {
    let w = Theatre::new().map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut app = Ui {
        artwork: Artwork::new(api.clone()),
        api,
        preferences: Value::Null,
        status: String::new(),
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
        note: String::new(),
        until: Instant::now(),
        mode: "key",
        changed: None,
        last_poll: Instant::now(),
        pending: None,
        pad: gilrs::Gilrs::new().ok(),
        repeat: None,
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

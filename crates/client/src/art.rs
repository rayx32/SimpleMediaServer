//! Decode artwork for the visible titles off the Slint thread.
use crate::api::Api;
use image::{ImageReader, Limits};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    path::Path,
    sync::mpsc,
    thread,
};

type Key = (i64, i64, &'static str);
type Pixels = SharedPixelBuffer<Rgb8Pixel>;

pub enum ArtworkState {
    Loading,
    Missing,
    Ready(Image),
}

impl ArtworkState {
    pub fn image(self) -> Option<Image> {
        match self {
            Self::Ready(image) => Some(image),
            _ => None,
        }
    }
}

// 14 posters, 4 episode stills and their fallbacks, a backdrop and at most
// one upcoming page. Keep them together so preloading cannot evict visible art.
const CAPACITY: usize = 32;
fn thumbnail(path: &Path, kind: &str) -> Option<Pixels> {
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let (width, height) = if kind == "backdrop" {
        (1024, 576)
    } else {
        (768, 512)
    };
    let image = if image.width() > width || image.height() > height {
        image.thumbnail(width, height)
    } else {
        image
    };
    let rgb = image.into_rgb8();
    Some(Pixels::clone_from_slice(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
    ))
}

pub struct Artwork {
    cached: RefCell<VecDeque<(Key, Option<Image>)>>,
    pending: RefCell<HashSet<Key>>,
    request: mpsc::SyncSender<Key>,
    ready: mpsc::Receiver<(Key, Option<Pixels>)>,
}
impl Artwork {
    pub fn new(api: Api) -> Self {
        // Each result triggers a render that requests the current selection
        // first. Keep just one request ahead of the decoder so old pages can't
        // hold up the latest backdrop or episode still during fast navigation.
        let (request, rx) = mpsc::sync_channel::<Key>(1);
        let (tx, ready) = mpsc::sync_channel(2);
        thread::spawn(move || {
            for key in rx {
                let pixels = api
                    .art(key.0, key.1, key.2)
                    .ok()
                    .and_then(|path| thumbnail(&path, key.2));
                if tx.send((key, pixels)).is_err() {
                    break;
                }
            }
        });
        Self {
            cached: RefCell::default(),
            pending: RefCell::default(),
            request,
            ready,
        }
    }
    pub fn load(&self, id: i64, revision: i64, kind: &'static str) -> ArtworkState {
        let key = (id, revision, kind);
        let mut cache = self.cached.borrow_mut();
        if let Some(i) = cache.iter().position(|entry| entry.0 == key) {
            let entry = cache.remove(i).unwrap();
            cache.push_front(entry);
            return cache[0]
                .1
                .clone()
                .map_or(ArtworkState::Missing, ArtworkState::Ready);
        }
        let mut pending = self.pending.borrow_mut();
        if !pending.contains(&key) && self.request.try_send(key).is_ok() {
            pending.insert(key);
        }
        ArtworkState::Loading
    }
    pub fn idle(&self) -> bool {
        self.pending.borrow().is_empty()
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let cache = self.cached.get_mut();
        for (key, pixels) in self.ready.try_iter() {
            self.pending.get_mut().remove(&key);
            cache.push_front((key, pixels.map(Image::from_rgb8)));
            cache.truncate(CAPACITY);
            changed = true;
        }
        changed
    }
    pub fn retry_missing(&mut self) {
        self.cached.get_mut().retain(|entry| entry.1.is_some());
    }
}

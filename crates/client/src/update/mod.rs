//! User-initiated GitHub updates, independent of library and playback tasks.
mod github;
mod install;

use anyhow::Result;
use install::{Offer, Prepared};
use std::{sync::mpsc, thread};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Offer),
    Downloading(u64),
    Installed(String),
    Failed(String),
}

enum Event {
    Checked(Option<Offer>),
    Progress(u64),
    Ready(Prepared),
}

#[derive(Default)]
pub struct Updates {
    pub status: Status,
    rx: Option<mpsc::Receiver<Result<Event>>>,
}

impl Updates {
    pub fn detail(&self) -> String {
        match &self.status {
            Status::Idle => format!("GitHub  ·  v{VERSION}"),
            Status::Checking => "Checking GitHub…".into(),
            Status::Current => format!("Up to date  ·  v{VERSION}"),
            Status::Available(offer) => format!("{} available", offer.tag),
            Status::Downloading(100) => "Verifying update…".into(),
            Status::Downloading(n) => format!("Downloading  ·  {n}%"),
            Status::Installed(tag) => format!("{tag} installed"),
            Status::Failed(_) => "Update failed  ·  Retry".into(),
        }
    }

    pub fn check(&mut self, remote: bool) {
        if !matches!(
            self.status,
            Status::Idle | Status::Current | Status::Failed(_)
        ) {
            return;
        }
        self.status = Status::Checking;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let result = github::latest().and_then(|release| {
                if release.newer_than(VERSION)? {
                    Ok(Event::Checked(Some(Offer::for_device(release, remote)?)))
                } else {
                    Ok(Event::Checked(None))
                }
            });
            let _ = tx.send(result);
        });
    }

    pub fn dismiss(&mut self) {
        if matches!(self.status, Status::Available(_)) {
            self.status = Status::Idle;
        }
    }

    pub fn approve(&mut self) {
        let status = std::mem::take(&mut self.status);
        let Status::Available(offer) = status else {
            self.status = status;
            return;
        };
        self.status = Status::Downloading(0);
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let size = offer.size;
            let mut last = 0;
            let prepared = offer.prepare(|bytes| {
                let pct = bytes * 100 / size;
                if pct != last {
                    tx.send(Ok(Event::Progress(pct)))?;
                    last = pct;
                }
                Ok(())
            });
            let _ = tx.send(prepared.map(Event::Ready));
        });
    }

    // Never call during playback. Drain progress messages together on return.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let mut changed = false;
        loop {
            let event = match rx.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => return changed,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Update interrupted. Try again."))
                }
            };
            changed = true;
            self.status = match event {
                Ok(Event::Progress(n)) => {
                    self.status = Status::Downloading(n);
                    continue;
                }
                Ok(Event::Checked(None)) => Status::Current,
                Ok(Event::Checked(Some(offer))) => Status::Available(offer),
                Ok(Event::Ready(prepared)) => match prepared.apply() {
                    Ok(tag) => Status::Installed(tag),
                    Err(err) => Status::Failed(err.to_string()),
                },
                Err(err) => Status::Failed(err.to_string()),
            };
            self.rx = None;
            return true;
        }
    }
}

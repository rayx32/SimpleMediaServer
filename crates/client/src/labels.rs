//! Library text shared by Home cards, the featured title and video guides.
use crate::catalog::{self, Home};
use simple_media_shared::{Episode, MediaItem, Show};

pub fn season_label(season: i64) -> String {
    match season {
        -2 => "Unmatched".into(),
        -1 => "Extras".into(),
        0 => "Specials".into(),
        n => format!("Season {n}"),
    }
}
pub fn episode_label(e: &Episode) -> String {
    if e.season == -1 && e.number == 0 {
        String::new()
    } else if e.season == -1 {
        format!("S{}", e.number)
    } else if e.season < 0 {
        "?".into()
    } else if e.through > e.number {
        format!("{:02}–{:02}", e.number, e.through)
    } else {
        format!("{:02}", e.number)
    }
}
pub fn count(n: usize, label: &str) -> String {
    format!("{n} {label}{}", if n == 1 { "" } else { "s" })
}
pub fn progress(m: &MediaItem) -> f32 {
    (m.pos / m.duration.max(1.)).clamp(0., 1.) as f32
}
pub fn clock(s: f64) -> String {
    let n = s as i64;
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}

pub fn duration(m: &MediaItem) -> Option<String> {
    (m.duration > 0.).then(|| {
        if m.movie_extra.is_some() {
            clock(m.duration.round())
        } else {
            format!("{} min", (m.duration / 60.).round() as u32)
        }
    })
}

fn resolution(m: &MediaItem) -> Option<String> {
    (m.height > 0).then(|| {
        if m.width >= 3800 {
            "4K".into()
        } else {
            format!("{}p", m.height)
        }
    })
}

pub enum Layout {
    Feature,
    Card,
}

pub struct HomeText<'a> {
    pub title: &'a str,
    pub summary: &'a str,
    pub details: String,
}

pub fn home<'a>(
    home: &Home,
    m: &'a MediaItem,
    show: Option<&'a Show>,
    recent: bool,
    layout: Layout,
) -> HomeText<'a> {
    let feature = matches!(layout, Layout::Feature);
    let mut details = vec![];
    let summary = match show {
        Some(s) if !recent || m.overview.is_empty() => &s.overview,
        _ => &m.overview,
    };
    match &m.episode {
        None => {
            details.push(m.year.clone());
            details.extend(duration(m));
            if feature {
                details.extend(resolution(m));
                if let Some(&n) = home.extra_counts.get(&m.id) {
                    details.push(format!("{} in Options", count(n, "extra")));
                }
            }
        }
        // Only cards display episode details before the show arrives.
        Some(_) if feature && show.is_none() => {}
        Some(e) if recent => {
            details.push(if e.season < 0 {
                season_label(e.season)
            } else {
                format!("S{} E{}", e.season, episode_label(e))
            });
            details.push(m.title.clone());
        }
        Some(e) => {
            details.extend(show.map(|s| s.year.clone()));
            if let Some(&n) = home.seasons.get(&e.series) {
                details.push(count(n, "season"));
            }
            if feature {
                if let Some(&n) = home.episode_counts.get(&e.series) {
                    details.push(count(n, "episode"));
                }
                details.extend(show.map(|s| s.genres.clone()));
            }
        }
    }
    if feature {
        if !m.online {
            details.push("Offline".into());
        } else if (recent || m.episode.is_none()) && m.pos >= 1. {
            details.push(format!("Resume at {}", clock(m.pos)));
        }
    }
    details.retain(|s| !s.is_empty());
    HomeText {
        title: catalog::title(m, show),
        summary,
        details: details.join(if feature { "   ·   " } else { "  ·  " }),
    }
}

pub fn guide(m: &MediaItem, season: i64) -> String {
    let mut labels = vec![if let Some(extra) = &m.movie_extra {
        extra.category.clone()
    } else if let Some(e) = m.episode.as_ref().filter(|e| e.season >= 0) {
        format!("Episode {}", episode_label(e))
    } else {
        season_label(season)
    }];
    labels.extend(duration(m));
    labels.extend(resolution(m));
    if m.watched {
        labels.push("Watched".into());
    }
    if !m.online {
        labels.push("Offline".into());
    }
    labels.join("   ·   ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_media_shared::MovieExtra;
    use std::collections::HashMap;

    #[test]
    fn movie_cards_and_features_share_title_and_running_time() {
        let movie = MediaItem {
            id: 1,
            kind: "Movies".into(),
            title: "Orbit".into(),
            year: "2025".into(),
            duration: 5401.,
            pos: 3661.,
            width: 3840,
            height: 2160,
            online: true,
            ..Default::default()
        };
        let extra = MediaItem {
            movie_extra: Some(MovieExtra {
                movie: 1,
                category: "Featurette".into(),
            }),
            duration: 63.6,
            height: 720,
            watched: true,
            ..Default::default()
        };
        let items = [movie, extra];
        let library = Home::build(&items, &HashMap::new(), "");
        let card = home(&library, &items[0], None, false, Layout::Card);
        let feature = home(&library, &items[0], None, false, Layout::Feature);
        assert_eq!(card.title, "Orbit");
        assert_eq!(feature.title, card.title);
        assert_eq!(card.details, "2025  ·  90 min");
        assert_eq!(
            feature.details,
            "2025   ·   90 min   ·   4K   ·   1 extra in Options   ·   Resume at 1:01:01"
        );
        assert_eq!(
            guide(&items[1], -1),
            "Featurette   ·   1:04   ·   720p   ·   Watched   ·   Offline"
        );
    }

    #[test]
    fn series_labels_distinguish_recent_episodes_and_extras() {
        let show = Show {
            title: "Orbit".into(),
            year: "2001".into(),
            overview: "Series".into(),
            ..Default::default()
        };
        let mut item = MediaItem {
            title: "Return".into(),
            overview: "Episode".into(),
            online: true,
            duration: 3000.,
            episode: Some(Episode {
                series: "a".into(),
                season: 2,
                number: 3,
                through: 4,
                verified: true,
            }),
            ..Default::default()
        };
        let library = Home::build(std::slice::from_ref(&item), &HashMap::new(), "");
        let feature = home(&library, &item, Some(&show), false, Layout::Feature);
        assert_eq!((feature.title, feature.summary), ("Orbit", "Series"));
        assert_eq!(feature.details, "2001   ·   1 season   ·   2 episodes");
        let recent = home(&library, &item, Some(&show), true, Layout::Card);
        assert_eq!(recent.details, "S2 E03–04  ·  Return");
        assert_eq!(recent.summary, "Episode");
        assert_eq!(guide(&item, 2), "Episode 03–04   ·   50 min");
        item.episode.as_mut().unwrap().season = -1;
        item.overview.clear();
        let bonus = home(&library, &item, Some(&show), true, Layout::Feature);
        assert_eq!(bonus.details, "Extras   ·   Return");
        assert_eq!(bonus.summary, "Series");
        assert_eq!(guide(&item, -1), "Extras   ·   50 min");
        let extra = item.episode.as_mut().unwrap();
        assert_eq!(episode_label(extra), "S3");
        extra.number = 0;
        assert_eq!(episode_label(extra), "");
    }
}

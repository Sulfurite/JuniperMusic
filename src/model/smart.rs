//! Local-only smart collections. Stable array slots are independent of translated names.
use super::{PlayOutcome, Queue, Track};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub enabled: [bool; 5],
    pub any: bool,
    pub days: u16,
    pub skips: u16,
    pub limit: u16,
    pub sort: u8,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            enabled: [false; 5],
            any: false,
            days: 30,
            skips: 2,
            limit: 50,
            sort: 0,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Rules(pub [Rule; 4]);
impl Default for Rules {
    fn default() -> Self {
        let mut r = [Rule::default(); 4];
        r[0].enabled[0] = true;
        r[1].enabled[1] = true;
        r[2].enabled[2] = true;
        r[2].enabled[3] = true;
        r[3].enabled[4] = true;
        for (i, rule) in r.iter_mut().enumerate() {
            rule.sort = i as u8;
        }
        Self(r)
    }
}
impl Rule {
    pub fn select(
        &self,
        source: &[Track],
        queue: &Queue,
        saved: &HashSet<&str>,
        favorite: impl Fn(&Track) -> bool,
        now: i64,
    ) -> (usize, Vec<Track>) {
        let mut plays: HashMap<(&str, &str), (i64, usize)> = HashMap::new();
        for event in queue.play_events() {
            if event.heard_ms.is_none() {
                continue;
            }
            let key = (event.track.store.as_str(), event.track.library_id());
            let e = plays.entry(key).or_insert((event.played_at, 0));
            e.0 = e.0.max(event.played_at);
            e.1 += usize::from(event.outcome == Some(PlayOutcome::Skipped));
        }
        let edge = now.saturating_sub(i64::from(self.days.max(1)) * 86400);
        let mut items = Vec::new();
        for t in source {
            let play = plays.get(&(t.store.as_str(), t.library_id()));
            let check = |i: usize| match i {
                0 => play.is_some_and(|p| p.0 <= edge),
                1 => t.date_added.is_some_and(|d| d >= edge && d <= now),
                2 => favorite(t),
                3 => saved.contains(t.id.as_str()) || saved.contains(t.library_id()),
                _ => play.is_some_and(|p| p.1 >= usize::from(self.skips.max(1))),
            };
            let mut active = (0..self.enabled.len()).filter(|&i| self.enabled[i]);
            if self.enabled.contains(&true)
                && (if self.any {
                    active.any(check)
                } else {
                    active.all(check)
                })
            {
                items.push((t, play));
            }
        }
        items.sort_by(|(a, x), (b, y)| {
            match self.sort {
                0 => x
                    .map(|p| p.0)
                    .unwrap_or(i64::MAX)
                    .cmp(&y.map(|p| p.0).unwrap_or(i64::MAX)),
                1 => b.date_added.cmp(&a.date_added),
                3 => y.map(|p| p.1).cmp(&x.map(|p| p.1)),
                _ => a.title.cmp(&b.title),
            }
            .then_with(|| a.id.cmp(&b.id))
        });
        (
            items.len(),
            items
                .into_iter()
                .take(usize::from(self.limit.clamp(1, 500)))
                .map(|(t, _)| t.clone())
                .collect(),
        )
    }
}
#[test]
fn unknown_is_not_old_and_saved_rules_filter_locally() {
    let mut tracks = vec![
        Track {
            id: "1".into(),
            ..Default::default()
        },
        Track {
            id: "2".into(),
            date_added: Some(9999999),
            ..Default::default()
        },
    ];
    tracks[0].in_favorites = Some(true);
    let mut q = Queue::default();
    q.start(tracks[0].clone());
    q.log_playback_at(1);
    let saved = HashSet::from(["1"]);
    let mut r = Rules::default();
    let select = |rule: Rule| {
        rule.select(
            &tracks,
            &q,
            &saved,
            |t| t.in_favorites == Some(true),
            10000000,
        )
        .0
    };
    assert_eq!(select(r.0[0]), 0);
    assert_eq!(select(r.0[1]), 1);
    assert_eq!(select(r.0[2]), 1);
    r.0[2].any = true;
    r.0[2].enabled[1] = true;
    assert_eq!(select(r.0[2]), 2);
    let copy: Rules = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
    assert!(copy.0[2].any);
}

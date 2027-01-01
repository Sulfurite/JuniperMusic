//! Inverse operations scoped to a single playing occurrence.
use super::{ListCursor, Queue, Track};
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub struct Edits {
    past: VecDeque<Step>,
    future: VecDeque<Step>,
    revision: u64,
}
struct Step {
    label: &'static str,
    delta: Delta,
    bytes: usize,
}

enum Delta {
    Take(Vec<usize>, bool),
    Put(Vec<(usize, Track)>, Option<ListCursor>),
    Move(usize, usize),
}

impl Delta {
    fn invert(self, queue: &mut Queue) -> Self {
        let q = &mut queue.upcoming;
        match self {
            Self::Move(a, b) => {
                q.swap(a, b);
                Self::Move(b, a)
            }
            Self::Take(indices, end) => {
                let mut removed = Vec::with_capacity(indices.len());
                let mut i = 0;
                let mut next = indices.into_iter().peekable();
                q.retain_mut(|track| {
                    let take = Some(&i) == next.peek();
                    if take {
                        next.next();
                        removed.push((i, std::mem::take(track)));
                    }
                    i += 1;
                    !take
                });
                Self::Put(removed, if end { queue.list.take() } else { None })
            }
            Self::Put(rows, list) => {
                let end = list.is_some();
                if end {
                    queue.list = list
                }
                let indices = rows.iter().map(|(i, _)| *i).collect();
                let mut old = std::mem::take(q).into_iter();
                q.reserve(old.len() + rows.len());
                for (i, row) in rows {
                    q.extend(old.by_ref().take(i - q.len()));
                    q.push(row);
                }
                q.extend(old);
                Self::Take(indices, end)
            }
        }
    }

    fn bytes(&self) -> usize {
        fn track_bytes(t: &Track) -> usize {
            std::mem::size_of::<Track>()
                + [
                    &t.id,
                    &t.store,
                    &t.title,
                    &t.artist,
                    &t.album,
                    &t.genre,
                    &t.year,
                    &t.release_date,
                    &t.release_id,
                    &t.isrc,
                    &t.original_id,
                ]
                .iter()
                .map(|s| s.capacity())
                .sum::<usize>()
                + t.artist_ids.capacity() * std::mem::size_of::<String>()
                + t.artist_ids.iter().map(String::capacity).sum::<usize>()
                + t.art
                    .iter()
                    .chain(t.url.iter())
                    .map(String::capacity)
                    .sum::<usize>()
        }
        std::mem::size_of::<Step>()
            + match self {
                Self::Take(v, _) => v.capacity() * std::mem::size_of::<usize>(),
                Self::Put(rows, list) => {
                    rows.iter().map(|(_, t)| 8 + track_bytes(t)).sum::<usize>()
                        + list
                            .iter()
                            .map(|l| {
                                l.prefix.iter().map(track_bytes).sum::<usize>()
                                    + l.previous_members.capacity()
                            })
                            .sum::<usize>()
                }
                Self::Move(_, _) => 0,
            }
    }
}

fn revision(q: &Queue) -> u64 {
    let mut stamp = DefaultHasher::new();
    for t in q.current.iter().chain(&q.upcoming) {
        (t.entry, t.queued_by_user, t.room_hint).hash(&mut stamp);
    }
    stamp.finish()
}
impl Edits {
    fn push(&mut self, q: &Queue, delta: Delta, label: &'static str, redo: bool) {
        self.revision = revision(q);
        let stack = if redo {
            &mut self.future
        } else {
            &mut self.past
        };
        let bytes = delta.bytes();
        stack.push_back(Step {
            delta,
            label,
            bytes,
        });
        let mut size = stack.iter().map(|s| s.bytes).sum::<usize>();
        while size > 2 * 1024 * 1024 || stack.len() > 50 {
            size -= stack.pop_front().unwrap().bytes;
        }
    }
    fn prepare(&mut self, q: &mut Queue) {
        self.future.clear();
        for t in q.current.iter_mut().chain(&mut q.upcoming) {
            if t.entry == 0 {
                t.fresh_entry();
            }
        }
        if revision(q) != self.revision {
            self.past.clear();
        }
    }
    pub fn add(&mut self, q: &mut Queue, tracks: Vec<Track>, first: bool) {
        if tracks.is_empty() {
            return;
        }
        self.prepare(q);
        let start = if first {
            0
        } else {
            q.upcoming.iter().take_while(|t| t.queued_by_user).count()
        };
        let end = start + tracks.len();
        q.enqueue_own(tracks, first);
        self.push(
            q,
            Delta::Take((start..end).collect(), false),
            crate::i18n::n_("добавление"),
            false,
        );
    }
    pub fn remove(&mut self, q: &mut Queue, index: usize) {
        if index >= q.upcoming.len() {
            return;
        }
        self.prepare(q);
        let inverse = Delta::Take(vec![index], false).invert(q);
        self.push(q, inverse, crate::i18n::n_("удаление"), false);
    }
    pub fn clear(&mut self, q: &mut Queue, own: bool) {
        self.prepare(q);
        let indices = q
            .upcoming
            .iter()
            .enumerate()
            .filter_map(|(i, t)| (t.queued_by_user == own).then_some(i))
            .collect();
        let inverse = Delta::Take(indices, !own).invert(q);
        self.push(q, inverse, crate::i18n::n_("очистку очереди"), false);
    }
    pub fn shift(&mut self, q: &mut Queue, i: usize, up: bool) {
        let Some(j) = (if up {
            i.checked_sub(1)
        } else {
            i.checked_add(1)
        }) else {
            return;
        };
        if i >= q.upcoming.len()
            || j >= q.upcoming.len()
            || q.upcoming[i].queued_by_user != q.upcoming[j].queued_by_user
        {
            return;
        }
        self.prepare(q);
        let inverse = Delta::Move(i, j).invert(q);
        self.push(q, inverse, crate::i18n::n_("перестановку"), false);
    }
    pub fn label(&self, redo: bool) -> Option<&'static str> {
        (if redo { &self.future } else { &self.past })
            .back()
            .map(|s| s.label)
    }
    pub fn apply(&mut self, q: &mut Queue, redo: bool) -> bool {
        if self.revision != revision(q) {
            *self = Self::default();
            return false;
        }
        let Some(step) = (if redo {
            &mut self.future
        } else {
            &mut self.past
        })
        .pop_back() else {
            return false;
        };
        let delta = step.delta.invert(q);
        self.push(q, delta, step.label, !redo);
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicates_clear_and_advance() {
        let mut q = Queue::default();
        q.begin_list(
            vec![],
            ["1", "2", "2", "3"]
                .map(|s| Track {
                    id: s.into(),
                    ..Default::default()
                })
                .to_vec(),
            false,
        );
        q.current = Some(q.upcoming.remove(0));
        let mut h = Edits::default();
        let ids = |q: &Queue| q.upcoming.iter().map(|t| t.entry).collect::<Vec<_>>();
        let original = ids(&q);
        assert_ne!(original[0], original[1]);
        h.remove(&mut q, 1);
        assert_eq!(ids(&q)[0], original[0]);
        h.shift(&mut q, 1, true);
        for _ in 0..2 {
            assert!(h.apply(&mut q, false));
        }
        assert_eq!(ids(&q), original);
        for _ in 0..2 {
            assert!(h.apply(&mut q, true));
        }
        assert_eq!(ids(&q), [original[2], original[0]]);
        h.add(&mut q, vec![Track::default()], true);
        h.clear(&mut q, false);
        assert_eq!(q.upcoming.len(), 1);
        assert!(h.apply(&mut q, false));
        assert!(q.list.is_some() && q.upcoming[0].queued_by_user);
        q.current = Some(q.upcoming.remove(0));
        assert!(!h.apply(&mut q, false));
    }
}

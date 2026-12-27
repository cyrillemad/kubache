//! The server's side of `create:belt2` (design 4.8): a tick's journal records become one frame
//! per changed line, numbered per line; whole-line snapshots for a new viewer, a reshaped line
//! and, every [`SAFETY_TICKS`], each moving line; per player, the item keys it lacks, sent just
//! before the frame that uses them.
//!
//! Nothing here knows players' positions or sends anything: the glue groups parts by who sees
//! their controller and sends the messages [`Dictionary::messages`] builds.

use rustc_hash::{FxHashMap, FxHashSet};

use super::proto::{self, Event, Frame, MESSAGE_MAX, Snapshot};
use crate::ids::{ItemId, LineId, Pos};
use crate::journal::Record;
use crate::lines::{ItemView, LineShape};

/// What the publisher reads of the lines, after their tick.
pub trait View {
    fn line_at(&self, controller: Pos) -> Option<LineId>;
    /// None: the line is no more.
    fn shape(&self, line: LineId) -> Option<LineShape>;
    /// Blocks per tick, signed.
    fn speed(&self, line: LineId) -> f32;
    /// The line's items, from its start, into `out` (cleared first).
    fn items(&self, line: LineId, out: &mut Vec<ItemView>);
    /// The key of an item number in use.
    fn key(&self, item: ItemId) -> &str;
}

/// One line's frame, for everyone who sees its controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub controller: Pos,
    pub frame: Vec<u8>,
    /// The item numbers the frame uses, each once.
    pub items: Vec<ItemId>,
}

/// A line went from empty to carrying or back. A client keeps the drawing of a still belt
/// until its block entity changes, so the glue touches it when a still one starts carrying.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flip {
    pub controller: Pos,
    pub carrying: bool,
    pub speed: f32,
}

/// A moving line's whole state goes to its viewers this often (5 s), each line on its own tick
/// of the period, against any drift of the clients' copies.
pub const SAFETY_TICKS: u64 = 100;

struct Known {
    /// The number of the line's next event.
    seq: u32,
    controller: Pos,
    speed: f32,
    carrying: bool,
}

/// Numbers per line and what the safety snapshots and flips need; one per level.
#[derive(Default)]
pub struct Publisher {
    known: FxHashMap<LineId, Known>,
    scratch: Vec<ItemView>,
}

impl Publisher {
    pub fn new() -> Self {
        Self::default()
    }

    /// The frames of a tick's `records`, read with `view` after the tick, one per line in the
    /// order the lines first appear; and the lines that became empty or carrying.
    ///
    /// A line the publisher has not numbered yet (new, or the server restarted) and a reshaped
    /// one go out as a snapshot; a line `view` no longer has, as `Gone`.
    pub fn parts(&mut self, records: &[Record], view: &dyn View) -> (Vec<Part>, Vec<Flip>) {
        let mut order: Vec<LineId> = Vec::new();
        let mut by_line: FxHashMap<LineId, Vec<&Record>> = FxHashMap::default();
        for r in records {
            let line = line_of(r);
            by_line
                .entry(line)
                .or_insert_with(|| {
                    order.push(line);
                    Vec::new()
                })
                .push(r);
        }
        let mut parts = Vec::new();
        let mut flips = Vec::new();
        for line in order {
            let records = &by_line[&line];
            let Some(shape) = view.shape(line) else {
                if let Some(k) = self.known.remove(&line) {
                    let mut frame = Vec::new();
                    proto::encode_frame(&Frame::Gone { line }, &mut frame);
                    parts.push(Part {
                        controller: k.controller,
                        frame,
                        items: Vec::new(),
                    });
                }
                continue;
            };
            let reshaped = records.iter().any(|r| matches!(r, Record::Reshaped { .. }));
            let fresh = !self.known.contains_key(&line);
            if reshaped || fresh {
                let was = self.known.get(&line).map(|k| k.carrying);
                if let Some(part) = self.snapshot(line, view) {
                    parts.push(part);
                }
                let k = &self.known[&line];
                if was.is_some_and(|w| w != k.carrying) || (was.is_none() && k.carrying) {
                    flips.push(Flip {
                        controller: k.controller,
                        carrying: k.carrying,
                        speed: k.speed,
                    });
                }
                continue;
            }
            view.items(line, &mut self.scratch);
            let mut events = Vec::new();
            let mut items = Vec::new();
            for r in records {
                events.push(match **r {
                    Record::Inserted {
                        uid,
                        item,
                        count,
                        pos,
                        ..
                    } => {
                        // Where it is after the tick, if it is still on the line: the client's
                        // copy moves it on from there.
                        let now = self.scratch.iter().find(|i| i.uid == uid);
                        if !items.contains(&item) {
                            items.push(item);
                        }
                        Event::Inserted {
                            uid,
                            item,
                            count,
                            pos: now.map_or(pos, |i| i.pos),
                            side: now.map_or(0.0, |i| i.side),
                        }
                    }
                    Record::Removed { uid, .. } => Event::Removed { uid },
                    Record::CountChanged { uid, count, .. } => Event::Count { uid, count },
                    Record::Locked { uid, pos, .. } => Event::Locked { uid, pos },
                    Record::Unlocked { uid, pos, .. } => Event::Unlocked { uid, pos },
                    Record::Speed { speed, .. } => Event::Speed { speed },
                    Record::Moved { .. } | Record::Reshaped { .. } => continue,
                });
            }
            let carrying = !self.scratch.is_empty();
            let speed = view.speed(line);
            let k = self.known.get_mut(&line).expect("known above");
            k.speed = speed;
            k.controller = shape.controller;
            if k.carrying != carrying {
                k.carrying = carrying;
                flips.push(Flip {
                    controller: shape.controller,
                    carrying,
                    speed,
                });
            }
            if events.is_empty() {
                continue;
            }
            let first = k.seq;
            k.seq = k.seq.wrapping_add(events.len() as u32);
            let mut frame = Vec::new();
            proto::encode_frame(
                &Frame::Events {
                    line,
                    first,
                    events,
                },
                &mut frame,
            );
            parts.push(Part {
                controller: shape.controller,
                frame,
                items,
            });
        }
        (parts, flips)
    }

    /// The whole of `line` as `view` has it now, numbered with the line's next event number;
    /// None when the line is no more.
    pub fn snapshot(&mut self, line: LineId, view: &dyn View) -> Option<Part> {
        let shape = view.shape(line)?;
        let speed = view.speed(line);
        let mut items = Vec::new();
        view.items(line, &mut items);
        let k = self.known.entry(line).or_insert(Known {
            seq: 0,
            controller: shape.controller,
            speed,
            carrying: false,
        });
        k.controller = shape.controller;
        k.speed = speed;
        k.carrying = !items.is_empty();
        let mut ids: Vec<ItemId> = items.iter().map(|i| i.item).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut frame = Vec::new();
        proto::encode_frame(
            &Frame::Line(Snapshot {
                line,
                seq: k.seq,
                shape,
                speed,
                items,
            }),
            &mut frame,
        );
        Some(Part {
            controller: shape.controller,
            frame,
            items: ids,
        })
    }

    /// The safety snapshots due at `tick`: each moving line carrying items, once per
    /// [`SAFETY_TICKS`], on the tick its index falls on.
    pub fn safety(&mut self, tick: u64, view: &dyn View) -> Vec<Part> {
        let due: Vec<LineId> = self
            .known
            .iter()
            .filter(|(l, k)| {
                k.speed != 0.0 && k.carrying && (u64::from(l.index) + tick) % SAFETY_TICKS == 0
            })
            .map(|(l, _)| *l)
            .collect();
        due.into_iter()
            .filter_map(|l| self.snapshot(l, view))
            .collect()
    }

    /// Whether the publisher has numbered `line`.
    pub fn knows(&self, line: LineId) -> bool {
        self.known.contains_key(&line)
    }
}

fn line_of(r: &Record) -> LineId {
    match *r {
        Record::Inserted { line, .. }
        | Record::Removed { line, .. }
        | Record::CountChanged { line, .. }
        | Record::Locked { line, .. }
        | Record::Unlocked { line, .. }
        | Record::Speed { line, .. }
        | Record::Moved { line }
        | Record::Reshaped { line } => line,
    }
}

/// Which item numbers each player's client knows the key of. One per world, like the interner.
#[derive(Default)]
pub struct Dictionary {
    known: FxHashMap<u128, FxHashSet<ItemId>>,
}

impl Dictionary {
    pub fn new() -> Self {
        Self::default()
    }

    /// The player left: its client knows nothing any more.
    pub fn forget_player(&mut self, player: u128) {
        self.known.remove(&player);
    }

    /// The interner freed `ids` (`Interner::sweep`): a later use may mean another key, so
    /// every client gets the key again before it.
    pub fn forget_items(&mut self, ids: &[ItemId]) {
        for set in self.known.values_mut() {
            for id in ids {
                set.remove(id);
            }
        }
    }

    /// The messages that carry `parts` to `player` at `tick`: `Reset` first when `reset` (and
    /// the player's keys forgotten), each part preceded by the keys the player lacks. A message
    /// holds at most [`MESSAGE_MAX`] bytes unless one key alone is longer. Empty when there is
    /// nothing to send.
    pub fn messages(
        &mut self,
        player: u128,
        tick: u64,
        reset: bool,
        parts: &[&Part],
        view: &dyn View,
    ) -> Vec<Vec<u8>> {
        if reset {
            self.known.remove(&player);
        }
        let known = self.known.entry(player).or_default();
        let mut header = Vec::new();
        proto::encode_header(tick, &mut header);
        let mut out: Vec<Vec<u8>> = Vec::new();
        let mut cur = header.clone();
        let mut push = |unit: &[u8], cur: &mut Vec<u8>| {
            if cur.len() > header.len() && cur.len() + unit.len() > MESSAGE_MAX {
                out.push(std::mem::replace(cur, header.clone()));
            }
            cur.extend_from_slice(unit);
        };
        if reset {
            let mut unit = Vec::new();
            proto::encode_frame(&Frame::Reset, &mut unit);
            push(&unit, &mut cur);
        }
        let mut unit = Vec::new();
        for part in parts {
            for &id in &part.items {
                if known.insert(id) {
                    unit.clear();
                    proto::encode_frame(
                        &Frame::Key {
                            id,
                            key: view.key(id).to_owned(),
                        },
                        &mut unit,
                    );
                    push(&unit, &mut cur);
                }
            }
            push(&part.frame, &mut cur);
        }
        if cur.len() > header.len() {
            out.push(cur);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{Dir, Slope};
    use crate::journal::{Journal, RemoveReason};
    use crate::net::double::TestLines;
    use crate::net::proto::decode;

    fn shape(x: i32) -> LineShape {
        LineShape {
            controller: [x, 64, 0],
            length: 10,
            facing: Dir::East,
            slope: Slope::Horizontal,
        }
    }

    fn frames(part: &Part) -> Frame {
        let mut bytes = Vec::new();
        proto::encode_header(0, &mut bytes);
        bytes.extend_from_slice(&part.frame);
        decode(&bytes).unwrap().frames.remove(0)
    }

    /// A server with two lines the publisher already numbered.
    fn two_lines() -> (TestLines, Publisher, LineId, LineId) {
        let mut s = TestLines::new();
        let mut j = Journal::default();
        let a = s.create(shape(0), &mut j);
        let b = s.create(shape(32), &mut j);
        let mut p = Publisher::new();
        p.snapshot(a, &s);
        p.snapshot(b, &s);
        (s, p, a, b)
    }

    #[test]
    fn events_are_numbered_per_line_in_order() {
        let (mut s, mut p, a, b) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        for k in 0..3 {
            s.insert(a, iron, 1, k as f32 * 2.0, 0.0, &mut j);
        }
        s.insert(b, iron, 1, 0.0, 0.0, &mut j);
        s.set_speed(b, 0.1, &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        let firsts: Vec<(LineId, u32, usize)> = parts
            .iter()
            .map(|part| match frames(part) {
                Frame::Events {
                    line,
                    first,
                    events,
                } => (line, first, events.len()),
                f => panic!("{f:?}"),
            })
            .collect();
        assert_eq!(firsts, vec![(a, 0, 3), (b, 0, 2)]);
        let mut j = Journal::default();
        s.set_speed(a, 0.1, &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        assert!(matches!(frames(&parts[0]), Frame::Events { first: 3, .. }));
    }

    #[test]
    fn moved_is_not_sent_and_reshape_sends_a_snapshot() {
        let (mut s, mut p, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let (parts, _) = p.parts(&[Record::Moved { line: a }], &s);
        assert!(parts.is_empty());
        let mut j = Journal::default();
        let uid = s.insert(a, iron, 2, 1.0, 0.0, &mut j);
        s.reshape(a, shape(0), &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        assert_eq!(parts.len(), 1);
        match frames(&parts[0]) {
            Frame::Line(snap) => {
                assert_eq!(snap.seq, 0);
                assert_eq!(snap.items.len(), 1);
                assert_eq!(snap.items[0].uid, uid);
            }
            f => panic!("{f:?}"),
        }
        assert_eq!(parts[0].items, vec![iron]);
    }

    #[test]
    fn a_line_seen_first_in_records_goes_out_whole() {
        let mut s = TestLines::new();
        let mut j = Journal::default();
        let a = s.create(shape(0), &mut j);
        s.set_speed(a, 0.1, &mut j);
        let mut p = Publisher::new();
        let (parts, _) = p.parts(&j.records, &s);
        assert!(matches!(frames(&parts[0]), Frame::Line(Snapshot { seq: 0, speed, .. }) if speed == 0.1));
        assert!(p.knows(a));
    }

    #[test]
    fn a_removed_line_is_gone() {
        let (mut s, mut p, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        s.insert(a, iron, 2, 1.0, 0.0, &mut j);
        let _ = p.parts(&j.records, &s);
        let mut j = Journal::default();
        s.remove(a, &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        assert_eq!(parts.len(), 1);
        assert_eq!(frames(&parts[0]), Frame::Gone { line: a });
        assert_eq!(parts[0].controller, [0, 64, 0]);
        assert!(!p.knows(a));
        // Records of a line it never knew, already gone: nothing.
        let (parts, _) = p.parts(&j.records, &s);
        assert!(parts.is_empty());
    }

    #[test]
    fn inserted_carries_the_side_and_position_after_the_tick() {
        let (mut s, mut p, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        s.set_speed(a, 0.25, &mut j);
        let uid = s.insert(a, iron, 2, 1.0, 0.125, &mut j);
        s.server_tick(&mut j);
        let (parts, _) = p.parts(&j.records, &s);
        let Frame::Events { events, .. } = frames(&parts[0]) else {
            panic!()
        };
        assert_eq!(
            events[1],
            Event::Inserted {
                uid,
                item: iron,
                count: 2,
                pos: 1.25,
                side: 0.125
            }
        );
    }

    #[test]
    fn speed_event_and_flip() {
        let (mut s, mut p, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        let uid = s.insert(a, iron, 1, 1.0, 0.0, &mut j);
        let (_, flips) = p.parts(&j.records, &s);
        assert_eq!(
            flips,
            vec![Flip {
                controller: [0, 64, 0],
                carrying: true,
                speed: 0.0
            }]
        );
        let mut j = Journal::default();
        s.set_speed(a, -0.5, &mut j);
        s.extract(a, uid, 1, &mut j);
        let (parts, flips) = p.parts(&j.records, &s);
        let Frame::Events { events, .. } = frames(&parts[0]) else {
            panic!()
        };
        assert_eq!(events, vec![Event::Speed { speed: -0.5 }, Event::Removed { uid }]);
        assert_eq!(
            flips,
            vec![Flip {
                controller: [0, 64, 0],
                carrying: false,
                speed: -0.5
            }]
        );
        assert!(matches!(
            j.records[1],
            Record::Removed {
                reason: RemoveReason::Extracted,
                ..
            }
        ));
    }

    #[test]
    fn safety_snapshots_only_moving_loaded_lines_once_per_100_ticks() {
        let (mut s, mut p, a, b) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        s.insert(a, iron, 1, 1.0, 0.0, &mut j);
        s.set_speed(a, 0.01, &mut j);
        s.set_speed(b, 0.01, &mut j); // moving but empty
        let _ = p.parts(&j.records, &s);
        let mut due = Vec::new();
        for tick in 1000..1200 {
            for part in p.safety(tick, &s) {
                due.push((tick, frames(&part)));
            }
        }
        let ticks: Vec<u64> = due.iter().map(|(t, _)| *t).collect();
        // a's index is 0: ticks 1000 and 1100.
        assert_eq!(ticks, vec![1000, 1100]);
        assert!(matches!(&due[0].1, Frame::Line(s) if s.line == a));
    }

    fn keys_in(messages: &[Vec<u8>]) -> Vec<ItemId> {
        messages
            .iter()
            .flat_map(|m| decode(m).unwrap().frames)
            .filter_map(|f| match f {
                Frame::Key { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn keys_are_sent_once_per_player() {
        let (mut s, mut p, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        s.insert(a, iron, 1, 1.0, 0.0, &mut j);
        s.insert(a, iron, 1, 3.0, 0.0, &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        let refs: Vec<&Part> = parts.iter().collect();
        let mut d = Dictionary::new();
        assert_eq!(keys_in(&d.messages(1, 5, false, &refs, &s)), vec![iron]);
        assert_eq!(keys_in(&d.messages(1, 6, false, &refs, &s)), vec![]);
        assert_eq!(keys_in(&d.messages(2, 6, false, &refs, &s)), vec![iron]);
        assert!(d.messages(1, 7, false, &[], &s).is_empty());
    }

    #[test]
    fn a_swept_id_is_sent_again_with_its_new_key() {
        let (mut s, mut p, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        let uid = s.insert(a, iron, 1, 1.0, 0.0, &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        let mut d = Dictionary::new();
        d.messages(1, 1, false, &parts.iter().collect::<Vec<_>>(), &s);
        let mut j = Journal::default();
        s.extract(a, uid, 1, &mut j);
        s.keys.release(iron);
        let swept = s.keys.sweep();
        assert_eq!(swept, vec![iron]);
        d.forget_items(&swept);
        let gold = s.keys.intern("minecraft:gold_ingot");
        assert_eq!(gold, iron, "the number is reused");
        s.insert(a, gold, 1, 1.0, 0.0, &mut j);
        let (parts, _) = p.parts(&j.records, &s);
        let m = d.messages(1, 2, false, &parts.iter().collect::<Vec<_>>(), &s);
        let frames = decode(&m[0]).unwrap().frames;
        assert_eq!(
            frames[0],
            Frame::Key {
                id: gold,
                key: "minecraft:gold_ingot".into()
            }
        );
    }

    #[test]
    fn reset_forgets_the_players_dictionary() {
        let (mut s, _, a, _) = two_lines();
        let iron = s.keys.intern("minecraft:iron_ingot");
        let mut j = Journal::default();
        s.insert(a, iron, 1, 1.0, 0.0, &mut j);
        let mut p = Publisher::new();
        let part = p.snapshot(a, &s).unwrap();
        let mut d = Dictionary::new();
        d.messages(1, 1, false, &[&part], &s);
        let m = d.messages(1, 2, true, &[&part], &s);
        let frames = decode(&m[0]).unwrap().frames;
        assert_eq!(frames[0], Frame::Reset);
        assert!(matches!(frames[1], Frame::Key { id, .. } if id == iron));
        assert!(matches!(frames[2], Frame::Line(_)));
        // A reset alone still goes out.
        assert_eq!(d.messages(1, 3, true, &[], &s).len(), 1);
    }

    #[test]
    fn messages_split_and_keys_come_before_their_use() {
        let mut s = TestLines::new();
        let mut j = Journal::default();
        let mut p = Publisher::new();
        let mut parts = Vec::new();
        for k in 0..20 {
            let line = s.create(shape(k * 16), &mut j);
            let key = format!("create:package#{k:02}{}", "ab".repeat(4100));
            let id = s.keys.intern(&key);
            s.insert(line, id, 1, 1.0, 0.0, &mut j);
            s.insert(line, id, 1, 3.0, 0.0, &mut j);
            parts.push(p.snapshot(line, &s).unwrap());
        }
        let mut d = Dictionary::new();
        let m = d.messages(1, 9, false, &parts.iter().collect::<Vec<_>>(), &s);
        assert!(m.len() > 1);
        let mut known = FxHashSet::default();
        let mut lines = 0;
        for msg in &m {
            let frames = decode(msg).unwrap().frames;
            assert!(msg.len() <= MESSAGE_MAX || frames.len() == 1, "{}", msg.len());
            for f in frames {
                match f {
                    Frame::Key { id, .. } => {
                        known.insert(id);
                    }
                    Frame::Line(snap) => {
                        lines += 1;
                        for i in snap.items {
                            assert!(known.contains(&i.item), "key before its use");
                        }
                    }
                    f => panic!("{f:?}"),
                }
            }
        }
        assert_eq!(lines, 20);
    }
}

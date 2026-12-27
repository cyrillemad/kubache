//! The `create:belt2` messages (design 4.8): the server's frames to a client and the client's
//! request for snapshots. Layout: `docs/superpowers/plans/2026-12-13-factory-f3-net.md`.

use super::wire::{Reader, put_f32, put_str, put_var, put_zig};
use crate::ids::{Dir, ItemId, LineId, Slope, Uid};
use crate::lines::{ItemView, LineShape};

/// The channel inside `create:net`.
pub const CHANNEL: &str = "create:belt2";
/// The layout's version, the first byte of every message.
pub const VERSION: u8 = 1;
/// The longest message the server builds, as `create:belt`'s; only a single key longer than
/// that goes alone in a longer one.
pub const MESSAGE_MAX: usize = 30_000;
/// The longest item key sent (`NAME_MAX` of the engine's belt messages, plus the `#` part).
pub const KEY_MAX: usize = 1 << 16;

/// One change to a line, as clients get it. `Moved` never goes out.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Inserted {
        uid: Uid,
        item: ItemId,
        count: u8,
        pos: f32,
        side: f32,
    },
    Removed {
        uid: Uid,
    },
    Count {
        uid: Uid,
        count: u8,
    },
    Locked {
        uid: Uid,
        pos: f32,
    },
    Unlocked {
        uid: Uid,
        pos: f32,
    },
    Speed {
        speed: f32,
    },
}

/// A whole line: its shape, speed and items, and the number its next event will carry.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub line: LineId,
    pub seq: u32,
    pub shape: LineShape,
    pub speed: f32,
    pub items: Vec<ItemView>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// Forget every line and key (the player came into another level).
    Reset,
    /// What item number `id` means from now on.
    Key { id: ItemId, key: String },
    Line(Snapshot),
    /// Events of one line numbered `first`, `first + 1`, ...
    Events {
        line: LineId,
        first: u32,
        events: Vec<Event>,
    },
    /// The line is no more.
    Gone { line: LineId },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// The server tick the frames were made at.
    pub tick: u64,
    pub frames: Vec<Frame>,
}

const RESET: u8 = 0;
const KEY: u8 = 1;
const LINE: u8 = 2;
const EVENTS: u8 = 3;
const GONE: u8 = 4;

const INSERTED: u8 = 0;
const REMOVED: u8 = 1;
const COUNT: u8 = 2;
const LOCKED: u8 = 3;
const UNLOCKED: u8 = 4;
const SPEED: u8 = 5;

const WANT: u8 = 0;

const DIRS: [Dir; 6] = [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East];
const SLOPES: [Slope; 5] = [
    Slope::Horizontal,
    Slope::Upward,
    Slope::Downward,
    Slope::Vertical,
    Slope::Sideways,
];

fn put_line(out: &mut Vec<u8>, line: LineId) {
    put_var(out, u64::from(line.index));
    put_var(out, u64::from(line.generation));
}

fn take_line(r: &mut Reader<'_>) -> Option<LineId> {
    Some(LineId {
        index: r.var_u32()?,
        generation: r.var_u32()?,
    })
}

/// The message's first bytes: the version and the tick.
pub fn encode_header(tick: u64, out: &mut Vec<u8>) {
    out.push(VERSION);
    put_var(out, tick);
}

pub fn encode_event(e: &Event, out: &mut Vec<u8>) {
    match *e {
        Event::Inserted {
            uid,
            item,
            count,
            pos,
            side,
        } => {
            out.push(INSERTED);
            put_var(out, u64::from(uid.0));
            put_var(out, u64::from(item.0));
            out.push(count);
            put_f32(out, pos);
            put_f32(out, side);
        }
        Event::Removed { uid } => {
            out.push(REMOVED);
            put_var(out, u64::from(uid.0));
        }
        Event::Count { uid, count } => {
            out.push(COUNT);
            put_var(out, u64::from(uid.0));
            out.push(count);
        }
        Event::Locked { uid, pos } | Event::Unlocked { uid, pos } => {
            out.push(if matches!(e, Event::Locked { .. }) {
                LOCKED
            } else {
                UNLOCKED
            });
            put_var(out, u64::from(uid.0));
            put_f32(out, pos);
        }
        Event::Speed { speed } => {
            out.push(SPEED);
            put_f32(out, speed);
        }
    }
}

pub fn encode_frame(f: &Frame, out: &mut Vec<u8>) {
    match f {
        Frame::Reset => out.push(RESET),
        Frame::Key { id, key } => {
            out.push(KEY);
            put_var(out, u64::from(id.0));
            put_str(out, key);
        }
        Frame::Line(s) => {
            out.push(LINE);
            put_line(out, s.line);
            put_var(out, u64::from(s.seq));
            for v in s.shape.controller {
                put_zig(out, v);
            }
            out.push(s.shape.length);
            let facing = DIRS.iter().position(|d| *d == s.shape.facing).unwrap_or(0) as u8;
            let slope = SLOPES.iter().position(|d| *d == s.shape.slope).unwrap_or(0) as u8;
            out.push(facing | slope << 3);
            put_f32(out, s.speed);
            put_var(out, s.items.len() as u64);
            for i in &s.items {
                put_var(out, u64::from(i.uid.0));
                put_var(out, u64::from(i.item.0));
                out.push(i.count);
                put_f32(out, i.pos);
                put_f32(out, i.side);
                out.push(u8::from(i.locked));
            }
        }
        Frame::Events {
            line,
            first,
            events,
        } => {
            out.push(EVENTS);
            put_line(out, *line);
            put_var(out, u64::from(*first));
            put_var(out, events.len() as u64);
            for e in events {
                encode_event(e, out);
            }
        }
        Frame::Gone { line } => {
            out.push(GONE);
            put_line(out, *line);
        }
    }
}

fn finite(v: f32) -> Option<f32> {
    v.is_finite().then_some(v)
}

fn take_event(r: &mut Reader<'_>) -> Option<Event> {
    Some(match r.u8()? {
        INSERTED => Event::Inserted {
            uid: Uid(r.var_u32()?),
            item: ItemId(r.var_u32()?),
            count: r.u8()?,
            pos: finite(r.f32()?)?,
            side: finite(r.f32()?)?,
        },
        REMOVED => Event::Removed {
            uid: Uid(r.var_u32()?),
        },
        COUNT => Event::Count {
            uid: Uid(r.var_u32()?),
            count: r.u8()?,
        },
        LOCKED => Event::Locked {
            uid: Uid(r.var_u32()?),
            pos: finite(r.f32()?)?,
        },
        UNLOCKED => Event::Unlocked {
            uid: Uid(r.var_u32()?),
            pos: finite(r.f32()?)?,
        },
        SPEED => Event::Speed {
            speed: finite(r.f32()?)?,
        },
        _ => return None,
    })
}

/// A count of things each at least `least` bytes long, checked against what is left, so a
/// forged count never reserves more than the message could hold.
fn take_count(r: &mut Reader<'_>, least: usize) -> Option<usize> {
    let n = usize::try_from(r.var()?).ok()?;
    (n <= r.left() / least).then_some(n)
}

fn take_frame(r: &mut Reader<'_>) -> Option<Frame> {
    Some(match r.u8()? {
        RESET => Frame::Reset,
        KEY => {
            let id = ItemId(r.var_u32()?);
            let key = r.str()?;
            if key.len() > KEY_MAX {
                return None;
            }
            Frame::Key {
                id,
                key: key.to_owned(),
            }
        }
        LINE => {
            let line = take_line(r)?;
            let seq = r.var_u32()?;
            let controller = [r.zig()?, r.zig()?, r.zig()?];
            let length = r.u8()?;
            let packed = r.u8()?;
            let facing = *DIRS.get(usize::from(packed & 7))?;
            let slope = *SLOPES.get(usize::from(packed >> 3))?;
            let speed = finite(r.f32()?)?;
            let n = take_count(r, 12)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(ItemView {
                    uid: Uid(r.var_u32()?),
                    item: ItemId(r.var_u32()?),
                    count: r.u8()?,
                    pos: finite(r.f32()?)?,
                    side: finite(r.f32()?)?,
                    locked: match r.u8()? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    },
                });
            }
            Frame::Line(Snapshot {
                line,
                seq,
                shape: LineShape {
                    controller,
                    length,
                    facing,
                    slope,
                },
                speed,
                items,
            })
        }
        EVENTS => {
            let line = take_line(r)?;
            let first = r.var_u32()?;
            let n = take_count(r, 2)?;
            let mut events = Vec::with_capacity(n);
            for _ in 0..n {
                events.push(take_event(r)?);
            }
            Frame::Events {
                line,
                first,
                events,
            }
        }
        GONE => Frame::Gone {
            line: take_line(r)?,
        },
        _ => return None,
    })
}

/// A message from the server; None when it is malformed, of another version, or longer than
/// its frames.
pub fn decode(bytes: &[u8]) -> Option<Message> {
    let mut r = Reader::new(bytes);
    if r.u8()? != VERSION {
        return None;
    }
    let tick = r.var()?;
    let mut frames = Vec::new();
    while !r.is_empty() {
        frames.push(take_frame(&mut r)?);
    }
    Some(Message { tick, frames })
}

/// The client's request for snapshots of `lines` (stale on it).
pub fn encode_want(lines: &[LineId]) -> Vec<u8> {
    let mut out = vec![VERSION, WANT];
    put_var(&mut out, lines.len() as u64);
    for &l in lines {
        put_line(&mut out, l);
    }
    out
}

pub fn decode_want(bytes: &[u8]) -> Option<Vec<LineId>> {
    let mut r = Reader::new(bytes);
    if r.u8()? != VERSION || r.u8()? != WANT {
        return None;
    }
    let n = take_count(&mut r, 2)?;
    let lines = (0..n).map(|_| take_line(&mut r)).collect::<Option<Vec<_>>>()?;
    r.is_empty().then_some(lines)
}

/// One message holding `frames`.
pub fn encode(tick: u64, frames: &[Frame]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_header(tick, &mut out);
    for f in frames {
        encode_frame(f, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(index: u32) -> LineId {
        LineId {
            index,
            generation: 3,
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            line: line(7),
            seq: 41,
            shape: LineShape {
                controller: [-30_000_000, -64, 5],
                length: 20,
                facing: Dir::West,
                slope: Slope::Downward,
            },
            speed: -0.125,
            items: vec![
                ItemView {
                    uid: Uid(300),
                    item: ItemId(2),
                    count: 64,
                    pos: 3.5,
                    side: -0.25,
                    locked: true,
                },
                ItemView {
                    uid: Uid(301),
                    item: ItemId(0),
                    count: 1,
                    pos: 19.0,
                    side: 0.0,
                    locked: false,
                },
            ],
        }
    }

    fn all_frames() -> Vec<Frame> {
        vec![
            Frame::Reset,
            Frame::Key {
                id: ItemId(5),
                key: "minecraft:iron_ingot".into(),
            },
            Frame::Line(snapshot()),
            Frame::Events {
                line: line(1),
                first: u32::MAX,
                events: vec![
                    Event::Inserted {
                        uid: Uid(9),
                        item: ItemId(5),
                        count: 3,
                        pos: 0.5,
                        side: 0.1,
                    },
                    Event::Removed { uid: Uid(8) },
                    Event::Count {
                        uid: Uid(9),
                        count: 2,
                    },
                    Event::Locked {
                        uid: Uid(9),
                        pos: 4.5,
                    },
                    Event::Unlocked {
                        uid: Uid(9),
                        pos: 4.5,
                    },
                    Event::Speed { speed: 0.0625 },
                ],
            },
            Frame::Gone { line: line(2) },
        ]
    }

    #[test]
    fn every_frame_round_trips() {
        let frames = all_frames();
        let bytes = encode(123_456, &frames);
        assert_eq!(
            decode(&bytes),
            Some(Message {
                tick: 123_456,
                frames
            })
        );
    }

    #[test]
    fn negative_controller_and_long_key_round_trip() {
        let key = format!("create:package#{}", "ab".repeat(4096));
        let frames = vec![
            Frame::Key {
                id: ItemId(70_000),
                key,
            },
            Frame::Line(snapshot()),
        ];
        let m = decode(&encode(0, &frames)).unwrap();
        assert_eq!(m.frames, frames);
    }

    #[test]
    fn garbage_is_rejected() {
        assert_eq!(decode(&[]), None);
        let mut other = encode(1, &[Frame::Reset]);
        other[0] = 2;
        assert_eq!(decode(&other), None);
        let whole = encode(1, &[Frame::Line(snapshot())]);
        // Two bytes are the header: a message of no frames is a valid one.
        assert_eq!(decode(&whole[..2]), Some(Message { tick: 1, frames: vec![] }));
        for cut in (1..whole.len()).filter(|&c| c != 2) {
            assert_eq!(decode(&whole[..cut]), None, "cut at {cut}");
        }
        let mut longer = whole.clone();
        longer.push(9);
        assert_eq!(decode(&longer), None);
        // A forged item count far past what the message holds.
        let mut forged = Vec::new();
        encode_header(1, &mut forged);
        forged.push(EVENTS);
        put_line(&mut forged, line(0));
        put_var(&mut forged, 0);
        put_var(&mut forged, u64::from(u32::MAX));
        assert_eq!(decode(&forged), None);
        // A non-finite position.
        let mut nan = Vec::new();
        encode_header(1, &mut nan);
        encode_frame(
            &Frame::Events {
                line: line(0),
                first: 0,
                events: vec![Event::Speed { speed: f32::NAN }],
            },
            &mut nan,
        );
        assert_eq!(decode(&nan), None);
    }

    #[test]
    fn want_round_trips() {
        let lines = vec![line(0), line(900)];
        assert_eq!(decode_want(&encode_want(&lines)), Some(lines));
        assert_eq!(decode_want(&encode_want(&[])), Some(vec![]));
        assert_eq!(decode_want(&[VERSION, 9, 0]), None);
        let mut longer = encode_want(&[line(1)]);
        longer.push(0);
        assert_eq!(decode_want(&longer), None);
    }

    #[test]
    fn event_sizes() {
        let size = |e: Event| {
            let mut out = Vec::new();
            encode_event(&e, &mut out);
            out.len()
        };
        assert_eq!(size(Event::Removed { uid: Uid(127) }), 2);
        assert_eq!(
            size(Event::Inserted {
                uid: Uid(16_383),
                item: ItemId(127),
                count: 1,
                pos: 0.0,
                side: 0.0
            }),
            13
        );
        assert_eq!(
            size(Event::Count {
                uid: Uid(5),
                count: 1
            }),
            3
        );
        assert_eq!(
            size(Event::Locked {
                uid: Uid(5),
                pos: 1.0
            }),
            6
        );
        assert_eq!(size(Event::Speed { speed: 1.0 }), 5);
    }
}

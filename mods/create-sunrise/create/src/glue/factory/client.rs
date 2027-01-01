//! The new core's belts on the client.
//!
//! Owner: front F3 (network and client). The client's copy of the lines it sees
//! (`factory::net::Replica` over the same `factory` line store as the server), built from
//! `create:belt2` snapshots, changed by its events and moved by the line's own tick; the items
//! `draw_belt_items` draws come from it ([`belt_contents`]) when the server sends `create:belt2`. Design:
//! `docs/superpowers/specs/2026-12-13-factory-core-design.md`, section 4.8; plan:
//! `docs/superpowers/plans/2026-12-13-factory-f3-net.md`.
//!
//! The signatures here are the contract with the integrator: change them only through it.

// Called from the phase, `chunk_sent`, `draw_belt_items` and `Subsystem` hooks the integrator
// adds in stage 2 (plan `2026-12-13-factory-f3-net.md`, "Точки подключения").
#![allow(dead_code)]

use std::cell::{Cell, RefCell};

use create_engine::belt;
use create_engine::kinetics::Dir as EDir;
#[cfg(test)]
use factory::net::HoldAtEnd;
use factory::net::{Replica, Store, playback, proto};
use factory::{Dir, Lines, Slope};

use crate::platform::ClientHost;

type ClientCopy = Replica<Box<dyn Store>>;

fn fresh() -> ClientCopy {
    let mut copy = Replica::new(Box::new(Lines::new()) as Box<dyn Store>);
    if std::env::var("KUBACHE_FLOW_LAZY").is_ok_and(|v| v == "1") {
        copy.defer_motion();
    }
    if std::env::var("KUBACHE_FLOW_SYNC").is_ok_and(|v| v == "1") {
        copy.sync_motion();
    }
    if std::env::var("KUBACHE_FLOW_PROBE").is_ok_and(|v| v == "1") {
        copy.monitor_motion();
    }
    copy
}

thread_local! {
    static COPY: RefCell<ClientCopy> = RefCell::new(fresh());
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// The first valid belt2 message selects the new core. Both servers send legacy
/// shape packets for collisions, so those cannot select the item protocol.
pub fn active() -> bool {
    ACTIVE.get()
}

/// Bytes from the server on `channel` (`Subsystem::server_message`). True when the channel is
/// the new core's.
pub fn server_message(_host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel == playback::CHANNEL {
        COPY.with_borrow_mut(|c| c.clock_response(data));
        return true;
    }
    if channel != proto::CHANNEL {
        return false;
    }
    if COPY.with_borrow_mut(|c| c.apply(data)) {
        ACTIVE.set(true);
    } else {
        crate::create_log!("[create] malformed create:belt2 message dropped");
    }
    true
}

/// Each tick of the client's level (`Subsystem::client_tick`): the copy's lines move on, and
/// the server is asked for the lines the copy lost track of.
pub fn client_tick(host: &mut dyn ClientHost) {
    let (wants, ping) = COPY.with_borrow_mut(|c| {
        c.tick_display();
        (c.wants(), c.clock_request())
    });
    if let Some(data) = ping {
        crate::glue::net::send_to_server(host, playback::CHANNEL, &data);
    }
    if !wants.is_empty() {
        crate::glue::net::send_to_server(host, proto::CHANNEL, &proto::encode_want(&wants));
    }
}

/// The client left its world (`Subsystem::client_reset`): drop the copy.
pub fn client_reset() {
    ACTIVE.set(false);
    COPY.with_borrow_mut(|c| {
        if let Some(stats) = c.motion_stats() {
            crate::create_log!("[math] client flow {stats:?}");
        }
        *c = fresh();
    });
}

/// A chunk left the client's view (`Subsystem::client_chunk_unload`): the lines whose
/// controllers are in it are dropped; the server sends them again with the chunk.
pub fn chunk_unload(chunk: [i32; 2]) {
    COPY.with_borrow_mut(|c| c.forget_column(chunk));
}

/// Whether the belt controlled at `controller` carries items in the copy: then it is drawn
/// every frame (`Subsystem::animated`).
pub fn carrying(controller: [i32; 3]) -> bool {
    COPY.with_borrow(|c| c.carrying(controller))
}

fn dir(d: Dir) -> EDir {
    match d {
        Dir::Down => EDir::Down,
        Dir::Up => EDir::Up,
        Dir::North => EDir::North,
        Dir::South => EDir::South,
        Dir::West => EDir::West,
        Dir::East => EDir::East,
    }
}

fn slope(s: Slope) -> belt::Slope {
    match s {
        Slope::Horizontal => belt::Slope::Horizontal,
        Slope::Upward => belt::Slope::Upward,
        Slope::Downward => belt::Slope::Downward,
        Slope::Vertical => belt::Slope::Vertical,
        Slope::Sideways => belt::Slope::Sideways,
    }
}

/// What `draw_belt_items` draws for the belt controlled at `controller`: the belt's segment
/// and length, its items as the copy has them now, and where each was a tick ago. None when
/// the copy does not hold it. Items whose key has not come yet are left out.
pub fn belt_contents(controller: [i32; 3]) -> Option<(belt::Contents, Vec<f32>)> {
    COPY.with_borrow(|c| {
        let mut items = Vec::new();
        let shape = c.display_view(controller, &mut items)?;
        let mut drawn = Vec::with_capacity(items.len());
        let mut prev = Vec::with_capacity(items.len());
        for (i, before) in items {
            let Some(key) = c.key(i.item) else {
                continue;
            };
            let mut item = belt::Item::new(key, i.count, i.uid.belt_angle(), false);
            item.position = i.pos;
            item.side_offset = i.side;
            item.locked = i.locked;
            item.stalled = i.pos == before;
            drawn.push(item);
            prev.push(before);
        }
        Some((
            belt::Contents {
                controller,
                segment: belt::Segment {
                    facing: dir(shape.facing),
                    slope: slope(shape.slope),
                    part: belt::Part::Start,
                },
                length: u16::from(shape.length),
                ending: belt::Ending::Blocked,
                items: belt::Inventory::from_saved(drawn, true),
            },
            prev,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use factory::net::double::TestLines;
    use factory::net::{Frame, Snapshot};
    use factory::{ItemId, ItemView, LineId, LineShape, Uid};

    fn with_test_store(f: impl FnOnce()) {
        COPY.with_borrow_mut(|c| *c = Replica::new(Box::new(TestLines::with_uids_from(500))));
        f();
        client_reset();
    }

    #[test]
    fn clock_only_retimes_the_draw_view() {
        let mut host = crate::platform::testing::FakeHost::new();
        let c = [1, 70, -3];
        let key = Frame::Key {
            id: ItemId(0),
            key: "minecraft:stone".into(),
        };
        let snapshot = Frame::Line(Snapshot {
            line: LineId {
                index: 2,
                generation: 0,
            },
            seq: 0,
            shape: LineShape {
                controller: c,
                length: 10,
                facing: Dir::East,
                slope: Slope::Horizontal,
            },
            speed: 0.0625,
            items: vec![ItemView {
                uid: Uid(1),
                item: ItemId(0),
                count: 1,
                pos: 2.,
                side: 0.,
                locked: false,
            }],
        });
        COPY.with_borrow_mut(|copy| {
            *copy = fresh();
            copy.sync_motion();
        });
        assert!(server_message(
            &mut host,
            proto::CHANNEL,
            &proto::encode(100, &[key, snapshot])
        ));
        let nonce = COPY.with_borrow_mut(|copy| {
            copy.tick(&mut HoldAtEnd);
            let ping = copy.clock_request().unwrap();
            playback::request(&ping).unwrap()
        });
        for _ in 0..4 {
            COPY.with_borrow_mut(|copy| copy.tick(&mut HoldAtEnd));
        }
        assert!(server_message(
            &mut host,
            playback::CHANNEL,
            &playback::response(nonce, 105)
        ));
        COPY.with_borrow_mut(|copy| copy.tick(&mut HoldAtEnd));
        let (contents, previous) = belt_contents(c).unwrap();
        assert_eq!(contents.items.items[0].position, 2. + 7. / 16.);
        assert_eq!(previous, vec![2. + 6. / 16.]);
        COPY.with_borrow(|copy| {
            let mut items = Vec::new();
            copy.view(c, &mut items).unwrap();
            assert_eq!(items[0].0.pos, 2. + 6. / 16.);
        });
        client_reset();
        assert!(!active());
    }

    #[test]
    fn belt_contents_follows_the_copy() {
        with_test_store(|| {
            let shape = LineShape {
                controller: [1, 70, -3],
                length: 6,
                facing: Dir::North,
                slope: Slope::Upward,
            };
            let snapshot = Frame::Line(Snapshot {
                line: LineId {
                    index: 0,
                    generation: 0,
                },
                seq: 0,
                shape,
                speed: 0.25,
                items: vec![
                    ItemView {
                        uid: Uid(40),
                        item: ItemId(3),
                        count: 2,
                        pos: 1.0,
                        side: 0.125,
                        locked: false,
                    },
                    ItemView {
                        uid: Uid(41),
                        item: ItemId(4),
                        count: 1,
                        pos: 3.0,
                        side: 0.0,
                        locked: false,
                    },
                ],
            });
            let key = Frame::Key {
                id: ItemId(3),
                key: "minecraft:iron_ingot".into(),
            };
            let mut host = crate::platform::testing::FakeHost::new();
            assert!(!server_message(&mut host, "create:belt", &[]));
            assert!(server_message(
                &mut host,
                proto::CHANNEL,
                &proto::encode(5, &[key, snapshot])
            ));
            assert!(carrying([1, 70, -3]));
            assert!(!carrying([0, 0, 0]));
            COPY.with_borrow_mut(|c| c.tick(&mut HoldAtEnd));
            let (contents, prev) = belt_contents([1, 70, -3]).unwrap();
            assert_eq!(contents.length, 6);
            assert_eq!(contents.segment.facing, EDir::North);
            assert_eq!(contents.segment.slope, belt::Slope::Upward);
            // Item 4's key has not come: it is not drawn.
            assert_eq!(contents.items.items.len(), 1);
            let it = &contents.items.items[0];
            assert_eq!(
                (it.item.as_str(), it.count, it.position, it.side_offset),
                ("minecraft:iron_ingot", 2, 1.25, 0.125)
            );
            assert_eq!(it.angle, Uid(40).belt_angle());
            assert_eq!(prev, vec![1.0]);
            chunk_unload([0, -1]);
            assert!(active());
            assert!(belt_contents([1, 70, -3]).is_none());
        });
    }

    #[test]
    fn angles_spread_and_stay_in_range() {
        let a: Vec<i32> = (0..1000).map(|id| Uid(id).belt_angle()).collect();
        assert!(a.iter().all(|x| (0..360).contains(x)));
        let distinct: std::collections::HashSet<_> = a.iter().collect();
        assert!(distinct.len() > 300);
    }
}

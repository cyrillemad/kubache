//! The new core's belts on the network, server side.
//!
//! Owner: front F3 (network and client). The `create:belt2` channel over the current
//! `create:net` (no change to `glue/net.rs`): journal events stamped with the server tick and a
//! per-line number, whole-line snapshots when a player starts seeing a chunk or enters a level,
//! a safety snapshot of each moving line every 5 s, and the item key dictionary. Design:
//! `docs/superpowers/specs/2026-12-13-factory-core-design.md`, section 4.8; plan:
//! `docs/superpowers/plans/2026-12-13-factory-f3-net.md`. The bytes and the numbering are in
//! `factory::net`; this file finds who sees what and sends.
//!
//! Everything goes out from [`publish`], once per level tick after the belts' phase: snapshots
//! asked for meanwhile (a chunk sent, a level entered, a client's request) wait for it, so they
//! always read the lines after their tick, and a player's `Reset` comes before them.
//!
//! The signatures here are the contract with the integrator: change them only through it.

// Called from the phase, `chunk_sent`, `draw_belt_items` and `Subsystem` hooks the integrator
// adds in stage 2 (plan `2026-12-13-factory-f3-net.md`, "Точки подключения").
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;

use factory::net::{Dictionary, Frame, Part, Publisher, View, playback, proto};
use factory::{ItemId, LineId, Pos};

use crate::glue::server::ServerLevel;
use crate::glue::world::{level_index, with_world};
use crate::platform::{PlayerRef, ServerHost, Tag};

/// Lines one request may name; more are ignored.
const WANT_MAX: usize = 256;

/// Snapshots a player is owed in one level, sent at that level's next [`publish`].
struct Owed {
    player: PlayerRef,
    /// The player came into the level: its client forgets every line and key first.
    reset: bool,
    controllers: Vec<Pos>,
    lines: Vec<LineId>,
    clock: Option<u64>,
}

#[derive(Default)]
struct Net {
    /// One per level: its lines' numbers.
    levels: HashMap<usize, Publisher>,
    /// Per player, the keys its client knows: one for the world, as the interner.
    dict: Dictionary,
    /// By level, then player uuid.
    owed: HashMap<usize, HashMap<u128, Owed>>,
}

thread_local! {
    static NET: RefCell<Net> = RefCell::new(Net::default());
}

fn owe(dim: usize, player: PlayerRef, f: impl FnOnce(&mut Owed)) {
    NET.with_borrow_mut(|n| {
        let owed = n
            .owed
            .entry(dim)
            .or_default()
            .entry(player.uuid())
            .or_insert_with(|| Owed {
                player,
                reset: false,
                controllers: Vec::new(),
                lines: Vec::new(),
                clock: None,
            });
        f(owed);
    });
}

/// The snapshots `o` asks for, read with `view`: a line no more goes as `Gone`.
fn owed_parts(p: &mut Publisher, o: &Owed, view: &dyn View) -> Vec<Part> {
    let mut seen = Vec::new();
    let asked = o
        .controllers
        .iter()
        .filter_map(|&c| view.line_at(c))
        .chain(o.lines.iter().copied());
    let mut out = Vec::new();
    for line in asked {
        if seen.contains(&line) {
            continue;
        }
        seen.push(line);
        out.push(p.snapshot(line, view).unwrap_or_else(|| gone(line)));
    }
    out
}

/// After level `lv`'s belts' phase, each tick: the tick's `records` (the phase drains the
/// journal after this call) to everyone who sees each line's controller, the safety snapshots
/// due, the snapshots owed, and the touch a still belt's block entity needs when it starts
/// carrying. `view` reads the level's lines after their tick.
pub fn publish(lv: &mut ServerLevel<'_>, records: &[factory::Record], view: &dyn View) {
    let dim = lv.dim;
    let tick = u64::try_from(lv.game_time()).unwrap_or(0);
    let (parts, flips, owed) = NET.with_borrow_mut(|n| {
        let p = n.levels.entry(dim).or_default();
        let (mut parts, flips) = p.parts(records, view);
        parts.extend(p.safety(tick, view));
        let owed: Vec<(Owed, Vec<Part>)> = n
            .owed
            .remove(&dim)
            .unwrap_or_default()
            .into_values()
            .map(|o| {
                let mine = owed_parts(p, &o, view);
                (o, mine)
            })
            .collect();
        (parts, flips, owed)
    });
    // Each viewer's share of the tick's parts, by the controllers it sees.
    let mut shares: HashMap<u128, (PlayerRef, Vec<usize>)> = HashMap::new();
    if !parts.is_empty() {
        let mut at: HashMap<Pos, Vec<usize>> = HashMap::new();
        for (i, p) in parts.iter().enumerate() {
            at.entry(p.controller).or_default().push(i);
        }
        let mut unique: Vec<Pos> = at.keys().copied().collect();
        unique.sort_unstable();
        crate::glue::net::for_viewers(lv, &unique, |_, players, batch| {
            for &player in players {
                let share = &mut shares
                    .entry(player.uuid())
                    .or_insert((player, Vec::new()))
                    .1;
                for c in batch {
                    share.extend_from_slice(&at[c]);
                }
            }
        });
    }
    let mut owed_by: HashMap<u128, (Owed, Vec<Part>)> = owed
        .into_iter()
        .map(|(o, p)| (o.player.uuid(), (o, p)))
        .collect();
    let mut players: Vec<u128> = shares.keys().chain(owed_by.keys()).copied().collect();
    players.sort_unstable();
    players.dedup();
    for uuid in players {
        let share = shares.remove(&uuid);
        let extra = owed_by.remove(&uuid);
        let Some(player) = share
            .as_ref()
            .map(|(p, _)| *p)
            .or(extra.as_ref().map(|(o, _)| o.player))
        else {
            continue;
        };
        let mut refs: Vec<&Part> = Vec::new();
        if let Some((_, idx)) = &share {
            // In the order the lines changed.
            let mut idx = idx.clone();
            idx.sort_unstable();
            idx.dedup();
            refs.extend(idx.iter().map(|&i| &parts[i]));
        }
        let reset = extra.as_ref().is_some_and(|(o, _)| o.reset);
        if let Some((_, owed)) = &extra {
            refs.extend(owed.iter());
        }
        if let Some(nonce) = extra.as_ref().and_then(|(o, _)| o.clock)
            && !reset
        {
            crate::glue::net::send_to_player(
                &mut *lv.host,
                player,
                playback::CHANNEL,
                &playback::response(nonce, tick),
            );
        }
        if refs.is_empty() && !reset {
            continue;
        }
        let messages = NET.with_borrow_mut(|n| n.dict.messages(uuid, tick, reset, &refs, view));
        for m in messages {
            crate::glue::net::send_to_player(&mut *lv.host, player, proto::CHANNEL, &m);
        }
    }
    // A client keeps the drawing of a still belt until its block entity changes: one that
    // starts carrying is touched, so its items get drawn. A turning belt is drawn every frame.
    // Only the touch matters, so the value is the tick: always new.
    for f in flips {
        if f.carrying && f.speed == 0.0 {
            crate::glue::drawn::publish_as(
                lv,
                f.controller,
                Tag::Long(i64::try_from(tick).unwrap_or(0)),
                false,
            );
        }
    }
}

fn gone(line: LineId) -> Part {
    let mut frame = Vec::new();
    proto::encode_frame(&Frame::Gone { line }, &mut frame);
    Part {
        controller: [0; 3],
        frame,
        items: Vec::new(),
    }
}

/// `player`'s client got `columns` of level `lv` (`chunk_sent`, or a slow client that caught
/// up): it is owed the lines whose controllers are in them.
pub fn chunk_sent(lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &[[i32; 2]]) {
    let dim = lv.dim;
    let wanted = crate::glue::column_filter(columns);
    let controllers: Vec<Pos> = with_world(|w| {
        w.dims[dim]
            .belts
            .keys()
            .filter(|p| wanted([p[0] >> 4, p[2] >> 4]))
            .copied()
            .collect()
    })
    .unwrap_or_default();
    if !controllers.is_empty() {
        owe(dim, player, |o| o.controllers.extend(controllers));
    }
}

/// `player` came into a level or into the world (`Subsystem::player_entered_level`): its
/// client drops every line and key. Without chunk tracking, or for the single-player owner (not
/// in the chunk watcher lists), it is owed every line of the level; otherwise its chunks bring
/// them (`chunk_sent`).
pub fn player_entered(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(level) = player.level(&*host) else {
        return;
    };
    let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    let Some(dim) = level_index(&dimension) else {
        return;
    };
    let all = !crate::glue::net::track_chunks() || player.is_singleplayer_owner(&*host);
    let controllers: Vec<Pos> = if all {
        with_world(|w| w.dims[dim].belts.keys().copied().collect()).unwrap_or_default()
    } else {
        Vec::new()
    };
    // What another level owed it is moot now.
    NET.with_borrow_mut(|n| {
        for (d, by) in n.owed.iter_mut() {
            if *d != dim {
                by.remove(&player.uuid());
            }
        }
    });
    owe(dim, player, |o| {
        o.reset = true;
        o.clock = None;
        o.controllers.extend(controllers);
    });
}

/// `player` logged in, or left the server: a client that connects knows no line and no key, so
/// the keys it was sent before (a reconnect keeps the uuid) and the snapshots it was owed go.
/// Its chunks bring the lines (`chunk_sent`), each with its keys. No `Reset` is owed: the new
/// client has nothing to drop, and a `Reset` published after a chunk's snapshot would drop it.
pub fn player_connection_changed(player: u128) {
    NET.with_borrow_mut(|n| {
        n.dict.forget_player(player);
        for by in n.owed.values_mut() {
            by.remove(&player);
        }
    });
}

/// Bytes from `player`'s client on `channel` (`Subsystem::client_message`). True when the
/// channel is the new core's: a request for snapshots of lines its copy lost track of, sent at
/// the next [`publish`] of the player's level.
pub fn client_message(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    channel: &str,
    data: &[u8],
) -> bool {
    if channel == playback::CHANNEL {
        if let Some(nonce) = playback::request(data)
            && let Some(level) = player.level(&*host)
            && let Some(dim) = level.dimension().id(&*host).and_then(level_index)
        {
            // Coalesce clock observations in the existing level outbox.
            owe(dim, player, |o| o.clock = Some(nonce));
        }
        return true;
    }
    if channel != proto::CHANNEL {
        return false;
    }
    let Some(mut lines) = proto::decode_want(data) else {
        return true;
    };
    lines.truncate(WANT_MAX);
    let dim = player
        .level(&*host)
        .and_then(|l| l.dimension().id(&*host).map(str::to_owned))
        .and_then(|d| level_index(&d));
    if let Some(dim) = dim
        && !lines.is_empty()
    {
        owe(dim, player, |o| o.lines.extend(lines));
    }
    true
}

/// The interner freed `ids` (`Interner::sweep`): each client gets their new keys before their
/// next use.
pub fn items_swept(ids: &[ItemId]) {
    NET.with_borrow_mut(|n| n.dict.forget_items(ids));
}

/// The world closed: forget the numbers, the dictionaries and what was owed.
pub fn world_closed() {
    NET.with_borrow_mut(|n| *n = Net::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use factory::net::double::TestLines;
    use factory::{Dir, Journal, LineShape, Slope};

    #[test]
    fn a_player_who_reconnects_gets_every_key_again_and_owes_nothing_old() {
        world_closed();
        let mut s = TestLines::new();
        let mut j = Journal::default();
        let a = s.create(
            LineShape {
                controller: [3, 64, 3],
                length: 4,
                facing: Dir::South,
                slope: Slope::Horizontal,
            },
            &mut j,
        );
        let iron = s.keys.intern("minecraft:iron_ingot");
        s.insert(a, iron, 1, 1.0, 0.0, &mut j);
        let part = Publisher::new().snapshot(a, &s).unwrap();
        let keys_sent = |s: &TestLines| {
            NET.with_borrow_mut(|n| n.dict.messages(7, 1, false, &[&part], s))
                .iter()
                .flat_map(|m| proto::decode(m).unwrap().frames)
                .filter(|f| matches!(f, Frame::Key { .. }))
                .count()
        };
        assert_eq!(keys_sent(&s), 1);
        assert_eq!(keys_sent(&s), 0, "the client knows the key");
        let mut host = FakeHost::new();
        host.join(7, 7);
        let player = host.player(7).unwrap();
        owe(0, player, |o| o.controllers.push([3, 64, 3]));
        // The player leaves; the same uuid connects again with an empty client.
        player_connection_changed(7);
        assert_eq!(keys_sent(&s), 1, "the new client gets the key again");
        assert!(NET.with_borrow(|n| n.owed.values().all(|by| !by.contains_key(&7))));
        world_closed();
    }

    #[test]
    fn clock_replies_coalesce_and_expire_on_disconnect() {
        world_closed();
        let mut host = FakeHost::new();
        host.join(7, 7);
        let player = host.player(7).unwrap();
        assert!(client_message(
            &mut host,
            player,
            playback::CHANNEL,
            &[1, 2]
        ));
        assert!(NET.with_borrow(|n| n.owed.is_empty()));
        for nonce in 1..=8 {
            owe(0, player, |o| o.clock = Some(nonce));
        }
        NET.with_borrow(|n| {
            let by = &n.owed[&0];
            assert_eq!(by.len(), 1);
            assert_eq!(by[&7].clock, Some(8));
            assert!(by[&7].lines.is_empty());
        });
        player_connection_changed(7);
        assert!(NET.with_borrow(|n| n.owed.values().all(|by| by.is_empty())));
        world_closed();
    }

    #[test]
    fn only_its_channel_is_taken() {
        world_closed();
        let mut host = FakeHost::new();
        host.join(7, 7);
        let player = host.player(7).unwrap();
        let want = proto::encode_want(&[LineId {
            index: 4,
            generation: 1,
        }]);
        assert!(!client_message(&mut host, player, "create:belt", &want));
        // Garbage on the channel is taken and dropped, before the player's level is looked up
        // (the fake host has no dimension names).
        assert!(client_message(&mut host, player, proto::CHANNEL, &[9, 9]));
        assert!(NET.with_borrow(|n| n.owed.is_empty()));
        world_closed();
    }

    #[test]
    fn owed_controllers_and_lines_are_snapshotted_once_and_missing_ones_are_gone() {
        let mut lines = TestLines::new();
        let mut j = Journal::default();
        let shape = LineShape {
            controller: [3, 64, 3],
            length: 4,
            facing: Dir::South,
            slope: Slope::Horizontal,
        };
        let a = lines.create(shape, &mut j);
        let missing = LineId {
            index: 9,
            generation: 0,
        };
        let mut host = FakeHost::new();
        host.join(7, 7);
        let o = Owed {
            player: host.player(7).unwrap(),
            reset: true,
            controllers: vec![[3, 64, 3], [100, 64, 100]],
            lines: vec![a, missing],
            clock: None,
        };
        let mut p = Publisher::new();
        let parts = owed_parts(&mut p, &o, &lines);
        let mut bytes = Vec::new();
        proto::encode_header(0, &mut bytes);
        for part in &parts {
            bytes.extend_from_slice(&part.frame);
        }
        let frames = proto::decode(&bytes).unwrap().frames;
        assert_eq!(frames.len(), 2);
        assert!(matches!(&frames[0], Frame::Line(s) if s.line == a && s.shape == shape));
        assert_eq!(frames[1], Frame::Gone { line: missing });
    }
}

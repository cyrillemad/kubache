//! What a track in hand shows before the second click (`TrackPlacement.clientTick`): with a pick
//! on the stack and the crosshair on a block, the connection the click would make is drawn,
//! green where it can be laid and red where it can't, its straight runs as two rail lines from
//! each end and its curve as the two rails along the bezier (dashed while it can't be laid), and
//! the action bar says whether it can (`track.valid_connection`) or why not. Looking at the top
//! of a block, the 5 × 5 blocks around show which second points would work (`hints`, Create's
//! checkered cluster), green or red. Outside creative the tracks and pavement the click would
//! take show over the hotbar, each lit while the inventory holds enough
//! (`BlueprintOverlayRenderer.displayTrackRequirements`); a turn with straight lead-ins (or one
//! already as large as it goes) tells the player the sprint key makes it as large as the ends
//! allow (`TrackPlacementOverlay`, `track.hold_for_smooth_curve`).
//!
//! Create works it out on the client. Here the client tells the server the block and face its
//! crosshair is on and whether the sprint key is held when they change, and the server, which
//! keeps the pick, the placement shape and the track's rules (`tracks::use_track`), answers
//! with what to draw, as the wrench's relocation preview does (`relocate`): one rule for the
//! click and its preview, the same for every player. The sprint key the click reads is the one
//! the client last told (`maximised`; Create's `PlaceExtendedCurvePacket`).
//!
//! Like Create's client (`tryConnect`'s `cached`, `hintPos`/`hintAngle`), a player's preview is
//! worked out again only when what it depends on changes: the block looked at, the look's
//! 8-degree heading bucket, the sprint key, the held stacks and the counts they can pay with.
//! A tick with none of that changed costs a few reads.

use super::super::server::ServerLevel;
use super::super::subsystem;
use super::tracks;
use crate::glue::items;
use crate::platform::{
    ClientHost, Hand, PlayerRef, Text, WorldDepth, WorldLine, WorldQuad, text::TextContent,
};
use create_engine::bezier::{Curve, bezier, bezier_derivative};
use create_engine::track::{self, End, Failure, Placement};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// Both ways: from the client the block and face its crosshair is on and the sprint key (empty:
/// none), from the server what to draw (empty: nothing).
pub const CHANNEL: &str = "create:track_preview";

type Vec3 = [f64; 3];

/// A block and the face of it the crosshair is on.
type Hover = ([i32; 3], [i32; 3]);

/// What a client hears from: its hover and whether the sprint key is held.
type Told = (Option<Hover>, bool);

/// What the click would take outside creative (`PlacementInfo.requiredTracks`,
/// `requiredPavement`) and whether the inventory holds it (`hasRequiredTracks`,
/// `hasRequiredPavement`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cost {
    tracks: u32,
    has_tracks: bool,
    pavement: u32,
    has_pavement: bool,
}

/// What a client draws: whether the connection can be laid, the ends and their straight runs,
/// the curve, the hints around a second point on a block's top, what it costs outside creative
/// and whether the sprint key's tip applies.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    valid: bool,
    ends: [Vec3; 2],
    axes: [Vec3; 2],
    normals: [Vec3; 2],
    extents: [i32; 2],
    curve: Option<[Vec3; 6]>,
    hints: Vec<([i32; 3], bool)>,
    cost: Option<Cost>,
    tip: bool,
}

/// What a preview depends on (Create's `hoveringPos`, `lastItem`, `hoveringMaxed`,
/// `hoveringAngle`), with the counts the player can pay with (its overlay and its
/// `not_enough_*`) and the off hand (its pavement and girder).
#[derive(Clone, Debug, PartialEq)]
struct Key {
    hover: Hover,
    heading: i32,
    sprint: bool,
    creative: bool,
    main: Option<crate::platform::ItemStack>,
    off: Option<crate::platform::ItemStack>,
    found: (u32, u32),
}

/// What the server last sent a player: the bytes, the game time their action bar was last
/// written (it fades after a while; Create writes it every tick), what they depended on and the
/// action bar's line.
struct Sent {
    bytes: Vec<u8>,
    said: i64,
    key: Option<Key>,
    line: Option<(&'static str, Option<&'static str>)>,
}

thread_local! {
    /// The server's: each player's hover and sprint key, as their client last said.
    static HOVERS: RefCell<HashMap<u128, (Hover, bool)>> = RefCell::new(HashMap::new());
    /// The server's: what each player was last sent.
    static SENT: RefCell<HashMap<u128, Sent>> = RefCell::new(HashMap::new());
    /// The client's: what it last told.
    static TOLD: Cell<Told> = const { Cell::new((None, false)) };
    /// The client's: what the server says to draw.
    static PREVIEW: RefCell<Option<Shown>> = const { RefCell::new(None) };
    /// The client's `extraTipWarmup`: ticks the sprint key's tip has applied, up to 20.
    static TIP_WARMUP: Cell<u32> = const { Cell::new(0) };
    /// The client's `animation`: 0 (red) to 1 (green), chasing whether the connection is valid.
    static ANIMATION: Cell<f32> = const { Cell::new(0.0) };
}

/// Valid green and invalid red (`TrackPlacement`'s `0x95CD41` and `0xEA5C2B`).
const GREEN: u32 = 0x95_CD41;
const RED: u32 = 0xEA_5C2B;

/// How often the action bar is written again while the hover stays, in ticks.
const RESAY: i64 = 20;

pub fn forget() {
    HOVERS.with_borrow_mut(HashMap::clear);
    SENT.with_borrow_mut(HashMap::clear);
}

pub fn client_reset() {
    PREVIEW.with_borrow_mut(|p| *p = None);
    TOLD.set((None, false));
    TIP_WARMUP.set(0);
}

/// Whether `player`'s client last said the sprint key is held: their click makes the turn as
/// large as its ends allow (`TrackBlockItem.useOn`'s `extend`).
pub fn maximised(player: PlayerRef) -> bool {
    HOVERS.with_borrow(|h| h.get(&player.uuid()).is_some_and(|(_, sprint)| *sprint))
}

/// What the client tells now: with a track holding a pick in the main hand, the block and face
/// under the crosshair; and the sprint key.
fn telling(host: &dyn ClientHost) -> Told {
    let picked = host
        .local_player()
        .and_then(|p| items::held(host, p, Hand::Main))
        .is_some_and(|s| {
            is_track(host, &s) && items::custom(&s).contains_key(&tracks::SELECTION.into())
        });
    let hover = match host.crosshair_target() {
        Some(crate::platform::CrosshairTarget::Block { pos, hit, .. }) if picked => {
            Some(([pos.x, pos.y, pos.z], hit.face))
        }
        _ => None,
    };
    (hover, crate::glue::keys::down(host, "key.sprint"))
}

fn tell(host: &mut dyn ClientHost, told: Told) {
    TOLD.set(told);
    let (hover, sprint) = told;
    if hover.is_none() {
        PREVIEW.with_borrow_mut(|p| *p = None);
    }
    let mut m = Vec::new();
    if let Some((pos, face)) = hover {
        for v in pos.into_iter().chain(face) {
            m.extend(v.to_le_bytes());
        }
        m.push(u8::from(sprint));
    }
    crate::glue::net::send_to_server(host, CHANNEL, &m);
}

/// The client's tick: what it tells is sent when it changes; the sprint key's tip warms up while
/// the server says it applies (`extraTipWarmup`).
pub fn client_tick(host: &mut dyn ClientHost) {
    let told = telling(&*host);
    if TOLD.get() != told {
        tell(host, told);
    }
    let (shown, valid, applies) = PREVIEW.with_borrow(|p| {
        p.as_ref()
            .map_or((false, false, false), |s| (true, s.valid, s.tip))
    });
    TIP_WARMUP.set(if applies {
        (TIP_WARMUP.get() + 1).min(20)
    } else {
        0
    });
    // `animation.chase(valid ? 1 : 0, 0.25, EXP)`, ticked while a preview shows.
    if shown {
        ANIMATION.set(chase(ANIMATION.get(), if valid { 1.0 } else { 0.0 }));
    }
}

/// One `tickChaser` of `LerpedFloat.chase(target, 0.25, Chaser.EXP)`: on the target once within
/// `Mth.equal`'s 1e-5 of it, else a quarter of the way there.
fn chase(value: f32, target: f32) -> f32 {
    if (f64::from(target) - f64::from(value)).abs() < 1.0e-5 {
        target
    } else {
        value + (target - value) * 0.25
    }
}

/// `Color.mixColors` of two RGB colours, `w` of the way from `a` to `b`, per channel truncated.
fn mix(a: u32, b: u32, w: f32) -> u32 {
    let ch = |c: u32, shift: u32| ((c >> shift) & 0xFF) as f32;
    [16, 8, 0].iter().fold(0, |out, &shift| {
        let v = ch(a, shift) + (ch(b, shift) - ch(a, shift)) * w;
        out | ((v as u32 & 0xFF) << shift)
    })
}

/// The client's click with a track in hand: the sprint key as it is now goes ahead of the click
/// (Create's `sendExtenderPacket` on `RightClickBlock`), so the server lays what was shown.
pub fn before_click(host: &mut dyn ClientHost) {
    let told = telling(&*host);
    if TOLD.get() != told {
        tell(host, told);
    }
}

/// Whether `stack` is a track.
fn is_track(host: &dyn crate::platform::Host, stack: &crate::platform::ItemStack) -> bool {
    crate::platform::Identifier::parse("create:track")
        .ok()
        .and_then(|id| host.item_key(&id))
        .is_some_and(|k| k == stack.item())
}

/// A client's word: its hover and sprint key, or none.
pub fn client_message(player: PlayerRef, data: &[u8]) {
    HOVERS.with_borrow_mut(|h| match parse_hover(data) {
        Some(told) => {
            h.insert(player.uuid(), told);
        }
        None => {
            h.remove(&player.uuid());
        }
    });
}

/// A hover as the client writes it: a block, a face one step from it, and the sprint key.
fn parse_hover(data: &[u8]) -> Option<(Hover, bool)> {
    let (ints, sprint) = match data.len() {
        25 => (&data[..24], data[24] != 0),
        _ => return None,
    };
    let ints: Vec<i32> = ints
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c))
        .collect();
    match ints[..] {
        [x, y, z, fx, fy, fz] if fx.abs() + fy.abs() + fz.abs() == 1 => {
            Some((([x, y, z], [fx, fy, fz]), sprint))
        }
        _ => None,
    }
}

/// `tryConnect`'s `lookAngle`: the look's heading in 8-degree buckets,
/// `(int) (22.5 + deg(atan2(z, x)) % 360) / 8`, truncating as Java does.
fn heading(look: Vec3) -> i32 {
    let deg = (look[2].atan2(look[0]) * 180.0 / std::f64::consts::PI) as f32;
    (22.5 + f64::from(deg % 360.0)) as i32 / 8
}

/// `tryConnect` as the second click at `pos2` would call it, `shape2` the track there (or the one
/// the click would place), with the player's items outside creative (`found`, against what
/// `held` costs): a valid connection they can't pay for is refused `not_enough_tracks` (or
/// `_pavement`) with nothing to draw, as Create's simulated pass does. The cost, outside
/// creative, once the connection itself can be made.
fn evaluate(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    from: End,
    second: ([i32; 3], track::TrackShape),
    look: Vec3,
    sprint: bool,
    found: Option<(u32, u32)>,
) -> (Placement, Option<Cost>) {
    let mut info = tracks::connect(lv, from, second, look, sprint, true);
    let Some((tracks_found, pavement_found)) = found else {
        return (info, None);
    };
    if !info.valid {
        return (info, None);
    }
    let laying = tracks::laying(lv, &info, player);
    let tracks = u32::try_from(laying.tracks).unwrap_or(0);
    let pavement = u32::try_from(laying.pavement).unwrap_or(0);
    let mut cost = Cost {
        tracks,
        has_tracks: true,
        pavement,
        has_pavement: true,
    };
    if tracks_found < tracks {
        cost.has_tracks = false;
        info.valid = false;
        info.curve = None;
        info.message = Some(Failure::NotEnoughTracks);
    } else if pavement_found < pavement {
        cost.has_pavement = false;
        info.valid = false;
        info.curve = None;
        info.message = Some(Failure::NotEnoughPavement);
    }
    (info, Some(cost))
}

/// What `player`, holding a track with a pick in the main hand and looking at `hover` (the
/// sprint key held or not), is shown, and the action bar's line (its `track.` key and colour).
/// None without a pick, or where the click would lay nothing.
fn shown_for(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    hover: Hover,
    sprint: bool,
    found: Option<(u32, u32)>,
) -> Option<(Shown, &'static str, Option<&'static str>)> {
    let host = &*lv.host;
    let stack = items::held(host, player, Hand::Main)?;
    if !is_track(host, &stack) {
        return None;
    }
    let from = tracks::selection(&stack)?;
    let look = player.entity().view_vector(host)?;
    let (pos, face) = hover;
    let here = lv.block_state(pos)?;
    // The second end: the track looked at, else the one the click would place
    // (`getPlacementState` against the face, past a block that can't be replaced).
    let (pos2, shape2) = match tracks::shape_of(host, here) {
        Some(shape) => (pos, shape),
        None => {
            let p = tracks::clicked_pos(lv, here, pos, face)?;
            (p, tracks::placement_shape(lv, player, p)?)
        }
    };
    let (info, cost) = evaluate(lv, player, from, (pos2, shape2), look, sprint, found);
    let (key, colour) = match (info.valid, info.message) {
        (true, _) => ("valid_connection", Some("green")),
        (false, Some(Failure::SecondPoint)) => ("second_point", Some("white")),
        (false, Some(m)) => (m.key(), Some("red")),
        (false, None) => ("", None),
    };
    // The 5 × 5 hints: the same track shape put down around the point, on a block's top, each
    // as the click there would go (the items included).
    let mut hints = Vec::new();
    if face == [0, 1, 0] {
        for dx in -2..=2 {
            for dz in -2..=2 {
                let p = [pos2[0] + dx, pos2[1], pos2[2] + dz];
                let ok = evaluate(lv, player, from, (p, shape2), look, sprint, found)
                    .0
                    .valid;
                hints.push(([p[0], p[1] - 1, p[2]], ok));
            }
        }
    }
    let curve = info.curve.as_ref().map(|c| {
        [
            c.starts[0],
            c.starts[1],
            c.axes[0],
            c.axes[1],
            c.normals[0],
            c.normals[1],
        ]
    });
    // `extraTipWarmup` grows while the connection is valid and either the turn is already as
    // large as it goes or both ends have a straight lead-in; `TrackPlacementOverlay` shows only
    // for a curve.
    let tip = info.valid
        && info.curve.is_some()
        && (sprint || (info.extents[0] != 0 && info.extents[1] != 0));
    let shown = Shown {
        valid: info.valid,
        ends: info.ends,
        axes: info.axes,
        normals: info.normals,
        extents: if info.valid { info.extents } else { [0, 0] },
        curve,
        hints,
        cost,
        tip,
    };
    Some((shown, key, colour))
}

fn encode(s: &Shown) -> Vec<u8> {
    let mut m = vec![u8::from(s.valid)];
    let f = |m: &mut Vec<u8>, v: Vec3| {
        for x in v {
            m.extend(x.to_le_bytes());
        }
    };
    for v in s.ends.iter().chain(&s.axes).chain(&s.normals) {
        f(&mut m, *v);
    }
    for e in s.extents {
        m.extend(e.to_le_bytes());
    }
    match &s.curve {
        Some(c) => {
            m.push(1);
            for v in c {
                f(&mut m, *v);
            }
        }
        None => m.push(0),
    }
    m.extend((s.hints.len() as u16).to_le_bytes());
    for (p, ok) in &s.hints {
        for v in p {
            m.extend(v.to_le_bytes());
        }
        m.push(u8::from(*ok));
    }
    match s.cost {
        Some(c) => {
            m.push(1);
            m.extend(c.tracks.to_le_bytes());
            m.push(u8::from(c.has_tracks));
            m.extend(c.pavement.to_le_bytes());
            m.push(u8::from(c.has_pavement));
        }
        None => m.push(0),
    }
    m.push(u8::from(s.tip));
    m
}

fn decode(data: &[u8]) -> Option<Shown> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = data.get(at..at + n)?;
        at += n;
        Some(s)
    };
    let vec3 = |b: &[u8]| -> Vec3 {
        std::array::from_fn(|i| {
            crate::glue::finite_f64(f64::from_le_bytes(
                b[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]),
            ))
        })
    };
    let valid = take(1)?[0] != 0;
    let mut v = [[0.0; 3]; 6];
    for slot in &mut v {
        *slot = vec3(take(24)?);
    }
    let i32_of = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap_or([0; 4]));
    let u32_of = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap_or([0; 4]));
    let extents = [i32_of(take(4)?), i32_of(take(4)?)];
    let curve = if take(1)?[0] != 0 {
        let mut c = [[0.0; 3]; 6];
        for slot in &mut c {
            *slot = vec3(take(24)?);
        }
        Some(c)
    } else {
        None
    };
    let n = u16::from_le_bytes(take(2)?.try_into().ok()?);
    let mut hints = Vec::with_capacity(usize::from(n).min(64));
    for _ in 0..n.min(64) {
        let b = take(13)?;
        hints.push((
            [i32_of(&b[0..4]), i32_of(&b[4..8]), i32_of(&b[8..12])],
            b[12] != 0,
        ));
    }
    let cost = if take(1)?[0] != 0 {
        let b = take(10)?;
        Some(Cost {
            tracks: u32_of(&b[0..4]),
            has_tracks: b[4] != 0,
            pavement: u32_of(&b[5..9]),
            has_pavement: b[9] != 0,
        })
    } else {
        None
    };
    let tip = take(1)?[0] != 0;
    Some(Shown {
        valid,
        ends: [v[0], v[1]],
        axes: [v[2], v[3]],
        normals: [v[4], v[5]],
        extents,
        curve,
        hints,
        cost,
        tip,
    })
}

/// What `player`'s preview depends on now, looking at `hover` with the sprint key `sprint`.
fn key_for(lv: &ServerLevel<'_>, player: PlayerRef, hover: Hover, sprint: bool) -> Option<Key> {
    let host = &*lv.host;
    let main = items::held(host, player, Hand::Main);
    let creative = items::creative(host, player);
    let found = match (&main, creative) {
        (Some(s), false) => tracks::found(lv, player, s.item()),
        _ => (0, 0),
    };
    Some(Key {
        hover,
        heading: heading(player.entity().view_vector(host)?),
        sprint,
        creative,
        main,
        off: items::held(host, player, Hand::Off),
        found,
    })
}

/// The server's tick in `lv`: each hovering player of this level is sent what their click would
/// do when it changes, and told on the action bar (again every second while it stays). A player
/// whose hover or pick went is sent nothing to draw once. The preview is worked out again only
/// when what it depends on changed (`Key`).
pub fn tick(lv: &mut ServerLevel<'_>) {
    let hovers: Vec<(u128, (Hover, bool))> =
        HOVERS.with_borrow(|h| h.iter().map(|(k, v)| (*k, *v)).collect());
    let gone: Vec<u128> = SENT.with_borrow(|s| {
        s.keys()
            .filter(|k| !hovers.iter().any(|(p, _)| p == *k))
            .copied()
            .collect()
    });
    for uuid in gone {
        SENT.with_borrow_mut(|s| s.remove(&uuid));
        if let Some(player) = lv.host.player(uuid) {
            crate::glue::net::send_to_player(lv.host, player, CHANNEL, &[]);
        }
    }
    let now = lv.game_time();
    for (uuid, (hover, sprint)) in hovers {
        let Some(player) = lv.host.player(uuid) else {
            HOVERS.with_borrow_mut(|h| h.remove(&uuid));
            continue;
        };
        let in_level = player
            .level(&*lv.host)
            .and_then(|l| l.dimension().id(&*lv.host).map(str::to_owned))
            .is_some_and(|d| super::super::world::level_index(&d) == Some(lv.dim));
        if !in_level {
            continue;
        }
        let key = key_for(lv, player, hover, sprint);
        let same =
            key.is_some() && SENT.with_borrow(|s| s.get(&uuid).is_some_and(|last| last.key == key));
        let (bytes, line, changed) = if same {
            let (bytes, line) = SENT.with_borrow(|s| {
                let last = &s[&uuid];
                (last.bytes.clone(), last.line)
            });
            (bytes, line, false)
        } else {
            let found = key.as_ref().and_then(|k| (!k.creative).then_some(k.found));
            let shown = shown_for(lv, player, hover, sprint, found);
            let bytes = shown
                .as_ref()
                .map(|(s, _, _)| encode(s))
                .unwrap_or_default();
            let line = shown.as_ref().map(|(_, k, c)| (*k, *c));
            let changed = SENT.with_borrow(|s| s.get(&uuid).is_none_or(|last| last.bytes != bytes));
            (bytes, line, changed)
        };
        let last_said = SENT.with_borrow(|s| s.get(&uuid).map(|l| l.said));
        let resay = last_said.is_none_or(|t| now - t >= RESAY);
        if changed {
            crate::glue::net::send_to_player(lv.host, player, CHANNEL, &bytes);
        }
        let mut said = last_said.unwrap_or(now);
        if let Some((key, colour)) = line
            && !key.is_empty()
            && (changed || resay)
        {
            tracks::say(lv, player, &format!("track.{key}"), colour);
            said = now;
        }
        SENT.with_borrow_mut(|s| {
            s.insert(
                uuid,
                Sent {
                    bytes,
                    said,
                    key,
                    line,
                },
            )
        });
    }
}

/// The server's preview, for the client.
pub fn server_message(data: &[u8]) {
    PREVIEW.with_borrow_mut(|p| *p = decode(data));
}

/// Over the hotbar, while a preview shows: outside creative the items the click would take
/// (`BlueprintOverlayRenderer.renderOverlay` for `displayTrackRequirements`), and the sprint
/// key's tip once it has applied for 4 ticks (`TrackPlacementOverlay`). Not with a screen open
/// or in spectator.
pub fn hud(host: &dyn ClientHost, draw: &mut dyn crate::platform::DrawContext) {
    if host.mod_screen().is_some() || host.screen_title().is_some() {
        return;
    }
    let Some(player) = host.local_player() else {
        return;
    };
    if player.game_mode(host) == Some(crate::platform::GameMode::Spectator) {
        return;
    }
    let Some((valid, curve, cost)) =
        PREVIEW.with_borrow(|p| p.as_ref().map(|s| (s.valid, s.curve.is_some(), s.cost)))
    else {
        return;
    };
    let size = draw.size();
    // `displayTrackRequirements` when the connection is valid or the items are short: the
    // tracks, then the off hand's pavement, in stacks of 64, each in a lit slot when the
    // inventory holds enough and with its count in gold when not.
    if let Some(c) = cost
        && (valid || !c.has_tracks || !c.has_pavement)
    {
        let mut ingredients: Vec<(crate::platform::ItemStack, bool)> = Vec::new();
        let off = items::held(host, player, Hand::Off);
        for (count, has, base) in [
            (
                c.tracks,
                c.has_tracks,
                crate::glue::packages::body::new_stack(host, "create:track", 1),
            ),
            (c.pavement, c.has_pavement, off),
        ] {
            let Some(base) = base else { continue };
            let mut left = count;
            while left > 0 {
                let n = left.min(64);
                left -= n;
                if let Some(s) = crate::glue::packages::body::with_count(&base, n) {
                    ingredients.push((s, has));
                }
            }
        }
        let w = 21.0 * ingredients.len() as f32;
        let mut x = ((size[0] - w) / 2.0).floor();
        let y = size[1] - 100.0;
        for (stack, has) in &ingredients {
            let slot = if *has {
                [0.0, 46.0, 22.0, 22.0]
            } else {
                [0.0, 68.0, 22.0, 22.0]
            };
            draw.sprite("create:gui/widgets", slot, [x, y, 22.0, 22.0], None);
            let count = (!has).then(|| format!("\u{a7}6{}", stack.count()));
            draw.gui_draw_item_with(stack, [x + 3.0, y + 3.0], count.as_deref());
            x += 21.0;
        }
    }
    let warmup = TIP_WARMUP.get();
    if !valid || !curve || warmup < 4 {
        return;
    }
    let active = crate::glue::keys::down(host, "key.sprint");
    let mut key = Text::new(TextContent::Keybind("key.sprint".into()));
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some(if active { "white" } else { "gray" }.to_owned());
    key = key.with_style(style);
    let text = Text::translate("create.track.hold_for_smooth_curve", vec![key]);
    let width = draw.text_width_styled(&text);
    let x = ((size[0] - width) / 2.0).floor();
    let y = size[1] - 61.0;
    let alpha = ((warmup as f32 - 4.0) / 3.0).clamp(0.1, 1.0);
    let argb = (((alpha * 255.0) as u32) << 24) | 0x4A_DB4A;
    let _ = draw.draw_gui(&mut |canvas| canvas.text(&text, [x, y], argb, false));
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn normalize(a: Vec3) -> Vec3 {
    let l = length(a);
    if l < 1.0e-9 { a } else { scale(a, 1.0 / l) }
}
fn lerp(t: f64, from: Vec3, to: Vec3) -> Vec3 {
    add(from, scale(sub(to, from), t))
}

/// A rail line from `a` to `b`, `width` blocks across: its top face (both windings, seen from
/// above and below) and its centre line, as Create's outliner draws a line as a thin box.
fn rail(
    quads: &mut Vec<WorldQuad>,
    lines: &mut Vec<WorldLine>,
    a: Vec3,
    b: Vec3,
    width: f64,
    colour: u32,
) {
    let d = [b[0] - a[0], b[2] - a[2]];
    let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if l > 1.0e-6 {
        let side = [-d[1] / l * width / 2.0, d[0] / l * width / 2.0];
        let c = |p: Vec3, s: f64| [p[0] + side[0] * s, p[1] + width / 2.0, p[2] + side[1] * s];
        for corners in [
            [c(a, -1.0), c(a, 1.0), c(b, 1.0), c(b, -1.0)],
            [c(b, -1.0), c(b, 1.0), c(a, 1.0), c(a, -1.0)],
        ] {
            quads.push(WorldQuad::new(corners, colour, WorldDepth::Tested));
        }
    }
    lines.push(WorldLine::new(a, b, colour, 2.0, WorldDepth::Tested));
}

/// `TrackPlacement.clientTick`'s lines and hints for what the server sent.
pub fn prepare_render_buffers(event: &mut crate::platform::PrepareRenderBuffersEvent<'_>) {
    let (quads, lines) = PREVIEW.with_borrow(|p| {
        let mut quads = Vec::new();
        let mut lines = Vec::new();
        let Some(s) = p else {
            return (quads, lines);
        };
        // `animation`: red to green as the connection becomes valid, over a few ticks.
        let anim = ANIMATION.get();
        let colour = 0xFF00_0000 | mix(RED, GREEN, anim);
        let up = [0.0, 4.0 / 16.0, 0.0];
        // Each end's two rails along its straight run (`line`): from a little behind the end to
        // its extent (two short of it with no curve, where the run ends on the other end).
        for i in 0..2 {
            let v = s.ends[i];
            let a = normalize(s.axes[i]);
            let n = scale(cross(s.normals[i], a), 15.0 / 16.0);
            let o = scale(a, 0.125);
            let extent = s.extents[i]
                - if s.curve.is_none() && s.extents[i] > 0 {
                    2
                } else {
                    0
                };
            let ex = scale(a, f64::from(extent) * length(s.axes[i]));
            for side in [n, scale(n, -1.0)] {
                let from = add(add(v, side), up);
                rail(
                    &mut quads,
                    &mut lines,
                    sub(from, o),
                    add(from, ex),
                    1.0 / 8.0,
                    colour,
                );
            }
        }
        // The curve's rails, segment by segment, each drawn whole when it can be laid and an
        // eighth of it about its middle when not.
        if let Some(c) = &s.curve {
            let curve = Curve::new([c[0], c[1]], [c[2], c[3]], [c[4], c[5]]);
            let [end1, end2] = curve.starts;
            let [finish1, finish2] = curve.finishes;
            let segments = curve.segments.clamp(1, 512);
            // `s` and `lw`: each segment drawn whole and thick when valid, an eighth of it about
            // its middle and thin when not, in between while the animation runs.
            let part = f64::from(anim * 7.0 / 8.0 + 1.0 / 8.0);
            let width = f64::from(anim / 16.0 + 1.0 / 16.0);
            let mut previous: Option<(Vec3, Vec3)> = None;
            for i in 0..=segments {
                let t = i as f64 / segments as f64;
                let result = bezier(end1, end2, finish1, finish2, t);
                let derivative = normalize(bezier_derivative(end1, end2, finish1, finish2, t));
                let normal = scale(cross(curve.normal(t), derivative), 15.0 / 16.0);
                let rail1 = add(add(result, normal), up);
                let rail2 = add(sub(result, normal), up);
                if let Some((p1, p2)) = previous {
                    for (prev, now) in [(p1, rail1), (p2, rail2)] {
                        let middle = scale(add(prev, now), 0.5);
                        rail(
                            &mut quads,
                            &mut lines,
                            lerp(part, middle, prev),
                            lerp(part, middle, now),
                            width,
                            colour,
                        );
                    }
                }
                previous = Some((rail1, rail2));
            }
        }
        // The hints: the top of each block under a point tried, checkered in Create, here a
        // translucent square; only when some work and some don't
        // (`!hints.either(Collection::isEmpty)`).
        let both = s.hints.iter().any(|h| h.1) && s.hints.iter().any(|h| !h.1);
        for (p, ok) in s.hints.iter().filter(|_| both) {
            let y = f64::from(p[1]) + 1.0 + 1.0 / 64.0;
            let (x0, z0) = (f64::from(p[0]) + 0.0625, f64::from(p[2]) + 0.0625);
            let (x1, z1) = (x0 + 0.875, z0 + 0.875);
            let c = 0x6000_0000 | if *ok { GREEN } else { RED };
            quads.push(WorldQuad::new(
                [[x0, y, z0], [x0, y, z1], [x1, y, z1], [x1, y, z0]],
                c,
                WorldDepth::Tested,
            ));
            quads.push(WorldQuad::new(
                [[x1, y, z0], [x1, y, z1], [x0, y, z1], [x0, y, z0]],
                c,
                WorldDepth::Tested,
            ));
        }
        (quads, lines)
    });
    subsystem::prepare_quads(event, &quads);
    subsystem::prepare_lines(event, &lines);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_server_sends_reads_back_as_it_was() {
        let s = Shown {
            valid: true,
            ends: [[1.5, 64.0, 2.0], [9.0, 64.0, 10.5]],
            axes: [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],
            normals: [[0.0, 1.0, 0.0]; 2],
            extents: [2, 0],
            curve: Some([
                [1.5, 64.0, 4.0],
                [9.0, 64.0, 10.5],
                [0.0, 0.0, 1.0],
                [-1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
            ]),
            hints: vec![([1, 63, 2], true), ([-3, 63, 0], false)],
            cost: Some(Cost {
                tracks: 130,
                has_tracks: false,
                pavement: 7,
                has_pavement: true,
            }),
            tip: true,
        };
        assert_eq!(decode(&encode(&s)), Some(s.clone()));
        let none = Shown {
            curve: None,
            hints: Vec::new(),
            cost: None,
            tip: false,
            ..s
        };
        assert_eq!(decode(&encode(&none)), Some(none));
        assert_eq!(decode(&[]), None);
        assert_eq!(decode(&[1, 2, 3]), None);
    }

    #[test]
    fn a_hover_needs_a_block_one_face_and_the_sprint_key() {
        let bytes = |v: [i32; 6], sprint: u8| {
            let mut b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            b.push(sprint);
            b
        };
        assert_eq!(
            parse_hover(&bytes([3, 64, -2, 0, 1, 0], 0)),
            Some((([3, 64, -2], [0, 1, 0]), false))
        );
        assert_eq!(
            parse_hover(&bytes([3, 64, -2, 0, 1, 0], 1)),
            Some((([3, 64, -2], [0, 1, 0]), true))
        );
        assert_eq!(parse_hover(&bytes([3, 64, -2, 1, 1, 0], 0)), None);
        // The old six-int word, without the key, is not one.
        assert_eq!(parse_hover(&bytes([3, 64, -2, 0, 1, 0], 0)[..24]), None);
        assert_eq!(parse_hover(&[]), None);
    }

    #[test]
    fn the_colour_runs_from_red_to_green() {
        assert_eq!(mix(RED, GREEN, 0.0), RED);
        assert_eq!(mix(RED, GREEN, 1.0), GREEN);
        // Halfway: (0xEA + 0x95) / 2 = 0xBF, (0x5C + 0xCD) / 2 = 0x94 (truncated), (0x2B + 0x41) / 2.
        assert_eq!(mix(RED, GREEN, 0.5), 0xBF_9436);
        let mut v = 0.0;
        let mut ticks = 0;
        while v < 1.0 {
            v = chase(v, 1.0);
            ticks += 1;
        }
        assert!((35..50).contains(&ticks), "{ticks}");
        assert!(chase(0.5, 0.0) < 0.5);
    }

    #[test]
    fn the_heading_buckets_are_java_s() {
        // `(int) (22.5 + deg % 360) / 8`, truncating toward zero both times.
        assert_eq!(heading([1.0, 0.0, 0.0]), 2);
        assert_eq!(heading([0.0, 0.0, 1.0]), 14);
        assert_eq!(heading([-1.0, 0.0, 0.0]), 25);
        // -90°: 22.5 - 90 = -67.5 -> -67 -> -8.
        assert_eq!(heading([0.0, 0.0, -1.0]), -8);
        // A few degrees apart stay in one bucket.
        let a = 3.0f64.to_radians();
        assert_eq!(heading([a.cos(), 0.0, a.sin()]), 3);
    }
}

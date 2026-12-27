//! The placement helpers' feedback (catnip's `PlacementClient`): while a held item's placement
//! helper would place a block from the one looked at, the block it would place shows there as a
//! ghost (`ghost.rs`) and an arrow beside the crosshair points toward it, fading in over 10
//! ticks and out at twice that pace. Shafts, cogs and the helpers of `helpers.rs` follow the
//! client's crosshair. Other helpers still use the server's placement hint. The server validates every click.
//!
//! The arrow is Ponder's default `TEXTURE` indicator (`PlacementClient.textured`): a frame of
//! Ponder's sheet of 16 arrows (`create:gui/placement_indicator`, MIT), the angle toward the
//! target chased each frame (`LerpedFloat.angular`, `Chaser.EXP` at 0.25) and snapped to 22.5
//! degrees, 18 GUI pixels square over the crosshair, its alpha the fade-in squared.

use super::super::net;
use super::super::server::ServerLevel;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::platform::{
    ClientHost, DrawContext, Hand, Host, HostBlockStates, ItemKey, PlayerRef, ServerHost,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub(super) const CHANNEL: &str = "create:placement";

/// The items whose placement helpers have a target (`matchesItem`).
fn helped(id: &str) -> bool {
    matches!(
        id,
        "create:shaft"
            | "create:cogwheel"
            | "create:large_cogwheel"
            | "create:metal_girder"
            | "create:copycat_panel"
            | "create:copycat_step"
            | "create:white_sail"
            | "create:sail_frame"
            | "create:display_board"
    ) || (id.starts_with("create:") && (id.ends_with("_table_cloth") || id.ends_with("_ladder")))
}

/// `PoleHelper`'s range for `player` (`placementAssistRange`, 4 more with one extendo grip in
/// hand, as the single range modifier follows the hands).
pub(crate) fn assist_range(host: &dyn Host, player: PlayerRef) -> usize {
    let grip = |hand| {
        crate::glue::items::held(host, player, hand)
            .is_some_and(|s| s.item().name(host) == "create:extendo_grip")
    };
    create_engine::place::assist_range(grip(Hand::Main), grip(Hand::Off))
}

/// A target and its ghost's block state.
type Sent = ([i32; 3], String);

thread_local! {
    /// The target and ghost last sent to each player.
    static SENT: RefCell<HashMap<u128, Option<Sent>>> = RefCell::new(HashMap::new());
}

/// The ghost's state (`withGhostState(blockItem.getBlock().defaultBlockState())`, through the
/// offset's transform): `item`'s block's default state with `props` set, as its string.
fn ghost_state(host: &dyn Host, item: ItemKey, props: &[(&str, String)]) -> Option<String> {
    host.block_state_string(super::helpers::helped_state(host, item, props)?)
}

/// `PlacementClient.checkHelpers` for `player`, on the server: the first helper of the main
/// hand's item, then the off hand's, with a target from the block looked at, and its ghost.
fn target(host: &mut dyn ServerHost, player: PlayerRef) -> Option<Sent> {
    let living = host.living(player.entity())?;
    let stacks: Vec<_> = [Hand::Main, Hand::Off]
        .into_iter()
        .filter_map(|h| living.hand_item(&*host, h))
        .filter(|s| {
            let id = s.item().name(&*host);
            helped(&id) && !crate::server_placement_banned(&id)
        })
        .collect();
    if stacks.is_empty() {
        return None;
    }
    // `if (mc.player.isShiftKeyDown()) return`.
    if super::super::items::sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
        return None;
    }
    let reach = living
        .attribute_value(&*host, "minecraft:block_interaction_range")
        .unwrap_or(4.5);
    let hit = player.entity().pick(&*host, reach, false)?;
    if hit.miss {
        return None;
    }
    let dimension = player.dimension(&*host)?.to_string();
    let lv = ServerLevel::new(host, &dimension)?;
    let (pos, point) = (hit.block, hit.location);
    stacks.iter().find_map(|s| {
        let item = s.item();
        let id = item.name(&*lv.host);
        let range = assist_range(&*lv.host, player);
        let (at, props) = super::super::transmission::helper_target(&lv, pos, point, &id, range)
            .or_else(|| super::super::copycat::helper_target(&lv, pos, point, &id, range))
            .or_else(|| super::super::display::helper_target(&lv, pos, point, &id))
            .or_else(|| super::super::decor::helper_target(&lv, player, pos, point, item))?;
        Some((at, ghost_state(&*lv.host, item, &props).unwrap_or_default()))
    })
}

/// Each player's tick: their target, sent when it changed.
pub(super) fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    let now = target(host, player);
    let key = player.uuid();
    if SENT.with_borrow(|s| s.get(&key).cloned().unwrap_or(None)) == now {
        return;
    }
    SENT.with_borrow_mut(|s| s.insert(key, now.clone()));
    let mut out = vec![u8::from(now.is_some())];
    if let Some((at, ghost)) = now {
        for v in at {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(ghost.as_bytes());
    }
    net::send_to_player(host, player, CHANNEL, &out);
}

pub(super) fn world_closed() {
    SENT.with_borrow_mut(HashMap::clear);
}

// ---------------------------------------------------------------------------------------------
// The client

thread_local! {
    /// The last non-kinetic hint, staged until the next local tick. A late
    /// server packet must never overwrite a local ghost between frames.
    static REMOTE: RefCell<Option<Sent>> = const { RefCell::new(None) };
    /// `PlacementClient.target`, `lastTarget` and `animationTick`.
    static TARGET: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    static LAST: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
    static ANIMATION: Cell<u32> = const { Cell::new(0) };
    /// `PlacementClient.angle`: its value and its value before its last chase.
    static ANGLE: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
    /// The ghost's block state at the target.
    static GHOST: RefCell<String> = const { RefCell::new(String::new()) };
}

pub(super) fn reset() {
    REMOTE.with_borrow_mut(|r| *r = None);
    TARGET.set(None);
    LAST.set(None);
    ANIMATION.set(0);
    GHOST.with_borrow_mut(String::clear);
}

pub(super) fn from_server(data: &[u8]) {
    let v = |i: usize| {
        data.get(1 + i * 4..5 + i * 4)
            .and_then(|b| b.try_into().ok())
            .map(i32::from_le_bytes)
    };
    let target = match (data.first(), v(0), v(1), v(2)) {
        (Some(1), Some(x), Some(y), Some(z)) => Some([x, y, z]),
        _ => None,
    };
    let ghost = data
        .get(13..)
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    REMOTE.with_borrow_mut(|r| *r = target.map(|p| (p, ghost.into_owned())));
}

fn client_target(host: &dyn ClientHost) -> Option<Sent> {
    use crate::glue::items;
    use crate::platform::CrosshairTarget;
    let player = host.local_player()?;
    if host.observed_screen_id().is_some()
        || items::sneaking(host, player)
        || player.may_build(host) == Some(false)
    {
        return None;
    }
    let Some(CrosshairTarget::Block { pos, hit, .. }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    let level = host.level(host.dimension())?;
    [Hand::Main, Hand::Off].into_iter().find_map(|hand| {
        let item = items::held(host, player, hand)?.item();
        let id = item.name(host);
        if crate::client_placement_banned(&id) {
            return None;
        }
        if let Some((at, props)) = super::helpers::target(host, level, player, pos, hit.point, &id)
        {
            return Some((at, ghost_state(host, item, &props)?));
        }
        if super::helpers::own_item(&id) {
            return None;
        }
        let gear = match id.as_str() {
            "create:shaft" => None,
            "create:cogwheel" => Some(false),
            "create:large_cogwheel" => Some(true),
            _ if helped(&id) => {
                return REMOTE.with_borrow(|r| {
                    r.as_ref()
                        .filter(|(_, s)| s.is_empty() || s.split('[').next() == Some(id.as_str()))
                        .cloned()
                });
            }
            _ => return None,
        };
        let state = |p| level.block_state(host, p);
        let neighbours =
            create_engine::place::Neighbours(&|p| super::super::client_state(host, state(p)?));
        let facts = host.block_states();
        let range = assist_range(host, player);
        let (at, axis) = neighbours.kinetic_preview(pos, hit.point, gear, range, |p| {
            state(p).is_some_and(|s| facts.replaceable(s) == Some(true))
        })?;
        let props = [(
            "axis",
            super::super::transmission::axis_name(axis).to_owned(),
        )];
        Some((at, ghost_state(host, item, &props)?))
    })
}

/// The target's direction on the screen from its middle, as GUI pixels go (right, down), and
/// whether it is behind the camera.
fn on_screen(host: &dyn ClientHost, target: [i32; 3]) -> Option<[f32; 2]> {
    let camera = host.camera()?;
    // `camera.getPosition()`: the camera's position is the eye's.
    let eye = camera.position;
    let v: [f64; 3] = std::array::from_fn(|i| f64::from(target[i]) + 0.5 - eye[i]);
    let (yaw, pitch) = (
        f64::from(camera.yaw).to_radians(),
        f64::from(camera.pitch).to_radians(),
    );
    let forward = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let right = [-yaw.cos(), 0.0, -yaw.sin()];
    // `right` x `forward`.
    let up = [
        right[1] * forward[2] - right[2] * forward[1],
        right[2] * forward[0] - right[0] * forward[2],
        right[0] * forward[1] - right[1] * forward[0],
    ];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (mut x, mut y) = (dot(v, right), dot(v, up));
    // `if (projTarget.z > 0) target = target.reverse()`: behind the view, the other way.
    if dot(v, forward) < 0.0 {
        (x, y) = (-x, -y);
    }
    Some([x as f32, -y as f32])
}

/// `PlacementClient.tick`'s animation, each client tick.
pub(super) fn tick(host: &dyn ClientHost) {
    if let Some((pos, state)) = client_target(host) {
        TARGET.set(Some(pos));
        LAST.set(Some(pos));
        GHOST.with_borrow_mut(|g| *g = state);
    } else {
        TARGET.set(None);
    }
    let a = ANIMATION.get();
    if TARGET.get().is_none() {
        ANIMATION.set(a.saturating_sub(2));
    } else if a < 10 {
        ANIMATION.set(a + 1);
    }
}

/// `drawDirectionIndicator`'s angle, each frame: the way to the target, clockwise from up in
/// degrees, chased (`angle.chase(targetAngle, .25, EXP)`, `tickChaser`) unless still fading
/// in; the value before the chase (`getValue(0)`) snapped to 22.5 degrees.
fn snapped_angle(host: &dyn ClientHost) -> Option<f32> {
    let d = on_screen(host, LAST.get()?)?;
    if d[0] == 0.0 && d[1] == 0.0 {
        return None;
    }
    let target = d[0].atan2(-d[1]).to_degrees();
    let (mut value, _) = ANGLE.get();
    if ANIMATION.get() < 10 {
        value = target;
    }
    // `AngleHelper.getShortestAngleDiff`, a quarter of it each frame.
    let diff = (target - value + 540.0).rem_euclid(360.0) - 180.0;
    ANGLE.set((value + diff * 0.25, value));
    // `(snapSize * Math.round(angle / snapSize)) % 360`.
    Some((22.5 * (value / 22.5 + 0.5).floor()).rem_euclid(360.0))
}

/// `onRenderCrosshairOverlay` with `textured`: the sheet's frame for the snapped angle (one 16
/// pixel frame a 22.5 degrees, down the sheet, clockwise from up), on a quad from -1 to 1
/// scaled by `indicatorScale` (1) * 0.75 * 12, white at the fade-in squared.
pub(super) fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let a = ANIMATION.get();
    if a == 0 || host.local_player().is_none() {
        return;
    }
    let Some(angle) = snapped_angle(host) else {
        return;
    };
    let progress = (a as f32 / 10.0).min(1.0);
    let alpha = progress * progress;
    let [w, h] = draw.size();
    let half = 0.75 * 12.0;
    let frame = ((angle / 22.5) as i32).rem_euclid(16) as f32;
    let tint = (((alpha * 255.0).round() as u32) << 24) | 0x00FF_FFFF;
    draw.sprite(
        INDICATOR,
        [0.0, frame * 16.0, 16.0, 16.0],
        [w / 2.0 - half, h / 2.0 - half, half * 2.0, half * 2.0],
        Some(tint),
    );
}

/// `PonderGuiTextures.PLACEMENT_INDICATOR_SHEET`.
const INDICATOR: &str = "create:gui/placement_indicator";

/// The ghost at the current target (`GhostBlocks.renderAll`): shown while a helper has one.
pub(super) fn draw_ghost(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let Some(target) = TARGET.get() else {
        return;
    };
    // `getCurrentAlpha`.
    let progress = (ANIMATION.get() as f32 / 10.0).min(1.0);
    GHOST.with_borrow(|g| {
        if !g.is_empty() {
            super::ghost::draw(host, event, g, target, progress);
        }
    });
}

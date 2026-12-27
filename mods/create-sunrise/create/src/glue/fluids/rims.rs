//! The pieces drawn on pipes' sides (`PipeAttachmentModel`): connectors, rims and drains as
//! `create_engine::fluids::rim` gives them, and a junction's casing. The server works them out
//! when a block beside a pipe changes and keeps them in the pipe's block entity data (`RIMS`);
//! scenes and incomplete client snapshots use those pieces. Live world draws can predict them.

use super::super::server::ServerLevel;
use super::super::states;
use super::info_at;
use super::pipes::pipe_sides_at;
#[cfg(feature = "kubache")]
use crate::platform::HostBlockStates;
use crate::platform::{ClientHost, Compound, Tag};
use create_engine::Block;
use create_engine::fluids::{self, Piped, Rim, RimPiece};
use create_engine::kinetics::Dir;
use create_engine::steam::Face;
use std::cell::RefCell;

/// The key of a pipe's pieces in its block entity data: an attachment (`Rim` ordinal) for each
/// side in `Dir::ALL` order, then 1 when its junction casing is drawn.
pub const RIMS: &str = "Rims";

thread_local! {
    /// Blocks whose pieces are worked out again, by level.
    static CHECKS: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// A block changed at `pos`: it and the blocks beside it look again.
pub(super) fn changed(dim: usize, pos: [i32; 3]) {
    CHECKS.with_borrow_mut(|c| {
        c.push((dim, pos));
        c.extend(Dir::ALL.map(|d| (dim, super::offset(pos, d))));
    });
}

pub(super) fn reset() {
    CHECKS.with_borrow_mut(Vec::clear);
}

/// What the block at `p` is to a pipe's pieces.
fn piped(lv: &ServerLevel<'_>, p: [i32; 3]) -> Piped {
    let Some((block, info)) = info_at(lv, p) else {
        return OTHER;
    };
    kind(block, info, || pipe_sides_at(lv, p))
}

const OTHER: Piped = Piped::Other {
    fluid: false,
    hose: false,
};

fn kind(block: Block, info: super::StateInfo, sides: impl FnOnce() -> u8) -> Piped {
    let other = |fluid, hose| Piped::Other { fluid, hose };
    let axis = |a: Option<create_engine::kinetics::Axis>, f: fn(_) -> Piped| {
        a.map_or(other(false, false), f)
    };
    match block {
        Block::FluidPipe => Piped::Pipe(sides()),
        Block::EncasedFluidPipe => Piped::Encased(sides()),
        Block::GlassFluidPipe => axis(info.axis, Piped::Glass),
        Block::SmartFluidPipe => axis(
            info.facing
                .map(|f| fluids::smart_pipe_axis(info.face == Some(Face::Wall), f)),
            Piped::Smart,
        ),
        Block::FluidValve => axis(
            info.facing
                .map(|f| fluids::valve_pipe_axis(f, info.along_first)),
            Piped::Valve,
        ),
        Block::MechanicalPump => info.facing.map_or(other(false, false), Piped::Pump),
        Block::FluidTank
        | Block::CreativeFluidTank
        | Block::Spout
        | Block::ItemDrain
        | Block::Basin
        | Block::PortableFluidInterface => other(true, false),
        Block::HosePulley => other(true, true),
        _ => other(false, false),
    }
}

/// The blocks that changed near pipes this tick show their pieces again.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut checks: Vec<[i32; 3]> = CHECKS.with_borrow_mut(|c| {
        let (mine, rest): (Vec<_>, Vec<_>) = c.drain(..).partition(|(d, _)| *d == dim);
        *c = rest;
        mine.into_iter().map(|(_, p)| p).collect()
    });
    if checks.is_empty() {
        return;
    }
    checks.sort();
    checks.dedup();
    for pos in checks {
        if !lv.is_loaded(pos) {
            continue;
        }
        let own = piped(lv, pos);
        if !own.draws_rims() {
            continue;
        }
        let mut v: Vec<i32> = Dir::ALL
            .into_iter()
            .map(|d| {
                let r = fluids::rim(own, d, piped(lv, super::offset(pos, d)));
                Rim::ALL.iter().position(|x| *x == r).unwrap_or(0) as i32
            })
            .collect();
        v.push(i32::from(
            matches!(own, Piped::Pipe(s) if fluids::draws_casing(s)),
        ));
        let Some(entity) = lv.host.block_entity(lv.level, pos) else {
            continue;
        };
        let data = Compound::from([(RIMS.into(), Tag::IntArray(v))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

#[cfg(feature = "kubache")]
fn local(
    host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    block: Block,
    info: super::StateInfo,
) -> Option<([Rim; 6], bool)> {
    use fluids::Cell;
    if !event.draw.watch_neighbors() {
        return None;
    }
    let level = host.level(host.dimension())?;
    let own = kind(block, info, || super::pipes::state_sides(host, event.state));
    let mut neighbors = [(Cell::Solid, OTHER); 6];
    for d in Dir::ALL {
        let p = super::offset(event.pos, d);
        let state = level.block_state(host, p)?;
        let slot = &mut neighbors[d as usize];
        if let Some((b, i)) = crate::glue::client_state(host, state) {
            let sides = || super::pipes::state_sides(host, state);
            slot.1 = kind(b, i, sides);
            if matches!(own, Piped::Pipe(_)) {
                slot.0 = match (b, slot.1) {
                    (_, Piped::Pipe(s)) => Cell::Pipe(s),
                    (_, Piped::Encased(s)) => Cell::Encased(s),
                    (Block::PortableFluidInterface, _) => Cell::Tank,
                    _ => super::place::block_cell(b, i, d, sides),
                };
            }
        } else if matches!(own, Piped::Pipe(_)) {
            let name = state.block().id(host)?;
            if !name.starts_with("minecraft:") {
                // A third-party fluid capability is visible only to the server.
                return None;
            }
            if fluids::vanilla_target(
                name,
                state
                    .property(&host.block_states(), "honey_level")
                    .ok()
                    .flatten()
                    .is_some(),
            ) {
                slot.0 = Cell::VanillaTarget;
            }
        }
    }
    let preview = fluids::pipe_preview(own, neighbors);
    if let Piped::Pipe(sides) = preview.shape
        && preview.shape != own
        && !preview.casing
    {
        let next = super::pipes::with_sides(host, event.state, sides);
        fill_body(host, event, next);
    }
    Some((preview.rims, preview.casing))
}

/// The chunk still contains the previous multipart body. A turn or a removed
/// branch can expose a face it lacks. Borrow just those faces from the new
/// baked state, so we never overlay the existing faces at the same depth.
#[cfg(feature = "kubache")]
fn fill_body(
    host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    next: crate::platform::BlockState,
) {
    let assets = host.render_assets();
    let (Ok(old), Ok(new)) = (
        assets.block_state_models(event.state),
        assets.block_state_models(next),
    ) else {
        return;
    };
    let mut present = [false; 6];
    for key in old {
        if let Ok(model) = assets.baked_model(key) {
            for q in model.quads() {
                present[q.facing as usize] = true;
            }
        }
    }
    for key in new {
        let Ok(model) = assets.baked_model(key) else {
            continue;
        };
        for q in model.quads() {
            if !present[q.facing as usize]
                && let Some((corners, uv)) = crate::glue::models::uv_rectangle(q.positions, q.uvs)
            {
                let sprite = q.sprite.strip_prefix("minecraft:").unwrap_or(q.sprite);
                event.draw.quad(sprite, corners, uv, 0xFF_FFFF);
            }
        }
    }
}

fn received(event: &crate::glue::Submit<'_>) -> Option<([Rim; 6], bool)> {
    let Some(Tag::IntArray(v)) = event.entity.nbt().get(&RIMS.into()) else {
        return None;
    };
    if v.len() != 7 {
        return None;
    }
    Some((
        std::array::from_fn(|i| Rim::ALL[v[i].clamp(0, 6) as usize]),
        v[6] != 0,
    ))
}

pub(super) fn draw(
    _host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    _block: Block,
    _info: super::StateInfo,
    _world: bool,
) {
    #[cfg(feature = "kubache")]
    let predicted = if _world {
        local(_host, event, _block, _info)
    } else {
        None
    };
    #[cfg(not(feature = "kubache"))]
    let predicted = None;
    let Some((pieces, casing)) = predicted.or_else(|| received(event)) else {
        return;
    };
    for (d, rim) in Dir::ALL.into_iter().zip(pieces) {
        for piece in rim.pieces() {
            let kind = match piece {
                RimPiece::Connection => "connection",
                RimPiece::RimConnector => "rim_connector",
                RimPiece::Rim => "rim",
                RimPiece::Drain => "drain",
            };
            if let Some(part) = states::partial(&format!(
                "part_pipe_{kind}_{}",
                crate::glue::kinetics::dir_name(d)
            )) {
                crate::glue::states::draw_block(&mut *event.draw, part, &[("facing", "up")]);
            }
        }
    }
    if casing && let Some(part) = states::partial("part_pipe_casing") {
        crate::glue::states::draw_block(&mut *event.draw, part, &[("facing", "up")]);
    }
}

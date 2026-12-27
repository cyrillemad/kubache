//! What clients draw of Create: Diesel Generators' engines (D1), translated from
//! `DieselEngineRenderer`, `ModularDieselEngineRenderer` and `HugeDieselEngineRenderer`
//! (Copyright (c) 2023 George VI, MIT): the normal and modular engines' pistons, one of five
//! frames by their shaft's angle, and the huge engine's piston, linkage and shaft connector
//! following its engine shaft. The shafts themselves turn with the kinetic parts
//! (`create_engine::client::draws`: Create's shaft through a normal or modular engine, Create's
//! powered shaft for the engine shaft, as `ShaftRenderer` and `SingleAxisRotatingVisual` draw
//! them).
//!
//! The models are the mod's own, read from the player's jar and baked as standalone models
//! ([`MODELS`]). Everything here runs on the client from what it already has: an engine's
//! speeds, its engine shaft's speeds and the block states around it. The engines' upgrades
//! (silencer, turbocharger) are not ported, so nothing of theirs is drawn.

use crate::glue::kinetics;
use crate::platform::{
    BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockPart, ClientHost, Identifier,
    ModelRef, Registrar,
};
use create_engine::Block;
use create_engine::diesel::engine::{Kind, shaft_of};
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;
use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, PI};

/// The mod's partial models drawn here (`CDGPartialModels`), in [`Part`] order.
pub const MODELS: [&str; 18] = [
    "createdieselgenerators:block/diesel_engine/pistons/pistons_0",
    "createdieselgenerators:block/diesel_engine/pistons/pistons_1",
    "createdieselgenerators:block/diesel_engine/pistons/pistons_2",
    "createdieselgenerators:block/diesel_engine/pistons/pistons_3",
    "createdieselgenerators:block/diesel_engine/pistons/pistons_4",
    "createdieselgenerators:block/diesel_engine/pistons/vertical_0",
    "createdieselgenerators:block/diesel_engine/pistons/vertical_1",
    "createdieselgenerators:block/diesel_engine/pistons/vertical_2",
    "createdieselgenerators:block/diesel_engine/pistons/vertical_3",
    "createdieselgenerators:block/diesel_engine/pistons/vertical_4",
    "createdieselgenerators:block/modular_diesel_engine/pistons/pistons_0",
    "createdieselgenerators:block/modular_diesel_engine/pistons/pistons_1",
    "createdieselgenerators:block/modular_diesel_engine/pistons/pistons_2",
    "createdieselgenerators:block/modular_diesel_engine/pistons/pistons_3",
    "createdieselgenerators:block/modular_diesel_engine/pistons/pistons_4",
    "createdieselgenerators:block/huge_diesel_engine/piston",
    "createdieselgenerators:block/huge_diesel_engine/linkage",
    "createdieselgenerators:block/huge_diesel_engine/shaft_connector",
];

/// A model of [`MODELS`]: a set of pistons at one of its 5 frames, or a part of the huge engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Pistons(u8),
    Vertical(u8),
    Modular(u8),
    HugePiston,
    HugeLinkage,
    HugeConnector,
}

impl Part {
    fn index(self) -> usize {
        match self {
            Part::Pistons(f) => usize::from(f),
            Part::Vertical(f) => 5 + usize::from(f),
            Part::Modular(f) => 10 + usize::from(f),
            Part::HugePiston => 15,
            Part::HugeLinkage => 16,
            Part::HugeConnector => 17,
        }
    }
}

thread_local! {
    /// [`MODELS`] resolved on the last bake; empty before it and after a reset.
    static RESOLVED: RefCell<Vec<Option<ModelRef>>> = const { RefCell::new(Vec::new()) };
}

/// `Subsystem::standalone_models`: the models drawn here, baked on every resource load.
pub(super) fn standalone_models(models: &mut Vec<String>) {
    models.extend(MODELS.iter().map(|m| (*m).to_owned()));
}

/// `Subsystem::models_baked`: resolves [`MODELS`].
pub(super) fn models_baked(host: &dyn ClientHost) {
    let resolved = MODELS
        .iter()
        .map(|file| {
            let id = Identifier::parse(file).ok()?;
            host.render_assets().model(&id).ok()
        })
        .collect();
    RESOLVED.with_borrow_mut(|r| *r = resolved);
}

/// The client left its world: the handles die with its resources.
pub(super) fn reset() {
    RESOLVED.with_borrow_mut(Vec::clear);
}

/// Draws `part` under the current pose; nothing before models are baked or when the jar lacks it.
fn draw_part(draw: &mut dyn crate::platform::BlockEntityDrawContext, part: Part) {
    if let Some(handle) = RESOLVED.with_borrow(|r| r.get(part.index()).copied().flatten()) {
        let _ = draw.model(handle, 0xFFFF_FFFF);
    }
}

pub(super) fn register(r: &mut dyn Registrar) {
    let Some(kind) = kinetics::kind() else {
        return;
    };
    if let Err(e) = r.block_entity_part(&kind, EngineEntity) {
        crate::create_log!("[create] the diesel engines' block entity part was refused: {e:?}");
    }
}

/// `Subsystem::animated`: a normal or modular engine whose shaft turns picks a piston frame
/// every frame; a huge engine follows its engine shaft, whose speed its own data does not hold,
/// so its drawing is never kept (a few parts on a rare block).
pub(super) fn animated(block: Block, entity: crate::platform::BlockEntityDataView<'_>) -> bool {
    match Kind::of(block) {
        Some(Kind::Normal | Kind::Modular) => kinetics::speeds_of(entity.nbt())[0] != 0.0,
        Some(Kind::Huge) => true,
        _ => false,
    }
}

/// `Direction.toYRot`: south 0, west 90, north 180, east 270 (up and down 270, as Java's
/// `data2d & 3`).
fn to_y_rot(d: Dir) -> f32 {
    match d {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East | Dir::Up | Dir::Down => 270.0,
    }
}

/// `AngleHelper.horizontalAngle`.
fn horizontal_angle(d: Dir) -> f32 {
    match d {
        Dir::North => 180.0,
        Dir::West => -90.0,
        Dir::East => -270.0,
        Dir::South | Dir::Up | Dir::Down => 0.0,
    }
}

/// `AngleHelper.verticalAngle`.
fn vertical_angle(d: Dir) -> f32 {
    match d {
        Dir::Up => -90.0,
        Dir::Down => 90.0,
        _ => 0.0,
    }
}

/// `KineticBlockEntityRenderer.getAngleForBe` of a part of `block` at `pos` turning about
/// `axis` at `speed`, at render time `time` (ticks): degrees, below 360 in size, its sign the
/// turn's.
fn angle_for(block: Block, pos: [i32; 3], axis: Axis, speed: f32, time: f64) -> f32 {
    let offset = create_engine::client::rotation_offset(block, axis, pos);
    (time as f32 * speed * 3.0 / 10.0 + offset) % 360.0
}

/// The piston frame (0 to 4) the normal and modular renderers pick at shaft angle `degrees`:
/// the angle tripled and cut in ten, the frames going out and back (`renderSafe`'s ladder).
pub fn piston_frame(degrees: f32) -> u8 {
    let step = ((f64::from(degrees.abs()) * 3.0 % 360.0) as i32) / 36;
    match step {
        9 | 2 => 1,
        8 | 3 => 2,
        7 | 4 => 3,
        6 | 5 => 4,
        _ => 0,
    }
}

/// `HugeDieselEngineBlockEntity.getTargetAngle` and the renderer's turn of it, for a huge
/// engine facing `facing` on a shaft about `axis` at `degrees`: radians, or None when the shaft
/// lies along the engine (its piston at rest).
pub fn huge_angle(facing: Dir, axis: Axis, degrees: f32) -> Option<f32> {
    let facing_axis = facing.axis();
    if axis == facing_axis {
        return None;
    }
    let mut angle = degrees / 180.0 * PI;
    if axis != Axis::Y && ((facing_axis == Axis::X) ^ facing.positive()) {
        angle = -angle;
    }
    if axis == Axis::X && facing == Dir::Down {
        angle = -angle;
    }
    let roll90 = roll90(facing, axis);
    let shaft_r = if roll90 {
        match facing {
            Dir::North => 180.0,
            Dir::East => -90.0,
            Dir::West => 90.0,
            _ => 0.0,
        }
    } else {
        match facing {
            Dir::Down | Dir::West => -90.0,
            Dir::Up | Dir::East => 90.0,
            _ => 0.0,
        }
    };
    Some(angle + shaft_r * PI / 180.0)
}

/// The renderer's `roll90`: the shaft crosses the engine the other way round.
fn roll90(facing: Dir, axis: Axis) -> bool {
    (facing.axis() != Axis::Y && axis == Axis::Y) || (facing.axis() == Axis::Y && axis == Axis::Z)
}

/// The huge engine's piston rise at `angle` (`(1 - sine) / 4 + 0.4375`) and its linkage's tilt
/// in degrees (`sine2 * 23`).
pub fn huge_stroke(facing: Dir, angle: f32) -> (f32, f32) {
    let sign = if facing.axis() == Axis::Y { -1.0 } else { 1.0 };
    let sine = angle.sin() * sign;
    let sine2 = (angle - FRAC_PI_2).sin() * sign;
    ((1.0 - sine) / 4.0 + 0.4375, sine2 * 23.0)
}

/// `PoweredEngineShaftBlockEntity.isEngineForConnectorDisplay`: of the huge engines facing the
/// shaft at `at` (about `axis`), the first found draws the connector.
fn connector_engine(host: &dyn ClientHost, at: [i32; 3], axis: Axis) -> Option<[i32; 3]> {
    let sides = [
        if axis == Axis::Z { Dir::Up } else { Dir::North },
        if axis == Axis::Z {
            Dir::Down
        } else {
            Dir::South
        },
        if axis == Axis::X { Dir::Up } else { Dir::East },
        if axis == Axis::X {
            Dir::Down
        } else {
            Dir::West
        },
    ];
    sides.into_iter().find_map(|d| {
        let p = create_engine::diesel::engine::step(at, d, 2);
        let (block, info) = state_at(host, p)?;
        (block == Block::CreatedieselgeneratorsHugeDieselEngine
            && info.facing == Some(d.opposite()))
        .then_some(p)
    })
}

/// The Create block and decoded state a client sees at `pos`.
fn state_at(host: &dyn ClientHost, pos: [i32; 3]) -> Option<(Block, StateInfo)> {
    let level = host.level(host.dimension())?;
    crate::glue::client_state(host, level.block_state(host, pos)?)
}

struct EngineEntity;

#[crate::platform::sunrise_part]
impl BlockPart for EngineEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for EngineEntity {
    /// A huge engine's linkage and connector reach to its shaft two blocks off.
    fn block_entity_render_bounding_box(
        &self,
        host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if let Some((Block::CreatedieselgeneratorsHugeDieselEngine, _)) =
            crate::glue::client_state(host, event.state)
        {
            *event.bounds = [-2.0, -2.0, -2.0, 3.0, 3.0, 3.0];
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        submit(host, &mut crate::glue::Submit::of(event));
    }
}

fn submit(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    let Some((block, info)) = crate::glue::client_state(host, event.state) else {
        return;
    };
    let Some(kind) = Kind::of(block) else {
        return;
    };
    let Some(facing) = info.facing else {
        return;
    };
    match kind {
        Kind::Normal | Kind::Modular => draw_pistons(host, event, block, kind, facing),
        Kind::Huge => draw_huge(host, event, facing),
        Kind::Shaft => {}
    }
}

/// `DieselEngineRenderer`, `ModularDieselEngineRenderer`: the frame of the pistons the
/// engine's shaft angle picks, turned to its facing.
fn draw_pistons(
    host: &dyn ClientHost,
    event: &mut crate::glue::Submit<'_>,
    block: Block,
    kind: Kind,
    facing: Dir,
) {
    let speed = kinetics::client_speeds(host, event.entity.nbt())[0];
    let draw = &mut *event.draw;
    let degrees = angle_for(
        block,
        event.pos,
        facing.axis(),
        speed,
        draw.animation_time(),
    );
    let frame = piston_frame(degrees);
    let c = [0.5; 3];
    draw.push();
    let part = if kind == Kind::Modular {
        draw.rotate_about([0.0, 1.0, 0.0], to_y_rot(facing), c);
        Part::Modular(frame)
    } else if facing.axis() != Axis::Y {
        draw.rotate_about([0.0, 1.0, 0.0], to_y_rot(facing), c);
        Part::Pistons(frame)
    } else {
        let down = facing == Dir::Down;
        draw.rotate_about([0.0, 1.0, 0.0], if down { 180.0 } else { 270.0 }, c);
        draw.rotate_about([0.0, 0.0, 1.0], if down { 180.0 } else { 0.0 }, c);
        Part::Vertical(frame)
    };
    draw_part(draw, part);
    draw.pop();
}

/// `HugeDieselEngineRenderer`: the piston, its linkage and, for one engine of the shaft, the
/// connector, at the engine shaft's angle; the piston alone at rest without a shaft across it.
fn draw_huge(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>, facing: Dir) {
    let at = shaft_of(event.pos, facing);
    let shaft = state_at(host, at)
        .filter(|(b, _)| *b == Block::CreatedieselgeneratorsPoweredEngineShaft)
        .and_then(|(_, i)| i.axis);
    let level = host.level(host.dimension());
    let draw = &mut *event.draw;
    let angle = shaft.zip(level).and_then(|(axis, level)| {
        let speed = kinetics::shown_speeds(host, level, at)[0];
        let degrees = angle_for(
            Block::CreatedieselgeneratorsPoweredEngineShaft,
            at,
            axis,
            speed,
            draw.animation_time(),
        );
        huge_angle(facing, axis, degrees).map(|a| (axis, a))
    });
    let c = [0.5; 3];
    let transformed = |draw: &mut dyn crate::platform::BlockEntityDrawContext, roll: bool| {
        draw.rotate_about([0.0, 1.0, 0.0], horizontal_angle(facing), c);
        draw.rotate_about([1.0, 0.0, 0.0], vertical_angle(facing) + 90.0, c);
        if roll {
            draw.rotate_about([0.0, 1.0, 0.0], -90.0, c);
        }
    };
    let Some((axis, angle)) = angle else {
        draw.push();
        transformed(draw, false);
        draw.translate([0.0, 0.53475, 0.0]);
        draw_part(draw, Part::HugePiston);
        draw.pop();
        return;
    };
    let roll = roll90(facing, axis);
    let (piston, tilt) = huge_stroke(facing, angle);
    draw.push();
    transformed(draw, roll);
    draw.translate([0.0, piston, 0.0]);
    draw_part(draw, Part::HugePiston);
    draw.pop();
    draw.push();
    transformed(draw, roll);
    draw.translate([0.0, 1.0 + piston, 0.0]);
    draw.rotate_about([1.0, 0.0, 0.0], tilt, [0.0, 4.0 / 16.0, 8.0 / 16.0]);
    draw_part(draw, Part::HugeLinkage);
    draw.pop();
    if connector_engine(host, at, axis) == Some(event.pos) {
        draw.push();
        transformed(draw, roll);
        draw.translate([0.0, 2.0, 0.0]);
        draw.rotate_about([1.0, 0.0, 0.0], (-angle + FRAC_PI_2).to_degrees(), c);
        draw_part(draw, Part::HugeConnector);
        draw.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `renderSafe`'s ladder: angle steps 10 to 2 give frames 0 1 2 3 4 4 3 2 1, the rest 0.
    #[test]
    fn the_piston_frames_go_out_and_back_three_times_a_turn() {
        let frames: Vec<u8> = (0..10)
            .map(|s| piston_frame(s as f32 * 12.0 + 1.0))
            .collect();
        assert_eq!(frames, [0, 0, 1, 2, 3, 4, 4, 3, 2, 1]);
        // A third of a turn later, the same frame; the sign of the turn does not matter.
        assert_eq!(piston_frame(50.0), piston_frame(170.0));
        assert_eq!(piston_frame(-50.0), piston_frame(50.0));
    }

    #[test]
    fn a_huge_engine_s_piston_rests_without_a_shaft_across_it() {
        assert_eq!(huge_angle(Dir::Up, Axis::Y, 30.0), None);
        let a = huge_angle(Dir::Up, Axis::X, 0.0).unwrap();
        // Facing up, the shaft along x: no turn of its own, a quarter turn to the shaft.
        assert!((a - FRAC_PI_2).abs() < 1e-6, "{a}");
        // At the top of its stroke the piston stands 0.4375 above its seat, at the bottom 0.9375.
        let (low, _) = huge_stroke(Dir::North, FRAC_PI_2);
        let (high, _) = huge_stroke(Dir::North, -FRAC_PI_2);
        assert!((low - 0.4375).abs() < 1e-6 && (high - 0.9375).abs() < 1e-6);
    }

    #[test]
    fn every_model_has_its_part() {
        let parts = (0..5)
            .flat_map(|f| [Part::Pistons(f), Part::Vertical(f), Part::Modular(f)])
            .chain([Part::HugePiston, Part::HugeLinkage, Part::HugeConnector]);
        let mut seen: Vec<usize> = parts.map(Part::index).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..MODELS.len()).collect::<Vec<_>>());
        assert!(MODELS[Part::Vertical(3).index()].ends_with("vertical_3"));
        assert!(
            MODELS[Part::Modular(0).index()].contains("modular_diesel_engine/pistons/pistons_0")
        );
    }
}

//! Shared placement preview for large wheels and drilling machines.
use super::super::{client_state, items, kinetics};
use crate::glue::names::Named as _;
use crate::platform::{BlockFace, SupportType};
use crate::platform::{
    ClientHost, CrosshairTarget, DrawContext, Hand, HostBlockStates, PrepareRenderBuffersEvent,
    SubmitCustomGeometryEvent,
};
use create_engine::kinetics::Dir;
use create_engine::place::{Context, Neighbours};
use create_engine::pos::saturating_add as add;
use create_engine::{ore_drill, waterwheel};
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Placement {
    Wheel(waterwheel::Placement),
    Drill(ore_drill::Placement, Dir),
}

impl Placement {
    fn clear(self) -> bool {
        match self {
            Self::Wheel(plan) => plan.clear,
            Self::Drill(plan, _) => plan.obstruction.is_none(),
        }
    }

    fn bounds(self) -> ([f64; 3], [f64; 3]) {
        match self {
            Self::Wheel(plan) => {
                let normal = Dir::from_axis(plan.axis, true).offset();
                let min = [0, 1, 2].map(|i| f64::from(plan.pos[i]) - 1.01 + f64::from(normal[i]));
                let max = [0, 1, 2].map(|i| f64::from(plan.pos[i]) + 2.01 - f64::from(normal[i]));
                (min, max)
            }
            Self::Drill(plan, _) => (
                ore_drill::cell_at(plan.pos, 0).map(|v| f64::from(v) - 0.01),
                ore_drill::cell_at(plan.pos, 17).map(|v| f64::from(v) + 1.01),
            ),
        }
    }
}

thread_local! {
    static PLAN: Cell<Option<Placement>> = const { Cell::new(None) };
}

pub(super) fn reset() {
    PLAN.set(None);
}

pub(super) fn tick(host: &dyn ClientHost) {
    PLAN.set(target(host));
}

fn target(host: &dyn ClientHost) -> Option<Placement> {
    let player = host.local_player()?;
    if host.observed_screen_id().is_some() || player.may_build(host) == Some(false) {
        return None;
    }
    let drill = [Hand::Main, Hand::Off].into_iter().find_map(|hand| {
        let stack = items::held(host, player, hand)?;
        match stack.item().name(host).as_str() {
            "create:large_water_wheel" => Some(false),
            "createoreexcavation:drilling_machine" if cfg!(feature = "addons") => Some(true),
            _ => None,
        }
    })?;
    let CrosshairTarget::Block { pos, hit, .. } = host.crosshair_target()? else {
        return None;
    };
    let clicked_face = Dir::from_offset(hit.face)?;
    let view = host.camera()?;
    let ctx = Context {
        yaw: view.yaw,
        pitch: view.pitch,
        sneaking: items::sneaking(host, player),
        clicked_face,
        operator: false,
    };
    let level = host.level(host.dimension())?;
    let state = |p| level.block_state(host, p);
    let facts = host.block_states();
    let free = |p| state(p).is_some_and(|s| facts.replaceable(s) == Some(true));
    let clicked = [pos.x, pos.y, pos.z];
    let hub = if free(clicked) {
        clicked
    } else {
        add(clicked, hit.face)
    };
    if drill {
        let plan = ore_drill::placement(hub, free, |p| {
            level.block_face_sturdy(host, p, BlockFace::Up, SupportType::Full) == Some(true)
        });
        return Some(Placement::Drill(
            plan,
            create_engine::place::horizontal_direction(ctx.yaw),
        ));
    }
    let neighbours = Neighbours(&|p| client_state(host, state(p)?));
    Some(Placement::Wheel(waterwheel::placement(
        hub,
        ctx,
        &neighbours,
        free,
    )))
}

pub(super) fn outline(event: &mut PrepareRenderBuffersEvent<'_>) {
    let Some(plan) = PLAN.get() else { return };
    let (min, max) = plan.bounds();
    let color = if plan.clear() {
        0xFF_95EAA5
    } else {
        0xFF_FF5D6C
    };
    let mut lines = Vec::with_capacity(12);
    crate::glue::logistics::client::box_lines(&mut lines, min, max, color);
    crate::glue::subsystem::prepare_lines(event, &lines);
}

pub(super) fn draw(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let Some(plan) = PLAN.get().filter(|p| p.clear()) else {
        return;
    };
    let plan = match plan {
        Placement::Drill(plan, facing) => {
            let facing = kinetics::dir_name(facing);
            let state = format!("createoreexcavation:drilling_machine[facing={facing}]");
            super::ghost::draw(host, event, &state, plan.pos, 1.0);
            return;
        }
        Placement::Wheel(plan) => plan,
    };
    // The hub state is invisible. Its block entity normally submits this partial.
    let facing = kinetics::dir_name(Dir::from_axis(plan.axis, true));
    let extension = if plan.extension { "_extension" } else { "" };
    let wood = waterwheel::DEFAULT_WOOD;
    let state = format!("create:part_large_water_wheel{extension}_{wood}[facing={facing}]");
    super::ghost::draw(host, event, &state, plan.pos, 1.0);
}

pub(super) fn warning(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let Some(plan) = PLAN.get().filter(|p| !p.clear()) else {
        return;
    };
    let text = match plan {
        Placement::Drill(p, _) if p.obstruction == Some(ore_drill::Obstruction::NoGround) => {
            let msg = host
                .translate("info.coe.drill.noGround")
                .unwrap_or_else(|| "The machine must be on solid ground".to_owned());
            format!("{msg} (3×3)")
        }
        _ => host
            .translate("create.large_water_wheel.not_enough_space")
            .unwrap_or_else(|| "Clear Blocks for Placement".to_owned()),
    };
    let [w, h] = draw.size();
    draw.text(
        &text,
        [((w - draw.text_width(&text)) * 0.5).floor(), h - 68.0],
        0xFF_FF5D6C,
        true,
    );
}

#[test]
fn drill_outline_matches_all_eighteen_cells_and_needs_nine_supports() {
    let p = [15, 64, -16];
    let base = [15, 63, -16];
    let ok = ore_drill::placement(base, |_| true, |_| true);
    assert_eq!(ok.pos, p);
    for facing in [Dir::North, Dir::South, Dir::West, Dir::East] {
        let plan = Placement::Drill(ok, facing);
        assert!(plan.clear());
        assert_eq!(
            plan.bounds(),
            ([13.99, 62.99, -17.01], [17.01, 65.01, -13.99])
        );
    }
    for x in 14..=16 {
        for z in -17..=-15 {
            for y in 63..=64 {
                let blocked = ore_drill::placement(base, |q| q != [x, y, z], |_| true);
                assert_eq!(blocked.obstruction, Some(ore_drill::Obstruction::Occupied));
                assert!(!Placement::Drill(blocked, Dir::East).clear());
            }
            let gap = ore_drill::placement(base, |_| true, |q| q != [x, 62, z]);
            assert_eq!(gap.obstruction, Some(ore_drill::Obstruction::NoGround));
        }
    }
}

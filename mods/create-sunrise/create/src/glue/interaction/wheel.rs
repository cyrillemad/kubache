//! Preview a large wheel's moving model and its one-block-thick frame.
use super::super::{client_state, items, kinetics};
use crate::glue::names::Named as _;
use crate::platform::{
    ClientHost, CrosshairTarget, DrawContext, Hand, HostBlockStates, PrepareRenderBuffersEvent,
    SubmitCustomGeometryEvent,
};
use create_engine::kinetics::Dir;
use create_engine::place::{Context, Neighbours};
use create_engine::pos::saturating_add as add;
use create_engine::waterwheel::{self, Placement};
use std::cell::Cell;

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
    if host.observed_screen_id().is_some()
        || ![Hand::Main, Hand::Off].into_iter().any(|hand| {
            items::held(host, player, hand)
                .is_some_and(|s| s.item().name(host) == "create:large_water_wheel")
        })
        || player.may_build(host) == Some(false)
    {
        return None;
    }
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
    let neighbours = Neighbours(&|p| client_state(host, state(p)?));
    Some(waterwheel::placement(hub, ctx, &neighbours, free))
}

pub(super) fn outline(event: &mut PrepareRenderBuffersEvent<'_>) {
    let Some(plan) = PLAN.get() else { return };
    let normal = Dir::from_axis(plan.axis, true).offset();
    let min = [0, 1, 2].map(|i| f64::from(plan.pos[i]) - 1.01 + f64::from(normal[i]));
    let max = [0, 1, 2].map(|i| f64::from(plan.pos[i]) + 2.01 - f64::from(normal[i]));
    let color = if plan.clear { 0xFF_95EAA5 } else { 0xFF_FF5D6C };
    let mut lines = Vec::with_capacity(12);
    crate::glue::logistics::client::box_lines(&mut lines, min, max, color);
    crate::glue::subsystem::prepare_lines(event, &lines);
}

pub(super) fn draw(host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
    let Some(plan) = PLAN.get().filter(|p| p.clear) else {
        return;
    };
    // The hub state is invisible. Its block entity normally submits this partial.
    let facing = kinetics::dir_name(Dir::from_axis(plan.axis, true));
    let extension = if plan.extension { "_extension" } else { "" };
    let wood = waterwheel::DEFAULT_WOOD;
    let state = format!("create:part_large_water_wheel{extension}_{wood}[facing={facing}]");
    super::ghost::draw(host, event, &state, plan.pos, 1.0);
}

pub(super) fn warning(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    if !PLAN.get().is_some_and(|p| !p.clear) {
        return;
    }
    let text = host
        .translate("create.large_water_wheel.not_enough_space")
        .unwrap_or_else(|| "Clear Blocks for Placement".to_owned());
    let [w, h] = draw.size();
    draw.text(
        &text,
        [((w - draw.text_width(&text)) * 0.5).floor(), h - 68.0],
        0xFF_FF5D6C,
        true,
    );
}

//! The oil barrel's glue (`create_engine::diesel::barrel`; `OilBarrelBlock`,
//! `OilBarrelBlockEntity`, `OilBarrelCTBehavior`, Copyright (c) 2023 George VI, MIT).
//!
//! - **Level tick**: barrels waiting to form again form; the blocks whose barrel changed take
//!   their texture group (their barrel's controller, `OilBarrelCTBehavior.connectsTo`) and
//!   clients learn what they hold.
//! - **Saves** as `OilBarrelBlockEntity.write`: `Controller`, `Uninitialized`, and a
//!   controller's `TankContent`, `Size` and `Height`.
//! - **Dye** recolours a block, or, on a block already of that colour, its whole layer of the
//!   barrel (`useItemOn`).
//! - **Goggles**: the barrel's fluid (`containedFluidTooltip`).
//!
//! Pipes reach it through the machines' fluid handler ([`create_engine::diesel::Diesel::tank`]);
//! the wrench turns it as any block with an `axis` (its barrel splits, `onWrenched`).

use crate::glue::server::{ServerLevel, update_all};
use crate::glue::world::with_world;
use crate::platform::{BlockPart, ClientHost, Compound, Tag};
use create_engine::Block;
use create_engine::diesel::Machine;
use create_engine::journal::Store;
use create_engine::kinetics::Axis;
use create_engine::tank::{CAPACITY, Fluid, Multi, Part, SavedTank, Tank};

const CONTROLLER: &str = "Controller";
const UNINITIALIZED: &str = "Uninitialized";
const TANK: &str = "TankContent";
const SIZE: &str = "Size";
const HEIGHT: &str = "Height";

/// The keys a barrel saves.
pub const KEYS: &[&str] = &[CONTROLLER, UNINITIALIZED, TANK, SIZE, HEIGHT];

/// What clients see of a barrel block: `C` its barrel's controller; a controller adds `W`, `H`
/// and `T` its fluid.
pub const VIEW: &str = "OilBarrelView";

fn is_barrel(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.info(pos)
        .is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsOilBarrel)
}

/// A barrel's turn: it takes none ([`level_tick`] does what changed).
pub(crate) fn turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let _ = (lv, pos);
}

/// Barrels waiting to form form (`tick`: `updateConnectivity`); the blocks whose barrel changed
/// take their texture group and show what they hold.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let changed = with_world(|w| {
        let b = &mut w.dims[dim].diesel.barrels;
        if !b.busy() {
            return Vec::new();
        }
        b.tick();
        b.take_regrouped()
    })
    .unwrap_or_default();
    for pos in changed {
        crate::glue::persist::mark_pos_unsaved(dim, pos);
        if !lv.is_loaded(pos) || !is_barrel(lv, pos) {
            continue;
        }
        let Some((group, view)) = with_world(|w| {
            let b = &w.dims[dim].diesel.barrels;
            Some((b.controller(pos), view(w, dim, pos)?))
        })
        .flatten() else {
            continue;
        };
        crate::glue::connection_group(lv, pos, group);
        if let Some(entity) = lv.host.block_entity(lv.level, pos) {
            let data = Compound::from([(VIEW.into(), view)]);
            let _ = entity.merge_data(&mut *lv.host, data);
        }
    }
}

/// What clients see of the barrel block at `pos` ([`VIEW`]).
fn view(w: &create_engine::world::CreateWorld, dim: usize, pos: [i32; 3]) -> Option<Tag> {
    let b = &w.dims[dim].diesel.barrels;
    let (c, m) = b.of(pos)?.get(pos)?;
    let mut v = Compound::from([("C".into(), Tag::IntArray(c.to_vec()))]);
    if c == pos {
        let fluid = m.tank.fluid.map(|f| (f, m.tank.amount));
        v.insert("W".into(), Tag::Int(i32::from(m.width)));
        v.insert("H".into(), Tag::Int(i32::from(m.height)));
        v.insert(
            "T".into(),
            Tag::Compound(crate::glue::fluids::fluid_tank_tag(fluid)),
        );
    }
    Some(Tag::Compound(v))
}

fn int(c: &Compound, key: &str) -> i32 {
    match c.get(&key.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    }
}

fn int_array(c: &Compound, key: &str) -> Option<[i32; 3]> {
    match c.get(&key.into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    }
}

/// `write` of the barrel block at `pos`, its controller's fluid as committed (`held`).
fn write(pos: [i32; 3], saved: &SavedTank, held: Option<(Fluid, u32)>) -> Compound {
    let mut c = Compound::new();
    if saved.part.update_connectivity {
        c.insert(UNINITIALIZED.into(), Tag::Byte(1));
    }
    if saved.part.controller != pos {
        c.insert(
            CONTROLLER.into(),
            Tag::IntArray(saved.part.controller.to_vec()),
        );
    }
    if let Some(m) = saved.multi {
        c.insert(
            TANK.into(),
            Tag::Compound(crate::glue::fluids::fluid_tank_tag(held)),
        );
        c.insert(SIZE.into(), Tag::Int(i32::from(m.width)));
        c.insert(HEIGHT.into(), Tag::Int(i32::from(m.height)));
    }
    c
}

/// What [`write`] wrote, for the block at `pos`; None for a tag no barrel wrote.
fn read(pos: [i32; 3], tag: &Compound) -> Option<SavedTank> {
    if !KEYS.iter().any(|k| tag.contains_key(&(*k).into())) {
        return None;
    }
    let controller = int_array(tag, CONTROLLER).unwrap_or(pos);
    let part = Part {
        controller,
        window: false,
        update_connectivity: matches!(tag.get(&UNINITIALIZED.into()), Some(Tag::Byte(b)) if *b != 0),
    };
    let multi = (controller == pos).then(|| {
        let fluid = match tag.get(&TANK.into()) {
            Some(Tag::Compound(t)) => crate::glue::fluids::fluid_tank_of_tag(t),
            _ => None,
        };
        let width = int(tag, SIZE).clamp(1, create_engine::diesel::barrel::MAX_WIDTH) as u8;
        let most = create_engine::diesel::barrel::LENGTH_PER_WIDTH * i32::from(width);
        Multi {
            tank: Tank {
                fluid: fluid.map(|f| f.0),
                amount: fluid.map_or(0, |f| f.1),
            },
            width,
            height: int(tag, HEIGHT).clamp(1, most) as u8,
            window: false,
        }
    });
    Some(SavedTank { part, multi })
}

fn saved_of(w: &create_engine::world::CreateWorld, dim: usize, p: [i32; 3]) -> Option<Compound> {
    let saved = w.dims[dim].diesel.barrels.saved(p)?;
    let held = saved.multi.and_then(|m| {
        let fluid = m.tank.fluid.map(|f| (f, m.tank.amount));
        w.committed_fluid(dim, Store::Diesel(Machine::Barrel), p, fluid)
    });
    Some(write(p, &saved, held))
}

pub(crate) fn live_fields(dim: usize, pos: [i32; 3], fields: &mut Compound) {
    with_world(|w| {
        if let Some(c) = saved_of(w, dim, pos) {
            for k in KEYS {
                fields.remove(&(*k).into());
            }
            for (k, v) in c {
                fields.insert(k, v);
            }
        }
    });
}

/// The barrel blocks of column `chunk`, into its save.
pub(crate) fn save_entities(
    dim: usize,
    chunk: [i32; 2],
    out: &mut crate::glue::entity_data::Entities,
) {
    with_world(|w| {
        let mut here: Vec<[i32; 3]> = w.dims[dim]
            .diesel
            .barrels
            .tanks
            .iter()
            .flat_map(|t| t.parts.keys())
            .filter(|p| [p[0] >> 4, p[2] >> 4] == chunk)
            .copied()
            .collect();
        here.sort();
        for p in here {
            if let Some(c) = saved_of(w, dim, p) {
                let entry = out.entry(p).or_default();
                for (k, v) in c {
                    entry.insert(k, v);
                }
            }
        }
    });
}

pub(crate) fn load_entity(dim: usize, pos: [i32; 3], tag: &Compound) {
    let Some(saved) = read(pos, tag) else {
        return;
    };
    with_world(|w| w.dims[dim].diesel.barrels.read(pos, saved));
}

pub(crate) fn register(r: &mut dyn crate::platform::Registrar) {
    r.block_part(
        crate::glue::states::key(Block::CreatedieselgeneratorsOilBarrel),
        Dye,
    );
}

/// The colour a dye item `id` paints (`OilBarrelColor.getForDyeColor`).
fn dye_color(id: &str) -> Option<&str> {
    id.strip_prefix("minecraft:")?.strip_suffix("_dye")
}

/// `OilBarrelBlock.useItemOn` with a dye.
struct Dye;

#[crate::platform::sunrise_part]
impl BlockPart for Dye {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseItemOnEvent<'_>,
    ) -> Option<crate::platform::InteractionResult> {
        use crate::glue::names::Named as _;
        use crate::platform::{HostSide, InteractionResult};
        let click = event.click;
        let held = click.stack.filter(|s| s.count() > 0)?.clone();
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => {
                return dye_color(&held.item().name(&*host)).map(|_| InteractionResult::Success);
            }
        };
        let player = host.player(click.player)?;
        let dimension = click.dimension.key().id().to_owned();
        let mut lv = ServerLevel::new(host, &dimension)?;
        let name = held.item().name(&*lv.host);
        let color = dye_color(&name)?.to_owned();
        let pos = click.pos;
        let state = lv.block_state(pos)?;
        let paint = |lv: &ServerLevel<'_>, s: crate::platform::BlockState| {
            let meta = crate::platform::HostBlockStates::block_states(&*lv.host);
            s.with(&meta, "color", &color).ok()
        };
        let colored = paint(&lv, state)?;
        if colored != state {
            // Another colour: this block takes it.
            lv.set_state(pos, colored, update_all());
            let _ = crate::glue::items::use_one(&mut *lv.host, player, click.hand);
            return Some(InteractionResult::Success);
        }
        // Already this colour: the barrel's layer through this block, a dye a block.
        let dim = lv.dim;
        let (axis, c, width) = with_world(|w| {
            let b = &w.dims[dim].diesel.barrels;
            let (c, m) = b.of(pos)?.get(pos)?;
            Some((b.axis_of(pos)?, c, i32::from(m.width)))
        })
        .flatten()?;
        let mut done = false;
        for x in 0..width {
            for z in 0..width {
                let at = match axis {
                    Axis::X => [pos[0], c[1] + x, c[2] + z],
                    Axis::Y => [c[0] + x, pos[1], c[2] + z],
                    Axis::Z => [c[0] + x, c[1] + z, pos[2]],
                };
                if !is_barrel(&lv, at) {
                    continue;
                }
                let creative = crate::glue::items::creative(&*lv.host, player);
                let left = crate::glue::items::held(&*lv.host, player, click.hand)
                    .is_some_and(|s| s.count() > 0);
                if !left && !creative {
                    break;
                }
                let Some(here) = lv.block_state(at) else {
                    continue;
                };
                let Some(mine) = paint(&lv, here) else {
                    continue;
                };
                if mine == here {
                    continue;
                }
                // `state.setValue(OIL_BARREL_COLOR, color)`: the clicked block's state, its axis.
                lv.set_state(at, colored, update_all());
                let _ = crate::glue::items::use_one(&mut *lv.host, player, click.hand);
                done = true;
            }
        }
        done.then_some(InteractionResult::Success)
    }
}

/// The goggles on a barrel: its fluid (`containedFluidTooltip`).
pub(crate) fn goggle_tooltip(
    host: &dyn ClientHost,
    pos: [i32; 3],
    lines: &mut Vec<Vec<(String, u32)>>,
) {
    let data = |p: [i32; 3]| {
        let level = host.level(host.dimension())?;
        host.block_entity(level, p)?.data(host)
    };
    let view = |p: [i32; 3]| match data(p)?.get(&VIEW.into()) {
        Some(Tag::Compound(v)) => Some(v.clone()),
        _ => None,
    };
    let Some(c) = view(pos).and_then(|v| int_array(&v, "C")) else {
        return;
    };
    let Some(v) = view(c) else {
        return;
    };
    let fluid = match v.get(&"T".into()) {
        Some(Tag::Compound(t)) => crate::glue::fluids::fluid_tank_of_tag(t),
        _ => None,
    };
    let (w, h) = (int(&v, "W").max(1) as u32, int(&v, "H").max(1) as u32);
    let tank = Tank {
        fluid: fluid.map(|f| f.0),
        amount: fluid.map_or(0, |f| f.1),
    };
    lines.extend(create_engine::tank::tooltip(
        tank,
        w * w * h * CAPACITY,
        &crate::glue::interaction::ClientLang(host),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_barrel_is_saved_and_read_back_as_java_writes_it() {
        let c = [0, 64, 0];
        let saved = SavedTank {
            part: Part {
                controller: c,
                window: false,
                update_connectivity: false,
            },
            multi: Some(Multi {
                tank: Tank::default(),
                width: 2,
                height: 8,
                window: false,
            }),
        };
        let tag = write(c, &saved, None);
        assert_eq!(tag.get(&SIZE.into()), Some(&Tag::Int(2)));
        assert_eq!(tag.get(&HEIGHT.into()), Some(&Tag::Int(8)));
        assert!(tag.get(&CONTROLLER.into()).is_none());
        assert_eq!(read(c, &tag), Some(saved));
        // A member: its controller, and Uninitialized when it waits to form.
        let member = SavedTank {
            part: Part {
                controller: c,
                window: false,
                update_connectivity: true,
            },
            multi: None,
        };
        let at = [1, 64, 0];
        let tag = write(at, &member, None);
        assert_eq!(tag.get(&UNINITIALIZED.into()), Some(&Tag::Byte(1)));
        assert_eq!(read(at, &tag), Some(member));
        assert_eq!(read(at, &Compound::new()), None);
    }

    #[test]
    fn dyes_paint_their_colour() {
        assert_eq!(dye_color("minecraft:light_blue_dye"), Some("light_blue"));
        assert_eq!(dye_color("minecraft:stick"), None);
    }
}

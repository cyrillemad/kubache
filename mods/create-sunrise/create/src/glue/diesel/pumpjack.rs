//! The pumpjack's glue (`create_engine::diesel::pumpjack`): its arm, its stroke and the oil it
//! draws. D2.
//!
//! - **Assembly**: a click with an empty hand on the pumpjack bearing (`PumpjackBearingBlock.
//!   useItemOn`) assembles it, or takes it apart when assembled. The structure is what the
//!   port's bearings gather (`contraption::gather_bearing` from the block in front), checked by
//!   the original's rules (`pumpjack::check_structure`, a refusal told on the action bar with
//!   the mod's message), then taken out of the world as a mechanical bearing's structure
//!   (`contraptions::assemble_pumpjack`, `PumpjackBearingBlockEntity` over
//!   `MechanicalBearingBlockEntity`): a moving contraption of the pumpjack's kind, with its
//!   riders, colliders, save and clients. Taken apart, its blocks go back where they were.
//! - **The swing**: each tick the arm's angle follows the crank's (`PumpjackBearingBlockEntity.
//!   tick`, [`tick`]); clients get the crank's state when it changes and swing it themselves.
//! - **The stroke** stays the bearing's timer, not the arm's: when its countdown runs out
//!   (`Pumpjack::busy`) the rig is read again from its structure (the crank under the hinge,
//!   normal 3 under or large 4 under), the well found under the head (up to 32 blocks), its
//!   pipe column read down to bedrock, and `min(stroke, room in the tank, what the chunk
//!   holds)` drawn from the chunk into the well's 8 000 mB tank (`pumpjackRotation`). Then the
//!   next stroke is counted.
//! - **The crank's speed** reaches the rig through `speed_changed` (`Subsystem`): the angle is
//!   settled, the countdown set again and the clients told. Its size is its value box
//!   (`crankSize`, [`set_crank_size`]).

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::oil;
use crate::platform::{
    BlockPart, Compound, HostBlockStates as _, HostSide, InteractionResult, Registrar, Tag, Text,
    UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::diesel::pumpjack::{
    self as rules, Below, HOLE_REACH, Piece, Pumpjack, Refused, Rig, WELL_CAPACITY,
};
use create_engine::kinetics::{Axis, Dir};
use create_engine::tank::Fluid;

/// The fluid a stroke gives (`#createdieselgenerators:pumpjack_output`'s one member).
const CRUDE_OIL: &str = "createdieselgenerators:crude_oil";
const PUMPJACK_PIPE: &str = "createdieselgenerators:pumpjack_pipe";
const OIL_DEPOSIT: &str = "createdieselgenerators:oil_deposit";

fn axis_index(a: Axis) -> u8 {
    match a {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn block_of(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<(Block, create_engine::parts::StateInfo)> {
    super::super::blocks::block_at(lv, pos).map(|(b, i, _)| (b, i))
}

/// The state of the pumpjack block at `pos`; None when it keeps none.
fn with_pumpjack<R>(dim: usize, pos: [i32; 3], f: impl FnOnce(&mut Pumpjack) -> R) -> Option<R> {
    with_world(|w| w.dims[dim].diesel.pumpjacks.get_mut(&pos).map(f)).flatten()
}

fn mark_unsaved(dim: usize, pos: [i32; 3]) {
    with_world(|w| w.dims[dim].unsaved.push((pos[0] >> 4, pos[2] >> 4)));
}

// ---- assembly ----

/// The pieces of `blocks` (offsets from the bearing, states) the checks look for.
fn pieces(blocks: &[([i32; 3], u32)]) -> Vec<([i32; 3], Piece)> {
    blocks
        .iter()
        .map(|(off, state)| {
            let piece = with_world(|w| w.table.get(*state).map(|(b, i)| (b, *i)))
                .flatten()
                .map_or(Piece::Other, |(b, i)| match b {
                    Block::CreatedieselgeneratorsPumpjackHead => Piece::Head,
                    Block::CreatedieselgeneratorsPumpjackBearingB => {
                        i.facing.map_or(Piece::Other, |f| Piece::Hinge {
                            axis: axis_index(f.axis()),
                        })
                    }
                    _ => Piece::Other,
                });
            (*off, piece)
        })
        .collect()
}

/// The rig of the bearing at `pos` facing `facing` whose structure is `blocks`, checked; with
/// the world positions of its crank and well.
fn rig_of(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    facing: Dir,
    blocks: &[([i32; 3], u32)],
) -> Result<Rig, Refused> {
    let facing_axis = axis_index(facing.axis());
    let found = rules::check_structure(facing_axis, pieces(blocks))?;
    let hinge = add(pos, found.hinge);
    let head = add(pos, found.head);
    // `PumpjackBearingBMovementBehaviour.tick`: a normal crank 3 under the hinge, else a large
    // one 4 under, turning across the bearing (its facing's clockwise axis is the bearing's).
    let crank_at = |below: i32, large: bool| {
        let p = add(hinge, [0, -below, 0]);
        let fits = block_of(lv, p).is_some_and(|(b, i)| {
            b == Block::CreatedieselgeneratorsPumpjackCrank
                && i.facing
                    .is_some_and(|f| axis_index(f.axis()) == 2 - facing_axis)
        }) && crank_is_large(lv.dim, p) == large;
        fits.then_some(p)
    };
    let (crank, large) = match crank_at(rules::CRANK_BELOW, false) {
        Some(p) => (p, false),
        None => match crank_at(rules::LARGE_CRANK_BELOW, true) {
            Some(p) => (p, true),
            None => ([i32::MIN; 3], false),
        },
    };
    let well = (0..HOLE_REACH).map(|i| add(head, [0, -i, 0])).find(|p| {
        block_of(lv, *p).is_some_and(|(b, _)| b == Block::CreatedieselgeneratorsPumpjackHole)
    });
    Ok(Rig {
        facing_axis,
        found,
        crank,
        large,
        well,
    })
}

/// The structure in front of the bearing at `pos` facing `facing`, checked
/// (`PumpjackBearingBlockEntity.assemble`'s checks before `super.assemble`).
fn gather(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> Result<Rig, Refused> {
    if axis_index(facing.axis()) == 1 {
        return Err(Refused::Vertical);
    }
    let (blocks, _) = create_engine::contraption::gather_bearing(pos, facing, 0, |p| {
        super::super::contraptions::found(lv, p)
    })
    .map_err(|_| Refused::HeadMissing)?;
    rig_of(lv, pos, facing, &blocks)
}

fn refusal_line(r: Refused) -> Text {
    let english = match r {
        Refused::BearingMissing => "Pumpjack is missing a back bearing",
        Refused::TooManyBearings => "Pumpjack has too many back bearings",
        Refused::HeadMissing => "Pumpjack is missing a head",
        Refused::TooManyHeads => "Pumpjack has too many heads",
        Refused::ArmTooShort => "Pumpjack's arm is too short",
        Refused::ArmTooLong => "Pumpjack's arm is too long",
        Refused::BackBearingNotCentered => "Pumpjack's back bearing is not centered",
        Refused::Vertical => "A pumpjack bearing cannot face up or down",
    };
    Text::translate_with_fallback(
        format!("createdieselgenerators.gui.assembly.exception.{}", r.key()),
        english,
        Vec::new(),
    )
}

/// The crank's speed now, 0 without a crank.
fn crank_speed(dim: usize, rig: &Rig) -> f32 {
    if rig.crank[0] == i32::MIN {
        return 0.0;
    }
    with_world(|w| w.speed(dim, rig.crank))
        .flatten()
        .unwrap_or(0.0)
}

/// The facing of the pumpjack bearing at `pos`.
fn bearing_facing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Dir> {
    block_of(lv, pos)
        .filter(|(b, _)| *b == Block::CreatedieselgeneratorsPumpjackBearing)
        .and_then(|(_, i)| i.facing)
}

/// Assembles the bearing at `pos` (`assemble`): Err with why not. Ok(false) when the checks
/// passed but the structure could not leave the world (the bearing's `LastException` says why,
/// as a mechanical bearing's).
pub(crate) fn assemble(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Result<bool, Refused> {
    let facing = bearing_facing(lv, pos).ok_or(Refused::Vertical)?;
    let rig = gather(lv, pos, facing)?;
    if !super::super::contraptions::assemble_pumpjack(lv, pos, facing) {
        return Ok(false);
    }
    let (dim, now) = (lv.dim, lv.game_time());
    let rpm = crank_speed(dim, &rig);
    // The arm leaves the world level (angle 0): its crank starts at 0, where the swing is 0.
    with_pumpjack(dim, pos, |p| {
        p.rig = Some(rig);
        p.reassemble = false;
        p.recheck = false;
        p.angle = 0.0;
        p.since = now;
        p.rpm = rpm;
        p.schedule(now);
    });
    mark_unsaved(dim, pos);
    Ok(true)
}

/// The rig at `pos` stops: no more strokes or swing.
fn stop(dim: usize, pos: [i32; 3]) {
    with_pumpjack(dim, pos, |p| {
        p.rig = None;
        p.countdown = 0;
        p.reassemble = false;
        p.recheck = false;
    });
    mark_unsaved(dim, pos);
}

/// Takes the bearing at `pos` apart (`disassemble`): its blocks go back, no more strokes.
pub(crate) fn disassemble(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if let Some(facing) = bearing_facing(lv, pos) {
        super::super::contraptions::disassemble_pumpjack(lv, pos, facing);
    }
    stop(lv.dim, pos);
}

/// The pumpjack bearing's click (`PumpjackBearingBlock.useItemOn` with an empty hand).
struct BearingPart;

#[crate::platform::sunrise_part]
impl BlockPart for BearingPart {
    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(_) => return Some(InteractionResult::Success),
        };
        let click = event.click;
        let player = host.player(click.player)?;
        if super::super::items::sneaking(&*host, player) {
            return Some(InteractionResult::Fail);
        }
        let dimension = click.dimension.key().id().to_owned();
        let line = {
            let mut lv = ServerLevel::new(host, &dimension)?;
            let dim = lv.dim;
            let running = super::super::contraptions::pumpjack_assembled(dim, click.pos)
                || with_world(|w| {
                    w.dims[dim]
                        .diesel
                        .pumpjacks
                        .get(&click.pos)
                        .is_some_and(|p| p.rig.is_some())
                })
                .unwrap_or(false);
            if running {
                disassemble(&mut lv, click.pos);
                None
            } else {
                assemble(&mut lv, click.pos).err().map(refusal_line)
            }
        };
        if let Some(line) = line {
            let _ = player.action_bar(host, line);
        }
        Some(InteractionResult::Success)
    }
}

// ---- the stroke ----

/// The block `i + 1` under the well at `pos` as the column reads it.
fn below(lv: &ServerLevel<'_>, pos: [i32; 3], i: i32) -> Below {
    let p = [pos[0], pos[1] - i - 1, pos[2]];
    let Some(state) = lv.block_state(p) else {
        return Below::Other;
    };
    let meta = lv.host.block_states();
    let open = |side: &str| state.property(&meta, side).ok().flatten() == Some("true");
    match block_of(lv, p) {
        Some((Block::FluidPipe | Block::EncasedFluidPipe, _)) => Below::Pipe {
            through: open("up") && open("down"),
        },
        Some((Block::GlassFluidPipe, i)) => Below::Glass {
            vertical: i.axis == Some(Axis::Y),
        },
        _ => {
            let tags = lv.host.tags();
            let in_tag = |t: &str| crate::glue::block_in_tag(tags, state.block(), t) == Some(true);
            if in_tag(PUMPJACK_PIPE) {
                Below::Tagged
            } else if in_tag(OIL_DEPOSIT) {
                Below::Deposit
            } else {
                Below::Other
            }
        }
    }
}

/// The well at `pos`'s pipe column now.
fn column(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<u32> {
    let min_y = lv.level.dimension_shape(&*lv.host).map_or(-64, |s| s.min_y);
    rules::column(pos[1] - min_y, |i| below(lv, pos, i))
}

/// `pumpjackRotation` at the well `well` for a stroke of `stroke` mB: what the chunk gave.
fn pump(lv: &mut ServerLevel<'_>, well: [i32; 3], stroke: u32) -> u32 {
    let dim = lv.dim;
    let pipe = column(lv, well);
    with_pumpjack(dim, well, |p| p.pipe = pipe);
    if pipe.is_none() {
        return 0;
    }
    let Some(fluid) = Fluid::of_registry_id(CRUDE_OIL) else {
        return 0;
    };
    let have = with_pumpjack(dim, well, |p| match p.tank {
        Some((f, n)) if f == fluid => n,
        Some((_, n)) if n > 0 => WELL_CAPACITY,
        _ => 0,
    })
    .unwrap_or(WELL_CAPACITY);
    let want = stroke.min(WELL_CAPACITY - have.min(WELL_CAPACITY));
    let chunk = [well[0] >> 4, well[2] >> 4];
    let taken = oil::draw(lv, chunk, want);
    let left = oil::left(lv, chunk).map_or(0, |(n, _)| n);
    with_pumpjack(dim, well, |p| {
        p.started = true;
        p.oil_amount = left;
        rules::fill(&mut p.tank, fluid, taken);
    });
    mark_unsaved(dim, well);
    taken
}

/// A pumpjack block's turn the engine found work for: the bearing's stroke, its check after
/// loading, or its look at the rig again.
pub(crate) fn turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let (dim, now) = (lv.dim, lv.game_time());
    let Some((was, reassemble, recheck, waited)) = with_world(|w| {
        w.dims[dim]
            .diesel
            .pumpjacks
            .get(&pos)
            .map(|p| (p.rig.clone(), p.reassemble, p.recheck, p.waited))
    })
    .flatten() else {
        return;
    };
    if was.is_none() && !reassemble {
        return;
    }
    let contraptions = super::super::contraptions::pumpjack_blocks(dim, pos);
    let Some(blocks) = contraptions else {
        if reassemble && waited < LOAD_WAIT {
            // Loaded before its structure: it comes with the bearing's column.
            with_pumpjack(dim, pos, |p| {
                p.waited += 1;
                p.countdown = 1;
            });
            return;
        }
        // Its structure went (broken, or never came back): no rig.
        stop(dim, pos);
        return;
    };
    // The rig as its structure and the crank under it are now.
    let rig = match bearing_facing(lv, pos).map(|f| rig_of(lv, pos, f, &blocks)) {
        Some(Ok(rig)) => rig,
        _ => {
            disassemble(lv, pos);
            return;
        }
    };
    let rpm = crank_speed(dim, &rig);
    let stroke = (!reassemble && !recheck && rpm.abs() >= rules::MIN_CRANK_SPEED)
        .then(|| (rig.well, rig.stroke()));
    let changed = with_pumpjack(dim, pos, |p| {
        if p.reassemble {
            // Loaded: its angle holds from now.
            p.since = now;
        }
        let changed = p.reassemble
            || p.rig
                .as_ref()
                .is_none_or(|r| r.crank != rig.crank || r.large != rig.large || r.well != rig.well)
            || (p.rpm - rpm).abs() > f32::EPSILON;
        p.rig = Some(rig);
        p.reassemble = false;
        p.recheck = false;
        p.waited = 0;
        if (p.rpm - rpm).abs() > f32::EPSILON {
            p.speed_changed(now, rpm);
        }
        changed
    })
    .unwrap_or(false);
    if changed {
        super::super::contraptions::pumpjack_changed(dim, pos);
    }
    if let Some((Some(well), amount)) = stroke {
        pump(lv, well, amount);
    }
    with_pumpjack(dim, pos, |p| p.schedule(now));
}

/// Turns a loaded rig waits for its structure before it stops.
const LOAD_WAIT: u8 = 40;

/// A kinetic block at `pos` turns at `speed` now: when it is a rig's crank, the rig counts its
/// strokes again and its clients swing the arm at the new speed.
pub(crate) fn speed_changed(lv: &mut ServerLevel<'_>, pos: [i32; 3], speed: f32) {
    let (dim, now) = (lv.dim, lv.game_time());
    let bearings = with_world(|w| {
        let mut out = Vec::new();
        for (at, p) in w.dims[dim].diesel.pumpjacks.iter_mut() {
            if p.rig.as_ref().is_some_and(|r| r.crank == pos) {
                p.speed_changed(now, speed);
                out.push(*at);
            }
        }
        out
    })
    .unwrap_or_default();
    for b in bearings {
        super::super::contraptions::pumpjack_changed(dim, b);
    }
}

// ---- the swing ----

/// `PumpjackBearingBlockEntity.tick` of every assembled pumpjack in `lv`: its arm's angle from
/// its crank's this tick.
pub(crate) fn tick(lv: &mut ServerLevel<'_>) {
    let (dim, now) = (lv.dim, lv.game_time());
    let loaded: Vec<[i32; 3]> = LOADED_LARGE.with_borrow_mut(|l| {
        if l.is_empty() {
            return Vec::new();
        }
        let mine = l.iter().filter(|e| e.0 == dim).map(|e| e.1).collect();
        l.retain(|e| e.0 != dim);
        mine
    });
    for pos in loaded {
        show_crank_size(lv, pos, true);
    }
    let swings: Vec<([i32; 3], f32)> = with_world(|w| {
        w.dims[dim]
            .diesel
            .pumpjacks
            .iter_mut()
            .filter_map(|(pos, p)| {
                if p.rig.is_none() || p.reassemble {
                    return None;
                }
                // Settled each tick: one step of the crank's, not a walk from the last stroke.
                p.settle(now);
                let rig = p.rig.as_ref()?;
                Some((*pos, rig.swing(p.angle)))
            })
            .collect()
    })
    .unwrap_or_default();
    for (pos, angle) in swings {
        super::super::contraptions::swing_pumpjack(dim, pos, angle, now);
    }
}

/// What the clients of the pumpjack bearing at `pos` swing its arm by: its crank as it stands
/// now. None without a rig.
pub(crate) fn swing_of(dim: usize, pos: [i32; 3]) -> Option<rules::Swing> {
    with_world(|w| {
        let p = w.dims[dim].diesel.pumpjacks.get(&pos)?;
        let rig = p.rig.as_ref()?;
        Some(rules::Swing::of(rig, p.angle, p.since, p.rpm))
    })
    .flatten()
}

// ---- the crank's size ----

/// `CrankSize`'s options, by index (`createdieselgenerators.tooltip.crank.*`).
pub(crate) const CRANK_SIZES: [&str; 2] = ["Normal", "Large"];

/// The crank's size in its save.
const CRANK_SIZE: &str = "CrankSize";
/// The crank's size as its clients get it (its renderer draws by it): 1 for the large one.
pub(crate) const CRANK_LARGE: &str = "CrankLarge";

thread_local! {
    /// Large cranks loaded since the last tick (dimension, position): their clients are told.
    static LOADED_LARGE: std::cell::RefCell<Vec<(usize, [i32; 3])>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The crank at `pos` was loaded large: its clients are told on the next tick.
pub(crate) fn crank_loaded(dim: usize, pos: [i32; 3], block: Block) {
    if block == Block::CreatedieselgeneratorsPumpjackCrank && crank_is_large(dim, pos) {
        LOADED_LARGE.with_borrow_mut(|l| l.push((dim, pos)));
    }
}

/// The crank at `pos`'s size into its block entity, for its clients.
fn show_crank_size(lv: &mut ServerLevel<'_>, pos: [i32; 3], large: bool) {
    if let Some(entity) = lv.host.block_entity(lv.level, pos) {
        let data = Compound::from([(CRANK_LARGE.into(), Tag::Byte(i8::from(large)))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// Whether the crank at `pos` is the large one.
fn crank_is_large(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| {
        w.dims[dim]
            .diesel
            .pumpjacks
            .get(&pos)
            .is_some_and(|p| p.large)
    })
    .unwrap_or(false)
}

/// The crank at `pos`'s size, as its value box shows it (0 normal, 1 large).
pub(crate) fn crank_size(lv: &ServerLevel<'_>, pos: [i32; 3]) -> i32 {
    i32::from(crank_is_large(lv.dim, pos))
}

/// A pick on the crank at `pos`'s value box (`crankSize.setValue`): its size, told to its
/// clients; the rigs look at their cranks again on their next turn.
pub(crate) fn set_crank_size(lv: &mut ServerLevel<'_>, pos: [i32; 3], value: i32) {
    let dim = lv.dim;
    let large = value == 1;
    let known = with_pumpjack(dim, pos, |p| p.large = large).is_some();
    if !known {
        return;
    }
    mark_unsaved(dim, pos);
    super::super::persist::mark_pos_unsaved(dim, pos);
    show_crank_size(lv, pos, large);
    with_world(|w| {
        for p in w.dims[dim].diesel.pumpjacks.values_mut() {
            if p.rig.is_some() && !p.reassemble {
                p.recheck = true;
                p.countdown = 1;
            }
        }
    });
}

// ---- the well's tank and save ----

const OIL_AMOUNT: &str = "OilAmount";
const STARTED: &str = "Started";
const TANK: &str = "WellTank";
const RUNNING: &str = "Running";
const ANGLE: &str = "CrankAngle";

pub(crate) const WELL_KEYS: &[&str] = &[OIL_AMOUNT, STARTED, TANK];
pub(crate) const BEARING_KEYS: &[&str] = &[RUNNING, ANGLE];
pub(crate) const CRANK_KEYS: &[&str] = &[CRANK_SIZE];

/// `PumpjackHoleBlockEntity.write` and the bearing's running flag and crank angle.
pub(crate) fn write(p: &Pumpjack, held: Option<(Fluid, u32)>, block: Block, out: &mut Compound) {
    match block {
        Block::CreatedieselgeneratorsPumpjackHole => {
            out.insert(
                OIL_AMOUNT.into(),
                Tag::Int(p.oil_amount.min(i32::MAX as u32) as i32),
            );
            out.insert(STARTED.into(), Tag::Byte(i8::from(p.started)));
            out.insert(
                TANK.into(),
                Tag::Compound(crate::glue::fluids::fluid_tank_tag(held)),
            );
        }
        Block::CreatedieselgeneratorsPumpjackBearing => {
            out.insert(RUNNING.into(), Tag::Byte(i8::from(p.rig.is_some())));
            out.insert(ANGLE.into(), Tag::Float(p.angle.to_bits()));
        }
        Block::CreatedieselgeneratorsPumpjackCrank => {
            out.insert(CRANK_SIZE.into(), Tag::Byte(i8::from(p.large)));
        }
        _ => {}
    }
}

/// Reads what [`write`] wrote; an assembled bearing checks its structure on its first turn.
pub(crate) fn read(p: &mut Pumpjack, block: Block, tag: &Compound) {
    match block {
        Block::CreatedieselgeneratorsPumpjackHole => {
            p.oil_amount = match tag.get(&OIL_AMOUNT.into()) {
                Some(Tag::Int(n)) => (*n).max(0) as u32,
                _ => 0,
            };
            p.started = matches!(tag.get(&STARTED.into()), Some(Tag::Byte(1)));
            p.tank = match tag.get(&TANK.into()) {
                Some(Tag::Compound(c)) => crate::glue::fluids::fluid_tank_of_tag(c),
                _ => None,
            };
        }
        Block::CreatedieselgeneratorsPumpjackBearing => {
            p.angle = match tag.get(&ANGLE.into()) {
                Some(Tag::Float(bits)) => f32::from_bits(*bits),
                _ => 0.0,
            };
            if matches!(tag.get(&RUNNING.into()), Some(Tag::Byte(1))) {
                p.reassemble = true;
                p.countdown = 1;
            }
        }
        Block::CreatedieselgeneratorsPumpjackCrank => {
            p.large = matches!(tag.get(&CRANK_SIZE.into()), Some(Tag::Byte(1)));
        }
        _ => {}
    }
}

pub(crate) fn register(r: &mut dyn Registrar) {
    r.block_part(
        super::super::states::key(Block::CreatedieselgeneratorsPumpjackBearing),
        BearingPart,
    );
    super::pumpjack_draw::register(r);
}

/// `PumpjackHoleBlock.onWrenched` (D3, from D2): the wrench on a horizontal face of the well
/// opens or shuts that side (`state.cycle`, flags 3), which pipes then join or leave; any other
/// face passes. True when the well took it.
pub(crate) fn hole_wrenched(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    clicked: create_engine::kinetics::Dir,
) -> bool {
    if clicked.axis() == create_engine::kinetics::Axis::Y {
        return false;
    }
    let key = crate::glue::kinetics::dir_name(clicked);
    let next = match lv.property(pos, key).as_deref() {
        Some("true") => "false",
        _ => "true",
    };
    if !lv.set_property(pos, key, next, crate::glue::server::update_all()) {
        return false;
    }
    crate::glue::items::wrench::rotate_sound(lv, pos);
    true
}

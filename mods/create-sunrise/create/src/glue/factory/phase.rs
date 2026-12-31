//! The belts' phase of the level tick.
//!
//! Owners: fronts F1 (lines) and F4 (bridge). What goes here: ticking every awake line in one
//! batch, hand-offs to the old path, carrying passengers, and the events that wake lines
//! (speed changes, block changes near a line). Design:
//! `docs/superpowers/specs/2026-12-13-factory-core-design.md`, sections 4.3 and 4.4.
//!
//! The signatures here are the contract with the integrator: change them only through it.
//!
//! Order of `run` (design 4.4): the speed and block changes noted since the last phase (both
//! hooks can fire inside a world write, so they only note), new lines take their shape and
//! speed, every awake line ticks with the old world answering its callbacks, the inserts that
//! waited for the tick go on, the journal marks what the old save and network must send, and
//! the passengers ride, asleep line or not.

use super::bridge::store::{LineStore, Store, dir_to_core, slope_to_core};
use super::bridge::{self, side::OldWorld};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::world::CreateWorld;
use factory::{LineShape, Record};
use std::cell::RefCell;
use std::collections::HashMap;

/// Positions noted since the last phase: `(dim, pos)`.
type Noted = RefCell<Vec<(usize, [i32; 3])>>;

thread_local! {
    static SPEEDS: Noted = const { RefCell::new(Vec::new()) };
    static BLOCKS: Noted = const { RefCell::new(Vec::new()) };
    /// When each line's moved items were last marked for saving: `(dim, controller)` to tick.
    static MOVED_SAVED: RefCell<HashMap<(usize, [i32; 3]), u64>> = RefCell::new(HashMap::new());
    /// Phases run so far, by dimension: the clock `MOVED_SAVE_TICKS` counts in.
    static PHASES: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

#[cfg(feature = "math-shadow")]
pub(crate) fn completed(dim: usize) -> u64 {
    PHASES.with_borrow(|p| p.get(dim).copied().unwrap_or_default())
}

/// How often the positions of a line whose items only moved are marked for saving (design 4.5:
/// `Moved` at most every 40 ticks). Counts are never deferred.
const MOVED_SAVE_TICKS: u64 = 40;

fn take(noted: &'static std::thread::LocalKey<Noted>, dim: usize) -> Vec<[i32; 3]> {
    noted.with_borrow_mut(|n| {
        let mut mine = Vec::new();
        n.retain(|(d, p)| {
            if *d == dim {
                mine.push(*p);
            }
            *d != dim
        });
        mine.sort();
        mine.dedup();
        mine
    })
}

#[cfg(feature = "math-shadow")]
fn project_transport(dim: usize, now: u64, s: &mut Store) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !ON.get_or_init(|| std::env::var("KUBACHE_FLOW_SERVER").is_ok_and(|v| v == "1")) {
        return;
    }
    use crate::glue::probe::count;
    // The press path drains these same pool counters when running together.
    if !super::shadow::chests::live::enabled() {
        let [travel, _] = s.lines.take_projected_steps();
        count("factory.live_motion_ticks", travel);
    }
    super::shadow::execute_routes(dim, now, s);
    count(
        "factory.transport_admitted",
        s.lines.project_transport() as u64,
    );
}

/// The belts' phase of level `lv`'s tick: runs only where a belt items port is installed.
pub fn run(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if !bridge::has_store(dim) {
        return;
    }
    let now = PHASES.with_borrow_mut(|p| {
        if p.len() <= dim {
            p.resize(dim + 1, 0);
        }
        p[dim] += 1;
        p[dim]
    });
    let timer = crate::glue::probe::timer;
    let (speeds, blocks) = (take(&SPEEDS, dim), take(&BLOCKS, dim));
    {
        let _t = timer("factory.sync");
        with_world(|w| {
            bridge::with_store(dim, |s| {
                sync(w, dim, s, &speeds, &blocks);
                #[cfg(feature = "math-shadow")]
                super::shadow::chests::live::before(w, dim, s);
            })
        });
    }
    {
        let _t = timer("factory.tick");
        if let Some(mut world) = game_world(lv) {
            bridge::with_store(dim, |s| {
                s.tick(&mut *world);
            });
        }
    }
    let records = {
        let _t = timer("factory.marks");
        bridge::flush_deferred(dim);
        let records = bridge::with_store(dim, Store::take_records).unwrap_or_default();
        with_world(|w| bridge::read_store(dim, |s| marks(w, dim, s, &records, now)));
        records
    };
    // Stage 2: the same records go to the ledger and the network (F3); saving (F2) learns of
    // them through `marks` (`belt_inventory_changed` -> `save_belts` -> `persist::changed`).
    bridge::read_store(dim, |s| super::ledger::after_phase(dim, &records, s));
    #[cfg(feature = "math-shadow")]
    if super::shadow::enabled() {
        with_world(|w| {
            bridge::read_store(dim, |s| {
                super::shadow::after_phase(dim, now, s, w, &records)
            });
            if super::shadow::chests::live::enabled() {
                bridge::with_store(dim, |s| super::shadow::chests::live::after(w, dim, s, now));
            }
        });
    }
    #[cfg(feature = "math-shadow")]
    bridge::with_store(dim, |s| project_transport(dim, now, s));
    {
        let _t = timer("factory.publish");
        publish(lv, &records);
    }
    let _t = timer("factory.passengers");
    carry_passengers(lv);
}

/// The tick's records to every viewer, with the safety and owed snapshots (F3 `net::publish`),
/// over the lines of `lv`'s store after their tick.
#[cfg(not(test))]
fn publish(lv: &mut ServerLevel<'_>, records: &[Record]) {
    let dim = lv.dim;
    bridge::read_store(dim, |s| {
        let view = factory::net::LinesView::new(&s.lines, &s.interner);
        super::net::publish(lv, records, &view);
    });
}

/// The tests' store is not F1's `Lines`: nothing is published.
#[cfg(test)]
fn publish(_lv: &mut ServerLevel<'_>, _records: &[Record]) {}

/// The kinetic speed at `pos` of level `lv` changed to `speed` (`Subsystem::speed_changed`).
pub fn speed_changed(lv: &mut ServerLevel<'_>, pos: [i32; 3], _speed: f32) {
    let dim = lv.dim;
    if bridge::has_store(dim) {
        SPEEDS.with_borrow_mut(|n| n.push((dim, pos)));
    }
}

/// A committed block change at `pos` of level `dim` (`Subsystem::block_changed`), inside the
/// write: note it, and act on it from the level tick.
pub fn block_changed(dim: usize, pos: [i32; 3]) {
    if bridge::has_store(dim) {
        BLOCKS.with_borrow_mut(|n| n.push((dim, pos)));
    }
}

/// The controller of the live belt with a segment at `pos`.
pub(super) fn controller_at(w: &CreateWorld, dim: usize, pos: [i32; 3]) -> Option<[i32; 3]> {
    let d = &w.dims[dim];
    let c = d.belt_of.get(&pos).copied().unwrap_or(pos);
    d.belts.contains_key(&c).then_some(c)
}

/// The direction aware speed of the belt at controller `c`, blocks a tick.
fn belt_speed(w: &CreateWorld, dim: usize, c: [i32; 3]) -> f32 {
    let rpm = w.speed(dim, c).unwrap_or(0.0);
    w.dims[dim].belts.get(&c).map_or(0.0, |b| {
        create_engine::belt::direction_aware_speed(rpm, b.segment.facing)
    })
}

/// Before the lines tick: lines new since the last phase take their shape and speed, belts
/// whose speed changed take theirs (turning an empty list round as `controller_turn` did),
/// and lines with a block changed on, over or past one of their segments wake.
pub(crate) fn sync<L: LineStore>(
    w: &mut CreateWorld,
    dim: usize,
    s: &mut Store<L>,
    speeds: &[[i32; 3]],
    blocks: &[[i32; 3]],
) {
    let mut turned = Vec::new();
    for c in s.unshaped() {
        let Some(b) = w.dims[dim].belts.get(&c) else {
            continue;
        };
        s.set_shape(
            c,
            LineShape {
                controller: c,
                length: u8::try_from(b.chain.len()).unwrap_or(u8::MAX),
                facing: dir_to_core(b.segment.facing),
                slope: slope_to_core(b.segment.slope),
            },
        );
        if s.set_speed(c, belt_speed(w, dim, c)) {
            turned.push(c);
        }
    }
    let mut changed: Vec<[i32; 3]> = speeds
        .iter()
        .filter_map(|p| controller_at(w, dim, *p))
        .collect();
    changed.sort();
    changed.dedup();
    for c in changed {
        if s.set_speed(c, belt_speed(w, dim, c)) {
            turned.push(c);
        }
    }
    for c in turned {
        w.belt_mutated(dim, c);
    }
    // A block on a segment (the belt itself, a casing), over it (funnel, tunnel: +1; press,
    // deployer, spout: +2), or beside it (what lies past an end).
    let mut woken = Vec::new();
    for p in blocks {
        for dy in [0, -1, -2] {
            for (dx, dz) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                if dy != 0 && (dx, dz) != (0, 0) {
                    continue;
                }
                let at = [p[0] + dx, p[1] + dy, p[2] + dz];
                if let Some(c) = controller_at(w, dim, at) {
                    woken.push(c);
                }
            }
        }
        // Past the end of a slope, a block lower or higher by one.
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for dy in [-1, 1] {
                if let Some(c) = controller_at(w, dim, [p[0] + dx, p[1] + dy, p[2] + dz]) {
                    woken.push(c);
                }
            }
        }
    }
    woken.sort();
    woken.dedup();
    #[cfg(feature = "math-shadow")]
    if super::shadow::enabled() {
        super::shadow::chests::changed(dim, blocks, speeds);
        for c in woken.iter().copied().chain(
            speeds
                .iter()
                .filter_map(|&[x, y, z]| controller_at(w, dim, [x, y - 2, z])),
        ) {
            if let Some(line) = s.line_of(c) {
                super::shadow::invalidate(dim, line);
            }
        }
    }
    for c in woken {
        s.wake(c);
    }
}

/// After the lines tick: what the journal says changed is marked for the old path's saving
/// (`belt_inventory_changed`) and its clients (`belt_changes`). A line whose items only moved
/// is marked for saving at most every [`MOVED_SAVE_TICKS`].
pub(crate) fn marks<L: LineStore>(
    w: &mut CreateWorld,
    dim: usize,
    s: &Store<L>,
    records: &[Record],
    now: u64,
) {
    let mut changed = Vec::new();
    let mut reshaped = Vec::new();
    let mut moved = Vec::new();
    for r in records {
        let line = match r {
            Record::Reshaped { line } => {
                if let Some(c) = s.controller_of(*line) {
                    changed.push(c);
                    reshaped.push(c);
                }
                continue;
            }
            Record::Inserted { line, .. }
            | Record::Removed { line, .. }
            | Record::CountChanged { line, .. }
            | Record::Locked { line, .. }
            | Record::Unlocked { line, .. } => {
                if let Some(c) = s.controller_of(*line) {
                    changed.push(c);
                }
                continue;
            }
            Record::Moved { line } => line,
            Record::Speed { .. } => continue,
        };
        if let Some(c) = s.controller_of(*line) {
            moved.push(c);
        }
    }
    changed.sort();
    changed.dedup();
    moved.sort();
    moved.dedup();
    MOVED_SAVED.with_borrow_mut(|last| {
        for c in &changed {
            last.insert((dim, *c), now);
        }
        for c in moved {
            if changed.binary_search(&c).is_ok() {
                continue;
            }
            let due = last
                .get(&(dim, c))
                .is_none_or(|t| now.saturating_sub(*t) >= MOVED_SAVE_TICKS);
            if due {
                last.insert((dim, c), now);
                w.belt_inventory_changed(dim, c);
            }
        }
    });
    reshaped.sort();
    reshaped.dedup();
    for c in changed {
        if w.dims[dim].belts.contains_key(&c) {
            w.belt_inventory_changed(dim, c);
            // The old channel `create:belt` carries only the belt's shape in this mode (stage 2):
            // it is resent when the line changed shape, not on every item change.
            if reshaped.binary_search(&c).is_ok() {
                w.dims[dim].belt_changes.push(c);
            }
        }
    }
}

/// The old world the lines' tick asks: `bridge::game::GameWorld` over `lv`.
fn game_world<'a>(lv: &'a mut ServerLevel<'_>) -> Option<Box<dyn OldWorld + 'a>> {
    bridge::game::world(lv)
}

/// Step 5 of the phase: every belt with passengers carries them (`tick_passengers`), whether its
/// line sleeps or not.
fn carry_passengers(lv: &mut ServerLevel<'_>) {
    bridge::game::carry_passengers(lv);
}

#[cfg(test)]
mod tests {
    use super::super::bridge::fake_lines::FakeLines;
    use super::super::bridge::parity::{long_belt_world, observe, set_motor, transport_walk};
    use super::*;
    use create_engine::belt::{Inventory, Item};

    fn store_of(w: &mut CreateWorld) -> Store<FakeLines> {
        let mut s = Store::<FakeLines>::default();
        for (c, b) in w.dims[0].belts.iter_mut() {
            s.attach(*c, std::mem::take(&mut b.items));
        }
        s
    }

    #[test]
    fn new_line_takes_its_shape_and_speed() {
        let mut w = long_belt_world(8, 32);
        let mut s = store_of(&mut w);
        let c = [0, 8, 0];
        sync(&mut w, 0, &mut s, &[], &[]);
        let line = s.line_of(c).unwrap();
        let shape = s.lines.shape(line);
        assert_eq!(shape.length, 8);
        assert_eq!(shape.facing, factory::Dir::South);
        assert_eq!(s.lines.speed(line), belt_speed(&w, 0, c));
        assert!(s.lines.speed(line) != 0.0);
        assert!(s.unshaped().is_empty());
    }

    #[test]
    fn reverse_flips_an_empty_line() {
        let mut w = long_belt_world(8, 32);
        let mut s = store_of(&mut w);
        let c = [0, 8, 0];
        sync(&mut w, 0, &mut s, &[], &[]);
        let before = s.positive(c).unwrap();
        set_motor(&mut w, [-1, 8, 0], -32);
        w.tick(0, &mut Vec::new());
        sync(&mut w, 0, &mut s, &[[0, 8, 3]], &[]);
        assert_eq!(s.positive(c), Some(!before));
        assert_eq!(s.lines.speed(s.line_of(c).unwrap()), belt_speed(&w, 0, c));
    }

    /// The gap stage 0 left (its notes): with a port, an empty belt whose motor reverses turns
    /// its list round as the old path's `controller_turn` does.
    #[test]
    fn parity_reverse_empty() {
        let mut a = long_belt_world(8, 32);
        let mut b = long_belt_world(8, 32);
        b.install_belt_items(0, super::super::bridge::new_port(0));
        let chain: Vec<[i32; 3]> = (0..8).map(|z| [0, 8, z]).collect();
        bridge::with_store(0, |s| sync(&mut b, 0, s, &[], &[]));
        for w in [&mut a, &mut b] {
            set_motor(w, [-1, 8, 0], -32);
            w.tick(0, &mut Vec::new());
            transport_walk(w);
        }
        bridge::with_store(0, |s| sync(&mut b, 0, s, &chain, &[]));
        assert_eq!(observe(&a), observe(&b));
    }

    #[test]
    fn block_change_above_wakes_the_line() {
        let mut w = long_belt_world(8, 32);
        let mut s = store_of(&mut w);
        sync(&mut w, 0, &mut s, &[], &[]);
        let line = s.line_of([0, 8, 0]).unwrap();
        s.lines.sleep(line);
        // A press two over segment 5.
        sync(&mut w, 0, &mut s, &[], &[[0, 10, 5]]);
        assert!(s.lines.awake(line));
        s.lines.sleep(line);
        // Far away: nothing wakes.
        sync(&mut w, 0, &mut s, &[], &[[9, 10, 5]]);
        assert!(!s.lines.awake(line));
        // Past the end (segment 7 is the last).
        sync(&mut w, 0, &mut s, &[], &[[0, 8, 8]]);
        assert!(s.lines.awake(line));
    }

    #[test]
    fn counts_mark_at_once_moves_every_forty_ticks() {
        let mut w = long_belt_world(8, 32);
        let c = [0, 8, 0];
        let mut item = Item::new("minecraft:iron_ingot", 1, 0, false);
        item.position = 2.5;
        w.dims[0].belts.get_mut(&c).unwrap().items = Inventory::from_saved(vec![item], true);
        let mut s = store_of(&mut w);
        let line = s.line_of(c).unwrap();
        w.take_belt_saved_changes(0);
        w.dims[0].belt_changes.clear();
        let moved = [Record::Moved { line }];
        marks(&mut w, 0, &s, &moved, 1000);
        assert_eq!(w.take_belt_saved_changes(0), [c].into());
        marks(&mut w, 0, &s, &moved, 1010);
        assert!(w.take_belt_saved_changes(0).is_empty());
        marks(&mut w, 0, &s, &moved, 1040);
        assert_eq!(w.take_belt_saved_changes(0), [c].into());
        assert!(w.dims[0].belt_changes.is_empty());
        s.extract_at(c, 2, 1, false);
        let records = s.take_records();
        marks(&mut w, 0, &s, &records, 1041);
        assert_eq!(w.take_belt_saved_changes(0), [c].into());
        // Items go to clients as `belt2` events: the old channel resends only a new shape.
        assert!(w.dims[0].belt_changes.is_empty());
        marks(&mut w, 0, &s, &[Record::Reshaped { line }], 1042);
        assert_eq!(w.dims[0].belt_changes, [c]);
    }
}

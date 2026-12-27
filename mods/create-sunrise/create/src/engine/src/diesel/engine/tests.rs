use super::*;
use crate::diesel::fuel::{FuelType, Fuels};
use crate::world::{EntityTurn, StateTable};

const DIESEL: &str = "createdieselgenerators:diesel";

/// The jar's `fuel_type/diesel.json` (D0b reads the same file into the same registry).
fn fuels() {
    let per = |speed, strength| PerEngine {
        speed,
        strength,
        burn_rate: 0.05,
    };
    super::super::fuel::set(Fuels::new(vec![(
        FuelType {
            id: "createdieselgenerators:diesel".into(),
            normal: per(96.0, 6144.0),
            modular: per(96.0, 8192.0),
            huge: per(224.0, 16384.0),
            sound_pitch: 0.9,
            burner_multiplier: 0.6,
        },
        vec![
            DIESEL.into(),
            "createdieselgenerators:flowing_diesel".into(),
        ],
    )]));
}

fn diesel(n: u32) -> Option<(Fluid, u32)> {
    Some((Fluid::of_key(DIESEL).unwrap(), n))
}

const NORMAL_EAST: u32 = 10;
const MODULAR_EAST: u32 = 11;
const HUGE_UP: u32 = 12;
const HUGE_DOWN: u32 = 13;
const HUGE_NORTH: u32 = 14;
const HUGE_SOUTH: u32 = 15;
const SHAFT_X: u32 = 16;
const DRILL_NORTH: u32 = 17;
const PLAIN_X: u32 = 18;

fn world() -> CreateWorld {
    fuels();
    let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "createdieselgenerators:diesel_engine",
            vec![
                ("facing", "east"),
                ("powered", "false"),
                ("waterlogged", "false"),
            ],
        ),
        (
            "createdieselgenerators:large_diesel_engine",
            vec![("facing", "east"), ("pipe", "true"), ("powered", "false")],
        ),
        (
            "createdieselgenerators:huge_diesel_engine",
            vec![("facing", "up")],
        ),
        (
            "createdieselgenerators:huge_diesel_engine",
            vec![("facing", "down")],
        ),
        (
            "createdieselgenerators:huge_diesel_engine",
            vec![("facing", "north")],
        ),
        (
            "createdieselgenerators:huge_diesel_engine",
            vec![("facing", "south")],
        ),
        (
            "createdieselgenerators:powered_engine_shaft",
            vec![("axis", "x"), ("waterlogged", "false")],
        ),
        (
            "createoreexcavation:drilling_machine",
            vec![("facing", "north")],
        ),
        (
            "create:shaft",
            vec![("axis", "x"), ("waterlogged", "false")],
        ),
    ];
    CreateWorld::new(StateTable::new(
        10,
        names.iter().map(|(n, p)| (*n, p.iter().copied())),
    ))
}

/// One tick: the walk (the glue's turn of an engine is [`tick`]), then the solve. Returns the
/// engines' glue turns.
fn run(w: &mut CreateWorld, now: u64, sleep: bool) -> usize {
    run_walk(w, now, sleep, true)
}

/// [`run`] in the walk of the awake (S2) or, `awake` false, the old walk of all
/// (`KUBACHE_SCHED=old`).
fn run_walk(w: &mut CreateWorld, now: u64, sleep: bool, awake: bool) -> usize {
    let mut phase = w.block_entity_ticks(0, now);
    phase.set_sleep(sleep);
    phase.set_awake(w, awake);
    let mut turns = 0;
    while let Some(turn) = phase.next(w) {
        if let EntityTurn::Diesel(p, _) = turn {
            turns += 1;
            if tick(w, 0, p).drained {
                w.mark_unsaved(0, p);
            }
        }
    }
    w.tick(0, &mut Vec::new());
    turns
}

/// The network's speed and capacity at `pos` (what a speedometer and a stressometer read).
fn reading(w: &CreateWorld, pos: [i32; 3]) -> (f32, f32) {
    let (speed, _, capacity, _) = w.dims[0].kinetics.network(pos).unwrap();
    (speed, capacity)
}

fn fill(w: &mut CreateWorld, pos: [i32; 3], tank: Option<(Fluid, u32)>) {
    w.dims[0].diesel.set_tank(pos, tank);
}

fn engine(w: &CreateWorld, pos: [i32; 3]) -> &Engine {
    &w.dims[0].diesel.engines[&pos]
}

fn engine_mut(w: &mut CreateWorld, pos: [i32; 3]) -> &mut Engine {
    w.dims[0].diesel.engines.get_mut(&pos).unwrap()
}

const A: [i32; 3] = [0, 64, 0];

#[test]
fn sound_follows_fill_throttle_and_quiet_drain_once_per_transition() {
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    assert!(!tick(&mut w, 0, A).heard);
    fill(&mut w, A, diesel(1));
    assert!(tick(&mut w, 0, A).heard);
    assert!(!tick(&mut w, 0, A).heard);
    for power in [7, 15, 0] {
        let e = engine_mut(&mut w, A);
        e.signal = power;
        e.wake();
        assert!(tick(&mut w, 0, A).heard);
        assert!(!tick(&mut w, 0, A).heard);
    }
    for _ in 0..30 {
        if engine_mut(&mut w, A).busy(true, false).0 {
            break;
        }
    }
    assert_eq!(engine(&w, A).tank, diesel(1));
    assert!(tick(&mut w, 0, A).heard);
    assert!(engine(&w, A).tank.is_none());
    assert!(!tick(&mut w, 0, A).heard);
}

#[test]
fn a_normal_engine_on_diesel_turns_96_rpm_with_6144_su_and_51_2_at_signal_7() {
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    fill(&mut w, A, diesel(1000));
    for now in 0..3 {
        run(&mut w, now, true);
    }
    let (speed, capacity) = reading(&w, A);
    assert_eq!(speed.abs(), 96.0);
    assert_eq!(capacity, 6144.0);
    // An analog lever at 7: `96 × 8/15`.
    engine_mut(&mut w, A).signal = 7;
    engine_mut(&mut w, A).wake();
    for now in 3..6 {
        run(&mut w, now, true);
    }
    let (speed, capacity) = reading(&w, A);
    assert!((speed.abs() - 51.2).abs() < 1e-4, "{speed}");
    assert!((capacity - 64.0 * 51.2).abs() < 0.01, "{capacity}");
    // At 15 it stops.
    engine_mut(&mut w, A).signal = 15;
    engine_mut(&mut w, A).wake();
    for now in 6..9 {
        run(&mut w, now, true);
    }
    assert_eq!(reading(&w, A).0, 0.0);
}

#[test]
fn reversed_it_turns_the_other_way() {
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    fill(&mut w, A, diesel(1000));
    run(&mut w, 0, true);
    run(&mut w, 1, true);
    let forward = reading(&w, A).0;
    assert_ne!(forward, 0.0);
    engine_mut(&mut w, A).reverse = true;
    engine_mut(&mut w, A).wake();
    run(&mut w, 2, true);
    run(&mut w, 3, true);
    assert_eq!(reading(&w, A).0, -forward);
}

#[test]
fn an_engine_burns_1_mb_a_second_stops_when_dry_and_runs_again_when_filled() {
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    fill(&mut w, A, diesel(3));
    let mut stopped = None;
    for now in 0..100 {
        run(&mut w, now, true);
        if stopped.is_none() && now > 2 && reading(&w, A).0 == 0.0 {
            stopped = Some(now);
        }
    }
    // 0.05 mB a tick at full throttle: three mB last about 60 ticks; the tick after the last
    // drain sees an empty tank.
    assert_eq!(engine(&w, A).tank, None);
    assert!(
        stopped.is_some_and(|t| (59..=63).contains(&t)),
        "{stopped:?}"
    );
    fill(&mut w, A, diesel(500));
    run(&mut w, 100, true);
    run(&mut w, 101, true);
    assert_eq!(reading(&w, A).0.abs(), 96.0);
}

#[test]
fn an_overstressed_engine_burns_nothing() {
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    let drill = [1, 64, 0];
    w.block_changed(0, drill, 0, DRILL_NORTH);
    fill(&mut w, A, diesel(10));
    run(&mut w, 0, true);
    assert!(w.set_impact(0, drill, 1000.0));
    for now in 1..200 {
        run(&mut w, now, true);
    }
    assert!(w.dims[0].kinetics.network(A).unwrap().3, "overstressed");
    assert_eq!(engine(&w, A).tank.map(|t| t.1), Some(10));
    // Lighter again, it burns.
    assert!(w.set_impact(0, drill, 1.0));
    for now in 200..242 {
        run(&mut w, now, true);
    }
    assert_eq!(engine(&w, A).tank.map(|t| t.1), Some(8));
}

#[test]
fn a_modular_engine_of_5_gives_40960_su_from_one_tank() {
    let mut w = world();
    for x in 0..5 {
        w.block_changed(0, [x, 64, 0], 0, MODULAR_EAST);
    }
    for now in 0..2 {
        run(&mut w, now, true);
    }
    // Pipes reach the line's tank from any of its blocks: the controller's.
    fill(&mut w, [3, 64, 0], diesel(1000));
    for now in 2..5 {
        run(&mut w, now, true);
    }
    let c = engine(&w, A);
    assert_eq!((c.controller, c.length), (None, 5));
    assert_eq!(engine(&w, [4, 64, 0]).controller, Some(A));
    let (speed, capacity) = reading(&w, A);
    assert_eq!(speed.abs(), 96.0);
    assert_eq!(capacity, 40960.0);
    // 5 × 0.05 mB a tick.
    let before = w.dims[0].diesel.tank(A).unwrap().1.unwrap().1;
    for now in 5..45 {
        run(&mut w, now, true);
    }
    let after = w.dims[0].diesel.tank([2, 64, 0]).unwrap().1.unwrap().1;
    assert!((9..=11).contains(&(before - after)), "{before} {after}");
    // The line broken in two: each part forms again, the first keeps the tank.
    w.block_changed(0, [2, 64, 0], MODULAR_EAST, 0);
    for now in 45..49 {
        run(&mut w, now, true);
    }
    assert_eq!(engine(&w, A).length, 2);
    assert_eq!(engine(&w, [3, 64, 0]).controller, None);
    assert_eq!(engine(&w, [3, 64, 0]).length, 2);
    assert_eq!(reading(&w, A).1, 16384.0);
    assert_eq!(
        reading(&w, [4, 64, 0]).0,
        0.0,
        "the second part has no fuel"
    );
}

#[test]
fn a_huge_engine_of_four_turns_its_shaft_224_rpm_with_65536_su() {
    let mut w = world();
    let shaft = [0, 70, 0];
    w.block_changed(0, shaft, 0, SHAFT_X);
    let engines = [
        ([0, 68, 0], HUGE_UP),
        ([0, 72, 0], HUGE_DOWN),
        ([0, 70, 2], HUGE_NORTH),
        ([0, 70, -2], HUGE_SOUTH),
    ];
    for (p, s) in engines {
        w.block_changed(0, p, 0, s);
        fill(&mut w, p, diesel(100));
    }
    for now in 0..4 {
        run(&mut w, now, true);
    }
    let (speed, capacity) = reading(&w, shaft);
    assert_eq!(speed.abs(), 224.0);
    assert!((capacity - 65536.0).abs() < 0.1, "{capacity}");
    // One less: 3/4 of the capacity, the same speed.
    w.block_changed(0, engines[0].0, HUGE_UP, 0);
    // The glue re-publishes the shaft of a removed engine (`engines::level_tick`).
    shaft_turn(&mut w, 0, shaft);
    for now in 4..8 {
        run(&mut w, now, true);
    }
    let (speed, capacity) = reading(&w, shaft);
    assert_eq!(speed.abs(), 224.0);
    assert!((capacity - 49152.0).abs() < 0.1, "{capacity}");
}

#[test]
fn a_shaft_placed_after_its_huge_engines_takes_all_four() {
    let mut w = world();
    let shaft = [0, 70, 0];
    let engines = [
        ([0, 68, 0], HUGE_UP),
        ([0, 72, 0], HUGE_DOWN),
        ([0, 70, 2], HUGE_NORTH),
        ([0, 70, -2], HUGE_SOUTH),
    ];
    for (p, s) in engines {
        w.block_changed(0, p, 0, s);
        fill(&mut w, p, diesel(100));
    }
    // The engines take their turns with no shaft, then sleep.
    for now in 0..4 {
        run(&mut w, now, true);
    }
    w.block_changed(0, shaft, 0, SHAFT_X);
    for now in 4..8 {
        run(&mut w, now, true);
    }
    let (speed, capacity) = reading(&w, shaft);
    assert_eq!(speed.abs(), 224.0);
    assert!((capacity - 65536.0).abs() < 0.1, "{capacity}");
}

#[test]
fn replacing_a_broken_shaft_reconnects_sleeping_huge_engines() {
    let mut w = world();
    let shaft = [0, 70, 0];
    let output = [1, 70, 0];
    w.block_changed(0, output, 0, PLAIN_X);
    w.block_changed(0, shaft, 0, SHAFT_X);
    for (p, state) in [([0, 68, 0], HUGE_UP), ([0, 70, 2], HUGE_NORTH)] {
        w.block_changed(0, p, 0, state);
        fill(&mut w, p, diesel(1000));
    }
    let mut now = 0;
    for gap in [0, 1, 60] {
        for _ in 0..5 {
            run(&mut w, now, true);
            now += 1;
        }
        let (speed, capacity) = reading(&w, output);
        assert_eq!(speed.abs(), 224.0);
        assert!((capacity - 32768.0).abs() < 0.1, "{capacity}");
        w.block_changed(0, shaft, SHAFT_X, 0);
        for _ in 0..gap {
            run(&mut w, now, true);
            now += 1;
        }
        if gap > 0 {
            assert_eq!(reading(&w, output).0, 0.0);
        }
        let read = |p| block_at(&w, 0, p).map(|(_, b, i)| (b, i));
        let next = crate::place::Neighbours(&read).shaft_for_placement(shaft, Axis::X);
        assert_eq!(next, Block::CreatedieselgeneratorsPoweredEngineShaft);
        w.block_changed(0, shaft, 0, SHAFT_X);
    }
    for _ in 0..5 {
        run(&mut w, now, true);
        now += 1;
    }
    assert_eq!(reading(&w, output).0.abs(), 224.0);
    assert_eq!(engine(&w, shaft).engines.len(), 2);
}

#[test]
fn a_sectional_engine_drives_a_replaced_plain_shaft() {
    let mut w = world();
    for x in 0..3 {
        w.block_changed(0, [x, 64, 0], 0, MODULAR_EAST);
    }
    fill(&mut w, A, diesel(1000));
    let shaft = [3, 64, 0];
    for start in [0, 8, 24] {
        w.block_changed(0, shaft, 0, PLAIN_X);
        for now in start..start + 4 {
            run(&mut w, now, true);
        }
        let (speed, capacity) = reading(&w, shaft);
        assert_eq!(speed.abs(), 96.0);
        assert!((capacity - 24576.0).abs() < 0.1, "{capacity}");
        w.block_changed(0, shaft, PLAIN_X, 0);
        for now in start + 4..start + 8 {
            run(&mut w, now, true);
        }
    }
}

#[test]
fn a_picked_direction_turns_the_engine_its_line_or_its_shaft_the_other_way() {
    // A normal engine.
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    fill(&mut w, A, diesel(1000));
    for now in 0..2 {
        run(&mut w, now, true);
    }
    let forward = reading(&w, A).0;
    assert_ne!(forward, 0.0);
    let changed = set_direction(&mut w.dims[0].diesel.engines, A, true);
    assert_eq!(changed, vec![A]);
    assert!(set_direction(&mut w.dims[0].diesel.engines, A, true).is_empty());
    for now in 2..4 {
        run(&mut w, now, true);
    }
    assert_eq!(reading(&w, A).0, -forward);

    // A modular line, picked on a member: every block of the line takes it.
    let mut w = world();
    for x in 0..5 {
        w.block_changed(0, [x, 64, 0], 0, MODULAR_EAST);
    }
    fill(&mut w, A, diesel(1000));
    for now in 0..4 {
        run(&mut w, now, true);
    }
    let forward = reading(&w, A).0;
    assert_ne!(forward, 0.0);
    let changed = set_direction(&mut w.dims[0].diesel.engines, [3, 64, 0], true);
    assert_eq!(changed.len(), 5);
    assert!((0..5).all(|x| engine(&w, [x, 64, 0]).reverse));
    for now in 4..6 {
        run(&mut w, now, true);
    }
    assert_eq!(reading(&w, A).0, -forward);

    // Four huge engines, picked on one: all four take it, the shaft turns the other way.
    let mut w = world();
    let shaft = [0, 70, 0];
    w.block_changed(0, shaft, 0, SHAFT_X);
    let engines = [
        ([0, 68, 0], HUGE_UP),
        ([0, 72, 0], HUGE_DOWN),
        ([0, 70, 2], HUGE_NORTH),
        ([0, 70, -2], HUGE_SOUTH),
    ];
    for (p, s) in engines {
        w.block_changed(0, p, 0, s);
        fill(&mut w, p, diesel(100));
    }
    for now in 0..4 {
        run(&mut w, now, true);
    }
    let forward = reading(&w, shaft).0;
    assert_eq!(forward.abs(), 224.0);
    let changed = set_direction(&mut w.dims[0].diesel.engines, engines[2].0, true);
    assert_eq!(changed.len(), 4);
    for now in 4..8 {
        run(&mut w, now, true);
    }
    let (speed, capacity) = reading(&w, shaft);
    assert_eq!(speed, -forward);
    assert!((capacity - 65536.0).abs() < 0.1, "{capacity}");
}

/// A scenario with every event: fuel poured in, run dry, refilled with another fluid, the
/// signal turned, the direction flipped, overload on and off, a modular line grown and broken,
/// a huge engine refilled.
fn events(w: &mut CreateWorld, now: u64) {
    let drill = [1, 64, 0];
    match now {
        0 => {
            w.block_changed(0, A, 0, NORMAL_EAST);
            w.block_changed(0, drill, 0, DRILL_NORTH);
            for x in 10..13 {
                w.block_changed(0, [x, 64, 0], 0, MODULAR_EAST);
            }
            w.block_changed(0, [0, 70, 20], 0, SHAFT_X);
            w.block_changed(0, [0, 68, 20], 0, HUGE_UP);
            fill(w, A, diesel(4));
            fill(w, [0, 68, 20], diesel(7));
        }
        5 => fill(w, [11, 64, 0], diesel(30)),
        // A pump tops the tank up without waking it.
        50..=52 => {
            let t = w.dims[0].diesel.tank(A).unwrap().1;
            fill(w, A, t.map(|(f, n)| (f, n + 1)));
        }
        110 => fill(w, A, Some((Fluid::Water, 1000))),
        130 => fill(w, A, diesel(20)),
        150 => {
            let e = engine_mut(w, A);
            e.signal = 9;
            e.wake();
        }
        170 => {
            let e = engine_mut(w, A);
            e.reverse = true;
            e.wake();
        }
        200 => {
            w.set_impact(0, drill, 1000.0);
        }
        260 => {
            w.set_impact(0, drill, 1.0);
        }
        300 => w.block_changed(0, [13, 64, 0], 0, MODULAR_EAST),
        340 => w.block_changed(0, [11, 64, 0], MODULAR_EAST, 0),
        380 => fill(w, [0, 68, 20], diesel(50)),
        // Direction picks on a value box: a huge engine on its shaft, a modular line's member.
        400 => {
            set_direction(&mut w.dims[0].diesel.engines, [0, 68, 20], true);
        }
        420 => {
            set_direction(&mut w.dims[0].diesel.engines, [10, 64, 0], true);
        }
        _ => {}
    }
}

/// The engines with the sleep's own flag set aside.
fn engines_of(w: &CreateWorld) -> HashMap<[i32; 3], Engine> {
    let mut all = w.dims[0].diesel.engines.clone();
    for e in all.values_mut() {
        e.settled = false;
    }
    all
}

#[test]
fn engines_keep_their_state_through_sleep() {
    // Asleep in the walk of the awake, asleep in the old walk of all, and awake.
    let (mut on, mut old, mut off) = (world(), world(), world());
    let (mut ran_on, mut ran_old, mut ran_off) = (0, 0, 0);
    for now in 0..480 {
        events(&mut on, now);
        events(&mut old, now);
        events(&mut off, now);
        ran_on += run(&mut on, now, true);
        ran_old += run_walk(&mut old, now, true, false);
        ran_off += run(&mut off, now, false);
        assert_eq!(engines_of(&on), engines_of(&off), "engines at {now}");
        assert_eq!(
            engines_of(&old),
            engines_of(&off),
            "old walk: engines at {now}"
        );
        for p in [A, [0, 70, 20], [10, 64, 0], [12, 64, 0], [13, 64, 0]] {
            let awake = off.dims[0].kinetics.network(p);
            assert_eq!(
                on.dims[0].kinetics.network(p),
                awake,
                "network at {p:?}, tick {now}"
            );
            assert_eq!(
                old.dims[0].kinetics.network(p),
                awake,
                "old walk: network at {p:?}, tick {now}"
            );
        }
    }
    // The sleep is there in both walks: most turns were the formula's.
    assert_eq!(ran_on, ran_old);
    assert!(
        ran_on * 3 < ran_off,
        "{ran_on} glue turns asleep, {ran_off} awake"
    );
}

#[test]
fn each_event_wakes_an_engine_and_a_top_up_does_not() {
    let mut w = world();
    w.block_changed(0, A, 0, NORMAL_EAST);
    fill(&mut w, A, diesel(500));
    run(&mut w, 0, true);
    run(&mut w, 1, true);
    assert!(engine(&w, A).settled());
    // The same fuel, more of it: asleep.
    fill(&mut w, A, diesel(600));
    assert!(engine(&w, A).settled());
    assert_eq!(run(&mut w, 2, true), 0);
    // Another fluid.
    fill(&mut w, A, Some((Fluid::Water, 10)));
    assert!(!engine(&w, A).settled());
    assert_eq!(run(&mut w, 3, true), 1);
    // Emptied.
    fill(&mut w, A, None);
    assert!(!engine(&w, A).settled());
    run(&mut w, 4, true);
    // A machine joining its shaft does not wake it; its network's overload does (its turn
    // reads it).
    fill(&mut w, A, diesel(500));
    run(&mut w, 5, true);
    let drill = [1, 64, 0];
    w.block_changed(0, drill, 0, DRILL_NORTH);
    run(&mut w, 6, true);
    run(&mut w, 7, true);
    assert_eq!(run(&mut w, 8, true), 0);
    w.set_impact(0, drill, 1000.0);
    run(&mut w, 9, true);
    assert_eq!(run(&mut w, 10, true), 1, "overload seen");
    assert_eq!(run(&mut w, 11, true), 0);
}
#[test]
fn extending_a_running_modular_engine_retires_the_previous_generator() {
    let mut w = world();
    let b = [1, 64, 0];
    w.block_changed(0, b, 0, MODULAR_EAST);
    fill(&mut w, b, diesel(500));
    for now in 0..3 {
        run(&mut w, now, true);
    }
    assert_eq!(reading(&w, b), (96.0, 8192.0));
    w.block_changed(0, A, 0, MODULAR_EAST);
    for now in 3..10 {
        run(&mut w, now, true);
    }
    let k = &w.dims[0].kinetics;
    assert_eq!(k.saved_state(A).unwrap().source, None);
    assert_eq!(k.saved_state(b).unwrap().source, Some(A));
    assert_eq!(reading(&w, b), (96.0, 16384.0));
    assert_eq!(engine(&w, b).tank, None);
    assert!(engine(&w, A).tank.is_some());
}

#[test]
fn saved_modular_drive_is_repaired_in_either_load_order_but_external_drives_are_kept() {
    use crate::kinetics::{SavedKineticState, SavedNetwork, network_id};
    let b = [1, 64, 0];
    let external = [2, 64, 0];
    for order in [[A, b], [b, A]] {
        for outside in [false, true] {
            let mut w = world();
            for p in order {
                w.block_loaded(0, p, MODULAR_EAST);
                let e = engine_mut(&mut w, p);
                e.reform = false;
                if p == A {
                    e.tank = diesel(115);
                    e.length = 2;
                } else {
                    e.controller = Some(A);
                }
                restore(&mut w, 0, p);
                let saved = SavedKineticState {
                    speed: 96.0,
                    sequence: None,
                    source: if p == A {
                        Some(b)
                    } else {
                        outside.then_some(external)
                    },
                    network: Some(SavedNetwork {
                        id: network_id(if outside { external } else { b }),
                        capacity: 24576.0,
                        stress: 0.0,
                        size: 2,
                        added_stress: 0.0,
                        added_capacity: if p == A {
                            16384.0 / 96.0
                        } else {
                            8192.0 / 96.0
                        },
                    }),
                    needs_speed_update: false,
                };
                assert!(w.restore_kinetic_state(0, p, saved));
            }
            let k = &w.dims[0].kinetics;
            if outside {
                assert_eq!(k.saved_state(A).unwrap().source, Some(b));
                assert_eq!(k.saved_state(b).unwrap().source, Some(external));
                continue;
            }
            assert_eq!(k.saved_state(A).unwrap().source, None);
            assert_eq!(k.saved_state(b).unwrap().source, Some(A));
            for now in 0..10 {
                run(&mut w, now, true);
            }
            assert_eq!(reading(&w, b).0, 96.0);
            assert_eq!(reading(&w, A), (96.0, 16384.0));
            assert_eq!(
                w.dims[0]
                    .kinetics
                    .saved_state(b)
                    .unwrap()
                    .network
                    .unwrap()
                    .added_capacity,
                0.0
            );
        }
    }
}

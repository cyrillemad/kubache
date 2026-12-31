use super::events::{self, Window};
use super::*;
use crate::layout::Lane;

#[test]
fn overdue_items_wait_for_capacity_and_wake_immediately() {
    let mut w = Window { t: 30, n: 39 };
    let late = VecDeque::from([29]);
    w.arrival(&late, false);
    assert_eq!(w.n, 39);
    w.arrival(&VecDeque::from([38]), true);
    assert_eq!(w.n, 7);
    w.arrival(&late, true);
    assert_eq!(w.n, 0);
}

#[test]
fn mill_stops_before_recipe_or_cooldown() {
    for speed in [16., 96., -173., 512.] {
        let rate = processing::processing_speed(speed);
        for timer in -1..=250 {
            let mill = Millstone {
                timer,
                ..Default::default()
            };
            let mut w = Window { t: 100, n: 39 };
            w.mill(&mill, rate, 0);
            if w.n > 0 {
                assert!(timer - rate * w.n as i32 > 0);
            }
            if w.n < 39 {
                assert!(timer - rate * (w.n as i32 + 1) <= 0);
            }
            let mut w = Window { t: 100, n: 39 };
            w.mill(&mill, rate, 106);
            assert_eq!(w.n, 5);
        }
    }
}

#[test]
fn press_never_skips_an_impact_or_completion() {
    for speed in [1., -96., 135., 256., 512.] {
        for tick in 0..=300 {
            let mut p = Press::default();
            p.start_in_basin(0);
            p.ticks = tick;
            let mut check = p;
            let mut w = Window { t: 0, n: 39 };
            w.press(&p, speed, true);
            events::advance_press(&mut p, speed, w.n);
            for _ in 0..w.n {
                assert_eq!(check.tick(speed), Tick::Moving);
            }
            assert_eq!(check, p);
            if w.n < 39 {
                assert_ne!(check.tick(speed), Tick::Moving);
            }
        }
    }
}

#[test]
fn crusher_preserves_fractional_countdown_through_early_wake() {
    for rpm in [1., -96., 131.5, 256.] {
        for applied in [false, true] {
            let mut c = crusher::Crusher::default();
            crusher::intake(&mut c, ROCK, 1, Some(250));
            c.remaining = 55.25;
            c.applied = applied;
            let mut w = Window { t: 5, n: 39 };
            let states = events::crushing_window(&c, rpm, &mut w);
            for i in 0..=w.n {
                assert_eq!(c.remaining.to_bits(), states[i as usize].to_bits());
                let step = crusher::tick_inventory(&mut c, crusher::crushing_speed(rpm));
                if i < w.n {
                    assert_eq!(step, crusher::Step::Wait);
                } else if w.n < 39 {
                    assert_ne!(step, crusher::Step::Wait);
                }
            }
        }
    }
}

// A short synthetic plumbing network with the two fuel consumers, an
// intermediate lava tank and a press. Item paths are already compiled here.
pub(super) fn fixture() -> (Site<'static>, Plant) {
    configure_fuel();
    let mut site = Site::parse(
        "0 2 0 create:mechanical_pump facing=down
0 1 0 create:fluid_pipe up=true down=true east=true
0 0 0 createdieselgenerators:large_diesel_engine facing=south _root=0,0,0
1 1 0 create:mechanical_pump facing=east
2 1 0 create:glass_fluid_pipe axis=x
3 1 0 createdieselgenerators:burner _power=15 _tick=65000
3 2 0 create:basin _minecraft:cobblestone=32
3 4 0 create:mechanical_mixer
4 2 0 create:glass_fluid_pipe axis=x
5 2 0 create:mechanical_pump facing=east
6 2 0 create:glass_fluid_pipe axis=x
7 2 0 create:fluid_tank _root=7,2,0
8 2 0 create:glass_fluid_pipe axis=x
9 2 0 create:mechanical_pump facing=east
10 2 0 create:glass_fluid_pipe axis=x
11 2 0 create:basin _minecraft:gravel=32 _minecraft:flint=32
11 4 0 create:mechanical_press
12 2 0 create:millstone _timer=4 _minecraft:gravel=32
13 2 0 create:mechanical_drill _progress=9
14 2 0 create:crushing_wheel
15 2 0 create:crushing_wheel_controller _minecraft:cobblestone=1 _remaining=25.25",
    );
    for b in site.0.values_mut() {
        b.rpm = if b.name == "create:mechanical_mixer" {
            -192.
        } else {
            96.
        };
    }
    let lane = |due: Vec<i64>| Lane {
        path: vec![[0; 3]; 4],
        ticks: 20,
        due: due.into(),
        end: [15, 2, 0],
    };
    let plant = Plant {
        pump: [0, 2, 0],
        motor: [0, 0, 0],
        fire: [3, 1, 0],
        mix: [3, 2, 0],
        vat: [7, 2, 0],
        press: [11, 2, 0],
        barrel: [11, 0, 0],
        mill: [12, 2, 0],
        drills: vec![[13, 2, 0]],
        wheel: [14, 2, 0],
        stock: 32,
        capacity: 64,
        feed: lane(vec![1, 14]),
        stone: lane(vec![2]),
        crush: lane(vec![7]),
        gravel: lane(vec![3]),
        grinding: lane(vec![2]),
        direct: lane(vec![]),
        flint: lane(vec![3]),
        rock_index: 1,
        gravel_index: 0,
    };
    (site, plant)
}

#[test]
fn sleep_is_bounded_by_refill_crank_and_periodic_refresh() {
    let (site, g) = fixture();
    let (mut l, mut tr, order) = plumbing(&site, &g);
    let mut clock = events::PipeClock::default();
    let b = Burner::default();
    for tick in 1..=39 {
        l.now = tick;
        clock.step(&mut l, &mut tr, &order, Mode::Active);
    }
    assert!(clock.walks < 39);
    assert_eq!(clock.horizon(&l, &b, None), 0);
    let before = clock.walks;
    l.now = 40;
    clock.step(&mut l, &mut tr, &order, Mode::Active);
    assert_eq!(clock.walks, before + 1);
    for tick in 41..=94 {
        l.now = tick;
        clock.step(&mut l, &mut tr, &order, Mode::Active);
    }
    assert_eq!(clock.horizon(&l, &b, None), 6);
    assert_eq!(clock.horizon(&l, &b, Some(97)), 2);
    l.crank = false;
    assert_eq!(clock.horizon(&l, &b, None), 0);
}

#[test]
fn paired_replay_includes_rollover_restart_backpressure_and_refill() {
    let (site, g) = fixture();
    for (buckets, space, pause) in [(0, 8, 0), (2, 0, 0), (2, 8, 100)] {
        let case = Case {
            buckets,
            space,
            pause,
            delay: 30,
            initial: g.stock,
        };
        let baseline = simulate(&site, &g, case, Mode::Tick);
        let fast = simulate(&site, &g, case, Mode::Active);
        assert_eq!(baseline.out, fast.out);
        assert_eq!(fast.out.made, if buckets == 0 { 0 } else { space });
        if buckets == 2 && pause == 0 {
            assert!(fast.hits > 0 && fast.batched > 0);
        }
        assert!(fast.walks < baseline.walks);
        assert!(fast.steps < baseline.steps);
    }
}

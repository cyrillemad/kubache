use super::*;
use crate::math::{Buffer, Graph, Operation, runtime::Motor};

const A: Pos = [0; 3];
const B: Pos = [1; 3];
const FEED: Pump = Pump {
    controller: A,
    first: 3,
    every: 3,
    limit: 2,
};

fn site(stock: u64, tank: Tank, two: bool) -> Circuit {
    let graph = Graph::new(
        [
            ("crude", 10000),
            ("gas", 50),
            ("stone", 10000),
            ("gravel", 10000),
        ]
        .map(|(key, capacity)| Buffer {
            key: key.into(),
            capacity,
        })
        .into(),
        vec![
            Operation {
                inputs: vec![(0, 1)],
                output: (1, 2),
                ticks: 3,
            },
            Operation {
                inputs: vec![(2, 1)],
                output: (3, 1),
                ticks: 4,
            },
        ],
    )
    .unwrap();
    let mut p = graph.start(0);
    if stock != 0 {
        p.insert(0, stock).unwrap();
        p.insert(2, stock).unwrap();
    }
    let motor = Motor {
        supply: 1,
        fluid: "gas".into(),
        capacity: 32,
        auxiliary_mb: 0,
        tank,
    };
    let mut motors = std::collections::BTreeMap::from([(A, motor.clone())]);
    if two {
        motors.insert(B, motor);
    }
    Circuit::compile(p, &[Some(A), Some(if two { B } else { A })], motors).unwrap()
}

#[test]
fn shared_burner_opens_a_full_tank_before_the_first_engine_drain() {
    let c = site(
        100,
        Tank {
            amount: 32,
            rate: 0.125,
            debt: 0.,
        },
        false,
    );
    let (plant, mut motors) = c.into_parts();
    motors.get_mut(&A).unwrap().auxiliary_mb = 1;
    let mut c = Circuit::compile(plant, &[Some(A), Some(A)], motors).unwrap();
    // The refinery produces two mB before the first engine drain.
    let run = c
        .advance_pumped(
            5,
            &[Pump {
                first: 5,
                every: 100,
                ..FEED
            }],
        )
        .unwrap();
    assert_eq!(run.moved, 2);
    assert_eq!(c.motor(A).unwrap().tank.amount, 29);
    assert_eq!(c.wake_at(100).unwrap(), Some(30));
    assert_eq!(c.advance(100).unwrap().through, 30);
    assert_eq!(
        c.motor(A).unwrap().tank,
        Tank {
            amount: 1,
            debt: 0.75,
            rate: 0.125
        }
    );
}

fn initial() -> Tank {
    Tank {
        amount: 1,
        debt: 0.,
        rate: 0.25,
    }
}

#[test]
fn same_motor_makes_its_own_fuel_without_borrowing_a_tick() {
    let mut ok = site(100, initial(), false);
    let r = ok.advance_pumped(200, &[FEED]).unwrap();
    assert_eq!(r.prefix.through, 200);
    assert!(!r.prefix.power_boundary);
    assert_eq!(ok.plant().stocks()[3].available, 50);
    let fuel = ok.plant().stocks()[1];
    let made = ok.plant().jobs()[0].finished * 2;
    assert_eq!(fuel.available + r.moved, made);
    assert_eq!(
        1 + r.moved,
        50 + u64::from(ok.motor(A).unwrap().tank.amount)
    );

    let mut late = site(100, initial(), false);
    let late_pump = Pump { first: 4, ..FEED };
    let stop = late.advance_pumped(200, &[late_pump]).unwrap();
    assert_eq!((stop.prefix.through, stop.moved), (3, 0));
    assert!(stop.prefix.power_boundary);
    assert_eq!(late.plant().stocks()[1].available, 2);
    let before = late.plant().checkpoint();
    assert_eq!(
        late.advance_pumped(1000, &[late_pump])
            .unwrap()
            .prefix
            .through,
        3
    );
    assert_eq!(late.plant().checkpoint(), before);
}

#[test]
fn competing_pumps_obey_dispatch_order() {
    for order in [[A, B], [B, A]] {
        let mut c = site(2, initial(), true);
        let pumps = order.map(|controller| Pump { controller, ..FEED });
        let r = c.advance_pumped(3, &pumps).unwrap();
        assert_eq!((r.moved, c.plant().stocks()[1].available), (2, 0));
        assert_eq!(c.motor(order[0]).unwrap().tank.amount, 3);
        assert_eq!(c.motor(order[1]).unwrap().tank.amount, 1);
    }
}

#[test]
fn arbitrary_split_and_fractional_fuel_match_each_powered_turn() {
    let tank = Tank {
        amount: 20,
        debt: 0.71,
        rate: 0.0317,
    };
    let pumps = [
        Pump {
            every: 1,
            limit: 3,
            ..FEED
        },
        Pump {
            controller: B,
            first: 2,
            every: 5,
            limit: 7,
        },
    ];
    let mut fast = site(2000, tank, true);
    let mut reference = site(2000, tank, true);
    let mut moved = 0;
    for end in [2, 3, 4, 50, 1000, 1234, 5000, 10000] {
        let start = reference.plant().now();
        let delta = fast.advance_pumped(end, &pumps).unwrap();
        for t in start + 1..=end {
            let one = reference.advance(t).unwrap();
            assert!(!one.power_boundary);
            for p in pumps {
                if t >= p.first && (t - p.first).is_multiple_of(p.every) {
                    moved += u64::from(reference.transfer(p.controller, p.limit).unwrap());
                }
            }
        }
        assert_eq!(delta.prefix.through, end);
        assert_eq!(fast.plant().checkpoint(), reference.plant().checkpoint());
        for pos in [A, B] {
            assert_eq!(
                fast.motor(pos).unwrap().tank,
                reference.motor(pos).unwrap().tank
            );
        }
        assert_eq!(
            fast.plant().jobs()[0].finished * 2,
            moved + fast.plant().stocks()[1].available
        );
    }
}

#[test]
fn empty_source_never_polls_or_mutates_on_invalid_schedule() {
    let mut c = site(
        0,
        Tank {
            amount: 32,
            debt: 0.,
            rate: 0.000001,
        },
        false,
    );
    let before = c.plant().checkpoint();
    assert!(
        c.advance_pumped(1000, &[FEED, Pump { every: 0, ..FEED }])
            .is_err()
    );
    assert!(c.advance_pumped(1000, &[FEED, FEED]).is_err());
    assert_eq!(before, c.plant().checkpoint());
    let r = c
        .advance_pumped(1_000_000, &[Pump { every: 1, ..FEED }])
        .unwrap();
    assert_eq!(
        (r.prefix.through, r.attempts, r.prefix.stats.intervals),
        // The material graph has two independent clocks on one motor.
        (1_000_000, 0, c.plant().operation_groups().len() as u64)
    );
}

#[test]
fn competing_pumps_respect_order_and_a_stalled_refinery_stays_dry() {
    let tank = Tank {
        amount: 3,
        debt: 0.,
        rate: 1.,
    };
    let second = Pump {
        controller: B,
        ..FEED
    };
    for (first, last) in [(FEED, second), (second, FEED)] {
        let mut c = site(100, tank, true).close(vec![first, last]).unwrap();
        let r = c.advance_to(3).unwrap();
        assert_eq!((r.stops, r.starts, r.moved, r.burned), (1, 0, 2, 6));
        assert_eq!(c.motor(first.controller).unwrap().tank.amount, 2);
        assert_eq!(c.motor(last.controller).unwrap().tank.amount, 0);
        let r = c.advance_to(1_000_000).unwrap();
        assert_eq!(
            (r.boundaries, r.stops, r.starts, r.moved, r.burned),
            (2, 1, 0, 0, 2)
        );
        assert_eq!(c.plant().jobs()[0].finished, 1);
        assert_eq!(
            c.plant().jobs()[1].finished,
            u64::from(first.controller == B)
        );
    }
    assert!(site(100, tank, false).close(vec![FEED, FEED]).is_err());
}

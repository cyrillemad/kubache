use super::super::shared::Supply;
use super::{Stand, pair, same};
use factory::math::runtime::Tank;

fn common(stock: u32, room: u32, tank: Tank, offset: bool) -> (Stand, Stand) {
    let mut group = pair(room);
    for t in &mut group.0 {
        t.supply = 0;
    }
    if offset {
        let t = &mut group.0[1];
        t.advance(8, t.project(8).unwrap()).unwrap();
        group.0[0].at += 7;
        group.0[0].next_exit += 7;
    }
    let supply = Supply { stock, tank };
    let other = super::Group(group.0.clone());
    (
        Stand::connected(group, supply).unwrap(),
        Stand::connected(other, supply).unwrap(),
    )
}

fn fuel() -> Tank {
    Tank {
        amount: 1000,
        debt: 0.3125,
        rate: 1. / 32.,
    }
}

fn verify(actual: &Stand, reference: &Stand, total: u64) {
    let (a, b) = (actual.supply().unwrap(), reference.supply().unwrap());
    assert_eq!(a, b);
    assert_eq!(a.tank.debt.to_bits(), b.tank.debt.to_bits());
    let (x, y) = (actual.view().unwrap(), reference.view().unwrap());
    assert_eq!(x.total().unwrap() + u64::from(a.stock), total);
    assert_eq!(y.total().unwrap() + u64::from(b.stock), total);
    assert_eq!(x.0.len(), y.0.len());
    for (p, q) in x.0.iter().zip(&y.0) {
        same(p, q);
    }
}

#[test]
fn first_inlet_gets_last_ingot_once() {
    let (mut a, mut b) = common(1, 1728, fuel(), false);
    let image = a.park().unwrap();
    assert!(a.supply().is_none());
    let mut bad = image.clone();
    *bad.data.last_mut().unwrap() ^= 1;
    assert!(a.resume(&bad, 10).is_none());
    a.resume(&image, 10).unwrap();
    assert!(a.resume(&image, 10).is_none());
    assert!(b.run(10));
    verify(&a, &b, 3);
    assert_eq!(a.supply().unwrap().stock, 0);
    let lanes = a.view().unwrap();
    assert_eq!(lanes.0[0].belt.to_save().items.len(), 2);
    assert_eq!(lanes.0[1].belt.to_save().items.len(), 1);
    for tick in 11..=140 {
        assert!(a.run(tick) && b.run(tick));
        verify(&a, &b, 3);
    }
}

#[test]
fn shared_stock_output_and_backpressure_match_dispatch() {
    for offset in [false, true] {
        for stock in [0, 1, 2, 5, 6, 9, 37, 300, 1727] {
            for room in [0, 1, 2, 5, 6, 10, 37, 1727] {
                let (mut a, mut b) = common(stock, room, fuel(), offset);
                let total = u64::from(1730 + stock - room);
                let (through, replay) = a.auto(5000, 1024).unwrap();
                assert!(
                    replay.is_some(),
                    "stock={stock} room={room} offset={offset}"
                );
                assert_eq!(through, 5000);
                assert_eq!(a.ticks, 0);
                assert!(b.run(5000));
                verify(&a, &b, total);
                assert!(a.run(5060) && b.run(5060));
                verify(&a, &b, total);
            }
        }
    }
}

#[test]
fn last_diesel_turn_and_fractional_debt_survive_round_trips() {
    for duration in [1, 9, 21, 22, 23, 41, 42, 66, 417, 1000] {
        let tank = Tank {
            amount: duration,
            debt: 0.,
            rate: 1.,
        };
        let (mut a, mut b) = common(83, 29, tank, false);
        let (end, replay) = a.auto(3000, 1).unwrap();
        assert_eq!(end, 1 + u64::from(duration));
        assert_eq!(replay.is_some(), duration > 1);
        assert_eq!(a.ticks, 1);
        assert!(b.run(3000));
        assert_eq!(b.ticks, u64::from(duration));
        verify(&a, &b, 1784);
        assert_eq!(a.auto(4000, 1), Some((end, None)));
        assert_eq!(a.ticks, 1);
    }
    let tank = Tank {
        amount: 100,
        debt: 0.73,
        rate: 0.0317,
    };
    let (mut a, mut b) = common(502, 400, tank, false);
    for end in [23, 24, 43, 123, 905, 1931, 5000] {
        let (at, replay) = a.auto(end, 1).unwrap();
        assert!(replay.is_some());
        assert!(b.run(end));
        assert_eq!(at, b.ticks + 1);
        verify(&a, &b, 1832);
    }
    assert_eq!(a.supply().unwrap().tank.amount, 0);
    assert_eq!(a.ticks, 1);
}

#[test]
fn selector_counts_only_powered_time_and_falls_back_atomically() {
    let tank = Tank {
        amount: 2,
        ..fuel()
    };
    let (mut a, mut b) = common(13, 0, tank, false);
    let (at, steps) = a.auto(1_000_000, 1024).unwrap();
    assert!(steps.is_none());
    assert!(b.run(1_000_000));
    assert_eq!(at, 1 + b.ticks);
    assert_eq!(a.ticks, b.ticks);
    verify(&a, &b, 1743);

    let mut group = pair(1728);
    for t in &mut group.0 {
        t.supply = 0;
    }
    group.0[1].next_exit += 1;
    let supply = Supply {
        stock: 21,
        tank: fuel(),
    };
    let mut actual = Stand::connected(super::Group(group.0.clone()), supply).unwrap();
    let mut reference = Stand::connected(group, supply).unwrap();
    assert_eq!(actual.auto(43, 1), Some((43, None)));
    assert_eq!(actual.ticks, 42);
    assert!(reference.run(43));
    verify(&actual, &reference, 23);
}

#[test]
#[ignore = "manual timing, use benchlock measure"]
fn measure_shared_switch() {
    use std::{hint::black_box, time::Instant};
    for duration in [100, 250, 500, 1000, 5000, 25000] {
        let mut times = [Vec::new(), Vec::new()];
        let mut steps = 0;
        let mut result = None;
        for pass in 0..8 {
            let (mut a, mut b) = common(1727, 1727, fuel(), false);
            for mode in [pass % 2, 1 - pass % 2] {
                let start = Instant::now();
                if mode == 0 {
                    assert!(black_box(&mut b).run(duration + 1));
                } else {
                    let (at, replay) = black_box(&mut a).auto(duration + 1, 1).unwrap();
                    assert_eq!(at, duration + 1);
                    steps = replay.unwrap();
                }
                let dt = start.elapsed().as_nanos();
                if pass != 0 {
                    times[mode].push(dt);
                }
            }
            verify(&a, &b, 1730);
            let supply = a.supply().unwrap();
            result = Some((
                supply.stock,
                supply.tank.amount,
                1727 - a.view().unwrap().0[0].space,
            ));
        }
        let (stock, tank, given) = result.unwrap();
        for sample in &mut times {
            sample.sort_unstable();
        }
        println!(
            "switch ticks={duration} live_ns={} replay_ns={} steps={steps} stock={stock} fuel={tank} given={given}",
            times[0][3], times[1][3]
        );
    }
}

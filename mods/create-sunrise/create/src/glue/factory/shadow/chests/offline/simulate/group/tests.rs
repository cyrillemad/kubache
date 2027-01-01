use super::{Group, Ticket, stand::Stand};
use crate::glue::factory::shadow::chests::offline::tests::sample;
use create_engine::kinetics::Dir;
use factory::Dir as Facing;

mod forecast;
mod power;

fn pair(space: u32) -> Group {
    let mut tickets = Vec::new();
    for (x, z, moving, facing) in [
        (8, 3, Dir::South, Facing::South),
        (3, 8, Dir::East, Facing::East),
    ] {
        let [dx, _, dz] = moving.offset();
        let mut t = sample();
        t.shape.controller = [x, 8, z];
        t.shape.facing = facing;
        t.moving = moving;
        t.route.source = [x - dx, 9, z - dz];
        t.route.target = [8, 9, 8];
        t.inlet_pos = [x, 9, z];
        t.press_pos = [x + 2 * dx, 10, z + 2 * dz];
        t.belt.items[0].inserted_from = Some(moving);
        t.space = space;
        tickets.push(t);
    }
    Group(tickets)
}

fn same(a: &Ticket, b: &Ticket) {
    assert_eq!(a.route, b.route);
    assert_eq!(
        (a.at, a.next_exit, a.cooldown, a.press, a.supply, a.space),
        (b.at, b.next_exit, b.cooldown, b.press, b.supply, b.space)
    );
    assert_eq!(
        a.belt.items.len(),
        b.belt.items.len(),
        "pending at {}",
        a.at
    );
    let normalize = |t: &Ticket| {
        let mut belt = t.belt.to_save();
        for item in &mut belt.items {
            item.side_offset = 0.;
        }
        belt
    };
    let (a, b) = (normalize(a), normalize(b));
    assert!(a.saved_eq(&b), "{a:?} vs {b:?}");
}

fn compare(a: &Stand, b: &Stand, units: u64) {
    let (a, b) = (a.view().unwrap(), b.view().unwrap());
    assert_eq!(a.total(), Some(units));
    assert_eq!(b.total(), Some(units));
    assert_eq!(a.0.len(), b.0.len());
    for (x, y) in a.0.iter().zip(&b.0) {
        same(x, y);
    }
}

#[test]
fn shared_output_skips_cycles_and_returns_once() {
    let units = pair(1727).total().unwrap();
    let mut actual = Stand::start(pair(1727));
    let mut reference = Stand::start(pair(1727));
    let image = actual.park().unwrap();
    assert!(actual.park().is_none());
    assert!(!actual.run(25_001));
    assert!(actual.view().is_none());
    let steps = actual.resume(&image, 25_001).unwrap();
    assert!(actual.resume(&image, 25_001).is_none());
    assert_eq!(actual.ticks, 0);
    assert!(reference.run(25_001));
    compare(&actual, &reference, units);
    let end = actual.view().unwrap();
    assert_eq!(end.0[0].space, 0);
    assert_eq!(end.0[0].next_exit, 43 + 864 * 25);
    assert_eq!(end.0[1].next_exit, 43 + 863 * 25);
    println!(
        "group elapsed={} live_lane_ticks={} replay_lane_ticks={steps} delivered=1727 image_bytes={}",
        reference.ticks,
        reference.ticks * 2,
        image.data.len()
    );
    assert!(steps < 1000, "{steps}");
    for t in 25_002..=25_060 {
        assert!(actual.run(t) && reference.run(t));
        compare(&actual, &reference, units);
    }
}

#[test]
fn one_slot_dispatch_order_decides_the_last_sheet() {
    for reverse in [true, false] {
        let mut group = pair(1);
        if reverse {
            group.0.reverse();
        }
        let units = group.total().unwrap();
        let mut actual = Stand::start(Group(group.0.clone()));
        let mut reference = Stand::start(group);
        let image = actual.park().unwrap();
        actual.resume(&image, 43).unwrap();
        assert!(reference.run(43));
        compare(&actual, &reference, units);
        let result = actual.view().unwrap();
        assert_eq!(result.0[0].next_exit, 68);
        assert_eq!(result.0[1].next_exit, 43);
        assert_eq!(result.0[1].belt.to_save().items[0].item, "sheet");
        for t in 44..=150 {
            assert!(actual.run(t) && reference.run(t));
            compare(&actual, &reference, units);
        }
    }
}

#[test]
fn repeated_handoff_before_impact_landing_and_delivery() {
    let units = pair(1728).total().unwrap();
    let mut actual = Stand::start(pair(1728));
    let mut reference = Stand::start(pair(1728));
    let mut stale = None;
    for t in [10, 13, 22, 23, 24, 34, 35, 42, 43, 120, 1000, 3200, 5000] {
        let image = actual.park().unwrap();
        if let Some(old) = &stale {
            assert!(actual.resume(old, t).is_none());
        }
        assert!(actual.resume(&image, 0).is_none());
        let mut corrupt = image.clone();
        corrupt.data.pop();
        assert!(Group::load(&corrupt.data).is_none());
        assert!(actual.resume(&corrupt, t).is_none());
        actual.resume(&image, t).unwrap();
        assert!(reference.run(t));
        compare(&actual, &reference, units);
        stale = Some(image);
    }
    for t in 5001..=5099 {
        assert!(actual.run(t) && reference.run(t));
        compare(&actual, &reference, units);
    }
}

#[test]
fn staggered_lanes_share_only_the_real_free_space() {
    for space in [0, 1, 2, 7, 8, 50, 1728] {
        let mut group = pair(space);
        // The second line started seven ticks earlier. The first runs
        // out of inputs long before the second.
        group.0[0].supply = 2;
        group.0[0].at += 7;
        group.0[0].next_exit += 7;
        let t = &mut group.0[1];
        t.advance(8, t.project(8).unwrap()).unwrap();
        let units = group.total().unwrap();
        let mut reference = Stand::start(Group(group.0.clone()));
        let mut actual = Stand::start(group);
        let image = actual.park().unwrap();
        actual.resume(&image, 1000).unwrap();
        assert!(reference.run(1000));
        compare(&actual, &reference, units);
    }
}

#[test]
#[ignore = "manual timing, use benchlock measure"]
fn measure_group_handoff() {
    use std::{hint::black_box, time::Instant};
    for (until, space) in [(101, 1727), (5_001, 1727), (25_001, 1727)] {
        let baseline = pair(space).total().unwrap();
        let mut times = [Vec::new(), Vec::new()];
        let mut steps = 0;
        let mut delivered = 0;
        for pass in 0..8 {
            let mut reference = Stand::start(pair(space));
            let mut actual = Stand::start(pair(space));
            for mode in [pass % 2, 1 - pass % 2] {
                let start = Instant::now();
                if mode == 0 {
                    assert!(black_box(&mut reference).run(until));
                } else {
                    let image = black_box(&mut actual).park().unwrap();
                    steps = black_box(&mut actual).resume(&image, until).unwrap();
                }
                let elapsed = start.elapsed().as_nanos();
                if pass != 0 {
                    times[mode].push(elapsed);
                }
            }
            compare(&actual, &reference, baseline);
            delivered = space - actual.view().unwrap().0[0].space;
        }
        for series in &mut times {
            series.sort_unstable();
        }
        println!(
            "handoff ticks={} reference_ns={} group_ns={} live_lane_ticks={} replay_lane_ticks={steps} delivered={delivered}",
            until - 1,
            times[0][3],
            times[1][3],
            2 * (until - 1)
        );
    }
}

#[test]
fn invalid_group_never_removes_live_stores() {
    for case in 0..5 {
        let mut group = pair(7);
        match case {
            0 => group.0[1].space = 6,
            1 => group.0[1].route.source = group.0[0].route.source,
            2 => group.0[1].output = "other".into(),
            3 => group.0[1] = group.0[0].clone(),
            _ => group.0[1].at += 1,
        }
        let mut stand = Stand::start(group);
        assert!(stand.park().is_none());
        assert_eq!(stand.view().unwrap().0.len(), 2);
    }
}

#[test]
fn second_lane_mismatch_never_publishes_the_first() {
    let mut group = pair(10);
    group.0[1].next_exit += 1;
    let mut stand = Stand::start(group);
    let image = stand.park().unwrap();
    assert!(stand.resume(&image, 43).is_none());
    assert!(stand.view().is_none());
    stand.resume(&image, 1).unwrap();
    for t in stand.view().unwrap().0 {
        assert_eq!((t.at, t.supply, t.space), (1, 1727, 10));
        assert_eq!(t.belt.items.len(), 1);
    }
}

use super::*;
use crate::math::{
    Graph, Plant,
    closure::{Drive, Port},
    tests::{bin, op, tick},
};

#[test]
fn shared_resources_merge_transitively_in_original_order() {
    let groups = components([vec![7, 7], vec![8], vec![], vec![9, 8], vec![7, 9], vec![3]]);
    assert_eq!(groups, vec![vec![0, 1, 3, 4], vec![2], vec![5]]);
}

fn loops() -> Plant {
    // Same keys, different slots. Operation order interleaves three loops.
    let mut p = Graph::new(
        (0..6).map(|_| bin("stone", 1)).collect(),
        vec![
            op(&[(0, 1)], (1, 1), 10),
            op(&[(2, 1)], (3, 1), 16),
            op(&[(4, 1)], (5, 1), 13),
            op(&[(1, 1)], (0, 1), 27),
            op(&[(3, 1)], (2, 1), 25),
            op(&[(5, 1)], (4, 1), 30),
        ],
    )
    .unwrap()
    .start(0);
    for b in [0, 2, 4] {
        p.insert(b, 1).unwrap();
    }
    p
}

#[test]
fn coprime_loops_skip_locally_and_resume_exactly() {
    let mut p = loops();
    let mut reference = loops();
    assert_eq!(
        p.operation_groups().collect::<Vec<_>>(),
        [&[0, 3], &[1, 4], &[2, 5]]
    );
    for (until, op, power) in [
        (7, 1, false),
        (8123, 1, true),
        (10991, 3, false),
        (17325, 3, true),
        (25000, 2, true),
    ] {
        let stats = p.advance_to(until).unwrap();
        assert!(stats.intervals < 32, "{stats:?}");
        while reference.now() < until {
            tick(&mut reference);
        }
        assert_eq!(p.checkpoint(), reference.checkpoint());
        p = loops().graph.restore(&p.checkpoint()).unwrap();
        p.set_power(op, power).unwrap();
        reference.set_power(op, power).unwrap();
    }
}

#[test]
fn parallel_elapsed_time_and_stats_do_not_wrap() {
    let mut p = loops();
    let stats = p.advance_to(u64::MAX).unwrap();
    assert_eq!(p.now(), u64::MAX);
    assert_eq!(stats.skipped_ticks, u64::MAX);
    for (i, period) in [37, 41, 43].into_iter().enumerate() {
        assert_eq!(p.jobs()[i + 3].finished, u64::MAX / period);
    }
}

#[test]
fn shared_stock_free_space_and_inflight_claims_never_split() {
    let make = || {
        Graph::new(
            (0..8).map(|_| bin("same", 6)).collect(),
            vec![
                op(&[(0, 1)], (1, 1), 5),
                op(&[(4, 1)], (5, 1), 3),
                op(&[(2, 1)], (1, 1), 2),
                op(&[(2, 1)], (3, 1), 1),
                op(&[(5, 1)], (6, 1), 7),
            ],
        )
        .unwrap()
        .start(0)
    };
    let mut p = make();
    let mut reference = make();
    for x in [&mut p, &mut reference] {
        for b in [0, 2, 4, 7] {
            x.insert(b, 6).unwrap();
        }
        x.insert(1, 5).unwrap();
    }
    assert_eq!(
        p.operation_groups().collect::<Vec<_>>(),
        vec![&[0, 2, 3][..], &[1, 4][..]]
    );
    p.advance_to(1).unwrap();
    tick(&mut reference);
    assert_eq!(p.stocks()[1].reserved, 1);
    for x in [&mut p, &mut reference] {
        x.set_power(0, false).unwrap();
    }
    p.advance_to(300).unwrap();
    for _ in 1..300 {
        tick(&mut reference);
    }
    assert_eq!(p, reference);
    assert_eq!(p.stocks()[7].available, 6);
    assert_eq!(p.jobs()[2].finished, 0);
}

#[test]
fn shared_power_couples_wakes_and_unknown_groups_fail_closed() {
    let p = loops();
    let mut drives = [Drive::Fixed; 6];
    for i in [0, 1] {
        drives[i] = Drive::Engine {
            supply: 1,
            change: Some(9),
        };
    }
    let mut ports = [Port::Owned; 6];
    let groups = p.discover_all(&drives, &ports).unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].operations, [0, 1, 3, 4].into());
    assert_eq!(groups[0].fuel, [1].into());
    assert_eq!(groups[1].operations, [2, 5].into());
    ports[4] = Port::Unknown;
    assert!(p.discover_all(&drives, &ports).is_none());
    assert_eq!(p.discover(0, &drives, &ports).unwrap(), groups[0]);
    assert!(p.discover(2, &drives, &ports).is_none());
}

#[test]
#[ignore = "manual comparison against the same single-history solver"]
fn measure_independent_loops() {
    use std::{hint::black_box, time::Instant};
    let mut timing = [vec![], vec![]];
    let mut expected = loops();
    for _ in 0..1_000_000 {
        tick(&mut expected);
    }
    let checkpoint = expected.checkpoint();
    for pass in 0..8 {
        for mode in [pass % 2, 1 - pass % 2] {
            let mut p = loops();
            if mode == 0 {
                p.graph.groups = vec![Group {
                    ops: (0..6).collect(),
                    bins: (0..6).collect(),
                    internal: (0..6).collect(),
                }];
            }
            let start = Instant::now();
            let stats = p.advance_to(black_box(1_000_000)).unwrap();
            let ns = start.elapsed().as_nanos();
            assert_eq!(p.checkpoint(), checkpoint);
            if pass != 0 {
                timing[mode].push(ns);
            }
            if pass == 0 {
                println!(
                    "mode={mode} intervals={} local_ticks={}",
                    stats.intervals, stats.skipped_ticks
                );
            }
        }
    }
    for (i, times) in timing.iter_mut().enumerate() {
        times.sort_unstable();
        println!("mode={i} median_ns={}", times[3]);
    }
}

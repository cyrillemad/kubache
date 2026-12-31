use super::*;

pub(super) fn bin(key: &str, capacity: u64) -> Buffer {
    Buffer {
        key: key.into(),
        capacity,
    }
}
pub(super) fn op(inputs: &[(usize, u64)], output: (usize, u64), ticks: u32) -> Operation {
    Operation {
        inputs: inputs.to_vec(),
        output,
        ticks,
    }
}

// Two deployers, a press, and a finite destination. Durations are fixture
// parameters, not a calibration against any specific RPM.
fn tracks(cap: u64) -> Graph {
    Graph::new(
        vec![
            bin("minecraft:andesite_slab", u64::MAX),
            bin("minecraft:iron_nugget", u64::MAX),
            bin("create:incomplete_track#1", 2),
            bin("create:incomplete_track#2", 2),
            bin("create:track", cap),
        ],
        vec![
            op(&[(0, 1), (1, 1)], (2, 1), 7),
            op(&[(2, 1), (1, 1)], (3, 1), 5),
            op(&[(3, 1)], (4, 1), 11),
        ],
    )
    .unwrap()
}

fn seeded(cap: u64, n: u64) -> Plant {
    let mut p = tracks(cap).start(0);
    p.insert(0, n).unwrap();
    p.insert(1, 2 * n).unwrap();
    p
}

// Independent clock. No next_event, ready, interval or period detection.
pub(super) fn tick(p: &mut Plant) {
    for (j, op) in p.jobs.iter_mut().zip(&p.graph.ops) {
        let (out, amount) = op.output;
        if !j.powered || j.remaining != 0 {
            continue;
        }
        if op.inputs.iter().any(|&(i, n)| p.bins[i].available < n) {
            continue;
        }
        let free = p.graph.buffers[out].capacity - p.bins[out].reserved - p.bins[out].available;
        if free < amount {
            continue;
        }
        for &(i, n) in &op.inputs {
            p.bins[i].available -= n;
        }
        p.bins[out].reserved += amount;
        j.remaining = op.ticks;
    }
    for (j, op) in p.jobs.iter_mut().zip(&p.graph.ops) {
        if j.powered && j.remaining > 0 {
            j.remaining -= 1;
            if j.remaining == 0 {
                let (out, n) = op.output;
                p.bins[out].reserved -= n;
                p.bins[out].available += n;
                j.finished += 1;
            }
        }
    }
    p.now += 1;
}

fn balance(p: &Plant, n: u64, removed: u64) {
    let count = |i: usize| p.bins[i].available + p.bins[i].reserved;
    assert_eq!(count(0) + count(2) + count(3) + count(4) + removed, n);
    assert_eq!(
        count(1) + count(2) + 2 * (count(3) + count(4) + removed),
        2 * n
    );
}

#[test]
fn rejects_empty_or_ambiguous_batches() {
    for bad in [
        op(&[], (1, 1), 1),
        op(&[(0, 0)], (1, 1), 1),
        op(&[(0, 1)], (1, 0), 1),
        op(&[(0, 1), (0, 1)], (1, 1), 1),
        op(&[(0, 1)], (1, 1), 0),
        op(&[(0, 1)], (0, 1), 1),
        op(&[(0, 3)], (1, 1), 1),
        op(&[(0, 1)], (2, 1), 1),
    ] {
        assert_eq!(
            Graph::new(vec![bin("a", 2), bin("b", 2)], vec![bad]),
            Err(Error::InvalidGraph)
        );
    }
    assert!(
        Graph::new(
            vec![bin("minecraft:air#x", 1), bin("b", 1)],
            vec![op(&[(0, 1)], (1, 1), 1)]
        )
        .is_err()
    );
}

#[test]
fn last_slab_full_output_and_restart() {
    let mut p = seeded(1, 1);
    p.insert(4, 1).unwrap();
    assert_eq!(p.next_event(), Some(1));
    p.advance_to(1).unwrap();
    assert_eq!(p.next_event(), Some(7));
    p.advance_to(5000).unwrap();
    assert_eq!(p.next_event(), None);
    assert_eq!(p.jobs[2].finished, 0);
    p = tracks(1).restore(&p.checkpoint()).unwrap();
    p.take(4, 1).unwrap();
    p.advance_to(5003).unwrap();
    assert_eq!(p.insert(4, 1), Err(Error::InvalidTransfer));
    p.set_power(2, false).unwrap();
    p = tracks(1).restore(&p.checkpoint()).unwrap();
    p.advance_to(9000).unwrap();
    assert_eq!(p.jobs[2].remaining, 8);
    assert_eq!(p.next_event(), None);
    p.set_power(2, true).unwrap();
    assert_eq!(p.next_event(), Some(9008));
    p.advance_to(9008).unwrap();
    p.take(4, 1).unwrap();
    p = tracks(1).restore(&p.checkpoint()).unwrap();
    p.advance_to(u64::MAX).unwrap();
    assert!(p.jobs.iter().all(|j| j.finished == 1));
    balance(&p, 1, 1);
    assert_eq!(p.advance_to(5), Err(Error::TimeReversed));
}

#[test]
fn intermediate_slot_freed_later_in_tick_wakes_producer() {
    let mut p = seeded(8, 3);
    p.insert(2, 2).unwrap();
    p.advance_to(2).unwrap();
    assert_eq!(p.jobs[0].remaining, 6);
    assert_eq!(p.jobs[1].remaining, 3);
}

#[test]
fn resume_rejects_wrong_graph_and_corrupt_state() {
    let mut p = seeded(3, 19);
    p.advance_to(174).unwrap();
    let mut bytes = p.checkpoint();
    assert_eq!(tracks(3).restore(&bytes).unwrap(), p);
    assert_eq!(tracks(4).restore(&bytes), Err(Error::InvalidCheckpoint));
    for n in 0..bytes.len() {
        assert!(tracks(3).restore(&bytes[..n]).is_err());
    }
    let i = bytes.len() - 16;
    bytes[i] ^= 1;
    assert_eq!(tracks(3).restore(&bytes), Err(Error::InvalidCheckpoint));
}

#[test]
fn every_observation_matches_the_tick_clock() {
    for n in [1, 2, 5, 64] {
        let mut reference = seeded(7, n);
        let mut origin = seeded(7, n);
        let mut removed = 0;
        for t in 1..=1400 {
            tick(&mut reference);
            let mut observed = tracks(7).restore(&origin.checkpoint()).unwrap();
            observed.advance_to(t).unwrap();
            assert_eq!(observed, reference, "n={n} t={t}");
            balance(&observed, n, removed);
            if t % 143 == 0 || t % 229 == 0 {
                let take = reference.bins[4].available;
                removed += take;
                for p in [&mut reference, &mut observed] {
                    if take > 0 {
                        p.take(4, take).unwrap();
                    }
                    p.set_power(1, t % 229 != 0).unwrap();
                }
                origin = observed;
            }
        }
    }
}

#[test]
fn bulk_stops_exactly_at_capacity_then_exhausts_inputs() {
    let n = 1_000_000_000;
    let mut p = seeded(n - 7, n);
    let s = p.advance_to(15 * n).unwrap();
    assert!(s.skipped_ticks > 10 * n && s.intervals < 200, "{s:?}");
    assert_eq!(p.next_event(), None);
    assert_eq!(p.bins[4].available, n - 7);
    balance(&p, n, 0);
    p.take(4, 7).unwrap();
    p.advance_to(16 * n).unwrap();
    assert!(p.jobs.iter().all(|j| j.finished == n));
    balance(&p, n, 7);
    assert_eq!(p.next_event(), None);
}

#[test]
fn shared_stock_is_claimed_once_even_when_a_second_input_is_missing() {
    let mut p = Graph::new(
        vec![bin("slab", 1), bin("nugget", 1), bin("result", 1)],
        vec![op(&[(0, 1), (1, 1)], (2, 1), 2), op(&[(0, 1)], (2, 1), 3)],
    )
    .unwrap()
    .start(0);
    p.insert(0, 1).unwrap();
    p.advance_to(1).unwrap();
    assert_eq!(p.jobs[0].remaining, 0);
    assert_eq!(p.jobs[1].remaining, 2);
    p.insert(0, 1).unwrap();
    p.insert(1, 1).unwrap();
    p.advance_to(100).unwrap();
    assert_eq!(p.jobs[0].finished, 0);
    assert_eq!(p.jobs[1].finished, 1);
    p.take(2, 1).unwrap();
    p.advance_to(102).unwrap();
    assert_eq!(p.jobs[0].finished, 1);
    assert_eq!(p.jobs[1].finished, 1);
    assert_eq!(p.bins[0].available, 0);
    assert_eq!(p.bins[1].available, 0);
}

#[test]
fn closed_loop_with_no_external_delta_skips_whole_periods() {
    let mut p = Graph::new(
        vec![bin("a", 1), bin("b", 1)],
        vec![op(&[(0, 1)], (1, 1), 2), op(&[(1, 1)], (0, 1), 3)],
    )
    .unwrap()
    .start(0);
    p.insert(0, 1).unwrap();
    let stats = p.advance_to(u64::MAX).unwrap();
    assert_eq!(stats.intervals, 2);
    assert_eq!(p.jobs[0].finished, u64::MAX / 5);
    assert_eq!(p.jobs[1].finished, u64::MAX / 5);
    assert_eq!(p.bins[0].available, 1);
}

#[test]
fn generated_shared_buffers_feedback_and_batch_sizes_match_tick_clock() {
    let mut seed = 42u64;
    let mut draw = |bound: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) % bound
    };
    for case in 0..400 {
        let ops = (0..5)
            .map(|_| {
                let from = draw(5) as usize;
                let to = (from + 1 + draw(4) as usize) % 5;
                let mut needs = vec![(from, 1 + draw(3))];
                if draw(2) == 1 {
                    needs.push((5, 1 + draw(2)));
                }
                op(&needs, (to, 1 + draw(3)), 1 + draw(12) as u32)
            })
            .collect();
        let g = Graph::new(
            (0..6)
                .map(|i| bin(&format!("item{i}"), if i == 5 { 500 } else { 9 }))
                .collect(),
            ops,
        )
        .unwrap();
        let mut p = g.start(0);
        for b in 0..6 {
            p.insert(b, if b == 5 { 500 } else { 1 + draw(8) }).unwrap();
        }
        let mut reference = Graph::new(
            p.graph
                .buffers
                .iter()
                .map(|b| bin(&b.key, b.capacity))
                .collect(),
            p.graph
                .ops
                .iter()
                .map(|o| op(&o.inputs, o.output, o.ticks))
                .collect(),
        )
        .unwrap()
        .restore(&p.checkpoint())
        .unwrap();
        for _ in 0..6 {
            let end = p.now + 1 + draw(600);
            let i = draw(5) as usize;
            let power = draw(4) != 0;
            reference.set_power(i, power).unwrap();
            p.set_power(i, power).unwrap();
            while reference.now < end {
                tick(&mut reference);
            }
            p.advance_to(end).unwrap();
            assert_eq!(p, reference, "case {case}, end {end}");
        }
    }
}

#[test]
#[ignore = "timing fixture, run alone with benchlock in measure mode"]
fn compare_clocks() {
    use std::{hint::black_box, time::Instant};
    let horizon = 1_000_000;
    let mut samples = [Vec::new(), Vec::new(), Vec::new()];
    let mut expected = None;
    for round in 0..8 {
        for offset in 0..3 {
            let mode = (round + offset) % 3;
            let mut p = seeded(horizon, horizon);
            let t = Instant::now();
            let stats = match mode {
                0 => {
                    for _ in 0..horizon {
                        tick(&mut p);
                    }
                    Stats {
                        intervals: horizon,
                        skipped_ticks: 0,
                    }
                }
                _ => p.run(black_box(horizon), mode == 2).unwrap(),
            };
            let dt = t.elapsed();
            balance(&p, horizon, 0);
            let state = p.checkpoint();
            assert_eq!(&state, expected.get_or_insert_with(|| state.clone()));
            if round > 0 {
                samples[mode].push(dt);
            } else {
                println!(
                    "mode={mode} intervals={} skipped_ticks={} tracks={}",
                    stats.intervals, stats.skipped_ticks, p.bins[4].available
                );
            }
        }
    }
    for (name, mut times) in ["tick", "events", "cycles"].into_iter().zip(samples) {
        times.sort();
        println!("{name} median {:?}", times[3]);
    }
}
#[test]
fn shared_warehouse_cannot_be_parked_twice_or_resumed_per_chunk() {
    let (a, b, c) = ([0, 64, 0], [32, 64, 0], [48, 64, 0]);
    let mut detached = Detached::default();
    let mut live = seeded(10, 100);
    detached.park([a, b], seeded(10, 100)).unwrap();
    let other = detached.park([c, b], seeded(5, 2)).unwrap_err();
    detached.park([c], *other).unwrap();
    for time in 1..=10_000 {
        tick(&mut live);
        match time {
            200 => {
                live.take(4, 5).unwrap();
                detached.at(b, time).unwrap().take(4, 5).unwrap();
            }
            206 | 400 => {
                live.set_power(2, time == 400).unwrap();
                detached
                    .at(a, time)
                    .unwrap()
                    .set_power(2, time == 400)
                    .unwrap();
            }
            _ => {}
        }
    }
    assert_eq!(detached.resume(b, 205), Err(Error::TimeReversed));
    assert_eq!(detached.resume(a, 10_000).unwrap(), live);
    assert_eq!(detached.resume(b, 10_000), Err(Error::UnknownSite));
    assert_eq!(detached.resume(c, 10_000).unwrap().stocks()[4].available, 2);
}

use super::*;

const FREE: Points = Points {
    machines: 0,
    funnels: 0,
    tunnels: 0,
};

fn belt(speed: f32, positions: &[f32]) -> Rig {
    let mut r = Rig::new(speed, positions);
    r.world.points = Some(FREE);
    r.world.machines.clear();
    r
}

#[test]
fn route_cannot_skip_a_real_insert_even_with_a_stale_deadline() {
    for (speed, pos) in [(0.125, 19.), (-0.125, 1.)] {
        let mut plain = belt(speed, &[pos]);
        let mut fast = belt(speed, &[pos]);
        for rig in [&mut plain, &mut fast] {
            rig.world.ending = Ending::Insert;
            rig.world.end_takes = 1;
            rig.tick();
        }
        plain.check(&mut fast);
        assert_eq!(fast.l.project_transport(), 0);
        assert_eq!(fast.l.project_routes(|_, _| Some(6)), 0);
        assert_eq!(fast.l.project_routes(|_, _| Some(5)), 1);
        for _ in 0..6 {
            plain.tick();
            fast.tick();
            plain.check(&mut fast);
            assert_eq!(plain.world.calls.insert, fast.world.calls.insert);
        }
        assert_eq!(fast.world.calls.insert, 1);
    }
}

#[test]
fn exact_frames_and_deadlines_with_interrupts_and_clock_wrap() {
    for speed in [
        1.0_f32 / 480.,
        0.07,
        0.2,
        0.499,
        0.125,
        -0.125,
        -0.2,
        -0.499,
    ] {
        let positions = if speed.abs() == 0.125 {
            [5., 6., 7.]
        } else {
            [4., 8.1, 12.]
        };
        let mut a = belt(speed, &positions);
        let mut b = belt(speed, &positions);
        let mut armed = 0;
        for r in [&mut a, &mut b] {
            r.l.now = u32::MAX - 10;
            r.world.ending = Ending::Insert;
            r.world.end_takes = 2;
        }
        for t in 0..400 {
            for r in [&mut a, &mut b] {
                match t {
                    4 => r.l.set_speed(r.id, -speed, &mut r.j),
                    8 => {
                        let mut stack = item(if speed > 0. { 18. } else { 0.5 });
                        stack.count = 11;
                        r.l.queue_insert(r.id, stack);
                    }
                    17 => r.l.wake(r.id),
                    21 => r.l.set_speed(r.id, 0., &mut r.j),
                    24 => r.l.set_speed(r.id, speed, &mut r.j),
                    _ => {}
                }
                r.tick();
            }
            a.check(&mut b);
            assert_eq!(a.world.calls.insert, b.world.calls.insert);
            assert_eq!(a.world.calls.points, b.world.calls.points);
            assert_eq!(a.world.took, b.world.took);
            armed += a.l.project_transport();
        }
        assert!(armed > 0);
        assert!(a.l.take_projected_steps()[0] > 0);
    }
}

#[test]
fn unproven_contacts_and_queues_stay_live() {
    for points in [
        Points::ALL,
        Points {
            machines: 1,
            ..FREE
        },
        Points { funnels: 2, ..FREE },
        Points { tunnels: 4, ..FREE },
    ] {
        let mut r = belt(0.125, &[2.]);
        r.world.points = Some(points);
        r.tick();
        assert_eq!(r.l.project_transport(), 0);
    }
    let mut r = belt(0.2, &[2., 3.]);
    r.tick();
    assert_eq!(r.l.project_transport(), 0);
    let mut r = belt(0.125, &[2., 3.]);
    r.tick();
    assert_eq!(r.l.project_transport(), 1);
    r.tick();
    let uid = r.l.items(r.id).next().unwrap().uid;
    r.l.hold_externally(r.id, uid, true);
    assert!(!r.l.is_projected(r.id));
    assert_eq!(r.l.project_transport(), 0);
    r.l.hold_externally(r.id, uid, false);
    r.l.queue_insert(r.id, item(0.1));
    assert_eq!(r.l.project_transport(), 0);
}

#[test]
fn remove_and_reuse_slot_before_old_alarm() {
    let mut a = belt(0.125, &[2.]);
    let mut b = belt(0.125, &[2.]);
    a.tick();
    b.tick();
    assert_eq!(a.l.project_transport(), 1);
    for _ in 0..11 {
        a.tick();
        b.tick();
    }
    let old = a.id;
    let shape = a.l.shape(old);
    assert_eq!(a.l.remove(old, &mut a.j), b.l.remove(b.id, &mut b.j));
    for r in [&mut a, &mut b] {
        r.id = r.l.create(shape);
        assert_ne!(r.id, old);
        r.l.set_speed(r.id, -0.125, &mut r.j);
        r.l.place(r.id, item(15.), &mut r.j);
        r.tick();
    }
    assert_eq!(a.l.project_transport(), 1);
    for _ in 0..50 {
        a.tick();
        b.tick();
        a.check(&mut b);
    }
}

#[test]
#[ignore = "release server transport comparison"]
fn compare_server_transport() {
    use std::hint::black_box;
    use std::time::Instant;
    let run = |project: bool, read: bool| {
        let mut r = belt(0.03125, &[]);
        let mut ids = vec![r.id];
        for x in 1..125 {
            let id = r.l.create(LineShape {
                controller: [x * 20, 0, 0],
                ..r.l.shape(r.id)
            });
            r.l.set_speed(id, if x % 2 == 0 { 0.03125 } else { -0.03125 }, &mut r.j);
            ids.push(id);
        }
        for &id in &ids {
            for i in 0..8 {
                r.l.place(id, item(4. + i as f32 * 1.625), &mut r.j);
            }
        }
        r.j.records.clear();
        let start = Instant::now();
        let mut log = Vec::new();
        for tick in 1..=100 {
            r.tick();
            if project {
                r.l.project_transport();
            }
            if read {
                for &id in &ids {
                    for v in r.l.items(id) {
                        black_box(v);
                    }
                }
            }
            log.extend(r.j.drain().map(|event| (tick, event)));
        }
        for &id in &ids {
            r.l.rouse(id);
        }
        let elapsed = start.elapsed();
        let items = ids.iter().flat_map(|&id| r.l.items(id)).collect::<Vec<_>>();
        assert_eq!(items.len(), 1000);
        (elapsed, r.l.take_projected_steps()[0], (log, items))
    };
    for read in [false, true] {
        let mut samples = [vec![], vec![]];
        let (_, skipped, expected) = run(true, read);
        // The 62 reverse lines reach the last block on tick 96.
        // Forward lines only wake for the first step and two Moved records.
        assert_eq!(skipped, 63 * 97 + 62 * 92);
        for i in 0..9 {
            for projected in [i % 2 == 0, i % 2 != 0] {
                let (time, _, actual) = run(projected, read);
                assert_eq!(actual, expected);
                samples[usize::from(projected)].push(time);
            }
        }
        for sample in &mut samples {
            sample.sort_unstable();
        }
        println!(
            "server_free read={} normal_us={} projected_us={} skipped={skipped}",
            u8::from(read),
            samples[0][4].as_micros(),
            samples[1][4].as_micros()
        );
    }
}

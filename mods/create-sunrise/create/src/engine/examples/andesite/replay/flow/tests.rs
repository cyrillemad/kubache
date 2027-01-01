use super::super::{events::PipeClock, tests::fixture};
use super::*;

#[test]
fn response_ranges_cover_exactly_the_equivalent_starting_amounts() {
    const CAP: u32 = 16;
    for start in 0..=CAP {
        for take in 0..=CAP + 1 {
            for put in 0..=CAP + 1 {
                let mut r = Range::new(start, CAP);
                // Simulate and execute a drain, then fill the same tank.
                r.restrict(start, take, false);
                let drained = start.min(take);
                r.restrict(CAP - start + drained, put, true);
                let response = |k: u32| (k.min(take), (CAP - k + k.min(take)).min(put));
                for k in 0..=CAP {
                    assert_eq!(r.contains(k), response(k) == response(start));
                }
            }
        }
    }
}

#[test]
fn compare_every_pump_turn_with_restarts_and_changing_backpressure() {
    let (site, g) = fixture();
    let (mut a, mut pipes, order) = plumbing(&site, &g);
    let (mut b, mut other, _) = plumbing(&site, &g);
    let mut reference = PipeClock::default();
    let mut cached = PipeClock::default();
    for tick in 1..=800 {
        for host in [&mut a, &mut b] {
            host.now = tick;
            host.on = !(335..=355).contains(&tick);
            host.crank = false;
            let mut set = |p, n| host.stock.get_mut(&p).unwrap().1 = n;
            set(
                up(g.pump),
                match tick % 131 {
                    0 => 0,
                    1 => 1,
                    2 => 8,
                    _ => 900 - tick as u32,
                },
            );
            set(g.motor, if tick % 10 == 0 { 999 } else { 1000 });
            set(
                g.fire,
                match tick % 111 {
                    0 => 100,
                    1 => 1,
                    _ => 99,
                },
            );
            set(g.mix, if tick % 17 < 4 { 50 } else { 0 });
            set(
                g.vat,
                match tick % 100 {
                    0 => 16000,
                    1 => 15999,
                    _ => 48,
                },
            );
            set(
                g.press,
                match tick % 50 {
                    0 => 1000,
                    1 => 999,
                    _ => 0,
                },
            );
        }
        reference.step(&mut a, &mut pipes, &order, Mode::Tick);
        cached.step(&mut b, &mut other, &order, Mode::Active);
        cached.flow.flush(&mut other);
        assert_eq!(a.stock, b.stock, "tank mismatch at tick {tick}");
        assert_eq!(pipes, other, "transport mismatch at tick {tick}");
    }
    assert!(cached.flow.hits > 100);
}

#[test]
fn active_interval_ends_before_press_can_start() {
    let (site, g) = fixture();
    let (mut l, tr, _) = plumbing(&site, &g);
    l.on = true;
    l.crank = false;
    let gas = Fluid::of_key(GAS).unwrap();
    let mut motor = engine::Engine::new(engine::Kind::Modular);
    motor.length = 2;
    motor.tank = Some((gas, 1000));
    motor.modular_output(Dir::South);
    let mut burner = Burner::default();
    burner.redstone = 15;
    burner.set_tank(Some((gas, 100)));
    for _ in 0..30 {
        burner.step(0.);
    }
    assert!(burner.ignited);
    let mut mixer = Mixer::default();
    mixer.start(0);
    for _ in 0..22 {
        mixer.tick(-192., 0);
    }
    assert_eq!(mixer.running_ticks, 20);
    assert!(mixer.processing_ticks > 1);
    let keys = ports(&g);
    for (p, n) in keys.into_iter().zip([10, 1000, 70, 100, 0, 97]) {
        l.stock.get_mut(&p).unwrap().1 = n;
    }
    let mut flow = Flow::default();
    let id = flow.intern(&tr).unwrap();
    flow.current = Some(id);
    let mut bounds = Probe::new(&l).bounds;
    bounds[0].min = 1;
    bounds[3].min = 1;
    bounds[5].max = 999;
    flow.states[id].edges.push(Edge {
        bounds,
        delta: [-1, 0, 1, -1, 0, 1],
        to: id,
    });
    assert_eq!(flow.hot_limit(&l, &burner, &mixer), 9);
    mixer.processing_ticks = 3;
    assert_eq!(flow.hot_limit(&l, &burner, &mixer), 2);
    mixer.processing_ticks = 15;
    let n = flow.advance(&mut l, &mut motor, 9, true);
    assert_eq!(n, 2);
    assert_eq!(keys.map(|p| l.stock[&p].1), [8, 1000, 70, 98, 0, 99]);
    assert_eq!(flow.advance(&mut l, &mut motor, 1, true), 0);
    burner.redstone = 1;
    assert_eq!(flow.hot_limit(&l, &burner, &mixer), 0);
}

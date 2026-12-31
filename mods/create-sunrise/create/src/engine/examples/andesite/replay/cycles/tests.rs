use super::super::tests::fixture;
use super::*;

#[test]
fn vault_guard_includes_peaks_between_two_arrivals() {
    // A +3 drift from 40 to 43 hides a transient peak at 58.
    assert_eq!(vault_limit(39, 58, 65, 3), 2);
    assert_eq!(vault_limit(7, 50, 65, -3), 2);
    assert_eq!(vault_limit(0, 40, 65, 1), 0);
    assert_eq!(vault_limit(40, 65, 65, -1), 0);
    assert_eq!(vault_limit(0, 65, 65, 0), u32::MAX);
}

#[test]
fn equal_fuel_totals_with_a_shifted_debit_are_rejected() {
    configure_fuel();
    let mut e = engine::Engine::new(engine::Kind::Modular);
    e.length = 2;
    e.tank = Some((Fluid::of_key(GAS).unwrap(), 1000));
    e.modular_output(Dir::South);
    let mut check = e.clone();
    let mut mask = 0;
    for i in 0..FRAME {
        if check.quiet_turn() {
            mask |= 1u64 << i;
        }
    }
    assert_eq!(mask.count_ones(), 4);
    assert!(!verify_debits(&mut e.clone(), mask >> 1));
    assert!(verify_debits(&mut e, mask));
    assert_eq!(e, check);
}

#[test]
fn shared_pipe_or_tank_disables_independent_clocks() {
    let (site, g) = fixture();
    let (mut l, tr, _) = plumbing(&site, &g);
    assert!(History::new(&l, &tr).is_some());
    let p = step(g.pump, Dir::West);
    l.cells.insert(p, Cell::Tank);
    l.aliases.insert(p, g.vat);
    assert!(History::new(&l, &tr).is_none());
}

#[test]
fn compare_long_run_through_starvation_and_last_bucket() {
    let (site, g) = fixture();
    let c = Case {
        buckets: 35,
        delay: 0,
        space: 1000,
        pause: 0,
        initial: g.stock,
    };
    let baseline = simulate(&site, &g, c, Mode::Tick);
    let fast = simulate(&site, &g, c, Mode::Cycles);
    assert_eq!(baseline.out, fast.out);
    assert!(fast.cycles.skipped > 0);
    assert_eq!(fast.cycles.produced, 0);
    assert_eq!(fast.out.motors + fast.out.fired, c.buckets * 1000);
}

#[test]
fn productive_cycles_stop_before_the_barrel_fills() {
    let (mut site, mut g) = fixture();
    for x in [16, 17] {
        let p = [x, 2, 0];
        let b = &site.0[&g.drills[0]];
        site.0.insert(
            p,
            Block {
                name: b.name,
                props: b.props.clone(),
                rpm: b.rpm,
            },
        );
        g.drills.push(p);
    }
    g.capacity = 3840;
    let c = Case {
        buckets: 64,
        delay: 5,
        space: 379,
        pause: 0,
        initial: g.stock,
    };
    let baseline = simulate(&site, &g, c, Mode::Tick);
    let fast = simulate(&site, &g, c, Mode::Cycles);
    assert_eq!(baseline.out, fast.out);
    assert_eq!(fast.out.made, c.space);
    assert!(fast.cycles.last_productive_jump < fast.out.last);
    assert!(
        fast.cycles.produced > 0 && fast.cycles.produced < c.space,
        "{:?}",
        fast.cycles
    );
}

#[test]
fn no_prediction_across_delayed_pours() {
    let (site, g) = fixture();
    let c = Case {
        buckets: 4,
        delay: 30,
        space: 12,
        pause: 100,
        initial: g.stock,
    };
    let baseline = simulate(&site, &g, c, Mode::Active);
    let fast = simulate(&site, &g, c, Mode::Cycles);
    assert_eq!(fast.cycles.skipped, 0);
    assert_eq!(baseline.out, fast.out);
}

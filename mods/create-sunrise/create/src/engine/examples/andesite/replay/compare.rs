use super::*;
use std::time::Instant;

pub(super) fn long(site: &Site, g: &Plant, space: u32) {
    let sample = |case, mode| {
        let start = Instant::now();
        let r = simulate(site, g, case, mode);
        (r, start.elapsed().as_micros())
    };
    for c in cases(space, g.stock) {
        let (active, _) = sample(c, Mode::Active);
        let (cycles, _) = sample(c, Mode::Cycles);
        assert_eq!(active.out, cycles.out, "short {c:?}");
        println!(
            "short buckets={} delay={} space={} pause={} stock={} made={} skipped={}",
            c.buckets, c.delay, c.space, c.pause, c.initial, cycles.out.made, cycles.cycles.skipped
        );
    }
    let base = Case {
        buckets: 128,
        delay: 30,
        space,
        pause: 0,
        initial: g.stock,
    };
    for c in [
        base,
        Case { delay: 5, ..base },
        Case { delay: 0, ..base },
        Case {
            space: space.min(257),
            buckets: 64,
            ..base
        },
    ] {
        let (reference, tick_us) = sample(c, Mode::Tick);
        let (active, active_us) = sample(c, Mode::Active);
        let (cycles, cycle_us) = sample(c, Mode::Cycles);
        assert_eq!(reference.out, active.out, "active {c:?}");
        assert_eq!(reference.out, cycles.out, "cycles {c:?}");
        let s = &cycles.cycles;
        println!(
            "long buckets={} delay={} space={} made={} ticks={} steps={} active_steps={} walks={} active_walks={} skipped={} periods={} projected={} first_period={} fuel_period={} tick_us={tick_us} active_us={active_us} cycle_us={cycle_us}",
            c.buckets,
            c.delay,
            c.space,
            cycles.out.made,
            cycles.out.tick,
            cycles.steps,
            active.steps,
            cycles.walks,
            active.walks,
            s.skipped,
            s.periods,
            s.produced,
            s.first_period,
            s.fuel_period
        );
    }
    if std::env::args().nth(3).as_deref() == Some("--bench") {
        let mut times = [[0u128; 5]; 2];
        let [active, cycles] = &mut times;
        for (pass, (ta, tb)) in active.iter_mut().zip(cycles).enumerate() {
            let (a, b) = if pass % 2 == 0 {
                (sample(base, Mode::Active), sample(base, Mode::Cycles))
            } else {
                let b = sample(base, Mode::Cycles);
                (sample(base, Mode::Active), b)
            };
            assert_eq!(a.0.out, b.0.out);
            *ta = a.1;
            *tb = b.1;
            println!("pass={} active_us={} cycle_us={}", pass + 1, a.1, b.1);
        }
        let [a, b] = times.map(|mut values| {
            values.sort_unstable();
            values[2]
        });
        println!("median active_us={a} cycle_us={b}");
    }
}
fn cases(space: u32, initial: u32) -> Vec<Case> {
    let base = Case {
        buckets: 4,
        delay: 30,
        space,
        pause: 0,
        initial,
    };
    let mut cases: Vec<_> = (0..=4).map(|buckets| Case { buckets, ..base }).collect();
    cases.push(Case { initial: 0, ..base });
    cases.extend([0, 5, 60, 90, 120, 180].map(|delay| Case { delay, ..base }));
    cases.extend([0, 12].map(|cap| Case {
        space: space.min(cap),
        ..base
    }));
    cases.extend([100, 600, 1200].map(|pause| Case { pause, ..base }));
    cases
}

// Each mode runs in each position twice over the six measured passes.
const ORDERS: [[Mode; 3]; 6] = {
    use Mode::*;
    [
        [Tick, Quiet, Active],
        [Active, Quiet, Tick],
        [Quiet, Active, Tick],
        [Tick, Active, Quiet],
        [Active, Tick, Quiet],
        [Quiet, Tick, Active],
    ]
};

fn compare(site: &Site, g: &Plant, c: Case, index: usize) -> (Run, Run, [u128; 3]) {
    let mut runs = [None, None, None];
    let mut times = [0; 3];
    for mode in ORDERS[index % 6] {
        let start = Instant::now();
        let r = simulate(site, g, c, mode);
        times[mode as usize] = start.elapsed().as_micros();
        runs[mode as usize] = Some(r);
    }
    let [reference, quiet, active] = runs.map(Option::unwrap);
    assert_eq!(reference.steps as i64, reference.out.tick);
    assert_eq!(reference.walks, reference.steps);
    for other in [&quiet, &active] {
        assert!(other.walks <= other.steps && other.steps <= reference.steps);
        assert_eq!(reference.out, other.out, "diverged on {c:?}");
    }
    (quiet, active, times)
}
pub(super) fn run(site: &Site, g: &Plant, space: u32) {
    let cases = cases(space, g.stock);
    let bench = std::env::args().nth(2).as_deref() == Some("--bench");
    for (i, &c) in cases.iter().enumerate() {
        let (q, r, [slow, quiet, fast]) = compare(site, g, c, i);
        let Case {
            buckets,
            delay,
            space,
            pause,
            initial,
        } = c;
        let Output {
            vault,
            mined,
            crushed,
            motors,
            fired,
            hot,
            drive,
            rock,
            ground,
            made,
            first,
            last,
            tick,
            ..
        } = r.out;
        println!(
            "buckets={buckets} delay={delay} space={space} pause={pause} stock={initial} left={vault} mined={mined} crushed={crushed} motor={motors} burner={fired} heat={hot} rpmTicks={drive} mixed={rock} ground={ground} made={made} first={first} last={last} ticks={tick} steps={} walks={} hits={} batched={} quiet_steps={} quiet_walks={} tick_us={slow} quiet_us={quiet} event_us={fast}",
            r.steps, r.walks, r.hits, r.batched, q.steps, q.walks
        );
    }
    if bench {
        let mut times = [[0u128; 6]; 3];
        for (pass, _) in ORDERS.iter().enumerate() {
            for (i, &c) in cases.iter().enumerate() {
                let (_, _, durations) = compare(site, g, c, pass + i);
                for j in 0..3 {
                    times[j][pass] += durations[j];
                }
            }
            println!(
                "pass={} tick_us={} quiet_us={} event_us={}",
                pass + 1,
                times[0][pass],
                times[1][pass],
                times[2][pass]
            );
        }
        let [slow, quiet, fast] = times.map(|mut t| {
            t.sort_unstable();
            (t[2] + t[3]) as f64 / 2.
        });
        println!("median tick_us={slow} quiet_us={quiet} event_us={fast}");
    }
}

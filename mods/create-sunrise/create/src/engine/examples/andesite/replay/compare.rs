use super::*;
use std::time::Instant;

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

fn pair(site: &Site, g: &Plant, c: Case, reverse: bool) -> (Run, [u128; 2]) {
    let sample = |events| {
        let start = Instant::now();
        let r = simulate(site, g, c, events);
        (r, start.elapsed().as_micros())
    };
    let ((a, slow), (b, fast)) = if reverse {
        let b = sample(true);
        (sample(false), b)
    } else {
        (sample(false), sample(true))
    };
    assert_eq!(a.steps as i64, a.out.tick);
    assert_eq!(a.walks, a.steps);
    assert!(b.walks <= b.steps && b.steps <= a.steps);
    assert_eq!(a.out, b.out, "diverged on {c:?}");
    (b, [slow, fast])
}

pub(super) fn run(site: &Site, g: &Plant, space: u32) {
    let cases = cases(space, g.stock);
    let bench = std::env::args().nth(2).as_deref() == Some("--bench");
    for (i, &c) in cases.iter().enumerate() {
        let (r, [slow, fast]) = pair(site, g, c, i % 2 == 1);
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
            "buckets={buckets} delay={delay} space={space} pause={pause} stock={initial} left={vault} mined={mined} crushed={crushed} motor={motors} burner={fired} heat={hot} rpmTicks={drive} mixed={rock} ground={ground} made={made} first={first} last={last} ticks={tick} steps={} walks={} tick_us={slow} event_us={fast}",
            r.steps, r.walks
        );
    }
    if bench {
        let mut times = [Vec::new(), Vec::new()];
        for pass in 0..5 {
            let mut total = [0; 2];
            for (i, &c) in cases.iter().enumerate() {
                let (_, durations) = pair(site, g, c, (pass + i) % 2 == 0);
                for j in 0..2 {
                    total[j] += durations[j];
                }
            }
            println!(
                "pass={} tick_us={} event_us={}",
                pass + 1,
                total[0],
                total[1]
            );
            for j in 0..2 {
                times[j].push(total[j]);
            }
        }
        for t in &mut times {
            t.sort_unstable();
        }
        println!("median tick_us={} event_us={}", times[0][2], times[1][2]);
    }
}

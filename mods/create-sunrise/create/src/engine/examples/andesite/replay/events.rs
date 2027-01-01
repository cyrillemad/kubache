//! Conservative event boundaries for the isolated replay. An uncertain boundary
//! always gives the next tick back to the ordinary machine code.
use super::*;
use create_engine::{crusher, drill, fluids::transport::Source, press};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct PipeClock {
    asleep: Option<Inputs>,
    quiet: u8,
    pub walks: u32,
    pub flow: flow::Flow,
}

#[derive(PartialEq)]
struct Inputs {
    on: bool,
    crank: bool,
    amounts: Vec<(Pos, u32)>,
}

impl PipeClock {
    fn stable(&self, l: &Level) -> bool {
        self.asleep.as_ref().is_some_and(|s| {
            s.on == l.on && s.crank == l.crank && s.amounts.iter().all(|(p, n)| l.stock[p].1 == *n)
        })
    }

    pub fn step(&mut self, l: &mut Level, tr: &mut Transport, order: &[Pos], mode: Mode) {
        let events = mode != Mode::Tick;
        // FluidNetwork refreshes its targets on these turns even without input.
        let refresh = l.now % 40 == 0;
        let learn =
            matches!(mode, Mode::Active | Mode::Cycles) && !refresh && flow::Flow::eligible(l);
        if learn {
            self.asleep = None;
            self.quiet = 0;
            if self.flow.start(l, tr) {
                return;
            }
        } else {
            self.flow.invalidate(tr);
        }
        if events && !refresh && self.stable(l) {
            return;
        }
        self.asleep = None;
        self.walks += 1;
        // Don't clone a moving network on every tick. Probe after two quiet
        // turns, then periodically while waiting for the last flow to settle.
        let probe = events && !refresh && self.quiet % 4 == 2;
        // Transport::clone shares handler caches. Only already-managed handlers
        // are immutable here. This host never creates open-ended sources.
        let before = if probe
            && tr.pipes.values().all(|pipe| {
                pipe.interfaces.iter().all(|(_, c)| match &c.source {
                    Some(Source::Handler(h)) => h.cached(),
                    Some(Source::Open(_)) => false,
                    _ => true,
                })
            }) {
            Some(tr.clone())
        } else {
            None
        };
        l.reads = before.as_ref().map(|_| Vec::new());
        let inputs = (events && !learn).then(|| {
            let g = l.graph;
            [up(g.pump), g.motor, g.fire, g.mix, g.vat, g.press].map(|p| (p, l.stock[&p].1))
        });
        tr.begin_tick();
        tr.prepare(l);
        for &p in order {
            tr.tick_pipe(l, p);
        }
        if learn {
            self.flow.finish(l, tr);
        }
        if let Some(inputs) = inputs {
            let reads = l.reads.take();
            if inputs.into_iter().all(|(p, n)| l.stock[&p].1 == n) {
                self.quiet = if refresh {
                    2
                } else {
                    self.quiet.wrapping_add(1)
                };
                if let Some(reads) = reads
                    && before.as_ref() == Some(tr)
                {
                    self.asleep = Some(Inputs {
                        on: l.on,
                        crank: l.crank,
                        amounts: reads.into_iter().map(|p| (p, l.stock[&p].1)).collect(),
                    });
                }
            } else {
                self.quiet = 0;
            }
        }
    }

    // Number of complete turns before the next external input or pressure refresh.
    pub fn horizon(&self, l: &Level, b: &Burner, refill: Option<i64>) -> i64 {
        if !self.stable(l) || b.tank.is_some() || b.heat != -1. || l.stock[&l.graph.fire].1 > 0 {
            return 0;
        }
        external_limit(l, refill)
    }
}
pub(super) fn external_limit(l: &Level, refill: Option<i64>) -> i64 {
    let mut n = (39 - l.now % 40).min(LIMIT - 1 - l.now);
    if l.now <= 100 {
        n = n.min(100 - l.now);
    }
    if let Some(t) = refill {
        n = n.min(t - l.now - 1);
    }
    n.max(0)
}

/// Deadlines use powered ticks. A blocked lane wakes when its consumer
/// changes state, not just because its front item is overdue.
pub(super) struct Window {
    pub t: i64,
    pub n: i64,
}
impl Window {
    pub fn before(&mut self, at: i64) {
        self.n = self.n.min((at - self.t - 1).max(0));
    }
    pub fn arrival(&mut self, q: &VecDeque<i64>, accept: bool) {
        if accept && let Some(&at) = q.front() {
            self.before(at)
        }
    }
    pub fn drills(&mut self, drills: &[(Pos, drill::Breaker, i64)]) {
        for (_, d, wake) in drills {
            if *wake > self.t + 1 {
                self.before(*wake);
            } else {
                self.n = self.n.min(i64::from(d.ticks_until.max(0)));
            }
        }
    }
    pub fn press(&mut self, p: &Press, rpm: f32, can_start: bool) {
        if !p.running {
            if can_start {
                self.n = 0;
            }
            return;
        }
        let half = press::CYCLE / 2;
        let rate = press::tick_speed(rpm);
        if rate == 0 || p.ticks == half || p.ticks > press::CYCLE {
            self.n = 0;
            return;
        }
        let moves = if p.ticks < half {
            (half - p.ticks + rate - 1) / rate
        } else {
            (press::CYCLE - p.ticks) / rate + 1
        };
        self.n = self.n.min(i64::from(moves));
    }
    pub fn mill(&mut self, m: &Millstone, rate: i32, extract: i64) {
        if extract > self.t + 1 {
            self.before(extract);
        } else {
            self.n = self.n.min(i64::from((m.timer - 1).max(0) / rate));
        }
    }
}

/// The diesel debt is f32. Preserve every rounded addition through the first
/// drain. The debit closes the interval, so pipes see it on the next turn.
pub(super) fn drive(e: &mut engine::Engine, limit: i64) -> i64 {
    for i in 1..=limit {
        if e.quiet_turn() {
            return i;
        }
    }
    limit
}

pub(super) fn advance_press(p: &mut Press, rpm: f32, n: i64) {
    if p.running {
        let half = press::CYCLE / 2;
        let next = p.ticks + press::tick_speed(rpm) * n as i32;
        p.ticks = if p.ticks < half { next.min(half) } else { next };
    }
}

// Probe the crusher's actual float countdown. A recipe application or output
// stays on the regular path. The probe never mutates the live slots.
pub(super) fn crushing_window(c: &crusher::Crusher, rpm: f32, window: &mut Window) -> Vec<f32> {
    let mut remaining = vec![c.remaining];
    let mut probe = c.clone();
    for i in 0..window.n {
        if crusher::tick_inventory(&mut probe, crusher::crushing_speed(rpm)) != crusher::Step::Wait
        {
            window.n = i;
            break;
        }
        remaining.push(probe.remaining);
    }
    remaining
}

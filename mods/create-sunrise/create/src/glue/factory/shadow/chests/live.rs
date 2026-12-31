//! An opt-in execution path inside the belt phase. Receipts, extraction,
//! conversion, power, the real press clock and the end of each graph window
//! remain ordinary Create turns. No new inventory or client protocol.
use super::{CHAINS, Chains, CreateWorld, LineId, Pos, Store};
use crate::glue::probe::count;
use create_engine::press::{CYCLE, Mode};
use std::sync::OnceLock;

pub(crate) fn enabled() -> bool {
    static LIVE: OnceLock<bool> = OnceLock::new();
    *LIVE.get_or_init(|| {
        std::env::var("KUBACHE_MATH_LIVE").is_ok_and(|s| s == "press") && super::enabled()
    })
}

pub(super) fn observing() -> bool {
    crate::glue::probe::on() || enabled()
}

#[derive(Default)]
pub(super) struct Live {
    // Only a genuinely held stack needs a press-state check. Free travel
    // has no per-tick list and is interrupted directly by owner mutations.
    holds: Vec<(LineId, Pos, Pos)>,
}

fn holding(w: &CreateWorld, dim: usize, pos: Pos) -> bool {
    let Some(p) = w.dims.get(dim).and_then(|d| d.presses.get(&pos)) else {
        return false;
    };
    p.running
        && p.mode == Mode::Belt
        && p.ticks != CYCLE / 2
        && w.speed(dim, pos)
            .is_some_and(|rpm| rpm.is_finite() && rpm != 0.)
}

impl Chains {
    fn return_cancelled(&mut self, s: &mut Store) {
        for c in self.graph.revoked() {
            if let Some(line) = s.line_of(c)
                && s.lines.is_projected(line)
            {
                s.lines.rouse(line);
                count("factory.live_cancelled", 1);
            }
        }
    }

    pub(super) fn before_live(&mut self, w: &CreateWorld, dim: usize, s: &mut Store) {
        self.return_cancelled(s);
        self.live.holds.retain(|&(id, c, pos)| {
            if !s.lines.is_projected(id) {
                return false;
            }
            // Use the clock after the machine's actual turn. Even a delayed
            // turn, a removed basin, a stall or an early impact is visible.
            if self.graph.live_until(c).is_none() || !holding(w, dim, pos) {
                s.lines.rouse(id);
                return false;
            }
            true
        });
    }

    pub(super) fn after_live(
        &mut self,
        w: &CreateWorld,
        dim: usize,
        s: &mut Store,
        now: u64,
    ) -> usize {
        self.return_cancelled(s);
        let [travel, hold] = s.lines.take_projected_steps();
        if travel != 0 {
            count("factory.live_motion_ticks", travel);
        }
        if hold != 0 {
            count("factory.live_hold_ticks", hold);
        }
        if !self.graph.has_windows() {
            return 0;
        }
        let Some(d) = w.dims.get(dim) else {
            return 0;
        };
        let n = s.lines.project_motion(|id, c, held, limit| {
            let Some(end) = self.graph.live_until(c) else {
                return 0;
            };
            let ticks = end.saturating_sub(now).saturating_sub(1).min(limit.into()) as u32;
            if ticks < 2
                || !self
                    .sites
                    .get(&c)
                    .is_some_and(|chain| chain.line == id && !chain.blocked)
            {
                return 0;
            }
            let Some(b) = d.belts.get(&c) else {
                return 0;
            };
            if !b.passengers.is_empty() {
                return 0;
            }
            if let Some(segment) = held {
                let Some(mut pos) = b.chain.get(usize::from(segment)).copied() else {
                    return 0;
                };
                pos[1] += 2;
                if !holding(w, dim, pos) {
                    return 0;
                }
                self.live.holds.push((id, c, pos));
            }
            ticks
        });
        if n > 0 {
            count("factory.live_admitted", n as u64);
        }
        n
    }
}

pub(in crate::glue::factory) fn before(w: &CreateWorld, dim: usize, s: &mut Store) {
    if !enabled() {
        return;
    }
    let _timing = crate::glue::probe::timer("factory.live");
    CHAINS.with_borrow_mut(|levels| {
        if let Some(chains) = levels.get_mut(&dim) {
            chains.before_live(w, dim, s);
        }
    });
}

pub(in crate::glue::factory) fn after(w: &CreateWorld, dim: usize, s: &mut Store, now: u64) {
    let _timing = crate::glue::probe::timer("factory.live");
    CHAINS.with_borrow_mut(|levels| {
        if let Some(chains) = levels.get_mut(&dim) {
            chains.after_live(w, dim, s, now);
        }
    });
}

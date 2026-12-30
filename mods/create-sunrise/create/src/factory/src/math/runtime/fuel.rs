//! Exact recurrence used by settled Create diesel engines. Never multiply
//! the rate by elapsed ticks: even the first drain may round differently.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tank {
    pub amount: u32,
    pub debt: f32,
    pub rate: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Burn {
    pub tank: Tank,
    /// Elapsed ticks including the drain that empties the tank.
    pub elapsed: u64,
    pub steps: u64,
}

impl Tank {
    /// With fixed exponent, consecutive values have uniform spacing. Two
    /// identical strides establish the rounded step (also for ties to even).
    /// Never jump across an exponent boundary or a whole-mB drain.
    fn stride(&self, left: u64) -> Option<(f32, u64)> {
        if left < 3 || self.debt <= 0.0 {
            return None;
        }
        let a = self.debt.to_bits();
        let b = (self.debt + self.rate).to_bits();
        let c = (f32::from_bits(b) + self.rate).to_bits();
        if a >> 23 != c >> 23 || b == a || b - a != c - b {
            return None;
        }
        let end = a | 0x7fffff;
        let n = left.min(u64::from((end - a) / (b - a)));
        Some((f32::from_bits(a + (n as u32) * (b - a)), n))
    }

    // Immediately after draining, debt is a multiple of 2^-23. While
    // every rounded sum stays strictly inside its original exponent band,
    // a shift by that quantum commutes with rounding: below 1 it moves
    // an even number of ULPs. At the final sum in [1,2), reject half-way
    // ties when the shift changes parity. Keep the last drain explicit.
    fn repeat_drain(&mut self, left: u64) -> Option<(u64, u64)> {
        if self.amount < 3 || self.rate < 1. / 64. || self.rate >= 1. || left < 4 {
            return None;
        }
        let mut lo = 1.0_f64;
        let mut hi = 1.0_f64;
        let mut v = self.debt;
        for dt in 1..=64.min(left / 2) {
            let r = v + self.rate;
            let base = f32::from_bits(r.to_bits() & 0xff800000) as f64;
            lo = lo.min(r as f64 - base);
            hi = hi.min(2. * base - r as f64);
            if r < 1. {
                v = r;
                continue;
            }
            if r >= 2. || lo == 0. {
                return None;
            }
            let delta = (r - 1.) as f64 - self.debt as f64;
            let units = delta / f32::EPSILON as f64;
            if units.fract() != 0.0 || delta == 0. {
                return None;
            }
            if (units as i64) & 1 != 0
                && (v as f64 + self.rate as f64 - r as f64).abs() == f32::EPSILON as f64 / 2.
            {
                return None;
            }
            let margin = if delta > 0. { hi } else { lo };
            // For k executions the largest shift of an addition is (k-1)*delta.
            let k = (left / dt)
                .min(u64::from(self.amount - 1))
                .min((margin / delta.abs()).ceil() as u64);
            if k < 2 {
                return None;
            }
            self.debt = (self.debt as f64 + k as f64 * delta) as f32;
            self.amount -= k as u32;
            return Some((k * dt, dt));
        }
        None
    }

    pub fn project(mut self, ticks: u64) -> Option<Burn> {
        if !(0.0..1.0).contains(&self.debt)
            || !(0.0..=1024.).contains(&self.rate)
            || self.rate == 0.
        {
            return None;
        }
        let mut elapsed = 0;
        let mut steps = 0;
        let mut anchor = (self.debt.to_bits(), self.amount, 0);
        while elapsed < ticks && self.amount > 0 {
            // A pathological rate must not monopolize a server phase.
            if steps >= 100000 {
                return None;
            }
            steps += 1;
            if let Some((debt, n)) = self.stride(ticks - elapsed) {
                self.debt = debt;
                elapsed += n;
                continue;
            }
            let debt = self.debt + self.rate;
            if debt == self.debt {
                elapsed = ticks;
                break;
            }
            elapsed += 1;
            let used = debt as u32;
            self.debt = debt - used as f32;
            self.amount = self.amount.saturating_sub(used);
            if used > 0 && self.amount > 0 {
                if anchor.0 == self.debt.to_bits() {
                    let period = elapsed - anchor.2;
                    let n = ((ticks - elapsed) / period)
                        .min(u64::from((self.amount - 1) / (anchor.1 - self.amount)));
                    self.amount -= n as u32 * (anchor.1 - self.amount);
                    elapsed += n * period;
                }
                if let Some((dt, work)) = self.repeat_drain(ticks - elapsed) {
                    elapsed += dt;
                    steps += work;
                }
                anchor = (self.debt.to_bits(), self.amount, elapsed);
            }
        }
        Some(Burn {
            tank: self,
            elapsed,
            steps,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drift_matches_reference_at_exponent_and_throttle_changes() {
        let mut seed = 1234567u32;
        for i in 0..2048 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let rate = if i < 315 {
                0.05 * (i % 21 + 1) as f32 * (0.25 + ((15 - i / 21) as f32 / 15.) * 0.75)
            } else {
                seed as f32 / u32::MAX as f32
            };
            let t = Tank {
                amount: 1000,
                rate,
                debt: (seed % 65536) as f32 / 65536.,
            };
            let mut real = t;
            let mut now = 0;
            for at in [31, 512, 2567, 20000] {
                while now < at && real.amount > 0 {
                    real.debt += rate;
                    while real.debt >= 1. {
                        real.debt -= 1.;
                        real.amount = real.amount.saturating_sub(1);
                    }
                    now += 1;
                }
                let b = t.project(at).unwrap();
                assert_eq!((b.tank, b.elapsed), (real, now), "case {i} tick {at}");
            }
        }
    }

    #[test]
    fn exact_against_individual_f32_turns() {
        for rate in [0.0001, 0.015625, 0.05, 0.1, 0.25, 0.3125, 0.99999, 1., 2.7] {
            for debt in [0., f32::from_bits(1), 0.125, 0.331, 0.99999] {
                let initial = Tank {
                    amount: 1000,
                    rate,
                    debt,
                };
                let mut real = initial;
                let mut now = 0;
                for t in [0, 1, 7, 19, 20, 37, 500, 20000, 21000, 100000] {
                    while now < t && real.amount > 0 {
                        real.debt += rate;
                        while real.debt >= 1. {
                            real.amount = real.amount.saturating_sub(1);
                            real.debt -= 1.;
                        }
                        now += 1;
                    }
                    let b = initial.project(t).unwrap();
                    assert_eq!((b.tank, b.elapsed), (real, now));
                }
            }
        }
        let b = Tank {
            amount: 1000,
            rate: 0.125,
            debt: 0.,
        }
        .project(u64::MAX)
        .unwrap();
        assert_eq!(b.elapsed, 8000);
        assert!(b.steps < 20);
    }
}

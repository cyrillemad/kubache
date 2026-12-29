//! Closed-form forecast for the first uninterrupted run of a one-item
//! press line. All times are absolute belt phases. The first input is already
//! on an otherwise empty line. A blocked exit ends this forecast.
use super::super::lines::held_position;

/// Three observations predicted by the single-item graph, plus the time
/// the press releases its result. No throughput is inferred from samples.
#[derive(Clone, Copy, Debug)]
pub struct Stroke {
    pub feed: u64,
    pub capture: u64,
    pub release: u64,
    pub exit: u64,
}

#[derive(Debug)]
pub struct Batch {
    stroke: Stroke,
    // Initial feed times up to saturation. Later feeds repeat at period.
    startup: Vec<u64>,
    period: u64,
    supply: u64,
    space: u64,
    end: u64,
}

impl Batch {
    /// Supply includes the first input. Space counts individual products,
    /// including room in matching partial stacks. No refills or drains.
    pub fn predict(
        stroke: Stroke,
        length: u8,
        press: u8,
        speed: f32,
        cooldown: u32,
        supply: u64,
        space: u64,
    ) -> Option<Self> {
        if !(4..=20).contains(&length)
            || press >= length
            || supply == 0
            || !(1.0 / 480.0..0.5 - 1.0 / 512.0).contains(&speed.abs())
            || !(stroke.feed < stroke.capture
                && stroke.capture < stroke.release
                && stroke.release <= stroke.exit)
        {
            return None;
        }
        let forward = speed > 0.0;
        let depth = if forward { press } else { length - 1 - press };
        if depth == 0 || depth > length - 3 {
            return None;
        }

        // The inlet tests the PREVIOUS tick's coordinate, strictly more
        // than one block from the insertion point. Preserve f32 rounding.
        let start = if forward { 0.0 } else { f32::from(length) };
        let mut pos = start;
        let mut travel = 0;
        let mut gates = Vec::new();
        for distance in 1..=depth {
            while (pos - start).abs() <= f32::from(distance) {
                pos += speed;
                travel += 1;
            }
            gates.push(travel);
        }
        let intake = gates[0].max(u64::from(cooldown) + 1);
        gates[0] = intake;

        // A pressed product moves once on landing, waits under the head,
        // then moves again on release. The follower can reach the centre
        // when the product has moved one block beyond that centre.
        let centre = f32::from(press) + 0.5;
        let mut pos = held_position(i32::from(press), !forward) + speed;
        let mut at = stroke.release.checked_sub(1)?;
        while (pos - centre).abs() <= 0.5 {
            pos += speed;
            at = at.checked_add(1)?;
        }
        let clears = at.checked_add(1)?;
        while (pos - centre).abs() < 1.0 {
            pos += speed;
            at = at.checked_add(1)?;
        }
        let period = intake.max(at - stroke.capture);
        // Either the last product is delivered or the first excess
        // product reaches the full chest. Never project through a stall.
        let end = stroke
            .exit
            .checked_add(space.min(supply - 1).checked_mul(period)?)?;
        let mut startup = vec![stroke.feed];
        // At admission i the stack k places ahead must have crossed
        // the k-block mark. Once the press limits admission, the same
        // pattern repeats because each gate takes at most k periods.
        if gates
            .iter()
            .enumerate()
            .any(|(i, &t)| t > (i as u64 + 1).saturating_mul(period))
        {
            return None;
        }
        if period == intake && clears - stroke.feed > (u64::from(depth) + 1) * period {
            return None;
        }
        if period > intake {
            while (startup.len() as u64) < supply {
                // Reject inconsistent stroke timings instead of expanding
                // an arbitrarily large supply into individual appointments.
                if startup.len() > 128 {
                    return None;
                }
                let i = startup.len();
                let mut next = 0;
                for (&previous, &delay) in startup.iter().rev().zip(&gates) {
                    next = next.max(previous.checked_add(delay)?);
                }
                if i > gates.len() {
                    let bound =
                        clears.checked_add(((i - gates.len() - 1) as u64).checked_mul(period)?)?;
                    if bound >= next {
                        if bound <= end {
                            startup.push(bound);
                        }
                        break;
                    }
                }
                if next > end {
                    break;
                }
                startup.push(next);
            }
        }
        Some(Self {
            stroke,
            startup,
            period,
            supply,
            space,
            end,
        })
    }

    /// Steady spacing of consecutive outputs while fed and unblocked.
    pub fn period(&self) -> u64 {
        self.period
    }
    pub fn output(&self) -> u64 {
        self.supply.min(self.space)
    }
    /// Includes the admission that started the batch. Past saturation
    /// only the last startup appointment and the period matter.
    pub fn fed_by(&self, tick: u64) -> u64 {
        let t = tick.min(self.end);
        let last = *self.startup.last().unwrap();
        if t < last {
            return self.startup.partition_point(|&at| at <= t) as u64;
        }
        self.supply.min((self.startup.len() as u64).saturating_add((t - last) / self.period))
    }

    pub fn delivered_by(&self, tick: u64) -> u64 {
        if tick < self.stroke.exit {
            return 0;
        }
        self.output()
            .min(1 + (tick - self.stroke.exit) / self.period)
    }

    /// Zero-based index. The last attempt can be a refusal.
    pub fn attempt(&self, index: u64) -> Option<u64> {
        (index < self.supply && index <= self.space).then(|| self.stroke.exit + index * self.period)
    }

    /// A packed inlet can hold depth+1 inputs. Each product clearing the
    /// half block past the press opens one more slot on the next tick.
    pub fn feed(&self, index: u64) -> Option<u64> {
        if index >= self.supply {
            return None;
        }
        let last = self.startup.len() - 1;
        if index <= last as u64 {
            return Some(self.startup[index as usize]);
        }
        let t = self.startup[last].checked_add((index - last as u64).checked_mul(self.period)?)?;
        (t <= self.end).then_some(t)
    }

    pub fn empty_at(&self) -> Option<u64> {
        self.feed(self.supply - 1)
    }
    pub fn full_at(&self) -> Option<u64> {
        if self.space == 0 {
            Some(self.stroke.feed)
        } else {
            self.attempt(self.space - 1)
        }
    }
    pub fn blocked_at(&self) -> Option<u64> {
        self.attempt(self.space)
    }
    pub fn drained_at(&self) -> Option<u64> {
        (self.supply <= self.space).then_some(self.end)
    }
    /// First source or destination boundary, including the initial phase.
    pub fn next_boundary(&self) -> u64 {
        self.empty_at()
            .into_iter()
            .chain(self.full_at())
            .min()
            .unwrap_or(self.end)
    }
}

#[cfg(test)]
mod tests;

//! Output clocks of isolated, continuously powered presses. Only the
//! receiving port is shared. The host owns the turn that fills it.
use crate::math::Error;

#[derive(Clone, Copy, Debug)]
pub struct Delivery {
    pub next: u64,
    pub period: u64,
    /// Includes units already travelling and all confirmed future inputs.
    pub units: u64,
}

impl Delivery {
    /// Cumulative demand, without backpressure. Never add one to u64::MAX.
    pub fn by(self, tick: u64) -> Option<u64> {
        if self.period == 0 {
            return None;
        }
        Some(
            tick.checked_sub(self.next)
                .map_or(0, |dt| (dt / self.period).saturating_add(1).min(self.units)),
        )
    }
}

/// First turn with enough demand to fill the port, inclusive. None means
/// all outputs fit through 'until'. Resolve this turn in real dispatch order,
/// never by dividing capacity or by the order of the clocks in this slice.
pub fn first_full(
    now: u64,
    until: u64,
    space: u64,
    clocks: &[Delivery],
) -> Result<Option<u64>, Error> {
    if until < now {
        return Err(Error::TimeReversed);
    }
    if clocks.is_empty()
        || clocks
            .iter()
            .any(|d| d.period == 0 || (space > 0 && d.units > 0 && d.next <= now))
    {
        return Err(Error::InvalidGraph);
    }
    if space == 0 {
        return Ok(Some(now));
    }
    let full = |t| {
        let mut left = space;
        for d in clocks {
            let demand = d.by(t).expect("validated period");
            if demand >= left {
                return true;
            }
            left -= demand;
        }
        false
    };
    if !full(until) {
        return Ok(None);
    }
    let (mut lo, mut hi) = (now, until);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if full(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Ok(Some(hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_boundary_matches_ordered_ticks_with_different_periods() {
        for a in 1..=8 {
            for b in 1..=8 {
                let mut outputs = [
                    Delivery {
                        next: 4,
                        period: a,
                        units: 7,
                    },
                    Delivery {
                        next: 6,
                        period: b,
                        units: 11,
                    },
                ];
                let mut turns = vec![Some(3)];
                let mut left = [7, 11];
                for t in 4..=53 {
                    for (i, d) in outputs.iter().enumerate() {
                        if t >= d.next && (t - d.next) % d.period == 0 && left[i] > 0 {
                            turns.push(Some(t));
                            left[i] -= 1;
                        }
                    }
                }
                for space in 0..=19 {
                    let expected = turns.get(space as usize).copied().flatten();
                    assert_eq!(first_full(3, 53, space, &outputs), Ok(expected));
                    outputs.reverse();
                    assert_eq!(first_full(3, 53, space, &outputs), Ok(expected));
                }
            }
        }
    }

    #[test]
    fn no_overflow_or_past_due_output() {
        let d = Delivery {
            next: 1,
            period: 1,
            units: u64::MAX,
        };
        assert_eq!(
            first_full(0, u64::MAX, u64::MAX, &[d, d]),
            Ok(Some(1 << 63))
        );
        assert_eq!(first_full(1, 2, 1, &[d]), Err(Error::InvalidGraph));
        assert_eq!(first_full(1, 0, 1, &[d]), Err(Error::TimeReversed));
        assert_eq!(
            first_full(0, 1, 1, &[Delivery { period: 0, ..d }]),
            Err(Error::InvalidGraph)
        );
    }
}

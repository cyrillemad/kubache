//! Optional belt display clock. Only server game ticks appear in the
//! positional formula. Local ticks measure elapsed time and round trips.
pub const CHANNEL: &str = "create:belt_clock";
const PERIOD: u64 = 10;
const MAX_RTT: u64 = 10;
const TIMEOUT: u64 = 2 * PERIOD + MAX_RTT;
const BACKOFF: u64 = 100;
const BUFFER: u64 = 1;

// The request is exactly one opaque counter. The server coalesces replies
// within a level tick and does not use client time for world simulation.
pub fn request(data: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(data.try_into().ok()?))
}

pub fn response(nonce: u64, tick: u64) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&nonce.to_le_bytes());
    bytes[8..].copy_from_slice(&tick.to_le_bytes());
    bytes
}

#[derive(Clone, Copy)]
struct Sample {
    server: u64,
    received: u64,
    midpoint: u64,
    rate: (u64, u64),
}

impl Sample {
    fn estimate(self, local: u64) -> Option<u64> {
        if local.checked_sub(self.received)? > TIMEOUT {
            return None;
        }
        let dt = local.checked_sub(self.midpoint)?;
        let elapsed = dt.checked_mul(self.rate.0)? / self.rate.1;
        Some(self.server.checked_add(elapsed)?.saturating_sub(BUFFER))
    }
}

#[derive(Default)]
pub struct Playback {
    pending: Option<u64>,
    retry: u64,
    sample: Option<Sample>,
    frame: Option<(u64, u64)>,
}

impl Playback {
    pub fn poll(&mut self, local: u64) -> Option<[u8; 8]> {
        if let Some(sent) = self.pending {
            if local.saturating_sub(sent) <= MAX_RTT {
                return None;
            }
            self.pending = None;
            if self.sample.is_none() {
                self.retry = local.saturating_add(BACKOFF);
            }
        }
        if local < self.retry {
            return None;
        }
        self.pending = Some(local);
        self.retry = local.saturating_add(PERIOD);
        Some(local.to_le_bytes())
    }

    pub fn receive(&mut self, local: u64, bytes: &[u8]) -> bool {
        let Ok(data) = <&[u8; 16]>::try_from(bytes) else {
            return false;
        };
        let sent = request(&data[..8]).unwrap();
        if self.pending != Some(sent) {
            return false;
        }
        self.pending = None;
        let Some(rtt) = local.checked_sub(sent).filter(|&n| n <= MAX_RTT) else {
            return false;
        };
        let server = request(&data[8..]).unwrap();
        let midpoint = local - rtt / 2;
        // A delayed reply is not proof of a TPS change. Ignore a single
        // tick of jitter. Freeze or slow the estimate for longer stalls.
        let rate = if let Some(last) = self
            .sample
            .filter(|s| local.saturating_sub(s.received) <= TIMEOUT)
        {
            let Some(ds) = server.checked_sub(last.server) else {
                return false;
            };
            let dl = midpoint.saturating_sub(last.midpoint);
            if dl > 0 && ds.saturating_add(1) < dl {
                (ds, dl)
            } else {
                (1, 1)
            }
        } else {
            (1, 1)
        };
        self.sample = Some(Sample {
            server,
            received: local,
            midpoint,
            rate,
        });
        true
    }

    // All visible belts use one pair of interpolation endpoints. Reading a
    // frame multiple times never advances the clock. Large jumps re-anchor.
    pub fn advance(&mut self, local: u64) {
        let Some(target) = self.sample.and_then(|s| s.estimate(local)) else {
            self.sample = None;
            self.frame = None;
            return;
        };
        let prev = self
            .frame
            .map(|(_, t)| t)
            .filter(|&t| t.abs_diff(target) <= MAX_RTT)
            .unwrap_or_else(|| target.saturating_sub(1));
        self.frame = Some((prev, target.clamp(prev, prev.saturating_add(2))));
    }

    pub fn frame(&self) -> Option<(u64, u64)> {
        self.frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(p: &mut Playback, start: u64, delay: u64, server: u64) {
        let data = p.poll(start).unwrap();
        let reply = response(request(&data).unwrap(), server);
        assert!(p.receive(start + delay, &reply));
        assert!(!p.receive(start + delay, &reply));
    }
    #[test]
    fn symmetric_rtt_estimates_the_same_frame() {
        for one_way in 0..=5 {
            let mut p = Playback::default();
            sample(&mut p, 0, one_way * 2, 100 + one_way);
            p.advance(11);
            assert_eq!(p.frame(), Some((109, 110)));
        }
    }
    #[test]
    fn pause_slowdown_and_recovery() {
        let mut p = Playback::default();
        sample(&mut p, 0, 0, 100);
        sample(&mut p, 10, 0, 105);
        p.advance(12);
        assert_eq!(p.frame().unwrap().1, 105);
        sample(&mut p, 20, 0, 105);
        p.advance(24);
        assert_eq!(p.frame(), Some((105, 105)));
        sample(&mut p, 30, 0, 115);
        p.advance(31);
        assert_eq!(p.frame(), Some((105, 107)));
        p.advance(61);
        assert_eq!(p.frame(), None);
    }
    #[test]
    fn old_servers_back_off_and_wrong_replies_are_ignored() {
        let mut p = Playback::default();
        assert!(p.poll(1).is_some());
        assert!(!p.receive(2, &[0; 15]));
        assert!(!p.receive(2, &response(0, 10)));
        assert!(p.poll(12).is_none());
        assert!(!p.receive(12, &response(1, 10)));
        assert!(p.poll(111).is_none());
        assert!(p.poll(112).is_some());
        assert!(!p.receive(113, &[0; 17]));
        assert!(p.receive(114, &response(112, 20)));
        p.advance(115);
        assert_eq!(p.frame(), Some((20, 21)));
    }
}

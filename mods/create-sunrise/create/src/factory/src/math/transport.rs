//! Conditional arrival times. The caller proves that every intermediate
//! belt is clear and that the receiver accepts on the first attempt.
use crate::lines::INSERT_MARGIN;
use rustc_hash::FxHashMap;

/// Local to one route compilation. A straight run normally needs just two
/// entries: the first stack position and Create's standard hand-off offset.
#[derive(Default)]
pub struct TravelTimes {
    spans: FxHashMap<(u8, u32, u32), u32>,
}

impl TravelTimes {
    /// First tick that attempts insertion, counting from the last completed
    /// tick. On a hand-off the arriving stack first moves the following tick.
    pub fn handoff(&mut self, length: u8, speed: f32, pos: f32) -> Option<u32> {
        let len = f32::from(length);
        if !(2..=32).contains(&length)
            || !(1.0 / 480.0..0.5).contains(&speed.abs())
            || !(-1.0..=len + 1.0).contains(&pos)
        {
            return None;
        }
        let key = (length, speed.to_bits(), pos.to_bits());
        Some(*self.spans.entry(key).or_insert_with(|| {
            let room = |x| if speed > 0. { len - x } else { x };
            // At these lengths all lattice points and differences fit f32.
            // An exact landing on the margin does not attempt insertion yet.
            let fixed = |x: f32| (x * 65536.).fract() == 0.;
            if fixed(pos) && fixed(speed) {
                let distance = ((room(pos) - INSERT_MARGIN).max(0.) * 65536.) as u32;
                return distance / (speed.abs() * 65536.) as u32 + 1;
            }
            // Match tick::step, including rounding at the insertion boundary.
            // Rounding a real-valued duration can shift every subsequent hop.
            let mut x = pos;
            let mut ticks = 1;
            while room(x) - INSERT_MARGIN >= speed.abs() {
                x += speed;
                ticks += 1;
            }
            ticks
        }))
    }

    pub fn distinct_spans(&self) -> usize {
        self.spans.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_first_insert_with_real_lines() {
        use crate::{
            Dir, Ending, ItemId, Journal, LineShape, Lines, NewItem, Slope, lines::fake::Fake,
        };

        let mut times = TravelTimes::default();
        for length in [2, 7, 20, 32] {
            for rpm in [1, 16, 60, 96, 120, 127, 239] {
                for sign in [1., -1.] {
                    let speed = sign * rpm as f32 / 480.;
                    let len = f32::from(length);
                    for offset in [-0.26, 0.5, len - 0.25] {
                        let pos = if speed > 0. { offset } else { len - offset };
                        let mut lines = Lines::new();
                        let id = lines.create(LineShape {
                            length,
                            controller: [0; 3],
                            facing: Dir::East,
                            slope: Slope::Horizontal,
                        });
                        let mut log = Journal::default();
                        let mut world = Fake::new(Ending::Insert);
                        world.end_takes = 1;
                        lines.set_speed(id, speed, &mut log);
                        lines.queue_insert(
                            id,
                            NewItem {
                                item: ItemId(0),
                                count: 1,
                                pos,
                                side: 0.,
                                tag: 0,
                                from: None,
                            },
                        );
                        let ticks = times.handoff(length, speed, pos).unwrap();
                        for _ in 1..ticks {
                            lines.tick(&mut world, &mut log);
                            assert_eq!(world.calls.insert, 0);
                        }
                        lines.tick(&mut world, &mut log);
                        assert_eq!(world.calls.insert, 1, "{length} {speed} {pos}");
                    }
                }
            }
        }
    }

    #[test]
    fn exact_margin_repeated_sections_and_invalid_motion() {
        let mut times = TravelTimes::default();
        assert_eq!(times.handoff(20, 0.125, 19.5), Some(3));
        assert_eq!(times.handoff(20, -0.125, 0.5), Some(3));
        for _ in 0..124 {
            assert_eq!(times.handoff(20, 0.2, -0.26), Some(101));
            assert_eq!(times.handoff(20, -0.2, 20.26), Some(101));
        }
        assert_eq!(times.distinct_spans(), 4);
        for speed in [0., -0.5, f32::NAN, f32::INFINITY] {
            assert_eq!(times.handoff(20, speed, 0.), None);
        }
        assert_eq!(times.handoff(20, 0.1, f32::NAN), None);
    }
}

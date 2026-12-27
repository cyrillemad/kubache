//! A bounded display-only forecast for straight track. The collision
//! carrier is still the authority. Do not extrapolate through a switch.
type Point = [f64; 3];

#[derive(Default, Clone, Copy)]
pub struct RailForecast {
    last: Option<(u32, Point)>,
    step: Point,
    from: Point,
    to: Point,
    held: bool,
}

fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl RailForecast {
    /// Observe the tracked stand-in once after each client physics tick.
    /// Blend a missing or double step only when the last displacement and
    /// the train's own velocity both confirm straight, forward motion.
    pub fn observe(&mut self, id: u32, at: Point, velocity: [f32; 3]) {
        let Some((was, old)) = self.last.replace((id, at)) else {
            return;
        };
        let raw: Point = std::array::from_fn(|i| at[i] - old[i]);
        let expected = velocity.map(|v| f64::from(v) * 0.05);
        let vv = dot(expected, expected);
        let ss = dot(self.step, self.step);
        let rr = dot(raw, raw);
        let aligned = |a: Point, b: Point| dot(a, b) > 0.9999 * (dot(a, a) * dot(b, b)).sqrt();
        let reset = was != id
            || !(0.01..=2.25).contains(&vv)
            || rr > 4.84 * vv
            || (rr > 1e-10 && !aligned(raw, expected));
        if reset {
            *self = Self {
                last: Some((id, at)),
                ..Self::default()
            };
            return;
        }
        self.from = self.to;
        let normal = (0.64 * vv..=1.44 * vv).contains(&rr);
        if normal {
            self.step = raw;
        }
        let missing = rr < 1e-10;
        if !(0.64 * vv..=1.44 * vv).contains(&ss) || !aligned(self.step, expected) {
            self.to = [0.; 3];
        } else if missing && self.held {
            // Stop advancing after one missing sample.
            self.to = self.from;
        } else {
            // Limit catch-up to 20% of the step, and total displacement
            // away from the physics origin to one step in either direction.
            let error: Point = std::array::from_fn(|i| self.from[i] + self.step[i] - raw[i]);
            let debt = dot(error, self.step) / dot(self.step, self.step);
            let excess = (debt - debt.clamp(-0.2, 0.2)).clamp(-1., 1.);
            self.to = self.step.map(|v| v * excess);
        }
        self.held = missing;
    }

    pub fn display(&self, raw: Point, partial: f32) -> Point {
        std::array::from_fn(|i| {
            raw[i] + ((1. - f64::from(partial)) * self.from[i] + f64::from(partial) * self.to[i])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_then_double_does_not_stop_the_camera() {
        let mut r = RailForecast::default();
        let mut prev = 0.;
        for x in [0., 1., 2., 2., 4., 5., 6.] {
            r.observe(7, [x, 0., 0.], [20., 0., 0.]);
            let at = r.display([x, 0., 0.], 1.)[0];
            if x > 0. {
                assert!((0.799..=1.201).contains(&(at - prev)));
            }
            prev = at;
        }
        assert_eq!(prev, 6.);
    }

    #[test]
    fn never_runs_away_and_resets_on_stop_turn_and_carrier_change() {
        let mut r = RailForecast::default();
        for x in [0., 1., 2., 2., 2., 2., 2.] {
            r.observe(7, [x, 0., 0.], [20., 0., 0.]);
        }
        let at = [2., 0., 0.];
        let visible = r.display(at, 1.)[0];
        assert!((2.7..=3.).contains(&visible));
        for (id, v) in [
            (7, [0.; 3]),
            (7, [0., 0., 20.]),
            (7, [-20., 0., 0.]),
            (8, [20., 0., 0.]),
        ] {
            let mut t = r;
            t.observe(id, at, v);
            assert_eq!(t.display(at, 1.), at);
        }
    }
}

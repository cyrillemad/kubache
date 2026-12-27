/// A free bearing's visual trajectory, in degrees on the client's animation
/// clock. The authoritative angle at a world tick remains `Turn::angle_at`.
/// A speed revision may reach the renderer after the instant it describes.
#[derive(Clone, Copy, Debug)]
pub struct RenderTurn {
    start: f64,
    target: f64,
    rate: f64,
    error: f64,
    duration: f64,
}

impl RenderTurn {
    /// Project the stamped angle to this frame exactly once. Keep the old
    /// rendered position on the handover frame, even mid-correction.
    pub fn receive(
        previous: Option<Self>,
        angle: f32,
        since: f64,
        rate: f32,
        world: f64,
        anim: f64,
    ) -> Self {
        let rate = f64::from(rate);
        let target = (f64::from(angle) + (world - since) * rate).rem_euclid(360.);
        let mut turn = Self {
            start: anim,
            target,
            rate,
            error: 0.,
            duration: 0.,
        };
        if let Some(old) = previous {
            let delta = (old.value(anim) - target + 180.).rem_euclid(360.) - 180.;
            // A cubic residual has a peak slope of 1.5. Cap extra speed at
            // 20% of the faster adjacent motion, without reversing a slow
            // drive to make up an error. A stopped drive can still settle.
            let mut budget = 0.2 * rate.abs().max(old.rate.abs()).max(1.);
            if rate * delta > 0. {
                budget = budget.min(rate.abs());
            }
            turn.error = delta;
            turn.duration = if delta.abs() < 1.0e-5 {
                0.
            } else {
                (1.5 * delta.abs() / budget).max(1.)
            };
        }
        turn
    }

    fn value(self, anim: f64) -> f64 {
        let elapsed = (anim - self.start).max(0.);
        let base = self.target + self.rate * elapsed;
        if elapsed >= self.duration {
            return base;
        }
        let u = elapsed / self.duration;
        base + self.error * (1. - u * u * (3. - 2. * u))
    }

    /// The same angle for the structure, the deck contact and the seat.
    pub fn degrees(self, anim: f64) -> f32 {
        (self.value(anim) % 360.) as f32
    }

    /// Only a constant-speed tail can be left to a cached GPU spin.
    pub fn steady(self, anim: f64) -> bool {
        anim - self.start >= self.duration
    }
}

#[cfg(test)]
mod render_turn_tests {
    use super::RenderTurn;

    fn difference(a: f32, b: f32) -> f32 {
        (a - b + 180.).rem_euclid(360.) - 180.
    }

    #[test]
    fn an_old_stamp_on_join_does_not_start_at_zero() {
        let t = RenderTurn::receive(None, 60., 100., 6., 111.5, 7.);
        assert_eq!(t.degrees(7.), 129.);
        assert_eq!(t.degrees(8.5), 138.);
        assert!(t.steady(7.));
    }

    #[test]
    fn delayed_reversal_keeps_the_same_angle_and_converges_on_both_clients() {
        for lag in [0., 0.25, 1., 2.86, 3.22, 5.] {
            let old = RenderTurn::receive(None, 359., 10., 9.6, 10., 1.);
            let at = 1. + lag;
            let t = RenderTurn::receive(Some(old), 359., 10., -9.6, 10. + lag, at);
            assert!(difference(old.degrees(at), t.degrees(at)).abs() < 0.0001);
            for n in 0..800 {
                let s = at + n as f64 / 8.;
                let step = difference(t.degrees(s + 0.125), t.degrees(s));
                assert!((-1.441..=-1.199).contains(&step), "{lag} {step}");
            }
            assert!(t.steady(101.));
            assert!(difference(t.degrees(101.), 359. - 960.).abs() < 0.001);
        }
    }

    #[test]
    fn revisions_during_recovery_rebase_on_the_visible_pose() {
        let mut t = RenderTurn::receive(None, 358., 0., 2., 0., 0.);
        for (i, rate) in [-9.6, 9.6, -1.8, 0., 2.].into_iter().enumerate() {
            let at = 3. + i as f64 * 0.75;
            let old = t.degrees(at);
            t = RenderTurn::receive(Some(t), 2., at, rate, at, at);
            assert!(difference(old, t.degrees(at)).abs() < 0.0001);
            assert!(t.error.abs() < 30.);
            assert!(t.steady(at + 300.));
        }
    }
}

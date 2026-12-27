//! Catnip's `LerpedFloat`: a value with its previous tick, optionally chasing a target.

/// `Chaser.LINEAR` and `Chaser.EXP`; [`Chaser::Idle`] stands for no chase function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chaser {
    Idle,
    Linear,
    Exp,
}

/// `Mth.EPSILON` of `Mth.equal(double, double)`.
const EPSILON: f64 = 1.0e-5;

/// `LerpedFloat`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lerped {
    previous: f32,
    value: f32,
    target: f32,
    speed: f32,
    chaser: Chaser,
}

impl Lerped {
    pub(super) const ZERO: Lerped = Lerped::at(0.0);
    /// `startWithValue`.
    pub fn new(value: f32) -> Self {
        Lerped::at(value)
    }
    pub(super) const fn at(value: f32) -> Self {
        Lerped {
            previous: value,
            value,
            target: value,
            speed: 0.0,
            chaser: Chaser::Idle,
        }
    }
    /// `startWithValue` on a value that keeps its chaser.
    pub fn start(&mut self, value: f32) {
        (self.previous, self.value, self.target) = (value, value, value);
    }
    /// `setValue`: the old value becomes the previous one.
    pub fn set(&mut self, value: f32) {
        self.previous = self.value;
        self.value = value;
    }
    /// `chase`.
    pub fn chase(&mut self, target: f32, speed: f32, chaser: Chaser) {
        (self.target, self.speed, self.chaser) = (target, speed, chaser);
    }
    /// `updateChaseTarget`.
    pub fn retarget(&mut self, target: f32) {
        self.target = target;
    }
    /// `settled`: standing still where it was sent.
    pub fn settled(&self) -> bool {
        self.previous == self.value && (self.chaser == Chaser::Idle || self.value == self.target)
    }
    /// `getChaseTarget`.
    pub fn target(&self) -> f32 {
        self.target
    }
    /// `tickChaser`.
    pub fn tick(&mut self) {
        self.previous = self.value;
        let (c, s, t) = (
            f64::from(self.value),
            f64::from(self.speed),
            f64::from(self.target),
        );
        if self.chaser == Chaser::Idle {
            return;
        }
        self.value = if (t - c).abs() < EPSILON {
            self.target
        } else if self.chaser == Chaser::Linear {
            (c + (t - c).clamp(-s, s)) as f32
        } else {
            (c + (t - c) * s) as f32
        };
    }
    /// `getValue(partialTicks)`.
    pub fn value(&self, pt: f32) -> f32 {
        self.previous + (self.value - self.previous) * pt
    }
    /// `getValue()`.
    pub fn now(&self) -> f32 {
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exp_chase_covers_a_share_of_the_rest_each_tick() {
        let mut v = Lerped::new(0.0);
        v.chase(1.0, 0.1, Chaser::Exp);
        (0..3).for_each(|_| v.tick());
        assert!((v.now() - 0.271).abs() < 1e-6);
        assert!((v.value(0.0) - 0.19).abs() < 1e-6, "the tick before");
    }

    #[test]
    fn a_linear_chase_stops_at_its_target() {
        let mut v = Lerped::new(0.0);
        v.chase(1.0, 0.4, Chaser::Linear);
        (0..3).for_each(|_| v.tick());
        assert_eq!(v.now(), 1.0);
        v.tick();
        assert_eq!(v.value(0.5), 1.0);
    }

    #[test]
    fn setting_keeps_the_tick_before() {
        let mut v = Lerped::new(0.0);
        v.set(1.0);
        assert_eq!(v.value(0.25), 0.25);
    }

    #[test]
    fn a_value_is_settled_once_it_stands_at_its_target() {
        let mut v = Lerped::new(2.0);
        assert!(v.settled());
        v.chase(3.0, 1.0, Chaser::Linear);
        assert!(!v.settled(), "it has yet to go");
        v.tick();
        assert!(!v.settled(), "it moved this tick");
        v.tick();
        assert!(v.settled());
    }
}

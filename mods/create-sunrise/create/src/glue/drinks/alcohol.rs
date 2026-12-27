//! A dose is measured in hundredths of an intoxication point. A 50 mB sip of
//! beer adds exactly 250, so splitting the volume never rounds the dose up.

const LIMIT: u32 = 10_000;
const PERIOD: u32 = 100;
const MINUTE: u32 = 60 * 20;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub(super) enum Stage {
    #[default]
    Sober,
    Tipsy,
    Drunk,
    Weak,
    Severe,
    Poisoned,
}

impl Stage {
    const BANDS: [(u32, Self); 5] = [
        (9000, Self::Poisoned),
        (7000, Self::Severe),
        (5000, Self::Weak),
        (3000, Self::Drunk),
        (1000, Self::Tipsy),
    ];

    fn at(level: u32) -> Self {
        Self::BANDS
            .into_iter()
            .find(|(min, _)| level >= *min)
            .map_or(Self::Sober, |(_, s)| s)
    }

    pub(super) fn by_effect(id: &str) -> Option<Self> {
        Self::BANDS
            .into_iter()
            .map(|(_, s)| s)
            .find(|s| s.effect() == Some(id))
    }

    fn floor(self) -> u32 {
        Self::BANDS
            .into_iter()
            .find(|(_, s)| *s == self)
            .map_or(0, |(min, _)| min)
    }

    fn penalty(self) -> u32 {
        match self {
            Self::Sober | Self::Tipsy => 0,
            Self::Drunk => MINUTE,
            Self::Weak => 3 * MINUTE,
            Self::Severe => 5 * MINUTE,
            Self::Poisoned => 10 * MINUTE,
        }
    }

    pub(super) fn effect(self) -> Option<&'static str> {
        Some(match self {
            Self::Sober => return None,
            Self::Tipsy => "kubache_drinks:tipsy",
            Self::Drunk => "kubache_drinks:intoxication",
            Self::Weak => "kubache_drinks:intoxication_ii",
            Self::Severe => "kubache_drinks:severe",
            Self::Poisoned => "kubache_drinks:poisoning",
        })
    }

    /// Spread along a random direction, preserving the projectile's speed.
    pub(super) fn scatter(self, v: [f64; 3], noise: [f64; 3]) -> [f64; 3] {
        let spread = match self {
            Self::Sober | Self::Tipsy => return v,
            Self::Drunk | Self::Weak => 0.035,
            Self::Severe | Self::Poisoned => 0.08,
        };
        let length = |[x, y, z]: [f64; 3]| (x * x + y * y + z * z).sqrt();
        let speed = length(v);
        let changed = [0, 1, 2].map(|i| v[i] + noise[i] * speed * spread);
        let magnitude = length(changed);
        if magnitude > 0.0 && magnitude.is_finite() {
            changed.map(|c| c * speed / magnitude)
        } else {
            v
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Alcohol {
    level: u32,
    peak: u32,
    elapsed: u32,
    pub(super) hangover: u32,
    poisoning: u32,
}

pub(super) const HANGOVER: &str = "kubache_drinks:hangover";

/// Both timers may run independently. Only the current dose band is shown.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Effects {
    pub stage: Stage,
    pub remaining: u32,
    pub hangover: u32,
}

impl Effects {
    /// Count online ticks since the last pulse, independently of sips and band changes.
    /// End by the time the player reaches Tipsy, without ever clearing
    /// nausea the player might have acquired from another source.
    pub fn nausea_wave(self, since: &mut Option<u32>) -> Option<u32> {
        let (seconds, interval) = match self.stage {
            Stage::Sober | Stage::Tipsy => {
                *since = None;
                return None;
            }
            Stage::Drunk => (5, 25),
            Stage::Weak => (7, 20),
            Stage::Severe => (9, 16),
            Stage::Poisoned => (10, 13),
        };
        if let Some(age) = since {
            *age = age.saturating_add(1);
            if *age < interval * 20 {
                return None;
            }
        }
        *since = Some(0);
        // Even a full wave fits well inside the Drunk band when starting above it.
        let duration = seconds * 20;
        Some(if self.stage == Stage::Drunk {
            self.remaining.min(duration)
        } else {
            duration
        })
    }

    pub fn countdown(self) -> Self {
        Self {
            remaining: self.remaining.saturating_sub(1),
            hangover: self.hangover.saturating_sub(1),
            ..self
        }
    }
}

impl Alcohol {
    pub(super) fn save(self) -> [i32; 5] {
        [
            self.level,
            self.peak,
            self.elapsed,
            self.hangover,
            self.poisoning,
        ]
        .map(|v| v as i32)
    }

    pub(super) fn load(saved: [i32; 5]) -> Self {
        let [level, peak, elapsed, hangover, poisoning] = saved.map(|v| v.max(0) as u32);
        let level = level.min(LIMIT);
        let mut state = Self {
            hangover: hangover.min(10 * MINUTE),
            ..Self::default()
        };
        if level > 0 {
            state.level = level;
            state.peak = peak.clamp(level, LIMIT);
            state.elapsed = elapsed.min(PERIOD - 1);
            if state.stage() == Stage::Poisoned {
                state.poisoning = poisoning.min(PERIOD - 1);
            }
        }
        state
    }

    pub(super) fn stage(self) -> Stage {
        Stage::at(self.level)
    }

    pub(super) fn effects(self) -> Effects {
        let stage = self.stage();
        // The first decay that crosses the lower bound ends this effect,
        // even if the dose is fractional or a sip came between decay ticks.
        let remaining = if stage == Stage::Sober {
            0
        } else {
            let floor = stage.floor();
            (1 + (self.level - floor) / 100) * PERIOD - self.elapsed
        };
        Effects {
            stage,
            remaining,
            hangover: self.hangover,
        }
    }

    /// Milk or an explicit clear. Removing the previous stage during a
    /// transition must never cancel the new dose or its eventual hangover.
    pub(super) fn cure(&mut self, id: &str) {
        if id == HANGOVER {
            self.hangover = 0;
        } else if self.stage().effect() == Some(id) {
            *self = Self {
                hangover: self.hangover,
                ..Self::default()
            };
        }
    }

    #[cfg(test)]
    pub(super) fn sober_in(self) -> u32 {
        self.level.div_ceil(100) * PERIOD - self.elapsed
    }

    pub(super) fn sip(&mut self, mb: u32, strength: u32) {
        self.level = self
            .level
            .saturating_add(mb.saturating_mul(strength))
            .min(LIMIT);
        self.peak = self.peak.max(self.level);
    }

    /// Extra 50% water cost. Alternate rounding for odd costs such as idle.
    pub(super) fn extra_water(self, normal_cost: u32) -> u32 {
        if self.hangover == 0 {
            0
        } else {
            (normal_cost + self.hangover % 2) / 2
        }
    }

    /// Count online ticks only. A second episode cannot shorten a running penalty.
    /// Return true once per five consecutive seconds in the poisoning band.
    pub(super) fn tick(&mut self) -> bool {
        self.hangover = self.hangover.saturating_sub(1);
        if self.level == 0 {
            return false;
        }
        if self.stage() == Stage::Poisoned {
            self.poisoning += 1;
        }
        let hurt = self.poisoning == PERIOD;
        self.elapsed += 1;
        if self.elapsed == PERIOD {
            self.elapsed = 0;
            self.level = self.level.saturating_sub(100);
            if self.level == 0 {
                self.hangover = self.hangover.max(Stage::at(self.peak).penalty());
                self.peak = 0;
            }
        }
        if hurt || self.stage() != Stage::Poisoned {
            self.poisoning = 0;
        }
        hurt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_timers_end_exactly_at_every_band_boundary() {
        for (floor, stage) in Stage::BANDS {
            for offset in [0, 49, 100, 599] {
                let a = Alcohol::load([floor as i32 + offset, 10000, 73, 0, 0]);
                let effect = a.effects();
                assert_eq!(effect.stage, stage);
                assert_eq!(
                    Stage::by_effect(effect.stage.effect().unwrap()),
                    Some(stage)
                );
                let mut run = a;
                for remaining in (1..=effect.remaining).rev() {
                    assert_eq!(run.stage(), stage);
                    assert_eq!(run.effects().remaining, remaining);
                    run.tick();
                }
                assert!(run.stage() < stage);
            }
        }
        assert_eq!(Stage::by_effect("minecraft:poison"), None);
        assert_eq!(
            Alcohol::load([999, 1900, 9, 0, 0]).effects(),
            Effects::default()
        );
    }

    #[test]
    fn removing_an_old_stage_leaves_the_new_dose_and_hangover_intact() {
        let mut a = Alcohol::load([4000, 5100, 99, 1500, 0]);
        let snapshot = a;
        a.cure(Stage::Weak.effect().unwrap());
        a.cure("minecraft:slowness");
        assert_eq!(a, snapshot);
        a.cure(Stage::Drunk.effect().unwrap());
        assert_eq!(a.save(), [0, 0, 0, 1500, 0]);
        a.sip(250, 12);
        a.cure(HANGOVER);
        assert_eq!(a.save(), [3000, 3000, 0, 0, 0]);
    }

    #[test]
    fn volume_is_additive_even_for_partial_doses_and_clamped_at_one_hundred() {
        for (volume, strength, expected) in [(500, 5, 2500), (250, 6, 1500), (150, 12, 1800)] {
            let mut entire = Alcohol::default();
            entire.sip(volume, strength);
            assert_eq!(entire.level, expected);
            let mut split = Alcohol::default();
            for _ in 0..volume / 50 {
                split.sip(17, strength);
                split.sip(33, strength);
            }
            assert_eq!(split, entire);
        }
        let mut a = Alcohol::default();
        a.sip(u32::MAX, 12);
        assert_eq!((a.level, a.peak), (LIMIT, LIMIT));
    }

    #[test]
    fn exact_stage_boundaries_and_hangover_lengths_follow_the_episode_peak() {
        for (boundary, stage, minutes) in [
            (1000, Stage::Tipsy, 0),
            (3000, Stage::Drunk, 1),
            (5000, Stage::Weak, 3),
            (7000, Stage::Severe, 5),
            (9000, Stage::Poisoned, 10),
        ] {
            let mut a = Alcohol::default();
            a.sip(boundary - 1, 1);
            assert!(a.stage() < stage);
            a.sip(1, 1);
            assert_eq!(a.stage(), stage);
            for _ in 0..a.sober_in() - 1 {
                a.tick();
            }
            assert_eq!(a.peak, boundary);
            assert_eq!(a.hangover, 0);
            a.tick();
            assert_eq!(a.hangover, minutes * MINUTE);
            assert_eq!((a.level, a.peak), (0, 0));
            for _ in 0..a.hangover {
                a.tick();
            }
            assert_eq!(a, Alcohol::default());
        }
    }

    #[test]
    fn a_new_episode_runs_alongside_the_previous_hangover() {
        let mut a = Alcohol::load([0, 0, 0, 10 * MINUTE as i32, 0]);
        a.sip(250, 12);
        assert_eq!(a.stage(), Stage::Drunk);
        let mut extra = 0;
        for _ in 0..a.sober_in() {
            extra += a.extra_water(1);
            a.tick();
        }
        assert_eq!(extra, 1500);
        assert_eq!(a.hangover, 10 * MINUTE - 3000);
        assert!(a.effects().hangover > 0);
    }

    #[test]
    fn reloading_does_not_restart_the_damage_or_decay_interval() {
        let mut a = Alcohol::default();
        a.sip(1000, 10);
        for tick in 1..=1101 {
            if tick == 83 || tick == 200 {
                a = Alcohol::load(a.save());
            }
            assert_eq!(a.tick(), tick % 100 == 0);
            assert_eq!(a.level, LIMIT - tick / 100 * 100);
        }
        assert_eq!(a.stage(), Stage::Severe);
        assert_eq!(a.peak, LIMIT);
        for _ in 0..100 {
            assert!(!a.tick());
        }
    }

    #[test]
    fn only_drunken_shots_scatter_and_speed_is_preserved() {
        let v = [0., 0., 3.];
        let noise = [0.8, -0.5, 0.];
        assert_eq!(Stage::Tipsy.scatter(v, noise), v);
        let mild = Stage::Drunk.scatter(v, noise);
        let strong = Stage::Severe.scatter(v, noise);
        assert!(strong[0] > mild[0] && mild[0] > 0.);
        for shot in [mild, strong] {
            assert!((shot.into_iter().map(|x| x * x).sum::<f64>() - 9.).abs() < 1e-12);
        }
        assert_eq!(Stage::Poisoned.scatter([0.; 3], noise), [0.; 3]);
    }
}

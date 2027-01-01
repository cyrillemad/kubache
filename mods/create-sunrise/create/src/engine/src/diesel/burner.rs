//! The burner (`BurnerBlockEntity`, `BurnerBlock`; Copyright (c) 2023 George VI, MIT): heat from
//! a liquid fuel for the distillation tower, Create's basin and boiler (`BoilerHeater`,
//! registered in `CDGBlocks`).
//!
//! - **Power.** Kubache (owner, 2027-01-01): the valve is set by hand on a value box
//!   ([`Burner::set_power`]), 0 to 300 % in steps of 10 %, as a creative motor's speed is. In the
//!   original the shaft's speed moves it between 0 and 1 and a redstone signal opens it to
//!   `4 × power`; here neither does anything to it.
//! - **Tick.** The rest of Java's `tick` is [`Burner::step`]: the heat is `(valve + 1) × the
//!   fuel's burner multiplier`, and 1 mB burns on every tick where `(int)(tick % (10 / valve))
//!   == 0`. The step reads nothing of the world, so the engine takes it in the level's walk
//!   itself, every tick, as Java does (a turn by formula, `sim-pipeline.md` §1.1, S2.2).
//! - **Sleep.** The glue gets a turn only when the step leaves it something to do in the world
//!   ([`Effects`]): the block state's heat level and `lit` to set (`setBlockAndUpdate`, which
//!   tells the basin, the tower and the boiler above), a comparator to tell, a sound to play, its
//!   clients to tell.
//! - **Packets.** Java sends the whole block entity to clients on every millibucket burned
//!   (`sendData`); the port tells clients only what they draw from: the valve and the multiplier,
//!   when one of them changes (decision 9 of `diesel-design.md`).

use crate::fan::Heat;
use crate::tank::Fluid;

/// `SmartFluidTank(100, ...)`: the burner's tank.
pub const CAPACITY: u32 = 100;
/// The valve a burner is placed with (`valveState = 0.2f`).
pub const VALVE_PLACED: f32 = 0.2;
/// The top of the power's scale, in its steps of 10 %: a valve of 3. Every fuel reaches the
/// "superheated" heat within it.
pub const POWER_MAX: i32 = 30;

/// One burner's state: Java's fields, and what the glue last set of its block state.
#[derive(Clone, Debug, PartialEq)]
pub struct Burner {
    /// `valveState`, 0 to 3: the power set by hand.
    pub valve: f32,
    /// `heat`: -1 while it burns nothing.
    pub heat: f32,
    /// `tick`, kept to 16 bits.
    pub tick: i32,
    /// The tank: its fluid and amount (100 at most).
    pub tank: Option<(Fluid, u32)>,
    /// `multiplier`: the burner multiplier of the last fuel it held (kept while the tank is
    /// empty, as Java's field is).
    pub multiplier: f32,
    /// `ignited`, `ignitionTries`: the ignition sounds' state.
    pub ignited: bool,
    pub tries: i32,
    /// `redstoneOutput`: what a comparator reads, `heat × 6` clamped to 0..15.
    pub output: i32,
    /// The heat level and `lit` its block state has, as the glue last set or read them; None
    /// until the glue looks (a burner just placed or loaded).
    pub shown: Option<(Heat, bool)>,
    /// What the glue still has to do in the world.
    pub effects: Effects,
    /// The burner multiplier of the fluid the tank holds, as last looked up: the fluid's id and
    /// the multiplier (`FuelType.getTypeFor(...).burnerStrength()`).
    cache: Option<(&'static str, f32)>,
}

impl Default for Burner {
    fn default() -> Self {
        Burner {
            valve: VALVE_PLACED,
            heat: -1.0,
            tick: 0,
            tank: None,
            multiplier: 0.0,
            ignited: false,
            tries: 0,
            output: 0,
            shown: None,
            effects: Effects::default(),
            cache: None,
        }
    }
}

/// What a step leaves the glue to do in the world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// The block state's heat level or `lit` differs from the heat (`setBlockAndUpdate`).
    pub state: bool,
    /// `redstoneOutput` changed: comparators read it.
    pub output: bool,
    /// `FLINTANDSTEEL_USE`: an ignition try.
    pub flint: bool,
    /// `FIRE_EXTINGUISH`: an ignited burner went out.
    pub extinguish: bool,
    /// The tank burned some: the column is unsaved.
    pub drained: bool,
    /// What its clients draw from changed (the power, the multiplier, whether it burns).
    pub clients: bool,
}

impl Effects {
    /// Whether the glue has anything to do in the world (a drain only marks the column, which
    /// the engine does itself).
    pub fn any(self) -> bool {
        self.state || self.output || self.flint || self.extinguish || self.clients
    }

    fn merge(&mut self, o: Effects) {
        self.state |= o.state;
        self.output |= o.output;
        self.flint |= o.flint;
        self.extinguish |= o.extinguish;
        self.drained |= o.drained;
        self.clients |= o.clients;
    }
}

/// `calculateHeatLevel`.
pub fn heat_level(heat: f32) -> Heat {
    if heat >= 1.8 {
        Heat::Seething
    } else if heat >= 1.4 {
        Heat::Kindled
    } else if heat >= 1.2 {
        Heat::Fading
    } else if heat >= 1.0 {
        Heat::Smouldering
    } else {
        Heat::None
    }
}

/// `Mth.clamp` on floats.
fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// The heat a burner gives at `valve` and `multiplier` (0 without a fuel), as the end of Java's
/// tick leaves it; what clients draw from.
pub fn heat_of(valve: f32, multiplier: f32) -> f32 {
    if multiplier != 0.0 && valve != 0.0 {
        (valve + 1.0) * multiplier
    } else {
        -1.0
    }
}

/// The burner's kinetic part: `BurnerBlock` is a `HorizontalAxisKineticBlock`, a shaft through
/// it along its `axis`; it adds no stress (`CDGBlocks` registers no impact for it).
pub fn part(s: &crate::parts::StateInfo) -> Option<crate::kinetics::Part> {
    Some(crate::kinetics::Part::shaft(s.axis?))
}

impl Burner {
    /// The burner multiplier of `fluid` (`FuelType.getTypeFor(...).burnerStrength()`), cached by
    /// the fluid until the fuels are read again ([`Burner::forget_fuel`]).
    fn multiplier_of(&mut self, fluid: Fluid) -> f32 {
        let id = fluid.id();
        if let Some((f, m)) = self.cache
            && f == id
        {
            return m;
        }
        let m = super::fuel::fuels().of(id).burner_multiplier;
        self.cache = Some((id, m));
        m
    }

    /// The fuels were read again: the multiplier is looked up again.
    pub fn forget_fuel(&mut self) {
        self.cache = None;
    }

    /// The multiplier the fuels give a burner holding `fluid`; for tests and the client.
    #[cfg(test)]
    pub(crate) fn knowing(mut self, fluid: Fluid, multiplier: f32) -> Burner {
        self.cache = Some((fluid.id(), multiplier));
        self
    }

    /// The power set by hand, in steps of 10 %.
    pub fn power(&self) -> i32 {
        (self.valve * 10.0).round() as i32
    }

    /// Sets the power, in steps of 10 % within 0 to [`POWER_MAX`]. True when it changed; its
    /// clients are told then.
    pub fn set_power(&mut self, power: i32) -> bool {
        let valve = power.clamp(0, POWER_MAX) as f32 / 10.0;
        let changed = self.valve != valve;
        self.valve = valve;
        if changed {
            self.effects.clients = true;
        }
        changed
    }

    /// One server tick of `BurnerBlockEntity.tick`: Java's fields move as they do there; what it
    /// would do in the world is added to [`Burner::effects`].
    pub fn step(&mut self) -> Effects {
        let mut fx = Effects::default();
        let before = (self.multiplier, self.heat > 0.0);
        self.tick = (self.tick + 1) & 0xFFFF;
        let mut valid = self.tank.is_some();
        if let Some((fluid, _)) = self.tank {
            self.multiplier = self.multiplier_of(fluid);
        }
        if self.multiplier == 0.0 {
            valid = false;
        }
        if self.valve == 0.0 || !valid {
            self.heat = -1.0;
            if self.ignited {
                fx.extinguish = true;
            }
            self.ignited = false;
            self.tries = 0;
        }
        if valid && self.valve != 0.0 {
            self.heat = (self.valve + 1.0) * self.multiplier;
            if self.tick % 5 == 0 && !self.ignited {
                fx.flint = true;
                self.tries += 1;
                if self.tries > 4 {
                    self.ignited = true;
                }
            }
            // `(int)(tick % (10 / valveOrRedstoneState)) == 0`, in Java's floats.
            let every = 10.0 / self.valve;
            if ((self.tick as f32) % every) as i32 == 0 {
                fx.drained = self.burn(1);
            }
        }
        let want = (heat_level(self.heat), self.heat > 0.0);
        if self.shown != Some(want) {
            fx.state = true;
        }
        let output = clamp(self.heat * 6.0, 0.0, 15.0) as i32;
        if output != self.output {
            self.output = output;
            fx.output = true;
        }
        if before != (self.multiplier, self.heat > 0.0) {
            fx.clients = true;
        }
        self.effects.merge(fx);
        fx
    }

    /// `tank.drain(amount, EXECUTE)`: whether anything came out.
    fn burn(&mut self, amount: u32) -> bool {
        let Some((fluid, have)) = self.tank else {
            return false;
        };
        let left = have.saturating_sub(amount);
        self.tank = (left > 0).then_some((fluid, left));
        true
    }

    /// The walk's question ([`super::Diesel::turn`]): takes its step, and answers
    /// whether the glue has work in the world this tick, and whether the tank burned (the walk
    /// marks the column unsaved itself). With `sleep` off the glue gets every turn (it then only
    /// applies what the step left, as with sleep).
    pub fn busy(&mut self, sleep: bool) -> (bool, bool) {
        self.step();
        let drained = std::mem::take(&mut self.effects.drained);
        (!sleep || self.effects.any(), drained)
    }

    /// What the glue has to do, taken.
    pub fn take_effects(&mut self) -> Effects {
        std::mem::take(&mut self.effects)
    }

    /// `BoilerHeater` for the burner (`CDGBlocks`): `lit ? Math.min(2, heat) : -1`, as the boiler
    /// counts it ([`crate::steam`]'s levels). Create adds a heater's float heat into its int
    /// `activeHeat` (`BoilerData.updateTemperature`: `activeHeat += heat` truncates), takes 0 as
    /// passive and skips -1; a heat between 0 and 1 adds nothing and is not passive: skipped too.
    /// `lit` is its block state's, as the glue last set it.
    pub fn boiler_heat(&self) -> Option<i32> {
        let lit = self.shown.is_some_and(|s| s.1);
        if !lit {
            return Some(crate::steam::NO_HEAT);
        }
        let h = self.heat.min(2.0);
        if h < 1.0 {
            return Some(crate::steam::NO_HEAT);
        }
        Some(h as i32)
    }

    /// Writes the tank, telling no one: what it burns is read by its next step anyway.
    pub fn set_tank(&mut self, fluid: Option<(Fluid, u32)>) {
        self.tank = fluid;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fluid(id: &str) -> Fluid {
        Fluid::of_registry_id(id).unwrap()
    }

    /// A burner holding `n` mB of `id`, whose burner multiplier is `m` (`fuel_type/*.json`:
    /// diesel 0.6, gasoline 1.1, plant oil 0.5).
    fn holding(id: &str, n: u32, m: f32) -> Burner {
        Burner {
            tank: Some((fluid(id), n)),
            ..Burner::default()
        }
        .knowing(fluid(id), m)
    }

    const DIESEL: &str = "createdieselgenerators:diesel";
    const GASOLINE: &str = "createdieselgenerators:gasoline";
    const PLANT_OIL: &str = "createdieselgenerators:plant_oil";

    #[test]
    fn the_heat_levels_are_java_s() {
        assert_eq!(heat_level(-1.0), Heat::None);
        assert_eq!(heat_level(0.99), Heat::None);
        assert_eq!(heat_level(1.0), Heat::Smouldering);
        assert_eq!(heat_level(1.2), Heat::Fading);
        assert_eq!(heat_level(1.4), Heat::Kindled);
        assert_eq!(heat_level(1.8), Heat::Seething);
    }

    /// The design's numbers: an open valve gives diesel 1.2 (fading: Create's
    /// "heated" for a basin), gasoline 2.2 (seething), plant oil 1.0 (smouldering: no heat for a
    /// recipe); 1 mB every 10 ticks.
    #[test]
    fn an_open_valve_heats_by_the_fuel_and_burns_two_millibuckets_a_second() {
        for (id, m, heat, level) in [
            (DIESEL, 0.6, 1.2, Heat::Fading),
            (GASOLINE, 1.1, 2.2, Heat::Seething),
            (PLANT_OIL, 0.5, 1.0, Heat::Smouldering),
        ] {
            let mut b = holding(id, 100, m);
            b.valve = 1.0;
            for _ in 0..200 {
                b.step();
            }
            assert!((b.heat - heat).abs() < 1e-5, "{id}: {}", b.heat);
            assert_eq!(heat_level(b.heat), level, "{id}");
            assert_eq!(b.heat, heat_of(b.valve, m));
            // 200 ticks at 1 mB per 10.
            assert_eq!(b.tank, Some((fluid(id), 80)), "{id}");
            assert!(b.ignited);
        }
    }

    /// The power each fuel needs for a tower's "heated" and "superheated", in steps of 10 %.
    #[test]
    fn the_power_set_by_hand_reaches_both_heats_with_every_fuel() {
        for (id, m, kindled, seething) in [
            (GASOLINE, 1.1, 3, 7),
            ("createdieselgenerators:ethanol", 0.9, 6, 10),
            (DIESEL, 0.6, 14, 20),
            ("createdieselgenerators:biodiesel", 0.5, 18, 26),
            (PLANT_OIL, 0.5, 18, 26),
        ] {
            let level = |power: i32| {
                let mut b = holding(id, 100, m);
                b.set_power(power);
                b.step();
                heat_level(b.heat)
            };
            assert_ne!(level(kindled - 1), Heat::Kindled, "{id}");
            assert_eq!(level(kindled), Heat::Kindled, "{id}");
            assert_eq!(level(seething - 1), Heat::Kindled, "{id}");
            assert_eq!(level(seething), Heat::Seething, "{id}");
        }
    }

    #[test]
    fn the_power_is_kept_within_its_scale_and_burns_by_it() {
        let mut b = holding(DIESEL, 100, 0.6);
        assert_eq!(b.power(), 2);
        for power in 0..=POWER_MAX {
            b.set_power(power);
            assert_eq!(b.power(), power);
        }
        assert!(!b.set_power(POWER_MAX + 5), "already at the top");
        assert_eq!(b.power(), POWER_MAX);
        // 300 %: 0.3 mB a tick.
        for _ in 0..100 {
            b.step();
        }
        let left = b.tank.unwrap().1;
        assert!((69..=71).contains(&left), "{left}");
        // Off: no heat and nothing burnt, though fuel is there.
        assert!(b.set_power(-3));
        assert_eq!(b.power(), 0);
        for _ in 0..100 {
            b.step();
        }
        assert_eq!(b.heat, -1.0);
        assert_eq!(b.tank.unwrap().1, left);
    }

    #[test]
    fn an_empty_tank_puts_it_out_once_with_a_sound() {
        let mut b = holding(GASOLINE, 3, 1.1);
        b.valve = 1.0;
        let (mut flints, mut out) = (0, 0);
        for _ in 0..60 {
            let fx = b.step();
            flints += u32::from(fx.flint);
            out += u32::from(fx.extinguish);
        }
        // 5 tries, then ignited; the 3 mB last 30 ticks.
        assert_eq!(flints, 5);
        assert_eq!(out, 1);
        assert_eq!(b.tank, None);
        assert_eq!(b.heat, -1.0);
        assert_eq!(b.output, 0);
    }

    #[test]
    fn water_is_no_fuel() {
        let mut b = holding("minecraft:water", 100, 0.0);
        b.valve = 1.0;
        for _ in 0..50 {
            b.step();
        }
        assert_eq!(b.heat, -1.0);
        assert_eq!(b.tank.unwrap().1, 100);
    }

    #[test]
    fn the_boiler_counts_the_heat_as_create_s_int_sum_does() {
        let b = |heat: f32, lit: bool| Burner {
            heat,
            shown: Some((heat_level(heat), lit)),
            ..Burner::default()
        };
        assert_eq!(b(1.2, true).boiler_heat(), Some(1));
        assert_eq!(b(2.2, true).boiler_heat(), Some(2));
        assert_eq!(b(5.4, true).boiler_heat(), Some(2));
        assert_eq!(b(0.6, true).boiler_heat(), Some(-1));
        assert_eq!(b(1.2, false).boiler_heat(), Some(-1));
    }

    /// The walk's turn by formula hands the glue only the ticks with work in the world; the
    /// fields are the same tick by tick as with every turn given (sleep off), and every event
    /// (the power, fuel) is seen.
    #[test]
    fn asleep_or_not_the_burner_is_the_same_every_tick_and_mostly_asleep() {
        let start = holding(DIESEL, 60, 0.6);
        let (mut on, mut off) = (start.clone(), start);
        let (mut slept, mut ran) = (0, 0);
        for t in 0..900 {
            if let Some(power) = match t {
                100 => Some(14),
                200 => Some(30),
                350 => Some(0),
                500 => Some(20),
                _ => None,
            } {
                on.set_power(power);
                off.set_power(power);
            }
            if t == 700 {
                // Refilled by a pipe.
                on.set_tank(Some((fluid(DIESEL), 100)));
                off.set_tank(Some((fluid(DIESEL), 100)));
            }
            let (busy_on, drained_on) = on.busy(true);
            let (busy_off, drained_off) = off.busy(false);
            assert!(busy_off);
            assert_eq!(drained_on, drained_off, "tick {t}");
            let b = off.take_effects();
            off.shown = Some((heat_level(off.heat), off.heat > 0.0));
            if busy_on {
                let a = on.take_effects();
                on.shown = Some((heat_level(on.heat), on.heat > 0.0));
                assert_eq!((a.state, a.output), (b.state, b.output), "tick {t}");
                ran += 1;
            } else {
                // Asleep: the turn it skipped had nothing to do in the world.
                assert!(!b.any(), "tick {t}: {b:?}");
                slept += 1;
            }
            assert_eq!(on, off, "tick {t}");
        }
        assert!(slept > ran * 3, "{slept} asleep, {ran} awake");
    }
}

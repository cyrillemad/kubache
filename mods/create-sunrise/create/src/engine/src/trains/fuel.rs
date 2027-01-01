//! A train's fuel (`Train.fuelTicks`, `Train.burnFuel`) and the speeds it gives
//! (`maxSpeed`, `maxTurnSpeed`, `acceleration`): a train with fuel left runs at the speeds of its
//! fuel's tier; one without stands, or with fuel not required runs at the standard speeds
//! (Create's unfuelled train). A train burns a tick of fuel each tick it is driven or navigates;
//! with none left it takes a portion ([`PORTION`] mB) of the best fuel any of its carriages
//! holds, the front carriage's on a tie (the back one's while it runs backwards).
//!
//! Kubache (owner's decisions, 16.12.2026, DIESEL-00 §5): trains run on liquid fuel alone, burnt
//! from the copper fluid tanks of their carriages; the fuels are tiers, from the worst (lava, 1)
//! to the best (diesel, 5), each with its speeds ([`Speeds::tiers`], `trains.cfg`) and the ticks
//! a portion of it burns ([`FluidFuels`], `train_fuels.cfg`). Until the oil fuels come, lava alone
//! burns: 14 m/s, 7 in turns, 0.75 m/s², 200 ticks a portion (a bucket's worth for 2000 ticks).
//! Create's own behaviour (an unfuelled train at the standard speeds) is `fuelRequired = false`.
//!
//! Where a carriage's fuel comes from is a [`FuelSource`]'s business: the glue's reads the
//! carriage's tanks.

use super::train::Train;

/// `trainStats` or a fuel tier's stats: top speed and turning top speed in m/s, acceleration in
/// m/s².
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub top_speed: f64,
    pub turning_top_speed: f64,
    pub acceleration: f64,
}

/// How many fuel tiers there are (1 to `TIERS`; 0 is no fuel).
pub const TIERS: usize = 5;

/// What a train burns at a time: 100 mB of one fuel (as the distillation's ingredients).
pub const PORTION: u32 = 100;

/// The server's train speeds (`CTrains`): an unfuelled train's (`trainStats`), each fuel tier's,
/// and whether a train needs fuel to run at all (`fuelRequired`, Kubache's: without fuel its top
/// speeds are 0 and it brakes using its last tier).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speeds {
    pub standard: Stats,
    /// Tier 1 to [`TIERS`], the worst first.
    pub tiers: [Stats; TIERS],
    pub required: bool,
}

const fn stats(top_speed: f64, turning_top_speed: f64, acceleration: f64) -> Stats {
    Stats {
        top_speed,
        turning_top_speed,
        acceleration,
    }
}

impl Speeds {
    /// Untouched settings written before the speed rebalance.
    const ALPHA_19: Speeds = Speeds {
        standard: stats(28.0, 14.0, 3.0),
        tiers: [
            stats(20.0, 10.0, 1.5),
            stats(28.0, 14.0, 3.0),
            stats(36.0, 18.0, 3.5),
            stats(40.0, 20.0, 4.0),
            stats(48.0, 24.0, 4.5),
        ],
        required: true,
    };

    /// Reduced traction and top speed, with independent service braking.
    pub const KUBACHE: Speeds = Speeds {
        standard: stats(19.6, 9.8, 1.5),
        tiers: [
            stats(14.0, 7.0, 0.75),
            stats(19.6, 9.8, 1.5),
            stats(25.2, 12.6, 1.75),
            stats(28.0, 14.0, 2.0),
            stats(33.6, 16.8, 2.25),
        ],
        required: true,
    };

    /// The stats of fuel tier `tier` (1 to [`TIERS`]; a tier out of range is the nearest, so a
    /// save's fuel from before the tiers, tier 0, burns as lava).
    pub fn tier(&self, tier: u8) -> Stats {
        self.tiers[usize::from(tier).clamp(1, TIERS) - 1]
    }
}

impl Default for Speeds {
    /// Create's defaults: 28 m/s, 14 m/s in turns, 3 m/s²; any fuel 40, 20 and 3 (`poweredTrain`);
    /// fuel optional.
    fn default() -> Speeds {
        Speeds {
            standard: stats(28.0, 14.0, 3.0),
            tiers: [stats(40.0, 20.0, 3.0); TIERS],
            required: false,
        }
    }
}

/// A train out of fuel (not saved): it wanted fuel (driven or navigating) and found none, and
/// whether its owner was told (`create.train.status.out_of_fuel`, once until it has fuel again).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FuelOut {
    pub wanting: bool,
    pub said: bool,
}

/// The server's train settings (`trains.cfg`): the speeds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub speeds: Speeds,
}

impl Default for Settings {
    /// Kubache's: liquid-fuel trains ([`Speeds::KUBACHE`]).
    fn default() -> Settings {
        Settings {
            speeds: Speeds::KUBACHE,
        }
    }
}

/// The settings file the server reads, written with the defaults when missing.
pub const DEFAULT_FILE: &str = "\
# Create train settings (server side). Read when the world opens. Delete this file to get the
# defaults back.
#
# Kubache: trains run on liquid fuel burnt from the copper fluid tanks (create:fluid_tank) on
# their carriages. Each fuel is a tier (train_fuels.cfg); a train runs at its fuel's tier's
# speeds and burns the best fuel it carries first. Lava is tier 1, the worst.
#
# Whether a train needs fuel to move. Without fuel it stands; one that runs out brakes to a
# stop and tells its owner. Create's own behaviour: fuelRequired = false.
fuelRequired = true
#
# Trains without fuel (only used when fuelRequired = false):
trainTopSpeed = 19.6            # m/s
trainTurningTopSpeed = 9.8      # m/s
trainAcceleration = 1.5         # m/s^2
#
# Each fuel tier: top speed, top speed in turns (m/s), acceleration (m/s^2).
tier1TopSpeed = 14              # lava
tier1TurningTopSpeed = 7
tier1Acceleration = 0.75
tier2TopSpeed = 19.6            # vegetable oil
tier2TurningTopSpeed = 9.8
tier2Acceleration = 1.5
tier3TopSpeed = 25.2            # biodiesel
tier3TurningTopSpeed = 12.6
tier3Acceleration = 1.75
tier4TopSpeed = 28              # gasoline
tier4TurningTopSpeed = 14
tier4Acceleration = 2
tier5TopSpeed = 33.6            # diesel
tier5TurningTopSpeed = 16.8
tier5Acceleration = 2.25
";

/// The fuel list the server reads, written with these when missing.
pub const DEFAULT_FUEL_FILE: &str = "\
# What trains burn (server side): liquids in the copper fluid tanks (create:fluid_tank) on their
# carriages. Read when the world opens. Delete this file to get the defaults back.
#
#   <fluid id> = <tier>, <ticks per 100 mB>
#
# The tier (1 to 5) gives the speeds in trains.cfg. A train burns 100 mB at a time, of the best
# tier any carriage holds (the front carriage's on a tie); less than 100 mB left burns for its
# share. Liquids not listed (water, milk) are left alone.
# Kubache: lava only until the oil fuels come; 1000 mB (a bucket) lasts 2000 ticks, 100 seconds,
# 1.4 km at full speed.
minecraft:lava = 1, 200
";

/// A line of a settings file that was not understood, by its 1-based number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadLine {
    pub line: usize,
    pub why: &'static str,
}

/// `key = value` lines, `#` comments: each line's number, key and value.
fn lines(text: &str) -> impl Iterator<Item = (usize, Result<(&str, &str), &'static str>)> {
    text.lines().enumerate().filter_map(|(i, raw)| {
        let line = raw.split('#').next().unwrap_or_default().trim();
        (!line.is_empty()).then(|| {
            let kv = line
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim()))
                .ok_or("no `=`");
            (i + 1, kv)
        })
    })
}

/// The tier and stat a `tier<N><Stat>` key names, or a key of the files before the tiers
/// (`poweredTrain<Stat>`, lava's numbers: tier 1).
fn tier_key(key: &str) -> Option<(usize, &str)> {
    if let Some(stat) = key.strip_prefix("poweredTrain") {
        return Some((1, stat));
    }
    let rest = key.strip_prefix("tier")?;
    let digit = rest.chars().next()?.to_digit(10)? as usize;
    (1..=TIERS).contains(&digit).then(|| (digit, &rest[1..]))
}

impl Settings {
    /// Reads a settings file. A bad line is skipped (its key keeps the default) and reported.
    /// Every speed is at least 0 (`ConfigFloat`'s min). The keys of the files before the tiers
    /// still read: `poweredTrain*` as tier 1, and `fuelMode` is left alone (trains burn liquids
    /// alone now).
    pub fn parse(text: &str) -> (Settings, Vec<BadLine>) {
        let mut s = Settings::default();
        let mut bad = Vec::new();
        for (line, kv) in lines(text) {
            let fail = |why| BadLine { line, why };
            let (key, value) = match kv {
                Ok(kv) => kv,
                Err(why) => {
                    bad.push(fail(why));
                    continue;
                }
            };
            let sp = &mut s.speeds;
            let slot = match key {
                "fuelRequired" => {
                    match value {
                        "true" => sp.required = true,
                        "false" => sp.required = false,
                        _ => bad.push(fail("not `true` or `false`")),
                    }
                    continue;
                }
                "fuelMode" => continue,
                "trainTopSpeed" => &mut sp.standard.top_speed,
                "trainTurningTopSpeed" => &mut sp.standard.turning_top_speed,
                "trainAcceleration" => &mut sp.standard.acceleration,
                _ => {
                    let tier = tier_key(key).and_then(|(n, stat)| {
                        let t = &mut sp.tiers[n - 1];
                        match stat {
                            "TopSpeed" => Some(&mut t.top_speed),
                            "TurningTopSpeed" => Some(&mut t.turning_top_speed),
                            "Acceleration" => Some(&mut t.acceleration),
                            _ => None,
                        }
                    });
                    match tier {
                        Some(slot) => slot,
                        None => {
                            bad.push(fail("unknown key"));
                            continue;
                        }
                    }
                }
            };
            match value.parse::<f64>() {
                Ok(v) if v.is_finite() && v >= 0.0 => *slot = v,
                _ => bad.push(fail("not a number of at least 0")),
            }
        }
        (s, bad)
    }

    /// Recognizes the full Alpha 19 tier table as well as a file written
    /// before the tiers (it has `poweredTrain*` or `fuelMode` lines and no `tier*` line) with
    /// the numbers of before the lava trains (Create's, fuel not required), the first lava
    /// numbers (18 / 10 / 2) or the lava buckets' (20 / 10 / 1.5), fuel required. It is written
    /// again with today's; one with any value of its own is kept.
    pub fn is_old_default(text: &str) -> bool {
        let (s, bad) = Settings::parse(text);
        let keys: Vec<&str> = lines(text)
            .filter_map(|(_, kv)| kv.ok().map(|(k, _)| k))
            .collect();
        let has = |key: &str| keys.contains(&key);
        // Require the complete old file, including its keys in the original order.
        // Leave partial configs, duplicate keys and operator overrides alone.
        if bad.is_empty()
            && s.speeds == Speeds::ALPHA_19
            && keys
                .iter()
                .copied()
                .eq(lines(DEFAULT_FILE).filter_map(|(_, kv)| kv.ok().map(|(k, _)| k)))
        {
            return true;
        }
        let mode = lines(text)
            .find_map(|(_, kv)| kv.ok().filter(|(k, _)| *k == "fuelMode").map(|(_, v)| v));
        let before_tiers = keys.iter().all(|k| !k.starts_with("tier"))
            && keys
                .iter()
                .any(|k| k.starts_with("poweredTrain") || *k == "fuelMode");
        let powered = s.speeds.tiers[0];
        let standard = s.speeds.standard == Speeds::default().standard;
        let rest_default = s.speeds.tiers[1..] == Speeds::KUBACHE.tiers[1..];
        let before_lava = !has("fuelRequired")
            && powered == stats(40.0, 20.0, 3.0)
            && mode.is_none_or(|m| m == "furnace");
        let lava = s.speeds.required
            && mode.is_none_or(|m| m == "list")
            && (powered == stats(18.0, 10.0, 2.0) || powered == stats(20.0, 10.0, 1.5));
        bad.is_empty() && before_tiers && standard && rest_default && (before_lava || lava)
    }
}

/// One fuel of the list: its fluid id, tier and the ticks a portion ([`PORTION`] mB) burns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidFuel {
    pub fluid: String,
    pub tier: u8,
    pub ticks: u32,
}

/// The trains' fuels (`train_fuels.cfg`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidFuels {
    pub fuels: Vec<FluidFuel>,
}

impl Default for FluidFuels {
    /// Lava: tier 1, 200 ticks a portion.
    fn default() -> FluidFuels {
        FluidFuels::parse(DEFAULT_FUEL_FILE).0
    }
}

impl FluidFuels {
    /// Reads a fuel list: `<fluid id> = <tier>, <ticks per 100 mB>` lines. A bad line is
    /// skipped and reported; a later line for the same fluid wins. A tier of 0 or ticks of 0
    /// leave the fluid unburnt.
    pub fn parse(text: &str) -> (FluidFuels, Vec<BadLine>) {
        let mut fuels: Vec<FluidFuel> = Vec::new();
        let mut bad = Vec::new();
        for (line, kv) in lines(text) {
            let fail = |why| BadLine { line, why };
            let (id, value) = match kv {
                Ok(kv) => kv,
                Err(why) => {
                    bad.push(fail(why));
                    continue;
                }
            };
            if !id.contains(':') || id.contains(char::is_whitespace) {
                bad.push(fail("not a fluid id (namespace:name)"));
                continue;
            }
            let Some((tier, ticks)) = value.split_once(',') else {
                bad.push(fail("not `<tier>, <ticks per 100 mB>`"));
                continue;
            };
            let Ok(tier) = tier.trim().parse::<u8>() else {
                bad.push(fail("the tier is not a whole number"));
                continue;
            };
            if usize::from(tier) > TIERS {
                bad.push(fail("the tier is past 5"));
                continue;
            }
            let Ok(ticks) = ticks.trim().parse::<u32>() else {
                bad.push(fail("the ticks are not a whole number"));
                continue;
            };
            fuels.retain(|f| f.fluid != id);
            if tier > 0 && ticks > 0 {
                fuels.push(FluidFuel {
                    fluid: id.to_owned(),
                    tier,
                    ticks,
                });
            }
        }
        (FluidFuels { fuels }, bad)
    }

    /// Whether a fuel list is an older version's untouched one: the item lists before the
    /// liquid fuels (coal and charcoal 1600 with a lava bucket 20000, or a lava bucket alone for
    /// 3600 or 2000 ticks). It is written again with today's.
    pub fn is_old_default(text: &str) -> bool {
        let mut items = Vec::new();
        for (_, kv) in lines(text) {
            let Ok((id, ticks)) = kv else {
                return false;
            };
            let Ok(t) = ticks.parse::<u32>() else {
                return false;
            };
            items.push((id, t));
        }
        items.sort_unstable();
        items
            == [
                ("minecraft:charcoal", 1600),
                ("minecraft:coal", 1600),
                ("minecraft:lava_bucket", 20000),
            ]
            || items == [("minecraft:lava_bucket", 3600)]
            || items == [("minecraft:lava_bucket", 2000)]
    }

    /// The tier and the ticks a portion of fluid `id` burns; None for a fluid that is no fuel.
    pub fn get(&self, id: &str) -> Option<(u8, u32)> {
        self.fuels
            .iter()
            .find(|f| f.fluid == id)
            .map(|f| (f.tier, f.ticks))
    }
}

/// How much of a fuel a portion takes from `have` mB of it, and the ticks that burns at `ticks`
/// a full portion: [`PORTION`] mB, or what is left burning for its share (at least a tick).
pub fn portion(have: u32, ticks: u32) -> (u32, u32) {
    let take = have.min(PORTION);
    if take == 0 || ticks == 0 {
        return (0, 0);
    }
    let burns = (u64::from(ticks) * u64::from(take) / u64::from(PORTION)).max(1);
    (take, u32::try_from(burns).unwrap_or(u32::MAX))
}

/// A portion of fuel taken: the ticks it burns and its tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Portion {
    pub ticks: u32,
    pub tier: u8,
}

/// Where a train's fuel comes from, carriage by carriage.
///
/// A train out of fuel looks for more each tick it runs (`burnFuel`): it asks every carriage the
/// best tier it holds ([`FuelSource::best`]), then takes a portion from the carriage with the
/// best. One that found none sleeps ([`FuelSource::found_none`]) until its source says something
/// it reads may have changed ([`FuelSource::asleep`] false again), so an unfuelled train does not
/// search its carriages every tick. A source that cannot tell keeps the defaults: never asleep.
pub trait FuelSource {
    /// The best fuel tier carriage `car` of train `train` holds, without taking any; None when
    /// it holds none.
    fn best(&mut self, train: u32, car: usize) -> Option<u8>;

    /// Takes a portion of fuel of tier `tier` from carriage `car`: what it burns, None when it
    /// holds none of that tier.
    fn burn(&mut self, train: u32, car: usize, tier: u8) -> Option<Portion>;

    /// Whether train `train`, which found no fuel in any carriage, may skip looking again:
    /// nothing it would read changed since.
    fn asleep(&mut self, _train: u32) -> bool {
        false
    }

    /// Train `train` looked in every carriage and found no fuel.
    fn found_none(&mut self, _train: u32) {}
}

/// A source with no fuel anywhere: every train runs at the standard speeds once its own fuel
/// is out, or stands where fuel is required.
pub struct NoFuel;

impl FuelSource for NoFuel {
    fn best(&mut self, _: u32, _: usize) -> Option<u8> {
        None
    }

    fn burn(&mut self, _: u32, _: usize, _: u8) -> Option<Portion> {
        None
    }
}

impl Train {
    fn stats(&self, s: &Speeds) -> Stats {
        if self.fuel_ticks > 0 {
            s.tier(self.fuel_tier)
        } else if s.required {
            // No fuel, none to be had: it stands, keeping its braking tier.
            Stats {
                top_speed: 0.0,
                turning_top_speed: 0.0,
                acceleration: s.tier(self.fuel_tier).acceleration,
            }
        } else {
            s.standard
        }
    }

    /// `maxSpeed`: its top speed in blocks a tick.
    pub fn max_speed(&self, s: &Speeds) -> f64 {
        self.stats(s).top_speed / 20.0
    }

    /// `maxTurnSpeed`: its top speed in a turn, in blocks a tick.
    pub fn max_turn_speed(&self, s: &Speeds) -> f64 {
        self.stats(s).turning_top_speed / 20.0
    }

    /// `acceleration`: in blocks a tick, a tick.
    pub fn acceleration(&self, s: &Speeds) -> f64 {
        self.stats(s).acceleration / 400.0
    }

    /// The fuel-required profile doubles service braking without changing traction.
    /// Losing power preserves the last tier's brakes. Standard Create stays unchanged.
    pub fn deceleration(&self, s: &Speeds) -> f64 {
        self.acceleration(s) * if s.required { 2.0 } else { 1.0 }
    }

    /// `burnFuel`: a tick of its fuel burns; with none left it takes a portion of the best fuel
    /// any carriage holds (on a tie the first carriage holding it, from its back while it runs
    /// backwards), which burns from the next tick on. One that found none looks again only once
    /// `fuel` is no longer [`asleep`](FuelSource::asleep) for it.
    pub fn burn_fuel(&mut self, me: u32, fuel: &mut dyn FuelSource) {
        if self.fuel_ticks > 0 {
            self.fuel_ticks -= 1;
            return;
        }
        if fuel.asleep(me) {
            self.fuel_out.wanting = true;
            return;
        }
        let n = self.carriages.len();
        let back_first = self.speed < 0.0;
        let mut pick: Option<(u8, usize)> = None;
        for k in 0..n {
            let car = if back_first { n - 1 - k } else { k };
            if let Some(tier) = fuel.best(me, car).filter(|t| *t > 0)
                && pick.is_none_or(|(best, _)| tier > best)
            {
                pick = Some((tier, car));
            }
        }
        if let Some((tier, car)) = pick
            && let Some(p) = fuel.burn(me, car, tier).filter(|p| p.ticks > 0)
        {
            self.fuel_ticks = self.fuel_ticks.saturating_add(p.ticks);
            self.fuel_tier = p.tier;
            self.fuel_out = FuelOut::default();
            return;
        }
        self.fuel_out.wanting = true;
        fuel.found_none(me);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Carriages each with tanks of `(tier, mB)`, burnt a portion at a time at 200 ticks a
    /// portion per tier step (tier 1 200, tier 5 1000); the carriages asked to burn, in order.
    struct Tanks {
        cars: Vec<Vec<(u8, u32)>>,
        burnt: Vec<usize>,
        asked: usize,
    }

    impl Tanks {
        fn new(cars: Vec<Vec<(u8, u32)>>) -> Tanks {
            Tanks {
                cars,
                burnt: Vec::new(),
                asked: 0,
            }
        }
        fn left(&self) -> Vec<Vec<u32>> {
            self.cars
                .iter()
                .map(|c| c.iter().map(|t| t.1).collect())
                .collect()
        }
    }

    impl FuelSource for Tanks {
        fn best(&mut self, _: u32, car: usize) -> Option<u8> {
            self.asked += 1;
            self.cars
                .get(car)?
                .iter()
                .filter(|t| t.1 > 0)
                .map(|t| t.0)
                .max()
        }
        fn burn(&mut self, _: u32, car: usize, tier: u8) -> Option<Portion> {
            let tank = self
                .cars
                .get_mut(car)?
                .iter_mut()
                .find(|t| t.0 == tier && t.1 > 0)?;
            let (take, ticks) = portion(tank.1, 200 * u32::from(tier));
            tank.1 -= take;
            self.burnt.push(car);
            Some(Portion { ticks, tier })
        }
    }

    fn one_car() -> (crate::trains::Railway, usize) {
        let mut r = crate::trains::test_support::straight(30);
        r.ensure(std::iter::once((
            0,
            &crate::track_curves::Curves::default(),
        )));
        let a = crate::trains::test_support::assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        (r, a)
    }

    #[test]
    fn a_lava_portion_gives_lava_speeds_and_a_bucket_lasts_2000_ticks() {
        let (mut r, a) = one_car();
        let s = Speeds::KUBACHE;
        let t = &mut r.trains[a].train;
        assert_eq!(t.max_speed(&s), 0.0, "no fuel: it stands");
        let fuels = FluidFuels::default();
        let (tier, ticks) = fuels.get("minecraft:lava").unwrap();
        assert_eq!((tier, ticks), (1, 200));
        // A bucket's worth, 1000 mB, is ten portions of 200 ticks.
        let mut src = Tanks::new(vec![vec![(tier, 1000)]]);
        let mut burnt = 0u32;
        for _ in 0..3000 {
            t.burn_fuel(1, &mut src);
            if t.fuel_ticks > 0 {
                burnt += 1;
            }
        }
        assert_eq!(src.left(), vec![vec![0]]);
        assert_eq!(src.burnt.len(), 10);
        // Each portion burns its 200 ticks; the tick a portion is taken it does not burn yet.
        assert!((1990..=2000).contains(&burnt), "{burnt}");
        t.fuel_ticks = 1;
        assert_eq!(
            (t.max_speed(&s), t.max_turn_speed(&s), t.acceleration(&s)),
            (0.7, 0.35, 0.75 / 400.0)
        );
    }

    /// The best of what the whole train carries burns first: diesel in the back carriage before
    /// lava in the front one; on a tie the front carriage's, the back one's when running back.
    #[test]
    fn the_best_fuel_of_the_whole_train_burns_first_and_a_tie_goes_to_the_front() {
        use crate::trains::test_support::{assemble, straight};
        let mut r = straight(100);
        r.ensure(std::iter::once((
            0,
            &crate::track_curves::Curves::default(),
        )));
        let a = assemble(
            &mut r,
            &[[20, 64, 0], [15, 64, 0], [10, 64, 0]],
            [1.0, 0.0, 0.0],
        );
        let s = Speeds::KUBACHE;
        let t = &mut r.trains[a].train;
        assert_eq!(t.carriages.len(), 3);
        let mut src = Tanks::new(vec![vec![(1, 1000)], vec![], vec![(5, 150)]]);
        t.burn_fuel(1, &mut src);
        assert_eq!(
            (t.fuel_ticks, t.fuel_tier, &src.burnt[..]),
            (1000, 5, &[2][..])
        );
        assert_eq!(t.max_speed(&s), 33.6 / 20.0);
        // With fuel left a tick burns and nothing is asked.
        let asked = src.asked;
        t.burn_fuel(1, &mut src);
        assert_eq!((t.fuel_ticks, src.asked), (999, asked));
        // The diesel's last 50 mB burn for their share; then lava, and the speed drops.
        t.fuel_ticks = 0;
        t.burn_fuel(1, &mut src);
        assert_eq!((t.fuel_ticks, t.fuel_tier), (500, 5));
        t.fuel_ticks = 0;
        t.burn_fuel(1, &mut src);
        assert_eq!(
            (t.fuel_ticks, t.fuel_tier, src.burnt.last()),
            (200, 1, Some(&0))
        );
        assert_eq!(t.max_speed(&s), 14.0 / 20.0);
        // A tie: the front carriage's forward, the back carriage's backwards.
        let mut tie = Tanks::new(vec![vec![(1, 500)], vec![(1, 500)], vec![(1, 500)]]);
        t.fuel_ticks = 0;
        t.burn_fuel(1, &mut tie);
        assert_eq!(tie.burnt, [0]);
        t.fuel_ticks = 0;
        t.speed = -0.5;
        t.burn_fuel(1, &mut tie);
        assert_eq!(tie.burnt, [0, 2]);
        // Nothing anywhere: it stays out, wanting.
        let mut none = Tanks::new(vec![vec![], vec![(3, 0)], vec![]]);
        t.fuel_ticks = 0;
        t.burn_fuel(1, &mut none);
        assert_eq!(t.fuel_ticks, 0);
        assert!(t.fuel_out.wanting);
    }

    #[test]
    fn fuel_ticks_saturate_rather_than_overflow() {
        let (mut r, a) = one_car();
        let t = &mut r.trains[a].train;
        struct Huge;
        impl FuelSource for Huge {
            fn best(&mut self, _: u32, _: usize) -> Option<u8> {
                Some(1)
            }
            fn burn(&mut self, _: u32, _: usize, tier: u8) -> Option<Portion> {
                Some(Portion {
                    ticks: u32::MAX,
                    tier,
                })
            }
        }
        t.fuel_ticks = 5;
        t.burn_fuel(1, &mut Huge);
        assert_eq!(t.fuel_ticks, 4);
        t.fuel_ticks = 0;
        t.burn_fuel(1, &mut Huge);
        assert_eq!(t.fuel_ticks, u32::MAX);
        t.burn_fuel(1, &mut Huge);
        assert_eq!(t.fuel_ticks, u32::MAX - 1);
    }

    /// SIM pipeline: a train that found no fuel in any carriage does not look again while its
    /// source says nothing changed; once it changed, the next tick looks again and finds it.
    #[test]
    fn a_train_without_fuel_sleeps_until_its_source_changes() {
        let mut r = crate::trains::test_support::straight(30);
        r.ensure(std::iter::once((
            0,
            &crate::track_curves::Curves::default(),
        )));
        let a = crate::trains::test_support::assemble(
            &mut r,
            &[[16, 64, 0], [10, 64, 0]],
            [1.0, 0.0, 0.0],
        );
        let t = &mut r.trains[a].train;
        assert_eq!(t.carriages.len(), 2);
        struct Waking {
            tanks: Tanks,
            changes: u64,
            slept_at: Option<u64>,
        }
        impl FuelSource for Waking {
            fn best(&mut self, train: u32, car: usize) -> Option<u8> {
                self.tanks.best(train, car)
            }
            fn burn(&mut self, train: u32, car: usize, tier: u8) -> Option<Portion> {
                self.tanks.burn(train, car, tier)
            }
            fn asleep(&mut self, _: u32) -> bool {
                self.slept_at == Some(self.changes)
            }
            fn found_none(&mut self, _: u32) {
                self.slept_at = Some(self.changes);
            }
        }
        let mut src = Waking {
            tanks: Tanks::new(vec![vec![], vec![]]),
            changes: 0,
            slept_at: None,
        };
        t.burn_fuel(1, &mut src);
        assert_eq!((src.tanks.asked, t.fuel_ticks), (2, 0));
        for _ in 0..100 {
            t.burn_fuel(1, &mut src);
        }
        assert_eq!(src.tanks.asked, 2, "asleep: no carriage asked");
        // Lava goes into the back carriage's tank: the next tick looks and burns it at once.
        src.tanks.cars[1].push((1, 1000));
        src.changes += 1;
        t.burn_fuel(1, &mut src);
        assert_eq!((src.tanks.asked, t.fuel_ticks, t.fuel_tier), (4, 200, 1));
    }

    /// Without fuel a train does not move, driven or scheduled; with lava it runs at the lava
    /// speeds; when the lava runs out it brakes to a stop at its service rate, a step at a time,
    /// and its owner is told; after refuelling it sets off again.
    #[test]
    fn a_lava_train_stands_without_fuel_brakes_smoothly_when_it_runs_out_and_refuelled_runs() {
        use crate::trains::Manual;
        let speeds = Speeds::KUBACHE;
        let mut r = crate::trains::test_support::straight(3000);
        r.speeds = speeds;
        r.ensure(std::iter::once((
            0,
            &crate::track_curves::Curves::default(),
        )));
        let a = crate::trains::test_support::assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
        let id = r.trains[a].id;
        r.drive(
            id,
            Manual {
                throttle: 1.0,
                ..Manual::default()
            },
        );
        let mut events = Vec::new();
        let mut src = Tanks::new(vec![vec![]]);
        for _ in 0..40 {
            r.tick_fuelled(&mut events, &mut src);
        }
        assert_eq!(r.trains[a].train.speed, 0.0, "no fuel: it stands");
        let out_of_fuel = |r: &crate::trains::Railway| {
            r.statuses
                .iter()
                .filter(|s| s.1 == crate::trains::Status::OutOfFuel)
                .count()
        };
        assert_eq!(out_of_fuel(&r), 1, "its owner is told once");
        // 300 mB of lava: three portions, 600 ticks.
        src.cars[0].push((1, 300));
        let mut top = 0.0f64;
        let mut seen = Vec::new();
        for _ in 0..4000 {
            r.tick_fuelled(&mut events, &mut src);
            let t = &r.trains[a].train;
            top = top.max(t.speed);
            seen.push(t.speed);
            if t.fuel_ticks == 0 && t.speed == 0.0 && seen.len() > 100 {
                break;
            }
        }
        let t = &r.trains[a].train;
        assert!(top > 0.0, "it set off on lava");
        assert!(
            top <= 14.0 / 20.0 * crate::trains::MANUAL_SPEED + 1e-9,
            "{top}"
        );
        assert_eq!((t.fuel_ticks, t.speed), (0, 0.0), "out of lava, it stopped");
        let step = 2.0 * speeds.tier(1).acceleration / 400.0;
        let peak = seen.iter().position(|v| *v == top).unwrap_or(0);
        for w in seen[peak..].windows(2) {
            assert!(w[0] - w[1] <= step + 1e-12, "a jerk: {} -> {}", w[0], w[1]);
        }
        assert!(seen.len() > 600);
        assert_eq!(out_of_fuel(&r), 2);
        // Refuelled where it stopped: it sets off again.
        let stopped_at = r.trains[a].train.carriages[0].clone();
        src.cars[0].push((1, 1000));
        for _ in 0..100 {
            r.tick_fuelled(&mut events, &mut src);
        }
        assert!(r.trains[a].train.speed > 0.0, "refuelled, it runs");
        let _ = stopped_at;
    }

    /// A lava train heading for a station that runs out on the way, wherever on the way, brakes
    /// no harder than one burning fuel all the way to that station and stops at the station or
    /// short of it: a top speed of 0 does not stop it dead.
    #[test]
    fn a_lava_train_running_out_on_its_way_to_a_station_brakes_smoothly() {
        use crate::trains::Run;
        use crate::trains::test_support::{assemble, at, straight};
        let speeds = Speeds::KUBACHE;
        let run = |fuel: u32| {
            let mut r = straight(200);
            r.speeds = speeds;
            r.add_station(at([70, 64, 1]));
            r.ensure(std::iter::once((
                0,
                &crate::track_curves::Curves::default(),
            )));
            let a = assemble(&mut r, &[[10, 64, 0]], [1.0, 0.0, 0.0]);
            let station = r.station_index(at([70, 64, 1])).unwrap();
            assert!(r.navigate(a, &[station]));
            r.trains[a].train.fuel_ticks = fuel;
            r.trains[a].train.fuel_tier = 1;
            let mut none = NoFuel;
            let mut events = Vec::new();
            let mut seen = vec![0.0f64];
            for _ in 0..1000 {
                r.tick_fuelled(&mut events, &mut none);
                seen.push(r.trains[a].train.speed);
                if events.iter().any(|e| e.run == Run::Arrived) {
                    return (seen, true);
                }
                if seen.len() > 20 && seen[seen.len() - 20..].iter().all(|v| *v == 0.0) {
                    break;
                }
            }
            (seen, false)
        };
        let hardest = |seen: &[f64]| seen.windows(2).map(|w| w[0] - w[1]).fold(0.0f64, f64::max);
        let (fuelled, arrived) = run(100_000);
        assert!(arrived);
        let limit = hardest(&fuelled).max(speeds.tier(1).acceleration / 400.0) + 1e-12;
        let mut short = 0;
        for fuel in (0..260).step_by(3) {
            let (seen, arrived) = run(fuel);
            assert!(
                hardest(&seen) <= limit,
                "{fuel} ticks of fuel: braked {} a tick, a train with fuel {limit}",
                hardest(&seen)
            );
            short += usize::from(!arrived);
        }
        assert!(short > 0, "some ran out short of the station");
    }

    /// A save from before the tiers (`Fuel`, no `FuelTier`: tier 0) burns its ticks as lava,
    /// then needs fuel like any other train.
    #[test]
    fn fuel_left_from_a_save_before_the_tiers_burns_as_lava_then_fuel_is_needed() {
        let (mut r, a) = one_car();
        let t = &mut r.trains[a].train;
        t.fuel_ticks = 2;
        assert_eq!(t.fuel_tier, 0);
        let s = Speeds::KUBACHE;
        assert_eq!(t.max_speed(&s), 14.0 / 20.0);
        t.burn_fuel(1, &mut NoFuel);
        t.burn_fuel(1, &mut NoFuel);
        assert_eq!(t.fuel_ticks, 0);
        assert_eq!(t.max_speed(&s), 0.0);
        assert_eq!(
            t.acceleration(&s),
            0.75 / 400.0,
            "the last tier still supplies the base rate"
        );
    }

    /// A scheduled run down a 1200-block straight to a station 1100 blocks on: its top speed, the
    /// ticks it took and the fuel it has left.
    fn scheduled_run(speeds: Speeds, fuel: &mut dyn FuelSource) -> (f64, u32, u32) {
        use crate::track::TrackShape;
        use crate::track_curves::Curves;
        use crate::trains::test_support::{assemble, at, line};
        use crate::trains::{Railway, Run};
        let mut r = Railway::default();
        r.speeds = speeds;
        let mut t = std::collections::HashMap::new();
        line(&mut t, [0, 64, 0], [1, 0, 0], 1200, TrackShape::Xo);
        for (p, s) in t {
            r.set_track(at(p), s);
        }
        r.add_station(at([1110, 64, 1]));
        r.ensure(std::iter::once((0, &Curves::default())));
        let i = assemble(&mut r, &[[9, 64, 0]], [1.0, 0.0, 0.0]);
        assert!(r.navigate(i, &[0]));
        let (mut events, mut ticks, mut top) = (Vec::new(), 0, 0.0f64);
        loop {
            r.tick_fuelled(&mut events, fuel);
            ticks += 1;
            top = top.max(r.trains[i].train.speed);
            if events.iter().any(|e| e.run == Run::Arrived) {
                break;
            }
            assert!(ticks < 6000, "never arrived");
        }
        (top, ticks, r.trains[i].train.fuel_ticks)
    }

    /// Create's behaviour by settings: fuel not required, an unfuelled train runs at the standard
    /// speed and a fuelled one at its tier's. Kubache's: a diesel train outruns a lava one.
    #[test]
    fn scheduled_trains_run_at_their_fuels_tier() {
        let (top, slow, left) = scheduled_run(Speeds::default(), &mut NoFuel);
        assert!((top - 28.0 / 20.0).abs() < 1e-9, "28 m/s: {top}");
        assert_eq!(left, 0);
        let mut lava = Tanks::new(vec![vec![(1, 100_000)]]);
        let (top, fast, _) = scheduled_run(Speeds::default(), &mut lava);
        assert!((top - 40.0 / 20.0).abs() < 1e-9, "40 m/s: {top}");
        assert!(fast < slow, "{fast} ticks fuelled, {slow} without");
        let mut lava = Tanks::new(vec![vec![(1, 100_000)]]);
        let (lava_top, lava_ticks, _) = scheduled_run(Speeds::KUBACHE, &mut lava);
        assert!((lava_top - 14.0 / 20.0).abs() < 1e-9, "{lava_top}");
        let mut diesel = Tanks::new(vec![vec![(1, 100_000), (5, 100_000)]]);
        let (diesel_top, diesel_ticks, _) = scheduled_run(Speeds::KUBACHE, &mut diesel);
        assert!((diesel_top - 33.6 / 20.0).abs() < 1e-9, "{diesel_top}");
        assert!(diesel_ticks < lava_ticks);
        assert_eq!(
            diesel.cars[0][0].1, 100_000,
            "the lava is left while diesel lasts"
        );
    }

    #[test]
    fn diesel_stop_distance_in_both_directions() {
        use crate::trains::Manual;
        use crate::trains::test_support::{assemble, at, straight};
        for dir in [-1.0, 1.0] {
            for (throttle, expected_ticks, expected_distance) in
                [(0.0, 112, 69.93), (-dir, 56, 34.65)]
            {
                let mut r = straight(600);
                r.speeds = Speeds::KUBACHE;
                r.add_station(at([500, 64, 1]));
                r.ensure(std::iter::once((
                    0,
                    &crate::track_curves::Curves::default(),
                )));
                let a = assemble(&mut r, &[[260, 64, 0]], [1., 0., 0.]);
                let t = &mut r.trains[a].train;
                t.fuel_ticks = 600;
                t.fuel_tier = 5;
                t.speed = dir * 1.26;
                t.manual = Some(Manual {
                    throttle,
                    ..Manual::default()
                });
                let start = t.points[0].at(&r.net.graph)[0];
                let mut events = Vec::new();
                for _ in 0..expected_ticks {
                    r.tick_fuelled(&mut events, &mut NoFuel);
                }
                let t = &r.trains[a].train;
                let distance = (t.points[0].at(&r.net.graph)[0] - start).abs();
                assert!(t.speed.abs() < 1e-9, "remaining speed {}", t.speed);
                assert!(
                    (distance - expected_distance).abs() < 0.02,
                    "distance {distance}"
                );
            }
        }
    }

    #[test]
    fn a_train_driven_by_hand_burns_fuel_at_its_tiers_speed() {
        use crate::trains::test_support::{assemble, at, straight};
        use crate::trains::{MANUAL_SPEED, Manual};
        let after = |fuel: &mut dyn FuelSource, ticks: usize| {
            let mut r = straight(600);
            r.speeds = Speeds::KUBACHE;
            r.add_station(at([500, 64, 1]));
            r.ensure(std::iter::once((
                0,
                &crate::track_curves::Curves::default(),
            )));
            let a = assemble(&mut r, &[[8, 64, 0]], [1.0, 0.0, 0.0]);
            let id = r.trains[a].id;
            r.drive(
                id,
                Manual {
                    throttle: 1.0,
                    ..Manual::default()
                },
            );
            let mut events = Vec::new();
            for _ in 0..ticks {
                r.tick_fuelled(&mut events, fuel);
            }
            (r.trains[a].train.speed, r.trains[a].train.fuel_ticks)
        };
        let (speed, left) = after(&mut NoFuel, 600);
        assert_eq!((speed, left), (0.0, 0));
        let mut lava = Tanks::new(vec![vec![(1, 1000)]]);
        let (speed, left) = after(&mut lava, 600);
        assert!((speed - 14.0 / 20.0 * MANUAL_SPEED).abs() < 1e-9, "{speed}");
        // 600 ticks: three portions taken, the third with 1 of its 200 ticks gone... give or
        // take the tick each portion is taken on.
        assert!(left > 0 && left <= 200, "{left}");
        assert_eq!(lava.left(), vec![vec![700]]);
        // Diesel at full manual throttle: half the old acceleration, then a 25.2 m/s cap.
        for (ticks, expected) in [(100, 11.25), (224, 25.2), (300, 25.2)] {
            let mut diesel = Tanks::new(vec![vec![(5, 1000)]]);
            let (speed, _) = after(&mut diesel, ticks);
            assert!(
                (speed * 20.0 - expected).abs() < 1e-8,
                "{ticks} ticks: {} m/s",
                speed * 20.0
            );
        }
    }

    #[test]
    fn the_tiers_out_of_range_are_the_nearest() {
        let s = Speeds::KUBACHE;
        assert_eq!(s.tier(0), s.tiers[0]);
        assert_eq!(s.tier(1), s.tiers[0]);
        assert_eq!(s.tier(5), s.tiers[4]);
        assert_eq!(s.tier(9), s.tiers[4]);
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;

    // ---- 1. portion ----------------------------------------------------------

    #[test]
    fn portion_full() {
        assert_eq!(portion(100, 200), (100, 200));
        assert_eq!(portion(150, 200), (100, 200));
    }

    #[test]
    fn portion_partial() {
        assert_eq!(portion(30, 200), (30, 60));
    }

    #[test]
    fn portion_at_least_one_tick() {
        assert_eq!(portion(1, 1), (1, 1));
        assert_eq!(portion(1, 99), (1, 1));
    }

    #[test]
    fn portion_zeroes() {
        assert_eq!(portion(0, 200), (0, 0));
        assert_eq!(portion(100, 0), (0, 0));
    }

    #[test]
    fn portion_large_ticks_no_overflow() {
        let (take, burns) = portion(100, u32::MAX);
        assert_eq!(take, 100);
        assert_eq!(burns, u32::MAX);
    }

    // ---- 2. FluidFuels::parse -------------------------------------------------

    #[test]
    fn default_fuel_file_parses_to_default() {
        let (fuels, bad) = FluidFuels::parse(DEFAULT_FUEL_FILE);
        assert!(bad.is_empty());
        assert_eq!(fuels.fuels.len(), 1);
        assert_eq!(fuels.fuels[0].fluid, "minecraft:lava");
        assert_eq!(fuels.fuels[0].tier, 1);
        assert_eq!(fuels.fuels[0].ticks, 200);
        assert_eq!(fuels, FluidFuels::default());
    }

    #[test]
    fn get_lava_and_water() {
        let fuels = FluidFuels::default();
        assert_eq!(fuels.get("minecraft:lava"), Some((1, 200)));
        assert_eq!(fuels.get("minecraft:water"), None);
    }

    #[test]
    fn parse_bad_lines_with_line_numbers() {
        let text = "\
# comment
minecraft:noequals 1, 200
lavawater = 1, 200
minecraft:slime = 1
minecraft:honey = x, 200
minecraft:mead = 6, 200
minecraft:potion = 1, y
";
        let (_, bad) = FluidFuels::parse(text);
        assert_eq!(
            bad,
            vec![
                BadLine {
                    line: 2,
                    why: "no `=`"
                },
                BadLine {
                    line: 3,
                    why: "not a fluid id (namespace:name)"
                },
                BadLine {
                    line: 4,
                    why: "not `<tier>, <ticks per 100 mB>`"
                },
                BadLine {
                    line: 5,
                    why: "the tier is not a whole number"
                },
                BadLine {
                    line: 6,
                    why: "the tier is past 5"
                },
                BadLine {
                    line: 7,
                    why: "the ticks are not a whole number"
                },
            ]
        );
    }

    #[test]
    fn later_line_for_same_fluid_wins() {
        let text = "\
minecraft:lava = 1, 200
minecraft:lava = 2, 400
";
        let (fuels, bad) = FluidFuels::parse(text);
        assert!(bad.is_empty());
        assert_eq!(fuels.fuels.len(), 1);
        assert_eq!(fuels.get("minecraft:lava"), Some((2, 400)));
    }

    #[test]
    fn zero_tier_or_ticks_removes_entry() {
        let text = "\
minecraft:lava = 1, 200
minecraft:blaze = 2, 300
minecraft:blaze = 0, 300
minecraft:lava = 1, 0
minecraft:milk = 0, 100
";
        let (fuels, bad) = FluidFuels::parse(text);
        assert!(bad.is_empty());
        assert!(fuels.fuels.is_empty(), "{fuels:?}");
        assert_eq!(fuels.get("minecraft:lava"), None);
        assert_eq!(fuels.get("minecraft:blaze"), None);
    }

    // ---- 3. FluidFuels::is_old_default ----------------------------------------

    #[test]
    fn old_default_item_lists() {
        assert!(FluidFuels::is_old_default(
            "minecraft:coal = 1600\nminecraft:charcoal = 1600\nminecraft:lava_bucket = 20000\n"
        ));
        assert!(FluidFuels::is_old_default(
            "# old lists\nminecraft:lava_bucket = 20000\nminecraft:charcoal = 1600\nminecraft:coal = 1600\n"
        ));
        assert!(FluidFuels::is_old_default("minecraft:lava_bucket = 3600\n"));
        assert!(FluidFuels::is_old_default("minecraft:lava_bucket = 2000\n"));
    }

    #[test]
    fn not_old_default() {
        assert!(!FluidFuels::is_old_default(DEFAULT_FUEL_FILE));
        assert!(!FluidFuels::is_old_default(
            "minecraft:lava_bucket = 2500\n"
        ));
        assert!(!FluidFuels::is_old_default(""));
    }

    // ---- 4. Settings::parse ----------------------------------------------------

    #[test]
    fn default_file_parses_to_default() {
        let (s, bad) = Settings::parse(DEFAULT_FILE);
        assert!(bad.is_empty());
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn legacy_powered_train_key_sets_tier1() {
        let (s, bad) = Settings::parse("poweredTrainTopSpeed = 35\n");
        assert!(bad.is_empty());
        assert_eq!(s.speeds.tiers[0].top_speed, 35.0);
    }

    #[test]
    fn fuel_mode_accepted_without_bad_line() {
        let (s, bad) = Settings::parse("fuelMode = furnace\n");
        assert!(bad.is_empty());
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn tier3_acceleration_set() {
        let (s, bad) = Settings::parse("tier3Acceleration = 2.5\n");
        assert!(bad.is_empty());
        assert_eq!(s.speeds.tiers[2].acceleration, 2.5);
    }

    #[test]
    fn unknown_tier_keys_are_bad_lines() {
        for text in [
            "tier6TopSpeed = 1\n",
            "tier0TopSpeed = 1\n",
            "tier1Speed = 1\n",
        ] {
            let (_, bad) = Settings::parse(text);
            assert_eq!(
                bad,
                vec![BadLine {
                    line: 1,
                    why: "unknown key"
                }],
                "text: {text:?}"
            );
        }
    }

    #[test]
    fn negative_top_speed_is_bad_and_keeps_default() {
        let (s, bad) = Settings::parse("trainTopSpeed = -1\n");
        assert_eq!(
            bad,
            vec![BadLine {
                line: 1,
                why: "not a number of at least 0"
            }]
        );
        assert_eq!(s.speeds.standard.top_speed, 19.6);
    }

    #[test]
    fn fuel_required_false() {
        let (s, bad) = Settings::parse("fuelRequired = false\n");
        assert!(bad.is_empty());
        assert!(!s.speeds.required);
    }

    // ---- 5. Settings::is_old_default --------------------------------------------

    const OLD_LAVA_BUCKET: &str = "\
fuelRequired = true
trainTopSpeed = 28
trainTurningTopSpeed = 14
trainAcceleration = 3
poweredTrainTopSpeed = 20
poweredTrainTurningTopSpeed = 10
poweredTrainAcceleration = 1.5
fuelMode = list
";

    #[test]
    fn old_default_settings() {
        let tiers = "fuelRequired = true
trainTopSpeed = 28              # m/s
trainTurningTopSpeed = 14       # m/s
trainAcceleration = 3           # m/s^2
#
# Each fuel tier: top speed, top speed in turns (m/s), acceleration (m/s^2).
tier1TopSpeed = 20              # lava
tier1TurningTopSpeed = 10
tier1Acceleration = 1.5
tier2TopSpeed = 28              # vegetable oil (later)
tier2TurningTopSpeed = 14
tier2Acceleration = 3
tier3TopSpeed = 36              # biodiesel (later)
tier3TurningTopSpeed = 18
tier3Acceleration = 3.5
tier4TopSpeed = 40              # gasoline (later)
tier4TurningTopSpeed = 20
tier4Acceleration = 4
tier5TopSpeed = 48              # diesel (later)
tier5TurningTopSpeed = 24
tier5Acceleration = 4.5
";
        assert!(Settings::is_old_default(tiers));
        assert!(!Settings::is_old_default(&tiers.replace("= 48", "= 47")));
        assert!(!Settings::is_old_default(&format!(
            "{tiers}tier5Acceleration = 4.5\n"
        )));
        assert!(Settings::is_old_default(OLD_LAVA_BUCKET));
        assert!(Settings::is_old_default(
            &OLD_LAVA_BUCKET
                .replace("= 20", "= 18")
                .replace("= 1.5", "= 2")
        ));
        let pre_lava = "\
trainTopSpeed = 28
trainTurningTopSpeed = 14
trainAcceleration = 3
poweredTrainTopSpeed = 40
poweredTrainTurningTopSpeed = 20
poweredTrainAcceleration = 3
";
        assert!(Settings::is_old_default(pre_lava));
        assert!(Settings::is_old_default(&format!(
            "{pre_lava}fuelMode = furnace\n"
        )));
    }

    #[test]
    fn not_old_default_settings() {
        assert!(!Settings::is_old_default(DEFAULT_FILE));
        assert!(!Settings::is_old_default(
            &OLD_LAVA_BUCKET.replace("= 20", "= 21")
        ));
        assert!(!Settings::is_old_default(
            &OLD_LAVA_BUCKET.replace("fuelRequired = true", "fuelRequired = false")
        ));
    }
}

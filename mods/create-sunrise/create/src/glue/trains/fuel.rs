//! Trains' fuel (Kubache, DIESEL-00 §5): a train driven or on its way burns liquid fuel from the
//! copper fluid tanks (`create:fluid_tank`) its carriages carry, a portion at a time, and runs at
//! the speeds of its fuel's tier while it lasts (`create_engine::trains::fuel`). Only liquids the
//! fuel list names burn (by default lava alone); water, milk and the like are left alone. Items in
//! chests and barrels burn no longer (owner's decision, 16.12.2026: liquid fuel only).
//!
//! The settings are read when the world opens from the mod's data folder
//! (`sunrise-mod-data/create/`), each file written with its defaults when missing:
//! - `trains.cfg`: whether fuel is required (by default a train without fuel stands), an
//!   unfuelled train's speeds (Create's `trains.trainStats`, used when fuel is not required) and
//!   each fuel tier's speeds;
//! - `train_fuels.cfg`: the fuels, each fluid id with its tier and the ticks 100 mB of it burn
//!   (by default lava: tier 1, 200 ticks, a bucket's worth for 2000).
//!
//! The folder is the server's, kept across a world's wipe: a file still as the defaults of an
//! older version wrote it (Create's numbers, the lava buckets') is written again with today's;
//! one edited is kept, and said so in the log.
//!
//! SIM pipeline: a train looks for fuel only when its fuel ticks ran out (a portion of lava lasts
//! 200 ticks); one that found none in any carriage sleeps until some carried tank changes
//! (`actors::tank_changes`). Looking reads the tanks without counting as a change, so starved
//! trains do not wake each other; burning a portion is a change, which the clients are shown.

use super::super::contraptions::actors;
use super::super::data_dir::{DataDir, Leaf};
use create_engine::trains::{
    DEFAULT_FILE, DEFAULT_FUEL_FILE, FluidFuels, FuelSource, Portion, Settings, Speeds, portion,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Read as _;

/// The settings file and the fuel list in the mod's data folder.
const FILE: &str = "trains.cfg";
const FUEL_FILE: &str = "train_fuels.cfg";
/// A file longer than this is not read (the defaults apply).
const MAX_FILE: u64 = 64 * 1024;

thread_local! {
    static SETTINGS: Cell<Settings> = Cell::new(Settings::default());
    static FUELS: RefCell<FluidFuels> = RefCell::new(FluidFuels::default());
    /// The trains that found no fuel in any carriage, with [`actors::tank_changes`] then.
    static STARVED: RefCell<HashMap<u32, u64>> = RefCell::new(HashMap::new());
}

/// The speeds as the world opened with them.
pub(super) fn speeds() -> Speeds {
    SETTINGS.get().speeds
}

/// Reads the settings and the fuel list as the world opens (writing the defaults where there
/// are none); a problem is logged and its line keeps the default.
pub(super) fn world_opened(instance: &std::path::Path) {
    let (settings, fuels, problems) = read_in(instance);
    for p in &problems {
        log::warn!("create: {p}");
    }
    SETTINGS.set(settings);
    FUELS.set(fuels);
    STARVED.with_borrow_mut(HashMap::clear);
}

pub(super) fn forget() {
    SETTINGS.set(Settings::default());
    FUELS.set(FluidFuels::default());
    STARVED.with_borrow_mut(HashMap::clear);
}

/// The settings and the fuel list in the data folder of `instance`, with a line per problem.
fn read_in(instance: &std::path::Path) -> (Settings, FluidFuels, Vec<String>) {
    let mut problems = Vec::new();
    let settings = match text_in(instance, FILE, DEFAULT_FILE, Settings::is_old_default) {
        Ok(None) => Settings::default(),
        Ok(Some(text)) => {
            let (s, bad) = Settings::parse(&text);
            problems.extend(
                bad.iter()
                    .map(|b| format!("{FILE} line {}: {} (skipped)", b.line, b.why)),
            );
            s
        }
        Err(e) => {
            problems.push(format!("{FILE} not read ({e}): the defaults apply"));
            Settings::default()
        }
    };
    let fuels = match text_in(
        instance,
        FUEL_FILE,
        DEFAULT_FUEL_FILE,
        FluidFuels::is_old_default,
    ) {
        Ok(None) => FluidFuels::default(),
        Ok(Some(text)) => {
            let (l, bad) = FluidFuels::parse(&text);
            problems.extend(
                bad.iter()
                    .map(|b| format!("{FUEL_FILE} line {}: {} (skipped)", b.line, b.why)),
            );
            l
        }
        Err(e) => {
            problems.push(format!("{FUEL_FILE} not read ({e}): the defaults apply"));
            FluidFuels::default()
        }
    };
    (settings, fuels, problems)
}

/// The text of `file` in the data folder of `instance`; None when there was none, or it was an
/// older version's untouched defaults (`old`): it is written with `default`.
fn text_in(
    instance: &std::path::Path,
    file: &str,
    default: &str,
    old: fn(&str) -> bool,
) -> std::io::Result<Option<String>> {
    let dir = DataDir::open(instance, true)?;
    let leaf = Leaf::new(file)?;
    if dir.existing_name(leaf)?.is_none() {
        dir.write_new(leaf, default.as_bytes())?;
        return Ok(None);
    }
    let (f, meta) = dir.read_file(leaf)?;
    if meta.len() > MAX_FILE {
        return Err(std::io::Error::other("larger than 64 KiB"));
    }
    let mut text = String::new();
    f.take(MAX_FILE).read_to_string(&mut text)?;
    if old(&text) {
        log::info!("create: {file} had an older version's defaults: written with today's");
        dir.replace(leaf, default.as_bytes())?;
        return Ok(None);
    }
    Ok(Some(text))
}

/// Whether a carriage of train `train` carries a fluid tank at all (a train assembled without
/// one is told it will not move).
pub(super) fn carries_a_tank(train: u32, cars: usize) -> bool {
    (0..cars).any(|car| {
        actors::with_carried_tanks(0, super::cargo::key(train, car), |tanks| !tanks.is_empty())
            == Some(true)
    })
}

/// What each carriage's tanks hold, for the debug readout: `c0=minecraft:lava:900+empty`, one
/// word per carriage (`c1=-` for one without tanks).
pub(super) fn tanks_readout(train: u32, cars: usize) -> String {
    (0..cars)
        .map(|car| {
            let held = actors::with_carried_tanks(0, super::cargo::key(train, car), |tanks| {
                tanks
                    .iter()
                    .map(|m| match m.tank.fluid.filter(|_| m.tank.amount > 0) {
                        Some(f) => format!("{}:{}", f.id(), m.tank.amount),
                        None => "empty".to_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "-".to_owned());
            format!("c{car}={held}")
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The tier and the ticks a portion burn of what a carried tank holds; None for an empty tank or
/// one of no fuel.
fn fuel_of(fuels: &FluidFuels, tank: &create_engine::tank::Tank) -> Option<(u8, u32)> {
    let fluid = tank.fluid.filter(|_| tank.amount > 0)?;
    fuels.get(fluid.id())
}

/// The fuel in trains' carriages: each carriage's copper fluid tanks, controller by controller
/// (`MountedStorageManager.getFluids`).
pub(super) struct TankFuel;

impl FuelSource for TankFuel {
    fn best(&mut self, train: u32, car: usize) -> Option<u8> {
        let key = super::cargo::key(train, car);
        FUELS.with_borrow(|fuels| {
            actors::with_carried_tanks(0, key, |tanks| {
                tanks
                    .iter()
                    .filter_map(|m| fuel_of(fuels, &m.tank))
                    .map(|(tier, _)| tier)
                    .max()
            })
            .flatten()
        })
    }

    fn burn(&mut self, train: u32, car: usize, tier: u8) -> Option<Portion> {
        let key = super::cargo::key(train, car);
        let burnt = FUELS.with_borrow(|fuels| {
            actors::with_carried_tanks(0, key, |tanks| {
                // The first tank holding a fuel of that tier, the longest burning on a tie.
                let (tank, ticks) = tanks
                    .iter_mut()
                    .filter_map(|m| {
                        let (t, ticks) = fuel_of(fuels, &m.tank)?;
                        (t == tier).then_some((m, ticks))
                    })
                    .reduce(|a, b| if b.1 > a.1 { b } else { a })?;
                let (take, burns) = portion(tank.tank.amount, ticks);
                tank.tank.drain_amount(take)?;
                Some(Portion { ticks: burns, tier })
            })
            .flatten()
        })?;
        actors::mark_dirty(0, key);
        Some(burnt)
    }

    fn asleep(&mut self, train: u32) -> bool {
        STARVED.with_borrow(|s| s.get(&train) == Some(&actors::tank_changes()))
    }

    fn found_none(&mut self, train: u32) {
        STARVED.with_borrow_mut(|s| s.insert(train, actors::tank_changes()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::tank::{Fluid, Multi, Tank};

    fn tank(fluid: Option<Fluid>, amount: u32) -> Multi {
        Multi {
            tank: Tank { fluid, amount },
            ..Multi::default()
        }
    }

    fn held(train: u32, car: usize) -> Vec<Option<(Fluid, u32)>> {
        actors::with_carried_tanks(0, super::super::cargo::key(train, car), |t| {
            t.iter()
                .map(|m| m.tank.fluid.map(|f| (f, m.tank.amount)))
                .collect()
        })
        .unwrap_or_default()
    }

    #[test]
    fn missing_files_are_written_with_the_defaults_and_edited_ones_are_read() {
        let instance = crate::glue::temp_dir::TempDir::new("create-train-fuel");
        let (settings, fuels, problems) = read_in(instance.path());
        assert_eq!(settings, Settings::default());
        assert!(settings.speeds.required);
        assert_eq!(fuels, FluidFuels::default());
        assert_eq!(fuels.get("minecraft:lava"), Some((1, 200)));
        assert!(problems.is_empty(), "{problems:?}");
        let dir = instance.path().join("sunrise-mod-data/create");
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            DEFAULT_FILE
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(FUEL_FILE)).unwrap(),
            DEFAULT_FUEL_FILE
        );
        // An operator's own numbers and fuels, without code.
        let cfg = DEFAULT_FILE.replace("fuelRequired = true", "fuelRequired = false");
        std::fs::write(
            dir.join(FILE),
            cfg + "tier5TopSpeed = 40\ntrainAcceleration = fast\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(FUEL_FILE),
            "minecraft:lava = 1, 200\ncreatedieselgenerators:diesel = 5, 1200\n\
             minecraft:lava_bucket = 2000\n",
        )
        .unwrap();
        let (settings, fuels, problems) = read_in(instance.path());
        assert!(!settings.speeds.required);
        assert_eq!(settings.speeds.tier(5).top_speed, 40.0);
        assert_eq!(settings.speeds.standard.acceleration, 1.5);
        assert_eq!(fuels.get("createdieselgenerators:diesel"), Some((5, 1200)));
        assert_eq!(fuels.get("minecraft:lava_bucket"), None);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].starts_with("trains.cfg line "), "{problems:?}");
        assert!(
            problems[1].starts_with("train_fuels.cfg line 3"),
            "{problems:?}"
        );
    }

    /// A server folder kept across the wipe with the files the lava-bucket build wrote: they are
    /// written again with the liquid-fuel defaults; an edited one stays, its lava numbers tier 1's.
    #[test]
    fn the_lava_bucket_files_are_written_again_and_edited_ones_kept() {
        let instance = crate::glue::temp_dir::TempDir::new("create-train-fuel-old");
        let dir = instance.path().join("sunrise-mod-data/create");
        std::fs::create_dir_all(&dir).unwrap();
        let old_cfg = "fuelRequired = true\ntrainTopSpeed = 28\ntrainTurningTopSpeed = 14\n\
                       trainAcceleration = 3\npoweredTrainTopSpeed = 20\n\
                       poweredTrainTurningTopSpeed = 10\npoweredTrainAcceleration = 1.5\n\
                       fuelMode = list\n";
        let old_list = "# lava\nminecraft:lava_bucket = 2000\n";
        std::fs::write(dir.join(FILE), old_cfg).unwrap();
        std::fs::write(dir.join(FUEL_FILE), old_list).unwrap();
        let (settings, fuels, problems) = read_in(instance.path());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(settings, Settings::default());
        assert_eq!(fuels, FluidFuels::default());
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            DEFAULT_FILE
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(FUEL_FILE)).unwrap(),
            DEFAULT_FUEL_FILE
        );
        let own = old_cfg.replace("poweredTrainTopSpeed = 20", "poweredTrainTopSpeed = 25");
        std::fs::write(dir.join(FILE), &own).unwrap();
        let (settings, _, problems) = read_in(instance.path());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(settings.speeds.tier(1).top_speed, 25.0);
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), own);
    }

    /// Lava in a carriage's tank burns 100 mB a portion, for 200 ticks, and the change is shown;
    /// the last 30 mB burn for their share; water beside it is never touched.
    #[test]
    fn lava_in_a_carriages_tank_burns_a_portion_and_water_is_left_alone() {
        forget();
        let (train, car) = (11, 0);
        let key = super::super::cargo::key(train, car);
        actors::set_test_tanks(
            0,
            key,
            vec![
                ([0, 1, 0], tank(Some(Fluid::Water), 4000)),
                ([1, 1, 0], tank(Some(Fluid::Lava), 130)),
            ],
        );
        let mut src = TankFuel;
        assert_eq!(src.best(train, car), Some(1));
        let shown = actors::dirty_serial(0, key);
        assert_eq!(
            src.burn(train, car, 1),
            Some(Portion {
                ticks: 200,
                tier: 1
            })
        );
        assert!(
            actors::dirty_serial(0, key) > shown,
            "the clients are shown the level"
        );
        assert_eq!(
            held(train, car),
            vec![Some((Fluid::Water, 4000)), Some((Fluid::Lava, 30))]
        );
        assert_eq!(
            src.burn(train, car, 1),
            Some(Portion { ticks: 60, tier: 1 })
        );
        assert_eq!(held(train, car), vec![Some((Fluid::Water, 4000)), None]);
        // Water alone: no fuel, and nothing taken.
        assert_eq!(src.best(train, car), None);
        assert_eq!(src.burn(train, car, 1), None);
        assert_eq!(held(train, car), vec![Some((Fluid::Water, 4000)), None]);
        // Another tier than asked: none.
        actors::set_test_tanks(0, key, vec![([0, 1, 0], tank(Some(Fluid::Lava), 1000))]);
        assert_eq!(src.burn(train, car, 2), None);
        assert!(carries_a_tank(train, 1));
        assert!(!carries_a_tank(train + 1, 1));
        actors::set_test_tanks(0, key, Vec::new());
        assert!(!carries_a_tank(train, 1));
        forget();
    }

    /// The best fuel of a carriage is its best tank's; with a tier-5 fuel listed it burns before
    /// the lava in another tank.
    #[test]
    fn a_carriage_offers_its_best_fuel() {
        forget();
        FUELS.set(FluidFuels::parse("minecraft:lava = 1, 200\ncreate:honey = 5, 1200\n").0);
        let (train, car) = (12, 0);
        let key = super::super::cargo::key(train, car);
        actors::set_test_tanks(
            0,
            key,
            vec![
                ([0, 1, 0], tank(Some(Fluid::Lava), 1000)),
                ([1, 1, 0], tank(Some(Fluid::Honey), 50)),
                ([2, 1, 0], tank(None, 0)),
            ],
        );
        let mut src = TankFuel;
        assert_eq!(src.best(train, car), Some(5));
        assert_eq!(
            src.burn(train, car, 5),
            Some(Portion {
                ticks: 600,
                tier: 5
            })
        );
        assert_eq!(src.best(train, car), Some(1));
        actors::set_test_tanks(0, key, Vec::new());
        forget();
    }

    /// SIM pipeline: looking through a starved train's tanks changes nothing, so it and the
    /// other starved trains stay asleep; a change to any carried tank wakes them.
    #[test]
    fn a_starved_train_sleeps_until_a_carried_tank_changes() {
        forget();
        let (train, car) = (7, 0);
        let key = super::super::cargo::key(train, car);
        actors::set_test_tanks(0, key, vec![([0, 1, 0], tank(None, 0))]);
        let mut src = TankFuel;
        assert!(!src.asleep(train));
        let before = actors::tank_changes();
        assert_eq!(src.best(train, car), None);
        assert_eq!(actors::tank_changes(), before, "looking is no change");
        src.found_none(train);
        assert!(src.asleep(train));
        assert!(!src.asleep(8), "another train is not asleep for it");
        // A pump fills some carried tank: the train looks again.
        actors::mark_dirty(0, key);
        assert!(!src.asleep(train));
        actors::set_test_tanks(0, key, Vec::new());
        forget();
    }
}

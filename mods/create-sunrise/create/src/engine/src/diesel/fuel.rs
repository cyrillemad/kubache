//! The fuels (`FuelType`, the `createdieselgenerators:fuel_type` data registry): what a fluid
//! gives each kind of engine and the burner. Shared by D1 (engines) and D3 (the burner).
//!
//! The glue reads `data/<ns>/createdieselgenerators/fuel_type/*.json` with each data load,
//! resolves each type's fluids (a tag or a list) and hands the registry here ([`set`]). All the
//! numbers are data: a server changes them without the code.

use std::sync::{Arc, RwLock};

/// `FuelType.PerEngineProperties`: what one kind of engine makes of the fuel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PerEngine {
    /// `speed`: the rpm it turns at.
    pub speed: f32,
    /// `strength`: the stress capacity it adds.
    pub strength: f32,
    /// `burn_rate` (`burn`): mB of fuel a tick.
    pub burn_rate: f32,
}

/// `EngineTypes`: which of [`FuelType`]'s three a block reads (`FuelType.getGenerated`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// `DieselEngineBlockEntity`.
    Normal,
    /// `ModularDieselEngineBlockEntity` (the large engine).
    Modular,
    /// `HugeDieselEngineBlockEntity`.
    Huge,
}

/// `FuelType`: one fuel. `fluid` is resolved by the glue into [`Fuels`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FuelType {
    /// The data file's id (`createdieselgenerators:diesel`): the registry's order.
    pub id: String,
    pub normal: PerEngine,
    pub modular: PerEngine,
    pub huge: PerEngine,
    /// `sound_pitch`, 1 when absent.
    pub sound_pitch: f32,
    /// `burner_multiplier` (`burnerStrength`), 1 when absent.
    pub burner_multiplier: f32,
}

/// `FuelType.EMPTY`: what a fluid without a fuel type gives: nothing.
pub static EMPTY: FuelType = FuelType {
    id: String::new(),
    normal: PerEngine {
        speed: 0.0,
        strength: 0.0,
        burn_rate: 0.0,
    },
    modular: PerEngine {
        speed: 0.0,
        strength: 0.0,
        burn_rate: 0.0,
    },
    huge: PerEngine {
        speed: 0.0,
        strength: 0.0,
        burn_rate: 0.0,
    },
    sound_pitch: 0.0,
    burner_multiplier: 0.0,
};

impl FuelType {
    /// `getGenerated`: the kind's numbers.
    pub fn generated(&self, kind: EngineKind) -> PerEngine {
        match kind {
            EngineKind::Normal => self.normal,
            EngineKind::Modular => self.modular,
            EngineKind::Huge => self.huge,
        }
    }

    /// `isFlammable`: a fuel the normal engine turns on.
    pub fn flammable(&self) -> bool {
        self.normal.speed != 0.0
    }
}

/// The fuel registry of one data load: each type with the fluids it names, by id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fuels {
    types: Vec<(FuelType, Vec<String>)>,
}

impl Fuels {
    /// The types, each with its fluids' ids (a tag already resolved), in the registry's order
    /// (by id, as `listElements` gives them).
    pub fn new(mut types: Vec<(FuelType, Vec<String>)>) -> Fuels {
        types.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        Fuels { types }
    }

    /// `FuelType.getTypeFor`: the first type naming fluid `id` (a source or flowing id), else
    /// [`EMPTY`].
    pub fn of(&self, id: &str) -> &FuelType {
        self.types
            .iter()
            .find(|(_, fluids)| fluids.iter().any(|f| f == id))
            .map_or(&EMPTY, |(t, _)| t)
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }
}

static FUELS: RwLock<Option<Arc<Fuels>>> = RwLock::new(None);

/// The registry of the data just loaded.
pub fn set(fuels: Fuels) {
    if let Ok(mut f) = FUELS.write() {
        *f = Some(Arc::new(fuels));
    }
}

/// The registry in force; empty before the first data load.
pub fn fuels() -> Arc<Fuels> {
    FUELS
        .read()
        .ok()
        .and_then(|f| f.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fuel(id: &str, speed: f32) -> FuelType {
        FuelType {
            id: id.into(),
            normal: PerEngine {
                speed,
                strength: 1.0,
                burn_rate: 0.05,
            },
            modular: PerEngine {
                speed: speed + 1.0,
                ..PerEngine::default()
            },
            huge: PerEngine {
                speed: speed + 2.0,
                ..PerEngine::default()
            },
            sound_pitch: 1.0,
            burner_multiplier: 1.0,
        }
    }

    #[test]
    fn each_kind_of_engine_reads_its_own_numbers() {
        let f = fuel("a:x", 96.0);
        assert_eq!(f.generated(EngineKind::Normal).speed, 96.0);
        assert_eq!(f.generated(EngineKind::Modular).speed, 97.0);
        assert_eq!(f.generated(EngineKind::Huge).speed, 98.0);
        assert!(f.flammable());
        assert!(!EMPTY.flammable());
        assert!(!fuel("a:water", 0.0).flammable());
    }

    #[test]
    fn the_first_type_by_id_that_names_the_fluid_is_its_fuel() {
        let fuels = Fuels::new(vec![
            (fuel("b:second", 2.0), vec!["m:oil".into()]),
            (
                fuel("a:first", 1.0),
                vec!["m:oil".into(), "m:flowing_oil".into()],
            ),
        ]);
        assert_eq!(fuels.of("m:oil").id, "a:first");
        assert_eq!(fuels.of("m:flowing_oil").id, "a:first");
        assert_eq!(fuels.of("m:none"), &EMPTY);
        assert_eq!(fuels.len(), 2);
    }
}

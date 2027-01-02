//! Vanilla's logical side: the gameplay the server jar holds, common code included.
#![forbid(unsafe_code)]

#[cfg(feature = "test-lab")]
type LabMetrics = fn() -> Vec<(&'static str, u64)>;

#[cfg(feature = "test-lab")]
static LAB_METRICS: std::sync::OnceLock<LabMetrics> = std::sync::OnceLock::new();

#[cfg(feature = "test-lab")]
type LabInspector = fn(&str, [i32; 3]) -> serde_json::Value;

#[cfg(feature = "test-lab")]
static LAB_INSPECTOR: std::sync::OnceLock<LabInspector> = std::sync::OnceLock::new();

/// Register the distribution's server-thread counters before startup.
#[cfg(feature = "test-lab")]
pub fn register_lab_metrics(read: LabMetrics, inspect: LabInspector) {
    assert!(LAB_METRICS.set(read).is_ok());
    assert!(LAB_INSPECTOR.set(inspect).is_ok());
}

#[cfg(feature = "test-lab")]
fn lab_metrics() -> std::collections::BTreeMap<&'static str, u64> {
    LAB_METRICS.get().into_iter().flat_map(|read| read()).collect()
}

#[cfg(test)]
mod_platform::__install_engine_test_platform!();

#[macro_use]
extern crate sunrise_gameplay_common;
pub mod allays;
pub mod block_entity_ticks;
pub use sunrise_gameplay_common::{
    brushing, cauldron_contents, class_tags, container_openers, crash_save, entity_uuids,
    execution_role, game_modes, game_tests, hit, hoppers, interaction_shapes, leash_knot, lectern,
    minecart_cells, mount_rules, particle_options, projectile_spawned_validation, smithing_icons,
    structure_blocks, test_blocks, test_entities, test_environments, test_instances, world_clock,
    worn_boots,
};
pub mod cat_spawner;
pub mod custom_spawner;
pub mod dedicated;
pub mod dispense_rules;
pub mod dragon_contacts;
pub mod foxes;
pub mod initial_spawn;
pub mod lan;
pub mod mob_level;
pub mod mob_looting;
pub mod rng_count;
pub mod teleport_transition;
pub mod tick_profile;
pub mod trident;
pub mod village_siege;
pub mod wandering_trader;

extern crate self as sunrise_gameplay;
pub mod game;
#[cfg(test)]
#[path = "../../sunrise-core/src/prepared_test_root.rs"]
pub(crate) mod prepared_test_root;
#[cfg(any(test, feature = "parity-fixtures"))]
mod test_game_dir;

/// Fixtures available to the parity dispatcher in this build.
#[cfg(feature = "parity-fixtures")]
pub fn parity_fixtures() -> &'static [(&'static str, fn())] {
    game::server_side::PARITY_FIXTURES
}

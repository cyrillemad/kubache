//! The new factory core's glue: the `Factory` subsystem and the switches that turn it on.
//!
//! Owner: the integrator (stage 0 and stage 2). Fronts write only their own files below and
//! ask the integrator for a new hook. Design: `docs/superpowers/specs/2026-12-13-factory-core-design.md`
//! (4.4 tick phases, 4.6 bridge, 4.7 saving, 4.8 network and client, 4.9 the switch).
//!
//! The server chooses the core with `KUBACHE_FACTORY`. The client follows the server's
//! belt protocol for the current world, regardless of its local environment. With
//! `new` the first level tick of each level asks the bridge for a belt items port and installs
//! it; until the bridge has one, the belts keep the old path.

pub mod bridge;
pub mod client;
pub(crate) mod ledger;
pub mod net;
pub mod persist;
pub mod phase;
pub(crate) mod profile;
#[cfg(feature = "math-shadow")]
pub(crate) mod shadow;

use super::server::ServerLevel;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::platform::{
    BlockUpdateFlags, ClientHost, Compound, PlayerRef, Registrar, RegistrationContext, ServerHost,
};
use std::sync::OnceLock;

/// `KUBACHE_FACTORY=new`: the belts' items move to the new core. Read once.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_FACTORY").is_ok_and(|v| v == "new"))
}

/// `KUBACHE_FACTORY_LEDGER=1`: the new core checks its item ledger in game. Read once.
pub fn ledger_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_FACTORY_LEDGER").is_ok_and(|v| v == "1"))
}

/// The new factory core's subsystem: right after `Logistics` in `SUBSYSTEMS`.
pub struct Factory;

/// The level tick of `lv` when the new core is `enabled`: a port is installed if the level has
/// none and the bridge makes one, then the belts' phase runs where a port stands.
fn tick_with(enabled: bool, lv: &mut ServerLevel<'_>) {
    if !enabled {
        return;
    }
    ensure_port(lv);
    if with_world(|w| w.has_belt_items_port(lv.dim)) == Some(true) {
        phase::run(lv);
    }
}

// A restored line can resume before Factory's first level_tick.
fn ensure_port(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    if with_world(|w| w.has_belt_items_port(dim)) == Some(false)
        && let Some(port) = bridge::make_port(lv)
    {
        with_world(|w| w.install_belt_items(dim, port));
    }
}

impl Subsystem for Factory {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        // Both modes: the old core reads and retires the new form (F2, H1).
        persist::register(r);
    }

    fn block_changed(&self, dim: usize, pos: [i32; 3], _old: u32, _new: u32, _: BlockUpdateFlags) {
        if enabled() {
            phase::block_changed(dim, pos);
        }
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        // Both modes (F2, H1).
        persist::chunk_load(lv, chunk, data);
        #[cfg(feature = "math-shadow")]
        if enabled() && shadow::enabled() {
            shadow::chests::offline::loaded(lv.dim, chunk);
        }
    }

    fn chunk_data_save(&self, lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
        if enabled() {
            persist::chunk_save(lv, chunk, data);
        }
    }

    fn speed_changed(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], speed: f32) {
        if enabled() {
            phase::speed_changed(lv, pos, speed);
        }
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick_with(enabled(), lv);
    }

    fn probe_name(&self) -> &'static str {
        "factory"
    }

    fn player_entered_level(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        if enabled() {
            net::player_entered(host, player);
        }
    }

    fn player_joined(&self, _host: &mut dyn ServerHost, player: PlayerRef) {
        if enabled() {
            net::player_connection_changed(player.uuid());
        }
    }

    fn player_left(&self, player: u128) {
        if enabled() {
            net::player_connection_changed(player);
        }
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        enabled() && net::client_message(host, player, channel, data)
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        client::server_message(host, channel, data)
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        if client::active() {
            client::client_tick(host);
        }
    }

    fn client_reset(&self) {
        client::client_reset();
    }

    fn animated(
        &self,
        block: create_engine::Block,
        pos: [i32; 3],
        _entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        // The client copy moves this belt's items: its drawing is not kept (F3).
        block == create_engine::Block::Belt && client::active() && client::carrying(pos)
    }

    fn client_chunk_unload(&self, chunk: [i32; 2]) {
        if client::active() {
            client::chunk_unload(chunk);
        }
    }

    fn world_opened(&self, _host: &mut dyn ServerHost) {
        profile::opened();
    }

    fn world_closed(&self) {
        if enabled() {
            net::world_closed();
            bridge::forget_all();
            ledger::forget_all();
            #[cfg(feature = "math-shadow")]
            shadow::reset();
        }
    }

    fn level_save(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut crate::platform::LevelSaveEvent<'_>,
    ) {
        // Keys no stack holds any more are freed at a save (design 4.2); clients learn it (F3).
        if enabled() {
            let dims = with_world(|w| w.dims.len()).unwrap_or(0);
            for dim in 0..dims {
                if let Some(swept) = bridge::with_store(dim, |s| s.interner.sweep())
                    && !swept.is_empty()
                {
                    net::items_swept(&swept);
                }
            }
        }
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        for usage in [
            "create_debug belts <from:block_pos> <to:block_pos>",
            "create_debug ledger",
            "create_debug factory",
        ] {
            commands.push(crate::platform::Command::op(usage, 2));
        }
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::glue::subsystem::CommandCall<'_>,
    ) -> crate::platform::Flow {
        use crate::platform::Flow;
        let Some(verb) = crate::glue::packages::debug_verb(event, &["belts", "ledger", "factory"])
        else {
            return Flow::Continue;
        };
        let line = match verb {
            "ledger" => ledger::describe(),
            "factory" => profile::describe(),
            _ => {
                let pos = |name: &str| match event.command.argument(name) {
                    Some(crate::platform::CommandArgumentValue::BlockPos(p)) => Some(*p),
                    _ => None,
                };
                let dimension = event.command.dimension.id(&*host).map(str::to_owned);
                match (
                    pos("from"),
                    pos("to"),
                    dimension.and_then(|d| super::world::level_index(&d)),
                ) {
                    (Some(a), Some(b), Some(dim)) => belts_in_box(dim, a, b),
                    _ => "usage: create_debug belts <x y z> <x y z>".into(),
                }
            }
        };
        crate::glue::packages::feedback(host, line);
        Flow::Cancel
    }
}

/// `create_debug belts`: the items on the live belts whose controller is in the box, by item
/// name, in either mode (`bridge::items::view`): "belts N: minecraft:iron_ingot x12, ...".
fn belts_in_box(dim: usize, a: [i32; 3], b: [i32; 3]) -> String {
    let lo = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
    let hi = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
    let inside = |p: &[i32; 3]| (0..3).all(|i| lo[i] <= p[i] && p[i] <= hi[i]);
    let (n, totals) = with_world(|w| {
        let mut totals: std::collections::BTreeMap<String, u64> = Default::default();
        let mut n = 0;
        let Some(d) = w.dims.get(dim) else {
            return (0, totals);
        };
        let mut cs: Vec<[i32; 3]> = d.belts.keys().copied().filter(inside).collect();
        cs.sort();
        for c in cs {
            n += 1;
            if let Some(inv) = bridge::items::view(w, dim, c) {
                for it in &inv.items {
                    let name = it.item.split('#').next().unwrap_or(&it.item).to_owned();
                    *totals.entry(name).or_default() += u64::from(it.count);
                }
            }
        }
        (n, totals)
    })
    .unwrap_or_default();
    let list: Vec<String> = totals.iter().map(|(k, v)| format!("{k} x{v}")).collect();
    format!("belts {n}: {}", list.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::SUBSYSTEMS;
    use crate::glue::world::with_test_world;
    use create_engine::world::{CreateWorld, StateTable};

    #[test]
    fn factory_is_a_subsystem() {
        let at = SUBSYSTEMS
            .iter()
            .position(|s| s.probe_name() == "factory")
            .expect("Factory is in SUBSYSTEMS");
        assert!(at > 0);
        assert_eq!(
            SUBSYSTEMS[at - 1].probe_name(),
            std::any::type_name::<crate::glue::logistics::Logistics>(),
            "Factory comes right after Logistics"
        );
    }

    fn belt_world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            10,
            [(
                "create:belt",
                [
                    ("facing", "east"),
                    ("slope", "horizontal"),
                    ("part", "start"),
                ]
                .into_iter(),
            )]
            .into_iter(),
        ))
    }

    /// Two level ticks of a belt world, the new core on (`KUBACHE_FACTORY=new`) or off: whether a
    /// belt items port stands afterwards.
    fn port_after_ticks(enabled: bool) -> Option<bool> {
        with_test_world(belt_world(), || {
            let mut host = crate::platform::testing::FakeHost::new();
            let level = host.level.level();
            let mut lv = ServerLevel {
                host: &mut host,
                level,
                dim: 0,
                dimension: "minecraft:overworld",
            };
            tick_with(enabled, &mut lv);
            tick_with(enabled, &mut lv);
            with_world(|w| w.has_belt_items_port(0))
        })
    }

    #[test]
    fn old_mode_installs_no_port_and_keeps_the_old_path() {
        assert_eq!(port_after_ticks(false), Some(false));
    }

    #[test]
    fn client_follows_the_current_servers_belt_protocol() {
        use factory::net::{Frame, proto};

        let mut host = crate::platform::testing::FakeHost::new();
        Factory.client_reset();
        assert!(!client::active());
        assert!(!Factory.server_message(&mut host, "create:belt", &[]));
        assert!(Factory.server_message(&mut host, proto::CHANNEL, &[]));
        assert!(!client::active());
        let reset = proto::encode(0, &[Frame::Reset]);
        assert!(Factory.server_message(&mut host, proto::CHANNEL, &reset));
        assert!(client::active());
        assert!(!Factory.server_message(&mut host, "create:belt", &[]));
        assert!(client::active());
        Factory.client_reset();
        assert!(!client::active());
    }

    #[test]
    fn new_mode_installs_a_port() {
        assert_eq!(port_after_ticks(true), Some(true));
    }
}

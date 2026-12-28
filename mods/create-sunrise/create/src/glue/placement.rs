//! The server reads its own file once per world. Only server-to-client messages
//! can replace the local display list, never the server's enforcement list.
use super::{
    data_dir::{DataDir, Leaf},
    net,
    subsystem::Subsystem,
};
use crate::platform::{BlockState, ClientHost, Host, PlayerRef, ServerHost};
use create_engine::placement::Bans;
use std::{
    cell::RefCell,
    io::{self, Read},
    path::Path,
};

const FILE: &str = "placement_bans.toml";
const DEFAULT: &str = r#"[placement]
disabled = []

[world]
fire_spread = true
explosion_block_damage = true
"#;

// Keep the previous protections on read errors. A missing file gets DEFAULT instead.
const RESTRICTED: &str = r#"[placement]
disabled = ["minecraft:tnt", "minecraft:tnt_minecart", "minecraft:elytra"]

[world]
fire_spread = false
explosion_block_damage = false
"#;

#[derive(Debug, PartialEq, Eq)]
struct Rules {
    disabled: Bans,
    fire_spread: bool,
    explosion_block_damage: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            disabled: Bans::default(),
            fire_spread: true,
            explosion_block_damage: true,
        }
    }
}

const CHANNEL: &str = "create:placement_bans";
const LIMIT: u64 = 64 * 1024;
thread_local! {
    static SERVER: RefCell<Rules> = RefCell::default();
    static CLIENT: RefCell<Bans> = RefCell::default();
}

pub fn server_placement_banned(id: &str) -> bool {
    SERVER.with_borrow(|rules| rules.disabled.contains(id))
}
pub fn fire_spread() -> bool {
    SERVER.with_borrow(|rules| rules.fire_spread)
}
pub fn explosion_block_damage() -> bool {
    SERVER.with_borrow(|rules| rules.explosion_block_damage)
}
pub fn client_placement_banned(id: &str) -> bool {
    CLIENT.with_borrow(|bans| bans.contains(id))
}
pub(crate) fn forbidden(host: &dyn Host, state: BlockState) -> bool {
    let block = state.block();
    block.id(host).is_some_and(server_placement_banned)
        || host
            .block_item(block)
            .and_then(|item| item.id(host))
            .is_some_and(server_placement_banned)
}

fn parse(text: &str) -> io::Result<Rules> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "expected [placement] disabled = [\"namespace:item\", ...] and optional booleans in [world]",
        )
    };
    let table = text
        .trim_start_matches('\u{feff}')
        .parse::<toml::Table>()
        .map_err(|_| invalid())?;
    let values = table
        .get("placement")
        .and_then(|v| v.get("disabled"))
        .and_then(|v| v.as_array())
        .ok_or_else(invalid)?;
    let ids = values
        .iter()
        .map(|v| v.as_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid)?;
    // Older lists keep their item overrides and inherit safe world defaults.
    let world = table
        .get("world")
        .map(|v| v.as_table().ok_or_else(invalid))
        .transpose()?;
    let enabled = |key: &str| match world.and_then(|v| v.get(key)) {
        Some(value) => value.as_bool().ok_or_else(invalid),
        None => Ok(false),
    };
    Ok(Rules {
        disabled: Bans::from_ids(ids)
            .map_err(|msg| io::Error::new(io::ErrorKind::InvalidData, msg))?,
        fire_spread: enabled("fire_spread")?,
        explosion_block_damage: enabled("explosion_block_damage")?,
    })
}

fn read(instance: &Path) -> io::Result<Rules> {
    let dir = DataDir::open(instance, true)?;
    let leaf = Leaf::new(FILE)?;
    if !dir.occupied(leaf)? {
        dir.write_new(leaf, DEFAULT.as_bytes())?;
    }
    let (file, _) = dir.read_file(leaf)?;
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "limit is 64 KiB",
        ));
    }
    parse(&text)
}

pub struct Placement;
impl Subsystem for Placement {
    fn world_opened(&self, host: &mut dyn ServerHost) {
        let rules = read(&host.instance_dir()).unwrap_or_else(|err| {
            eprintln!("[create] {FILE}: {err}. Using protective fallback rules.");
            parse(RESTRICTED).expect("valid protective fallback")
        });
        SERVER.replace(rules);
    }
    fn entity_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut super::subsystem::Placed,
    ) -> crate::platform::Flow {
        if forbidden(&*host, event.state) {
            event.cancelled = true;
            return crate::platform::Flow::Cancel;
        }
        crate::platform::Flow::Continue
    }
    fn world_closed(&self) {
        SERVER.take();
    }
    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        self.player_entered_level(host, player);
    }
    fn player_entered_level(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let bytes = SERVER.with_borrow(|rules| rules.disabled.encode());
        net::send_to_player(host, player, CHANNEL, &bytes);
    }
    fn server_message(&self, _: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != CHANNEL {
            return false;
        }
        if data.len() <= LIMIT as usize + 1
            && let Some(bans) = Bans::decode(data)
        {
            CLIENT.replace(bans);
        }
        true
    }
    fn client_reset(&self) {
        CLIENT.take();
    }
}

#[cfg(test)]
pub(crate) fn load_test_defaults() {
    SERVER.replace(parse(RESTRICTED).unwrap());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deployer_cannot_consume_a_banned_stack_or_write_a_block() {
        use crate::glue::trains::test_server::TestServer;
        use create_engine::{deployer::Deployer, kinetics::Dir};
        let mut host = TestServer::with_states(&[("minecraft:air", 0)]);
        let mut hand = Deployer {
            held: Some(("minecraft:tnt".into(), 3)),
            ..Deployer::default()
        };
        load_test_defaults();
        let drops = crate::glue::processing::activate_deployer(
            &mut host.level(),
            [0, 2, 0],
            Dir::Down,
            &mut hand,
            1,
        );
        Placement.world_closed();
        assert!(drops.is_empty());
        assert_eq!(hand.held, Some(("minecraft:tnt".into(), 3)));
    }

    #[test]
    fn client_reset_does_not_clear_server_enforcement() {
        load_test_defaults();
        CLIENT.replace(Bans::decode(&SERVER.with_borrow(|rules| rules.disabled.encode())).unwrap());
        assert!(client_placement_banned("minecraft:tnt"));
        assert!(client_placement_banned("minecraft:elytra"));
        Placement.client_reset();
        assert!(!client_placement_banned("minecraft:tnt"));
        assert!(!client_placement_banned("minecraft:elytra"));
        assert!(server_placement_banned("minecraft:tnt"));
        assert!(server_placement_banned("minecraft:elytra"));
        Placement.world_closed();
        assert!(!server_placement_banned("minecraft:tnt"));
    }

    #[test]
    fn placement_uses_block_identity_independent_of_state_properties() {
        use crate::glue::trains::test_server::TestServer;
        let host = TestServer::with_states(&[("minecraft:tnt[unstable=false]", 0)]);
        let state = host.state("minecraft:tnt[unstable=false]");
        load_test_defaults();
        assert!(forbidden(&host, state));
        Placement.world_closed();
    }

    #[test]
    fn world_options_are_independent_of_the_placement_list() {
        let old = "[placement]\ndisabled = ['minecraft:tnt']\n";
        let rules = parse(old).unwrap();
        assert!(!rules.disabled.contains("minecraft:tnt_minecart"));
        assert!(!rules.fire_spread && !rules.explosion_block_damage);
        let rules = parse(&format!("{old}[world]\nfire_spread = true")).unwrap();
        assert!(rules.fire_spread && !rules.explosion_block_damage);
        let rules = parse(&format!("{old}[world]\nexplosion_block_damage = true")).unwrap();
        assert!(!rules.fire_spread && rules.explosion_block_damage);
        assert!(parse(&format!("{old}[world]\nfire_spread = 1")).is_err());
    }

    #[test]
    fn fresh_world_is_unrestricted() {
        let dir = crate::glue::temp_dir::TempDir::new("public-placement");
        let rules = read(dir.path()).unwrap();
        assert_eq!(rules, Rules::default());
        assert!(rules.fire_spread && rules.explosion_block_damage);
        assert_eq!(read(dir.path()).unwrap(), rules);
    }

    #[test]
    fn parse_bans() {
        let rules = parse(RESTRICTED).unwrap();
        assert!(rules.disabled.contains("minecraft:tnt"));
        assert!(rules.disabled.contains("minecraft:tnt_minecart"));
        assert!(rules.disabled.contains("minecraft:elytra"));
        assert!(!rules.disabled.contains("minecraft:iron_chestplate"));
        assert!(!rules.disabled.contains("minecraft:minecart"));
        assert!(!rules.fire_spread && !rules.explosion_block_damage);
        assert_eq!(
            parse("[placement]\ndisabled = []").unwrap(),
            Rules {
                fire_spread: false,
                explosion_block_damage: false,
                ..Rules::default()
            }
        );
        assert!(
            parse("[placement]\ndisabled = [\n # a machine\n 'create:shaft',\n]")
                .unwrap()
                .disabled
                .contains("create:shaft")
        );
        for bad in [
            "",
            "[placement]\ndisabled = 1",
            "[placement]\ndisabled = ['tnt']",
            "[placement]\ndisabled = [false]",
        ] {
            assert!(parse(bad).is_err());
        }
    }
}

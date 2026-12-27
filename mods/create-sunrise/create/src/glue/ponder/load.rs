//! An item's scenes, compiled on the structures Create ships
//! (`assets/create/ponder/<schematic>.nbt`, from the player's jar).

use crate::glue::schematics::body::decode_structure;
use crate::platform::{ClientHost, Identifier, PackType};
use create_engine::ponder::builder::compile;
use create_engine::ponder::registry::scenes_for;
use create_engine::ponder::scene::Scene;
use create_engine::ponder::world::World;
use create_engine::schematic::Structure;
use std::io::Read as _;

/// The scenes of `item` in Java's order, as the client's resources give them.
pub(super) fn scenes(host: &dyn ClientHost, item: &str) -> Vec<Scene> {
    compiled(item, |schematic| read(host, schematic))
}

/// Whether [`scenes`] gives any scene of `item`.
pub(super) fn present(host: &dyn ClientHost, item: &str) -> bool {
    any(item, |schematic| read(host, schematic))
}

fn read(host: &dyn ClientHost, schematic: &str) -> Option<Vec<u8>> {
    let name = Identifier::parse(&format!("create:ponder/{schematic}.nbt")).ok()?;
    let mut bytes = Vec::new();
    host.open_resource(PackType::ClientResources, &name)
        .ok()??
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

fn any(item: &str, read: impl Fn(&str) -> Option<Vec<u8>>) -> bool {
    scenes_for(item).any(|e| structure(e.schematic, &read).is_some())
}

/// The most cells a scene's structure may span: Create's largest has 2925, and a scene walks all
/// of them every frame, so a resource pack's endless one would hang the game.
const MOST_CELLS: i64 = 32 * 32 * 32;

/// Whether a structure of `size` can be a scene.
fn fits(size: [i32; 3]) -> bool {
    let cells = size.map(i64::from).into_iter();
    cells.fold(1, i64::saturating_mul) <= MOST_CELLS
}

/// The structure `schematic`, unless it is missing, broken or too large for a scene.
fn structure(schematic: &str, read: impl Fn(&str) -> Option<Vec<u8>>) -> Option<Structure> {
    let Some(bytes) = read(schematic) else {
        crate::create_log!("[create] no structure for the Ponder scene {schematic}");
        return None;
    };
    let structure = decode_structure(schematic, &bytes)?;
    if !fits(structure.size) {
        crate::create_log!("[create] the Ponder structure {schematic} is too large");
        return None;
    }
    Some(structure)
}

/// A scene without a structure is left out.
fn compiled(item: &str, read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<Scene> {
    scenes_for(item)
        .filter_map(|e| {
            let structure = structure(e.schematic, &read)?;
            Some(compile(World::new(&structure), e.board))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::schematics::body::encode_structure;

    #[test]
    fn a_missing_or_broken_structure_opens_nothing() {
        assert!(compiled("create:shaft", |_| None).is_empty());
        assert!(compiled("create:shaft", |_| Some(b"not a structure".to_vec())).is_empty());
        assert!(compiled("minecraft:dirt", |_| panic!("dirt has no scenes")).is_empty());
    }

    #[test]
    fn an_item_promises_only_scenes_that_open() {
        let whole = |size| {
            encode_structure(&Structure {
                data_version: None,
                size,
                palette: Vec::new(),
                blocks: Vec::new(),
                entities: Vec::new(),
            })
        };
        let one = |s: &str| {
            if s == "shaft/relay" {
                whole([1; 3])
            } else {
                None
            }
        };
        assert!(any("create:shaft", one), "one of its scenes is enough");
        assert!(!any("create:shaft", |_| None), "no jar");
        assert!(!any("create:shaft", |_| Some(b"broken".to_vec())));
        assert!(!any("create:shaft", |_| whole([1_000_000, 1, 1])));
        assert!(!any("minecraft:dirt", |_| whole([1; 3])));
    }

    #[test]
    fn a_pack_s_endless_structure_is_no_scene() {
        assert!(fits([44, 13, 15]), "larger than any of Create's");
        assert!(!fits([1_000_000, 1, 1]));
        assert!(!fits([i32::MAX; 3]));
    }
}

//! Test-only structure fixtures. Coordinates refer to the active server level.
use crate::game::ServerGame;
use serde_json::{Value, json};
use sunrise_core::nbt::Tag;
use sunrise_core::position::BlockPos;
use sunrise_gameplay_common::structure_blocks::load_settings;
use sunrise_world::worldgen::structure::{Mirror, Rotation, StructureTemplate};

type Pos = [i32; 3];
const MAX_CELLS: usize = 1_048_576;

fn key(name: &str) -> Option<String> {
    (!name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')))
    .then(|| format!("kubache_lab:{name}"))
}

fn validate(game: &ServerGame<'_>, origins: &[Pos], size: Pos, empty: bool) -> Option<Value> {
    let cells = size.into_iter().try_fold(origins.len(), |v, n| {
        v.checked_mul(usize::try_from(n).ok()?)
    });
    if origins.len() > 4096 || !matches!(cells, Some(1..=MAX_CELLS)) {
        return Some(json!({"error":"invalid blueprint volume or copy count"}));
    }
    let world = &game.common.world;
    for (i, &pos) in origins.iter().enumerate() {
        let mut last = pos;
        for a in 0..3 {
            let Some(end) = pos[a].checked_add(size[a] - 1) else {
                return Some(json!({"error":"coordinate overflow","pos":pos}));
            };
            last[a] = end;
        }
        if !game.clone_writable(pos)
            || !game.clone_writable(last)
            || !(pos[0] >> 4..=last[0] >> 4)
                .all(|x| (pos[2] >> 4..=last[2] >> 4).all(|z| world.chunks.contains_key(&(x, z))))
        {
            return Some(json!({"error":"unloaded or outside build height","pos":pos}));
        }
        if origins[..i]
            .iter()
            .any(|prev| (0..3).all(|a| prev[a].abs_diff(pos[a]) < size[a] as u32))
        {
            return Some(json!({"error":"overlapping copies","pos":pos}));
        }
        if empty {
            for y in pos[1]..=last[1] {
                for z in pos[2]..=last[2] {
                    for x in pos[0]..=last[0] {
                        if !world.is_air(world.block(x, y, z)) {
                            return Some(json!({"error":"occupied destination","pos":[x,y,z]}));
                        }
                    }
                }
            }
        }
    }
    None
}

// Create's persisted Network.Id and Source are absolute world identities.
// Keep configuration (including generator settings), let placement solve again.
fn detach_networks(tag: &mut Tag) {
    if let Some(Tag::List(blocks)) = tag.get_mut("blocks") {
        for block in blocks {
            if let Some(Tag::Compound(nbt)) = block.get_mut("nbt")
                && nbt.contains_key(&"create:fields".into())
            {
                for field in [
                    "KineticState",
                    "Speeds",
                    "Theory",
                    "Over",
                    "create:source_face",
                ] {
                    nbt.remove(&field.into());
                }
            }
        }
    }
}

pub(super) fn capture(game: &mut ServerGame<'_>, name: &str, origin: Pos, size: Pos) -> Value {
    let Some(id) = key(name) else {
        return json!({"error":"invalid blueprint name"});
    };
    if let Some(error) = validate(game, &[origin], size, false) {
        return error;
    }
    if game.template_entry(&id).is_some() {
        return json!({"error":"blueprint already exists"});
    }
    let mut tag = game.template_from_world(origin, size, false, true);
    if !matches!(tag.get("blocks"), Some(Tag::List(blocks)) if !blocks.is_empty()) {
        return json!({"error":"empty blueprint"});
    }
    detach_networks(&mut tag);
    if !game.write_template(&id, &tag) {
        return json!({"error":"could not save blueprint"});
    }
    game.server.structure_templates.remove(&id);
    json!({"tick":game.common.world.game_time,"name":name,"size":size})
}

pub(super) fn deploy(game: &mut ServerGame<'_>, name: &str, origins: Vec<Pos>) -> Value {
    let Some(id) = key(name) else {
        return json!({"error":"invalid blueprint name"});
    };
    let Some(mut entry) = game.template_entry(&id) else {
        return json!({"error":"unknown blueprint"});
    };
    let Some(transforms) = game.state_transforms() else {
        return json!({"error":"no state table"});
    };
    detach_networks(&mut entry.tag);
    let template =
        StructureTemplate::from_nbt(&entry.tag, game.common.pack.assets.registry, transforms);
    let size = template.size;
    if let Some(error) = validate(game, &origins, size, true) {
        return error;
    }
    let [palette] = template.palettes() else {
        return json!({"error":"expected one palette"});
    };
    if palette.blocks().is_empty()
        || palette
            .blocks()
            .iter()
            .any(|block| !(0..3).all(|a| (0..size[a]).contains(&block.pos[a])))
    {
        return json!({"error":"empty blueprint or invalid block offset"});
    }
    let mut settings = load_settings(Mirror::None, Rotation::None, 1.0, 1, false);
    settings.ignore_entities = true;
    for (i, &[x, y, z]) in origins.iter().enumerate() {
        if !game.place_template_object(
            &template,
            BlockPos::new(x, y, z),
            settings,
            Mirror::None,
            Rotation::None,
        ) {
            return json!({"error":"placement failed","completed":i});
        }
    }
    json!({"tick":game.common.world.game_time,"name":name,"size":size,
           "copies":origins.len(),"blocks_per_copy":palette.blocks().len()})
}

//! What the repository may hold under `create/assets`: generated block states, models, item
//! definitions naming models by id, connected-texture rules and atlas references, the port's
//! shader, Catnip's MIT placement indicator and Ponder's MIT icon sheet. Everything under Create's
//! `src/main/resources/assets/` is All Rights Reserved: textures, models, particles, sounds and
//! translations of Create's come from the player's jar through the manifest's `[[jar]]` layer,
//! never from a committed file. Where Create's jar is at hand (`$CREATE_JAR`, else the registry's
//! download cache), no committed file under `create/assets` or `create/data` may be one of the
//! jar's assets, byte for byte or as JSON (a file that holds all of a jar asset's JSON at its own
//! path, with keys added, counts as a copy).

use crate::registry::items::custom_definition;
use crate::registry::visuals::{SPINNING_TOOLS, spinner_definition};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

fn files(dir: &Path, root: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, root, out);
        } else {
            out.push(
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether a committed file of an addon's namespace (`rel` below `<namespace>/`) is one of the two
/// kinds Kubache writes itself; anything else of an addon (textures, sounds, block models,
/// blockstates, copies of its JSON) comes from the player's jar.
/// - `items/<name>.json`: the 26.3 item definition, a plain model of `<ns>:item/<name>`, or a
///   special one drawn by the port (`minecraft:special` over `<ns>:item/<name>`, renderer
///   `<ns>:<name>`).
/// - `sunrise/connected/*.json`: a connected-texture table, which only names the addon's blocks
///   and sprites.
fn addon_file_allowed(ns: &str, rel: &str, bytes: Option<&[u8]>) -> bool {
    let Some(doc) = bytes.and_then(|b| serde_json::from_slice::<Value>(b).ok()) else {
        return false;
    };
    if let Some(name) = rel
        .strip_prefix("items/")
        .and_then(|n| n.strip_suffix(".json"))
    {
        if name.is_empty() || name.contains('/') {
            return false;
        }
        return doc
            == serde_json::json!({ "model": { "type": "minecraft:model", "model": format!("{ns}:item/{name}") } })
            || doc
                == serde_json::json!({ "model": { "type": "minecraft:special", "base": format!("{ns}:item/{name}"),
                    "model": { "type": format!("{ns}:{name}") } } });
    }
    if let Some(name) = rel
        .strip_prefix("sunrise/connected/")
        .and_then(|n| n.strip_suffix(".json"))
    {
        return !name.is_empty() && !name.contains('/') && connected_table(ns, &doc);
    }
    false
}

/// A connected-texture table of namespace `ns`: only the table's keys, its blocks (ids, or
/// objects naming one) and sprites the namespace's own ids.
fn connected_table(ns: &str, doc: &Value) -> bool {
    const KEYS: [&str; 8] = [
        "method",
        "blocks",
        "sprites",
        "faces",
        "connect",
        "sheet",
        "table",
        "connect_group",
    ];
    let Some(map) = doc.as_object() else {
        return false;
    };
    let sprite = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s.starts_with(&format!("{ns}:block/")))
    };
    map.keys().all(|k| KEYS.contains(&k.as_str()))
        && map
            .get("sprites")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty() && a.iter().all(sprite))
        && map.get("sheet").is_none_or(sprite)
        && map
            .get("blocks")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                !a.is_empty()
                    && a.iter().all(|b| {
                        // A block id, or an object naming one (with the states it covers).
                        b.as_str()
                            .or_else(|| b.get("block").and_then(Value::as_str))
                            .is_some_and(|s| s.starts_with(&format!("{ns}:")))
                    })
            })
}

#[test]
fn an_addon_s_textures_models_and_blockstates_are_refused() {
    let ns = "createdieselgenerators";
    let png = b"\x89PNG\r\n\x1a\n";
    assert!(!addon_file_allowed(
        ns,
        "textures/block/oil_barrel/top.png",
        Some(png)
    ));
    assert!(!addon_file_allowed(ns, "items/hammer.png", Some(png)));
    assert!(!addon_file_allowed(
        ns,
        "sunrise/connected/oil_barrel_0.png",
        Some(png)
    ));
    assert!(!addon_file_allowed(ns, "sounds/engine.ogg", Some(b"OggS")));
    let block_model =
        br#"{"parent":"block/cube_all","textures":{"all":"createdieselgenerators:block/asphalt"}}"#;
    assert!(!addon_file_allowed(
        ns,
        "models/block/asphalt_block.json",
        Some(block_model)
    ));
    let blockstate = br#"{"variants":{"":{"model":"createdieselgenerators:block/asphalt_block"}}}"#;
    assert!(!addon_file_allowed(
        ns,
        "blockstates/asphalt_block.json",
        Some(blockstate)
    ));
    // A copy of the jar's item model under items/ is not a definition.
    assert!(!addon_file_allowed(
        ns,
        "items/hammer.json",
        Some(block_model)
    ));
    // Special definitions only for the item's own renderer, tables only of the namespace's ids.
    let special = br#"{"model":{"type":"minecraft:special","base":"createdieselgenerators:item/hammer","model":{"type":"createdieselgenerators:hammer"}}}"#;
    assert!(addon_file_allowed(ns, "items/hammer.json", Some(special)));
    assert!(!addon_file_allowed(ns, "items/lighter.json", Some(special)));
    let table = br#"{"method":"table","blocks":[{"block":"createdieselgenerators:oil_barrel"}],"sprites":["createdieselgenerators:block/oil_barrel/top"],"sheet":"createdieselgenerators:block/oil_barrel/top_connected","table":"create:rectangle"}"#;
    assert!(addon_file_allowed(
        ns,
        "sunrise/connected/oil_barrel_0.json",
        Some(table)
    ));
    let ids = br#"{"method":"table","blocks":["createdieselgenerators:distillation_tank"],"sprites":["createdieselgenerators:block/distillation_tower/distillation_tank"]}"#;
    assert!(addon_file_allowed(
        ns,
        "sunrise/connected/distillation_tank_0.json",
        Some(ids)
    ));
    let foreign = br#"{"method":"table","blocks":[{"block":"create:andesite_casing"}],"sprites":["create:block/andesite_casing"]}"#;
    assert!(!addon_file_allowed(
        ns,
        "sunrise/connected/x.json",
        Some(foreign)
    ));
    let extra = br#"{"method":"table","blocks":[{"block":"createdieselgenerators:oil_barrel"}],"sprites":["createdieselgenerators:block/oil_barrel/top"],"elements":[]}"#;
    assert!(!addon_file_allowed(
        ns,
        "sunrise/connected/y.json",
        Some(extra)
    ));
}

#[test]
fn only_approved_asset_types_are_committed() {
    let root = repo().join("create/assets");
    let mut all = Vec::new();
    files(&root, &root, &mut all);
    let (generated_connections, _) = crate::ct::native_assets();
    // What a worn piece is drawn with names the jar's sheets by id.
    let worn: std::collections::BTreeMap<String, Vec<u8>> = crate::equipment::worn_assets()
        .into_iter()
        .map(|(name, doc)| (format!("create/equipment/{name}.json"), crate::pretty(&doc)))
        .collect();
    let addons = crate::addons::read_all(&repo()).unwrap();
    let refused: Vec<&String> = all
        .iter()
        .filter(|f| {
            // An addon's item definitions name its jar's item models by id (`addons.rs`).
            if let Some(a) = addons.iter().find(|a| f.starts_with(&format!("{}/", a.namespace))) {
                let rel = &f[a.namespace.len() + 1..];
                return !addon_file_allowed(&a.namespace, rel, std::fs::read(root.join(f)).ok().as_deref());
            }
            if let Some(name) = f.strip_prefix("create/items/").and_then(|name| name.strip_suffix(".json")) {
                let Ok(bytes) = std::fs::read(root.join(f)) else { return true };
                let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else { return true };
                if SPINNING_TOOLS.iter().any(|(item, _)| *item == name) {
                    return doc != spinner_definition(name);
                }
                if let Some(custom) = custom_definition(name) {
                    return doc != custom;
                }
                return !["block", "item"].into_iter().any(|kind| {
                    doc == serde_json::json!({ "model": { "type": "minecraft:model", "model": format!("create:{kind}/{name}") } })
                });
            }
            !(f.starts_with("create/blockstates/") && f.ends_with(".json")
                || f.starts_with("create/models/block/") && f.ends_with(".json")
                || worn.get(f.as_str()).is_some_and(|expected| std::fs::read(root.join(f)).is_ok_and(|bytes| bytes == *expected))
                || generated_connections.get(&format!("assets/{f}")).is_some_and(|expected| std::fs::read(root.join(f)).is_ok_and(|bytes| bytes == *expected))
                || matches!(f.as_str(), "create/textures/gui/placement_indicator.png"
                    | "create/textures/gui/ponder_widgets.png"
                    | "create/shaders/core/textured.fsh" | "minecraft/atlases/blocks.json"
                    | "minecraft/atlases/gui.json"))
        })
        .collect();
    assert!(
        refused.is_empty(),
        "unapproved asset type; Create's protected assets come from the player's jar: {refused:?}"
    );
}

/// Whether `a` holds all of `b`: the same, or an object with each of `b`'s keys holding
/// all of `b`'s value there.
fn holds(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            b.iter().all(|(k, v)| a.get(k).is_some_and(|w| holds(w, v)))
        }
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

#[test]
fn no_committed_file_is_one_of_create_s_assets() {
    let jar = std::env::var_os("CREATE_JAR")
        .map(PathBuf::from)
        .or_else(|| {
            crate::jar::cache_dir()
                .ok()
                .map(|d| d.join(crate::jar::CREATE.file))
        })
        .filter(|p| p.is_file());
    let Some(jar) = jar else {
        eprintln!("no Create jar at hand ($CREATE_JAR or the registry's cache): skipped");
        return;
    };
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&jar).unwrap()).unwrap();
    let mut bytes_seen: HashSet<Vec<u8>> = HashSet::new();
    let mut json_seen: HashSet<String> = HashSet::new();
    let mut json_at: BTreeMap<String, Value> = BTreeMap::new();
    for i in 0..zip.len() {
        let mut e = zip.by_index(i).unwrap();
        let name = e.name().to_owned();
        if e.is_dir() || !name.starts_with("assets/") {
            continue;
        }
        let mut b = Vec::new();
        e.read_to_end(&mut b).unwrap();
        if name.ends_with(".json")
            && let Ok(v) = serde_json::from_slice::<Value>(&b)
        {
            json_seen.insert(v.to_string());
            json_at.insert(name, v);
        }
        bytes_seen.insert(b);
    }
    let mut copies = Vec::new();
    for top in ["create/assets", "create/data"] {
        let root = repo().join(top);
        let mut all = Vec::new();
        files(&root, &root, &mut all);
        for f in all {
            let b = std::fs::read(root.join(&f)).unwrap();
            let at = format!("{}/{f}", top.trim_start_matches("create/"));
            let json = serde_json::from_slice::<Value>(&b).ok();
            let copy = bytes_seen.contains(&b)
                || json.as_ref().is_some_and(|v| {
                    json_seen.contains(&v.to_string())
                        || json_at.get(&at).is_some_and(|j| holds(v, j))
                });
            if copy {
                copies.push(format!("{top}/{f}"));
            }
        }
    }
    assert!(
        copies.is_empty(),
        "committed files that are Create's All Rights Reserved assets: {copies:?}"
    );
}

#[test]
fn a_file_with_keys_added_still_holds_the_original() {
    let jar = serde_json::json!({"textures": ["a", "b"], "n": 1});
    let ours = serde_json::json!({"textures": ["a", "b"], "n": 1.0, "horizon:x": {}});
    assert!(holds(&ours, &jar));
    assert!(!holds(&serde_json::json!({"textures": ["a"]}), &jar));
}

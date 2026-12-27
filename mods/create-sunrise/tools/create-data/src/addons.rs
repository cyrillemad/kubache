//! Create addons the port carries inside the Create mod, each in its own namespace
//! (`createoreexcavation:`), described in `tools/create-data/addons/<namespace>.json`.
//!
//! A description is the port's decision about the addon, as `blocks.rs` is about Create: which of
//! its blocks and items are ported now, with what template and properties (the addon's
//! registration Java is the evidence, named in each entry's `why`), and which wait (`pending`). It
//! also pins the addon's MIT source commit and its jar on Modrinth, the second `[[jar]]` layer of
//! `create/sunrise-mod.toml`, which supplies the addon's models, textures and language files (`data = false`:
//! its data is the converted copy here).
//!
//! `create-data addons --out <repository>` writes, with no checkout and no download:
//! - every addon block in the engine's `Block` table, after Create's (`table.rs`);
//! - the addon's declarations, `create/data/<namespace>/sunrise/{block,item,fluid,creative_tab}/`.
//!
//! Given the addon's pinned jar (`--jar <namespace>=<path>`), it also converts the jar's MIT data
//! to 26.3 as overlays (`create/data/<namespace>/...`, the same conversions `registry` makes for
//! Create: recipes, loot tables), leaves out what names a block, item or fluid not ported yet, and
//! writes the 26.3 item definitions (`create/assets/<namespace>/items/`) naming the jar's item
//! models by id. Nothing is downloaded: the jar comes from the cache the launcher fills.
//!
//! A description may also list:
//! - `fluids`: world fluids with their buckets (`data/<namespace>/sunrise/fluid/<name>.json`,
//!   whose `declaration` is the file); the fluid, its `flowing_` form and its `<name>_bucket` are
//!   the addon's ids;
//! - `copy`: folders under the jar's `data/<namespace>/` kept as they are (a registry of the
//!   addon's own, `createdieselgenerators/fuel_type/`), once nothing in them names an unported id;
//! - `overrides`: a converted data file's top-level keys replaced (`merge`), each with a `why`:
//!   the port's decision against the jar's number;
//! - `recipe_types`: the addon's own recipe types the port carries (`distillation`); a recipe of
//!   another type of its namespace is left out with its machine (COE's `drilling` is read by the
//!   port without being listed: a description with no list keeps every type);
//! - `creative_tab.title` (the tab's translation key, when the addon's is not Registrate's
//!   `itemGroup.<namespace>.<name>`) and `creative_tab.items` (the tab's order, by name).
//!
//! The addon's additions to tags outside its namespace (`data/minecraft/tags/`, `data/c/tags/`)
//! are merged with what other addons put in the same file: each file holds every addon's values,
//! grouped by namespace in namespace order.

use crate::table::Row;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

pub const DIR: &str = "tools/create-data/addons";

/// One addon's description.
#[derive(Clone, Debug)]
pub struct Addon {
    pub namespace: String,
    pub doc: Value,
}

impl Addon {
    fn list<'a>(&'a self, key: &str) -> impl Iterator<Item = &'a Value> {
        self.doc[key].as_array().into_iter().flatten()
    }

    fn names(&self, key: &str) -> Vec<String> {
        self.list(key)
            .filter_map(|e| e["name"].as_str().map(str::to_owned))
            .collect()
    }

    /// The addon's blocks as rows of the engine's table.
    pub fn rows(&self) -> Vec<Row> {
        self.list("blocks")
            .map(|b| Row {
                namespace: self.namespace.clone(),
                name: b["name"].as_str().unwrap_or_default().to_owned(),
                impact: b["impact"].as_f64().unwrap_or(0.0) as f32,
                capacity: b["capacity"].as_f64().unwrap_or(0.0) as f32,
                entity: b["entity"].as_bool().unwrap_or(false),
            })
            .collect()
    }

    /// Every id the port declares in the addon's namespace: its blocks (and their items), items,
    /// and fluids with their flowing forms and buckets.
    pub fn declared(&self) -> BTreeSet<String> {
        self.names("blocks")
            .into_iter()
            .chain(self.names("items"))
            .chain(self.names("fluids"))
            .chain(self.names("fluids").iter().map(|n| format!("flowing_{n}")))
            .chain(self.buckets())
            .map(|n| format!("{}:{n}", self.namespace))
            .collect()
    }

    /// The names of the buckets the game registers for the addon's world fluids.
    fn buckets(&self) -> Vec<String> {
        self.list("fluids")
            .filter(|f| f["declaration"]["world"]["bucket"] != false)
            .filter_map(|f| f["name"].as_str().map(|n| format!("{n}_bucket")))
            .collect()
    }

    /// The names of what the addon puts in its creative tab, in order: `creative_tab.items`, or
    /// its blocks with items, then its items, then its buckets.
    fn tab_items(&self) -> Vec<String> {
        if let Some(list) = self.doc["creative_tab"]["items"].as_array() {
            return list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        self.list("blocks")
            .filter(|b| b["declaration"]["item"] == true)
            .filter_map(|b| b["name"].as_str().map(str::to_owned))
            .chain(self.names("items"))
            .chain(self.buckets())
            .collect()
    }

    /// The addon's jar on Modrinth's CDN, as `jar.rs` pins Create's.
    pub fn pin(&self) -> Result<crate::jar::Pinned, String> {
        let field = |k: &str| -> Result<&'static str, String> {
            let v = self.doc["jar"][k]
                .as_str()
                .ok_or_else(|| format!("{}: jar.{k} is missing", self.namespace))?;
            Ok(Box::leak(v.to_owned().into_boxed_str()))
        };
        Ok(crate::jar::Pinned {
            version: field("version")?,
            file: field("file")?,
            url: field("url")?,
            sha512: field("sha512")?,
        })
    }

    fn check(&self) -> Result<(), String> {
        let ns = &self.namespace;
        let ok = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
        };
        if !ok(ns) || ns == "create" || ns == "minecraft" || ns == "c" {
            return Err(format!("{ns}: not an addon namespace"));
        }
        let mut seen = BTreeSet::new();
        for key in ["blocks", "items", "fluids"] {
            for e in self.list(key) {
                let name = e["name"].as_str().unwrap_or_default();
                if !ok(name) || name.contains('.') {
                    return Err(format!("{ns}: {key} entry {e} has no valid name"));
                }
                if !seen.insert(name.to_owned()) {
                    return Err(format!("{ns}:{name} is described twice"));
                }
                if e["why"].as_str().is_none_or(str::is_empty) {
                    return Err(format!(
                        "{ns}:{name}: say why (the registration it follows)"
                    ));
                }
                if key == "fluids" {
                    if !e["declaration"].is_object() {
                        return Err(format!("{ns}:{name}: a fluid's declaration is an object"));
                    }
                } else if !e["declaration"]["template"].is_string() {
                    return Err(format!("{ns}:{name}: its declaration names no template"));
                }
            }
        }
        // A fluid's flowing form and bucket are ids of the addon too.
        for name in self
            .names("fluids")
            .iter()
            .map(|n| format!("flowing_{n}"))
            .chain(self.buckets())
        {
            if !seen.insert(name.clone()) {
                return Err(format!("{ns}:{name} is described twice"));
            }
        }
        for name in self.tab_items() {
            if !seen.contains(&name) {
                return Err(format!(
                    "{ns}: creative_tab names {name}, which it does not describe"
                ));
            }
        }
        if let Some(o) = self.doc["overrides"].as_object() {
            for (path, e) in o {
                if !path.starts_with(&format!("data/{ns}/")) || !path.ends_with(".json") {
                    return Err(format!(
                        "{ns}: override {path} is not a data file of the addon"
                    ));
                }
                if e["why"].as_str().is_none_or(str::is_empty) || !e["merge"].is_object() {
                    return Err(format!("{ns}: override {path} needs a why and a merge"));
                }
            }
        }
        if let Some(p) = self.doc["pending"].as_object() {
            for name in p.keys() {
                if seen.contains(name) {
                    return Err(format!("{ns}:{name} is both ported and pending"));
                }
            }
        }
        let pin = self.pin()?;
        if pin.sha512.len() != 128 || !pin.url.ends_with(&format!("/{}", pin.file)) {
            return Err(format!("{ns}: the jar pin is malformed"));
        }
        Ok(())
    }
}

/// Every addon description, by namespace.
pub fn read_all(repo: &Path) -> Result<Vec<Addon>, String> {
    let dir = repo.join(DIR);
    let mut paths: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    paths.sort();
    let mut out = Vec::new();
    for p in paths {
        let bytes = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let doc: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        let namespace = doc["namespace"].as_str().unwrap_or_default().to_owned();
        if p.file_stem().and_then(|s| s.to_str()) != Some(namespace.as_str()) {
            return Err(format!(
                "{}: the file is named for another namespace than {namespace:?}",
                p.display()
            ));
        }
        let addon = Addon { namespace, doc };
        addon.check()?;
        out.push(addon);
    }
    Ok(out)
}

/// The addon's declarations, as files under `create/` (path, contents).
pub fn declarations(addon: &Addon) -> Vec<(String, Value)> {
    let ns = &addon.namespace;
    let mut out = Vec::new();
    for (key, dir) in [("blocks", "block"), ("items", "item"), ("fluids", "fluid")] {
        for e in addon.list(key) {
            let name = e["name"].as_str().unwrap();
            out.push((
                format!("data/{ns}/sunrise/{dir}/{name}.json"),
                e["declaration"].clone(),
            ));
        }
    }
    // Registrate's `defaultCreativeTab(name)`: its title is `itemGroup.<namespace>.<name>`,
    // unless the addon registers its tab itself under another key (`creative_tab.title`).
    if let Some(name) = addon.doc["creative_tab"]["name"].as_str() {
        let tab = &addon.doc["creative_tab"];
        let icon = tab["icon"].as_str().unwrap_or_default();
        let title = tab["title"]
            .as_str()
            .map_or_else(|| format!("itemGroup.{ns}.{name}"), str::to_owned);
        let items: Vec<String> = addon
            .tab_items()
            .iter()
            .map(|n| format!("{ns}:{n}"))
            .collect();
        out.push((
            format!("data/{ns}/sunrise/creative_tab/{name}.json"),
            json!({
                "title": title,
                "icon": format!("{ns}:{icon}"),
                "items": items,
            }),
        ));
    }
    out
}

/// The ids of the addon's namespace a data file names (`createoreexcavation:drill`), leaving out
/// tags (`#...`) and paths (`.../ore_vein_type/iron`, `blocks/x`), which are no block or item.
fn named_ids(v: &Value, ns: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            if let Some(rest) = s.strip_prefix(&format!("{ns}:"))
                && !rest.contains('/')
            {
                out.insert(s.clone());
            }
        }
        Value::Array(a) => a.iter().for_each(|v| named_ids(v, ns, out)),
        // A `type` names a recipe, loot or condition type, a `tag` a tag (a 1.21.1 ingredient's
        // `{"tag": ...}`), `veinId` a vein recipe: none of them a block or an item.
        Value::Object(o) => o
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "type" | "tag" | "veinId"))
            .for_each(|(_, v)| named_ids(v, ns, out)),
        _ => {}
    }
}

/// A fluid ingredient in the addon's own 1.21.1 shape (`{"type": "fluid_tag", "fluid_tag": ...}`,
/// `{"type": "fluid_stack", "fluid": ...}`) in the shape Create's 1.21.1 data has and the port
/// reads (`{"type": "neoforge:tag", "tag": ...}`, `{"type": "neoforge:single", "fluid": ...}`).
fn fluid_ingredient(v: &mut Value) {
    let Some(o) = v.as_object_mut() else {
        return;
    };
    match o.get("type").and_then(Value::as_str) {
        Some("fluid_tag") => {
            if let Some(tag) = o.remove("fluid_tag") {
                o.insert("tag".into(), tag);
            }
            o.insert("type".into(), json!("neoforge:tag"));
        }
        Some("fluid_stack") => {
            o.insert("type".into(), json!("neoforge:single"));
        }
        _ => {}
    }
}

/// The overlays of the addon's jar data: (path, contents). A recipe, loot table or advancement
/// naming an id of the addon the port has not declared is left out (a load condition naming a
/// mod no one has), as is every recipe advancement (`registry` leaves Create's out too). Others
/// are converted to 26.3 where 1.21.1 differs.
pub fn data_overlays(
    addon: &Addon,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, Value>, String> {
    let ns = &addon.namespace;
    let declared = addon.declared();
    let loaded = |id: &str| matches!(id, "create" | "minecraft") || id == ns;
    let left_out = json!({ "neoforge:conditions": [
        { "type": "neoforge:mod_loaded", "modid": crate::registry::NO_MOD }
    ] });
    let copied: Vec<String> = addon
        .list("copy")
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    let recipe_types: Vec<&str> = addon
        .list("recipe_types")
        .filter_map(Value::as_str)
        .collect();
    let mut out = BTreeMap::new();
    for (path, bytes) in files {
        // The jar is the addon's own: a recipe it puts in `minecraft:` (the netherite head's
        // smithing) is its too, and moves to its namespace (a mod's files stay in its own:
        // `sunrise-mod-package`'s `check_namespace`; a recipe's id names nothing).
        // Its additions to vanilla's tags stay there (`mineable/pickaxe`): the one place a mod
        // may add to `minecraft:`.
        // Its additions to the convention tags (`c:crude_oil`) stay there too.
        let (path, rest) = match path.strip_prefix(&format!("data/{ns}/")) {
            Some(rest) => (path.clone(), rest),
            None => match path.strip_prefix("data/minecraft/") {
                Some(rest) if rest.starts_with("recipe/") => (format!("data/{ns}/{rest}"), rest),
                Some(rest) if rest.starts_with("tags/") => (path.clone(), rest),
                _ => match path.strip_prefix("data/c/") {
                    Some(rest) if rest.starts_with("tags/") => (path.clone(), rest),
                    _ => continue,
                },
            },
        };
        if files.contains_key(&format!("data/minecraft/{rest}"))
            && files.contains_key(&format!("data/{ns}/{rest}"))
        {
            return Err(format!("{path}: the jar has it in two namespaces"));
        }
        if !path.ends_with(".json") || rest.starts_with("sunrise/") {
            continue;
        }
        let mut doc: Value = serde_json::from_slice(bytes).map_err(|e| format!("{path}: {e}"))?;
        // The jar's data is not a layer (`[[jar]] data = false`): its tags come from here, without
        // the ids not ported yet. A tag left empty is not written.
        if rest.starts_with("tags/") {
            if let Some(Value::Array(values)) = doc.get_mut("values") {
                values.retain(|v| {
                    let id = v.as_str().or_else(|| v["id"].as_str()).unwrap_or_default();
                    !id.starts_with(&format!("{ns}:")) || declared.contains(id)
                });
                if values.is_empty() {
                    continue;
                }
            }
            out.insert(path.clone(), doc);
            continue;
        }
        let mut names = BTreeSet::new();
        named_ids(&doc, ns, &mut names);
        let undeclared = names.iter().any(|n| !declared.contains(n));
        // A registry of the addon's own (`fuel_type/`): kept as it is, or not at all.
        if copied.iter().any(|c| rest.starts_with(c.as_str())) {
            if !undeclared {
                out.insert(path.clone(), doc);
            }
            continue;
        }
        if undeclared || rest.starts_with("advancement/") {
            out.insert(path.clone(), left_out.clone());
            continue;
        }
        // A recipe of a type of the addon's own the port does not carry yet (`recipe_types`)
        // waits with its machine.
        let unported_type = addon.doc["recipe_types"].is_array()
            && doc["type"]
                .as_str()
                .and_then(|t| t.strip_prefix(&format!("{ns}:")))
                .is_some_and(|t| !recipe_types.contains(&t));
        if rest.starts_with("recipe/") && unported_type {
            out.insert(path.clone(), left_out.clone());
            continue;
        }
        if rest.starts_with("recipe/") {
            let Some(mut converted) = crate::registry::convert_recipe_with(doc, &loaded) else {
                out.insert(path.clone(), left_out.clone());
                continue;
            };
            if let Some(Value::Array(list)) = converted.get_mut("ingredients") {
                list.iter_mut().for_each(fluid_ingredient);
            }
            // The port's decision against the jar's numbers (the addon's `overrides`).
            if let Some(Value::Object(merge)) = addon.doc["overrides"][path.as_str()].get("merge")
                && let Some(o) = converted.as_object_mut()
            {
                for (k, v) in merge {
                    o.insert(k.clone(), v.clone());
                }
            }
            // The addon's machines name the head they need as an ingredient (`drill`).
            if let Some(o) = converted.as_object_mut()
                && let Some(d) = o.get("drill")
            {
                let d = crate::registry::ingredient(d);
                o.insert("drill".into(), d);
            }
            doc = converted;
        } else if rest.starts_with("loot_table/") {
            crate::registry::convert_loot(&mut doc).map_err(|e| format!("{path}: {e}"))?;
        } else {
            continue;
        }
        out.insert(path.clone(), doc);
    }
    if let Some(o) = addon.doc["overrides"].as_object() {
        for path in o.keys() {
            if out
                .get(path)
                .is_none_or(|d| d.get("neoforge:conditions").is_some())
            {
                return Err(format!(
                    "{ns}: override {path} names no recipe the port keeps from the jar"
                ));
            }
        }
    }
    Ok(out)
}

/// A tag file's values grouped by namespace, in namespace order, each namespace's in its own
/// order: the same file whichever addon wrote it last.
fn merged_tag(existing: Option<&[u8]>, ours: &Value, ns: &str) -> Value {
    let id = |v: &Value| {
        v.as_str()
            .or_else(|| v["id"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let namespace = |v: &Value| {
        id(v)
            .split_once(':')
            .map_or(String::new(), |(n, _)| n.to_owned())
    };
    let mut doc = ours.clone();
    let others: Vec<Value> = existing
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|d| d["values"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|v| namespace(v) != ns)
        .collect();
    let mut values: Vec<Value> = others;
    values.extend(ours["values"].as_array().cloned().unwrap_or_default());
    // A stable sort by namespace keeps each namespace's own order.
    values.sort_by_key(namespace);
    doc["values"] = Value::Array(values);
    doc
}

/// 26.3's item definitions for the addon's declared items whose model the jar has.
pub fn item_definitions(addon: &Addon, has: impl Fn(&str) -> bool) -> BTreeMap<String, Value> {
    let ns = &addon.namespace;
    let mut out = BTreeMap::new();
    for id in addon.declared() {
        let name = id.split_once(':').unwrap().1;
        let is_item = addon.names("items").iter().any(|n| n == name)
            || addon.buckets().iter().any(|n| n == name)
            || addon
                .list("blocks")
                .any(|b| b["name"] == name && b["declaration"]["item"] == true);
        // An item drawn by code names its own definition (`item_definition`, a special model).
        let own = addon
            .list("items")
            .find(|i| i["name"] == name)
            .map(|i| &i["item_definition"])
            .filter(|d| d.is_object());
        if let Some(definition) = own {
            out.insert(format!("assets/{ns}/items/{name}.json"), definition.clone());
        } else if is_item && has(&format!("assets/{ns}/models/item/{name}.json")) {
            out.insert(
                format!("assets/{ns}/items/{name}.json"),
                json!({ "model": { "type": "minecraft:model", "model": format!("{ns}:item/{name}") } }),
            );
        }
    }
    out
}

/// Whether `create/<path>` is one of the files `addons` writes for `addon`.
fn owned(addon: &Addon, path: &str, with_jar: bool) -> bool {
    let ns = &addon.namespace;
    path.starts_with(&format!("data/{ns}/sunrise/"))
        || (with_jar
            && (path.starts_with(&format!("data/{ns}/"))
                || path.starts_with(&format!("assets/{ns}/items/"))))
}

/// `create-data addons`: the engine table and every addon's declarations; with an addon's jar,
/// its overlays too. With `check`, only says whether the committed files are current.
pub fn generate(repo: &Path, jars: &BTreeMap<String, PathBuf>, check: bool) -> Result<(), String> {
    let addons = read_all(repo)?;
    let mut rows = crate::table::read_create_rows(repo)?;
    for a in &addons {
        rows.extend(a.rows());
    }
    let mod_dir = repo.join("create");
    for a in &addons {
        let mut output: BTreeMap<String, Vec<u8>> = declarations(a)
            .into_iter()
            .map(|(p, v)| (p, crate::pretty(&v)))
            .collect();
        let jar = jars.get(&a.namespace);
        if let Some(jar_path) = jar {
            let pin = a.pin()?;
            let sha = crate::jar::sha512_of(jar_path)
                .map_err(|e| format!("{}: {e}", jar_path.display()))?;
            if sha != pin.sha512 {
                return Err(format!(
                    "{}: expected the pinned {} {} (SHA-512 {})",
                    jar_path.display(),
                    a.namespace,
                    pin.version,
                    pin.sha512
                ));
            }
            let mut zip = crate::registry::open_jar(jar_path)?;
            let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
            let mut files = BTreeMap::new();
            for n in names
                .iter()
                .filter(|n| n.starts_with("data/") && n.ends_with(".json"))
            {
                files.insert(n.clone(), crate::registry::jar_bytes(&mut zip, n)?);
            }
            for (p, v) in data_overlays(a, &files)? {
                // A tag outside the addon's namespace may hold other addons' values too.
                let v = if p.starts_with(&format!("data/{}/", a.namespace)) {
                    v
                } else {
                    merged_tag(fs::read(mod_dir.join(&p)).ok().as_deref(), &v, &a.namespace)
                };
                output.insert(p, crate::pretty(&v));
            }
            for (p, v) in item_definitions(a, |p| names.iter().any(|n| n == p)) {
                output.insert(p, crate::pretty(&v));
            }
        }
        let mut current = BTreeMap::new();
        for tree in ["data", "assets"] {
            let dir = mod_dir.join(tree).join(&a.namespace);
            if dir.exists() {
                walk(&mod_dir, &dir, &mut current)?;
            }
        }
        current.retain(|p, _| owned(a, p, jar.is_some()));
        // Its additions to vanilla's tags are compared, never removed: they are not in its
        // folders, and `registry` leaves them (`registry::owned`).
        for p in output
            .keys()
            .filter(|p| !current.contains_key(*p))
            .cloned()
            .collect::<Vec<_>>()
        {
            if let Ok(bytes) = fs::read(mod_dir.join(&p)) {
                current.insert(p, bytes);
            }
        }
        for stale in current.keys().filter(|p| !output.contains_key(*p)) {
            if check {
                return Err(format!(
                    "stale addon output: {stale} (rerun create-data addons)"
                ));
            }
            fs::remove_file(mod_dir.join(stale)).map_err(|e| format!("{stale}: {e}"))?;
        }
        for (p, bytes) in &output {
            if current.get(p) == Some(bytes) {
                continue;
            }
            if check {
                return Err(format!(
                    "missing or changed addon output: {p} (rerun create-data addons)"
                ));
            }
            crate::write(&mod_dir.join(p), bytes);
        }
        println!(
            "{}: {} blocks, {} items, {} files{}",
            a.namespace,
            a.names("blocks").len(),
            a.names("items").len(),
            output.len(),
            if jar.is_some() {
                " (with the jar's data)"
            } else {
                ""
            }
        );
    }
    if check {
        let fresh = crate::table::render(&rows)?;
        let committed = fs::read_to_string(repo.join("create/src/engine/src/generated.rs"))
            .map_err(|e| e.to_string())?;
        let squash = |s: &str| s.split_whitespace().collect::<String>().replace(",]", "]");
        if squash(&fresh) != squash(&committed) {
            return Err(
                "the engine's block table is not current (rerun create-data addons)".into(),
            );
        }
        return Ok(());
    }
    crate::table::write(repo, &rows)
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    for e in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.is_dir() {
            walk(root, &p, out)?;
        } else {
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let mut bytes = Vec::new();
            fs::File::open(&p)
                .and_then(|mut f| f.read_to_end(&mut bytes))
                .map_err(|e| format!("{}: {e}", p.display()))?;
            out.insert(rel, bytes);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// `sunrise-mod-package`'s `check_namespace`, refused only when the game loads the mod: a
    /// mod's files are in its own namespaces (its id and `namespaces`), or vanilla's and the
    /// convention tags, vanilla's atlases, data maps, or Sunrise's extension tags.
    #[test]
    fn the_mod_s_files_stay_in_its_namespaces() {
        let manifest = fs::read_to_string(repo().join("create/sunrise-mod.toml")).unwrap();
        let mut owned = vec!["create".to_owned()];
        if let Some(list) = manifest
            .lines()
            .find_map(|l| l.strip_prefix("namespaces = ["))
        {
            owned.extend(
                list.trim_end_matches(']')
                    .split(',')
                    .map(|n| n.trim().trim_matches('"').to_owned()),
            );
        }
        for addon in ["createoreexcavation", "createdieselgenerators"] {
            assert!(owned.contains(&addon.to_owned()), "{owned:?}");
        }
        let mut files = BTreeMap::new();
        for tree in ["data", "assets"] {
            walk(
                &repo().join("create"),
                &repo().join("create").join(tree),
                &mut files,
            )
            .unwrap();
        }
        let refused: Vec<&String> = files
            .keys()
            .filter(|f| {
                let mut parts = f.splitn(3, '/');
                let (top, ns, rest) = (
                    parts.next().unwrap(),
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or(""),
                );
                !(owned.iter().any(|o| o == ns)
                    || (top == "data"
                        && matches!(ns, "minecraft" | "c" | "neoforge")
                        && rest.starts_with("tags/"))
                    || (top == "assets" && ns == "minecraft" && rest.starts_with("atlases/"))
                    || (top == "data" && ns == "sunrise" && rest.starts_with("tags/"))
                    || (top == "data" && rest.starts_with("data_maps/"))
                    || f.as_str() == "data/neoforge/recipe_priorities.json")
            })
            .collect();
        assert!(
            refused.is_empty(),
            "outside the mod's namespaces: {refused:?}"
        );
    }

    fn ore() -> Addon {
        read_all(&repo())
            .unwrap()
            .into_iter()
            .find(|a| a.namespace == "createoreexcavation")
            .unwrap()
    }

    #[test]
    fn descriptions_are_well_formed_and_pinned_in_the_manifest() {
        let manifest = fs::read_to_string(repo().join("create/sunrise-mod.toml")).unwrap();
        for a in read_all(&repo()).unwrap() {
            let pin = a.pin().unwrap();
            assert!(
                manifest.contains(&format!("sha512 = \"{}\"", pin.sha512)),
                "{}: the manifest's [[jar]] must layer the pinned jar",
                a.namespace
            );
            assert!(
                manifest.contains(&format!("\"{}\"", a.namespace)),
                "{}: the manifest must claim the namespace",
                a.namespace
            );
        }
    }

    #[test]
    fn the_committed_declarations_are_current() {
        let a = ore();
        for (path, doc) in declarations(&a) {
            let file = repo().join("create").join(&path);
            let committed = fs::read(&file).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert_eq!(
                committed,
                crate::pretty(&doc),
                "{path}: rerun create-data addons"
            );
        }
    }

    #[test]
    fn leaves_out_data_naming_unported_ids_and_converts_the_rest() {
        let a = ore();
        let files = BTreeMap::from([
            (
                "data/createoreexcavation/recipe/drilling/iron.json".to_owned(),
                br#"{"type":"createoreexcavation:drilling","drill":{"tag":"createoreexcavation:drills"},
                    "output":[{"id":"minecraft:raw_iron"}],"priority":0,"stress":256,"ticks":600,
                    "veinId":"createoreexcavation:ore_vein_type/iron"}"#
                    .to_vec(),
            ),
            (
                "data/createoreexcavation/recipe/extractor.json".to_owned(),
                br#"{"type":"minecraft:crafting_shaped","key":{"A":{"item":"create:andesite_alloy"}},
                    "pattern":["A"],"result":{"id":"createoreexcavation:extractor"}}"#
                    .to_vec(),
            ),
            (
                "data/createoreexcavation/loot_table/blocks/drilling_machine.json".to_owned(),
                br#"{"type":"minecraft:block","pools":[{"bonus_rolls":0.0,"rolls":1.0,
                    "conditions":[{"condition":"minecraft:survives_explosion"}],
                    "entries":[{"type":"minecraft:item","name":"createoreexcavation:drilling_machine"}]}],
                    "random_sequence":"createoreexcavation:blocks/drilling_machine"}"#
                    .to_vec(),
            ),
            (
                "data/createoreexcavation/advancement/recipes/misc/drill.json".to_owned(),
                b"{}".to_vec(),
            ),
            (
                "data/createoreexcavation/recipe/ore_vein_type/iron.json".to_owned(),
                br#"{"type":"createoreexcavation:vein","icon":{"count":1,"id":"minecraft:raw_iron"},
                    "biomeWhitelist":"minecraft:is_overworld","priority":0}"#
                    .to_vec(),
            ),
            (
                "data/minecraft/recipe/netherite_drill_smithing.json".to_owned(),
                br#"{"type":"minecraft:smithing_transform","base":{"item":"createoreexcavation:diamond_drill"},
                    "addition":{"tag":"c:ingots/netherite"},"template":{"item":"minecraft:netherite_upgrade_smithing_template"},
                    "result":{"count":1,"id":"createoreexcavation:netherite_drill"}}"#
                    .to_vec(),
            ),
            (
                "data/minecraft/tags/block/mineable/pickaxe.json".to_owned(),
                br#"{"values":["createoreexcavation:drilling_machine","createoreexcavation:extractor"]}"#.to_vec(),
            ),
            (
                "data/minecraft/tags/block/needs_diamond_tool.json".to_owned(),
                br#"{"values":["createoreexcavation:extractor"]}"#.to_vec(),
            ),
            (
                "data/createoreexcavation/tags/item/drills.json".to_owned(),
                br#"{"values":["createoreexcavation:drill"]}"#.to_vec(),
            ),
        ]);
        let out = data_overlays(&a, &files).unwrap();
        let iron = &out["data/createoreexcavation/recipe/drilling/iron.json"];
        assert_eq!(iron["drill"], "#createoreexcavation:drills");
        assert_eq!(iron["stress"], 256);
        let extractor = &out["data/createoreexcavation/recipe/extractor.json"];
        assert_eq!(
            extractor["neoforge:conditions"][0]["modid"],
            crate::registry::NO_MOD
        );
        let loot = &out["data/createoreexcavation/loot_table/blocks/drilling_machine.json"];
        assert_eq!(
            loot["pools"][0]["condition"]["type"],
            "minecraft:survives_explosion"
        );
        assert!(out.contains_key("data/createoreexcavation/advancement/recipes/misc/drill.json"));
        assert_eq!(
            out["data/createoreexcavation/tags/item/drills.json"]["values"],
            json!(["createoreexcavation:drill"])
        );
        // A recipe or vein's own type, a tag and a vein id are not unported items.
        let vein = &out["data/createoreexcavation/recipe/ore_vein_type/iron.json"];
        assert_eq!(vein["type"], "createoreexcavation:vein");
        let smithing = &out["data/createoreexcavation/recipe/netherite_drill_smithing.json"];
        assert_eq!(
            smithing["result"]["id"],
            "createoreexcavation:netherite_drill"
        );
        assert_eq!(
            out["data/minecraft/tags/block/mineable/pickaxe.json"]["values"],
            json!(["createoreexcavation:drilling_machine"])
        );
        assert!(!out.contains_key("data/minecraft/tags/block/needs_diamond_tool.json"));
        assert!(out.keys().all(|p| !p.starts_with("data/minecraft/") || p.starts_with("data/minecraft/tags/")));
    }

    /// An addon in Create: Diesel Generators' shape: fluids, a registry of its own, its own
    /// recipe types, the owner's numbers and convention tags.
    fn diesel_like() -> Addon {
        Addon {
            namespace: "cdg".into(),
            doc: json!({
                "blocks": [{"name": "engine", "why": "x",
                            "declaration": {"template": "minecraft:stone", "item": true}}],
                "items": [],
                "fluids": [{"name": "oil", "why": "x", "declaration": {"world": {"bucket": true}}}],
                "copy": ["cdg/fuel_type/"],
                "recipe_types": ["distillation"],
                "overrides": {"data/cdg/recipe/distillation/oil.json": {
                    "why": "x", "merge": {"results": [{"id": "cdg:oil", "amount": 30}]}}},
                "creative_tab": {"name": "tab", "title": "itemGroup.tab", "icon": "engine",
                                 "items": ["oil_bucket", "engine"]},
                "jar": {"version": "1", "file": "a.jar", "url": "https://x/a.jar",
                        "sha512": "0".repeat(128)},
            }),
        }
    }

    #[test]
    fn diesel_style_addon_data_is_converted() {
        let a = diesel_like();
        a.check().unwrap();
        assert!(
            a.declared().contains("cdg:flowing_oil") && a.declared().contains("cdg:oil_bucket")
        );
        let files = BTreeMap::from([
            (
                "data/cdg/recipe/distillation/oil.json".to_owned(),
                br#"{"type":"cdg:distillation","ingredients":[{"type":"fluid_tag","fluid_tag":"c:oil","amount":100}],
                    "results":[{"id":"cdg:oil","amount":50}]}"#
                    .to_vec(),
            ),
            (
                "data/cdg/recipe/fermenting/x.json".to_owned(),
                br#"{"type":"cdg:fermenting","results":[{"id":"minecraft:apple"}]}"#.to_vec(),
            ),
            (
                "data/cdg/cdg/fuel_type/oil.json".to_owned(),
                br##"{"fluid":"#c:oil","normal":{"speed":1.0}}"##.to_vec(),
            ),
            (
                "data/c/tags/fluid/oil.json".to_owned(),
                br#"{"values":["cdg:oil","cdg:flowing_oil","cdg:biodiesel"]}"#.to_vec(),
            ),
            (
                "data/cdg/recipe/mix.json".to_owned(),
                br#"{"type":"create:mixing","ingredients":[{"type":"fluid_stack","fluid":"minecraft:water","amount":100}],
                    "results":[{"id":"cdg:oil","amount":1000}]}"#
                    .to_vec(),
            ),
        ]);
        let out = data_overlays(&a, &files).unwrap();
        let oil = &out["data/cdg/recipe/distillation/oil.json"];
        assert_eq!(
            oil["ingredients"][0],
            json!({"type": "neoforge:tag", "tag": "c:oil", "amount": 100})
        );
        assert_eq!(oil["results"], json!([{"id": "cdg:oil", "amount": 30}]));
        assert!(out["data/cdg/recipe/fermenting/x.json"]["neoforge:conditions"].is_array());
        assert_eq!(
            out["data/cdg/cdg/fuel_type/oil.json"],
            json!({"fluid": "#c:oil", "normal": {"speed": 1.0}})
        );
        assert_eq!(
            out["data/c/tags/fluid/oil.json"]["values"],
            json!(["cdg:oil", "cdg:flowing_oil"])
        );
        assert_eq!(
            out["data/cdg/recipe/mix.json"]["ingredients"][0]["type"],
            "neoforge:single"
        );
        // An override that names no kept recipe is refused.
        let mut stale = diesel_like();
        stale.doc["overrides"] =
            json!({"data/cdg/recipe/distillation/gone.json": {"why": "x", "merge": {}}});
        assert!(data_overlays(&stale, &files).is_err());
        // The tab keeps its own title and order, buckets included.
        let decl = declarations(&a);
        let (_, tab) = decl
            .iter()
            .find(|(p, _)| p.contains("creative_tab"))
            .unwrap();
        assert_eq!(tab["title"], "itemGroup.tab");
        assert_eq!(tab["items"], json!(["cdg:oil_bucket", "cdg:engine"]));
        assert!(
            decl.iter()
                .any(|(p, _)| p == "data/cdg/sunrise/fluid/oil.json")
        );
    }

    #[test]
    fn a_shared_tag_holds_every_addon_s_values_by_namespace() {
        let ours = json!({"values": ["cdg:new"]});
        let merged = merged_tag(Some(br#"{"values":["zz:b","cdg:old"]}"#), &ours, "cdg");
        assert_eq!(merged["values"], json!(["cdg:new", "zz:b"]));
        // The other addon writing next gives the same file.
        let again = merged_tag(
            Some(crate::pretty(&merged).as_slice()),
            &json!({"values": ["zz:b"]}),
            "zz",
        );
        assert_eq!(again["values"], merged["values"]);
    }

    #[test]
    fn item_definitions_name_the_jar_s_models() {
        let a = ore();
        let defs = item_definitions(&a, |p| p.ends_with("/drill.json"));
        assert_eq!(
            defs["assets/createoreexcavation/items/drill.json"]["model"]["model"],
            "createoreexcavation:item/drill"
        );
        assert_eq!(defs.len(), 1);
    }

    #[test]
    fn an_item_may_name_its_own_definition() {
        let mut a = ore();
        let special = json!({ "model": { "type": "minecraft:special", "base": "createoreexcavation:item/drill" } });
        for item in a.doc["items"].as_array_mut().unwrap() {
            if item["name"] == "drill" {
                item["item_definition"] = special.clone();
            }
        }
        let defs = item_definitions(&a, |_| false);
        assert_eq!(defs["assets/createoreexcavation/items/drill.json"], special);
    }
}

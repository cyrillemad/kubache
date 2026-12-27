//! The engine's block table (`create/src/engine/src/generated.rs`): Create's blocks and the
//! blocks of the addons the port carries (`addons/*.json`), each in its own namespace, as one
//! `Block` enum.
//!
//! `compile` reads Create's rows from Create's sources and keeps them in `create_blocks.json`
//! (generated, never edited), so `addons` can rebuild the table, with every addon's rows, without
//! a Create checkout.

use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

/// Create's rows as `compile` last read them.
pub const CREATE_ROWS: &str = "tools/create-data/src/create_blocks.json";

/// One block of the table.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub namespace: String,
    pub name: String,
    /// Stress impact per RPM (`CStress.setImpact`; 0 when none is set).
    pub impact: f32,
    /// Stress capacity per RPM generated (`CStress.setCapacity`).
    pub capacity: f32,
    /// Whether the block has a block entity.
    pub entity: bool,
}

impl Row {
    pub fn id(&self) -> String {
        format!("{}:{}", self.namespace, self.name)
    }

    /// The row as `create_blocks.json` keeps it (namespace left out: every row there is Create's).
    fn to_json(&self) -> Value {
        let mut o = json!({ "name": self.name });
        if self.impact != 0.0 {
            o["impact"] = json!(f64::from(self.impact));
        }
        if self.capacity != 0.0 {
            o["capacity"] = json!(f64::from(self.capacity));
        }
        if self.entity {
            o["entity"] = json!(true);
        }
        o
    }

    pub fn from_json(namespace: &str, v: &Value) -> Result<Row, String> {
        let name = v["name"]
            .as_str()
            .ok_or_else(|| format!("a {namespace} block row without a name: {v}"))?;
        Ok(Row {
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            impact: v["impact"].as_f64().unwrap_or(0.0) as f32,
            capacity: v["capacity"].as_f64().unwrap_or(0.0) as f32,
            entity: v["entity"].as_bool().unwrap_or(false),
        })
    }
}

/// Writes Create's rows for `addons` to read.
pub fn write_create_rows(repo: &Path, rows: &[Row]) {
    let list: Vec<Value> = rows.iter().map(Row::to_json).collect();
    crate::write(&repo.join(CREATE_ROWS), &crate::pretty(&Value::Array(list)));
}

/// Create's rows as `compile` last wrote them.
pub fn read_create_rows(repo: &Path) -> Result<Vec<Row>, String> {
    let path = repo.join(CREATE_ROWS);
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    doc.as_array()
        .ok_or_else(|| format!("{}: not a list", path.display()))?
        .iter()
        .map(|v| Row::from_json("create", v))
        .collect()
}

/// The table's source text, its rows sorted by id (the order the game registers them in, Create's
/// `create:` before any addon's longer namespace). Create comes first in `NAMESPACES` whether or
/// not it sorts first.
pub fn render(rows: &[Row]) -> Result<String, String> {
    let mut rows = rows.to_vec();
    rows.sort_by_key(Row::id);
    for w in rows.windows(2) {
        if w[0].id() == w[1].id() {
            return Err(format!("{} is declared twice", w[0].id()));
        }
    }
    let mut namespaces: Vec<&str> = vec!["create"];
    for r in &rows {
        if !namespaces.contains(&r.namespace.as_str()) {
            namespaces.push(&r.namespace);
        }
    }
    // A namespace's rows must be contiguous for `in_namespace`'s binary search.
    let mut seen: Vec<&str> = Vec::new();
    for r in &rows {
        if seen.last() != Some(&r.namespace.as_str()) {
            if seen.contains(&r.namespace.as_str()) {
                return Err(format!(
                    "namespace {} does not sort as one run of ids",
                    r.namespace
                ));
            }
            seen.push(&r.namespace);
        }
    }
    let ns_index = |ns: &str| namespaces.iter().position(|n| *n == ns).unwrap();
    let ranges: Vec<(usize, usize)> = namespaces
        .iter()
        .map(|ns| {
            let start = rows.iter().position(|r| r.namespace == *ns).unwrap_or(0);
            let len = rows.iter().filter(|r| r.namespace == *ns).count();
            (start, start + len)
        })
        .collect();
    let mut variants = Vec::with_capacity(rows.len());
    for r in &rows {
        let v = if r.namespace == "create" {
            camel(&r.name)
        } else {
            format!("{}{}", camel(&r.namespace), camel(&r.name))
        };
        if v.is_empty() || !v.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(format!("{} names no Rust variant", r.id()));
        }
        if variants.contains(&v) {
            return Err(format!("{} would be a second Block::{v}", r.id()));
        }
        variants.push(v);
    }
    let n = rows.len();
    let mut rs = String::from(
        "// @generated by tools/create-data from Create 6.0.11's MIT data and the MIT data of the\n\
         // addons in tools/create-data/addons. Do not edit.\n\n\
         /// Every block of Create and of the addons the port carries, in the order the game registers\n\
         /// them (sorted by id).\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]\n\
         #[repr(u16)]\npub enum Block {\n",
    );
    for v in &variants {
        writeln!(rs, "    {v},").unwrap();
    }
    rs.push_str(
        "}\n\nimpl Block {\n    /// The namespaces of the table, Create's first; `NAMESPACE` indexes this.\n",
    );
    writeln!(
        rs,
        "    pub const NAMESPACES: [&'static str; {}] = [",
        namespaces.len()
    )
    .unwrap();
    for ns in &namespaces {
        writeln!(rs, "        {ns:?},").unwrap();
    }
    rs.push_str(
        "    ];\n\n    /// Each namespace's blocks, `start..end` of `Block as usize`, by `NAMESPACES`' index.\n",
    );
    writeln!(
        rs,
        "    pub const RANGES: [(usize, usize); {}] = [",
        namespaces.len()
    )
    .unwrap();
    for (a, b) in &ranges {
        writeln!(rs, "        ({a}, {b}),").unwrap();
    }
    rs.push_str("    ];\n\n    /// The name without its namespace, by `Block as usize`.\n");
    writeln!(rs, "    pub const NAMES: [&'static str; {n}] = [").unwrap();
    for r in &rows {
        writeln!(rs, "        {:?},", r.name).unwrap();
    }
    rs.push_str("    ];\n\n    /// The full id (`create:shaft`), by `Block as usize`; sorted.\n");
    writeln!(rs, "    pub const IDS: [&'static str; {n}] = [").unwrap();
    for r in &rows {
        writeln!(rs, "        {:?},", r.id()).unwrap();
    }
    rs.push_str("    ];\n\n    /// Each block's namespace, an index into `NAMESPACES`, by `Block as usize`.\n");
    writeln!(rs, "    pub const NAMESPACE: [u8; {n}] = [").unwrap();
    for r in &rows {
        writeln!(rs, "        {},", ns_index(&r.namespace)).unwrap();
    }
    rs.push_str("    ];\n\n    /// Stress impact per RPM (CStress.setImpact; 0 when none is set), by `Block as usize`.\n");
    writeln!(rs, "    pub const IMPACT: [f32; {n}] = [").unwrap();
    for r in &rows {
        writeln!(rs, "        {:?},", r.impact).unwrap();
    }
    rs.push_str("    ];\n\n    /// Stress capacity per RPM generated (CStress.setCapacity), by `Block as usize`.\n");
    writeln!(rs, "    pub const CAPACITY: [f32; {n}] = [").unwrap();
    for r in &rows {
        writeln!(rs, "        {:?},", r.capacity).unwrap();
    }
    rs.push_str("    ];\n\n    /// Every block, by `Block as usize`.\n");
    writeln!(rs, "    pub const ALL: [Block; {n}] = [").unwrap();
    for v in &variants {
        writeln!(rs, "        Block::{v},").unwrap();
    }
    let entities: Vec<&String> = rows
        .iter()
        .zip(&variants)
        .filter(|(r, _)| r.entity)
        .map(|(_, v)| v)
        .collect();
    rs.push_str(
        "    ];\n\n    /// The blocks with a block entity (Create's: the blocks `AllBlockEntityTypes`\n    \
         /// registers one for), sorted.\n",
    );
    writeln!(
        rs,
        "    pub const WITH_ENTITY: [Block; {}] = [",
        entities.len()
    )
    .unwrap();
    for v in entities {
        writeln!(rs, "        Block::{v},").unwrap();
    }
    rs.push_str(
        "    ];\n\n    \
         /// The block with full id `id` (`create:shaft`); a binary search, done once per state\n    \
         /// when a world opens, never in a tick.\n    \
         pub fn from_id(id: &str) -> Option<Block> {\n        \
         Self::IDS.binary_search(&id).ok().map(|i| Self::ALL[i])\n    }\n\n    \
         /// The block `name` of namespace `namespace`.\n    \
         pub fn from_namespaced(namespace: &str, name: &str) -> Option<Block> {\n        \
         let k = Self::NAMESPACES.iter().position(|n| *n == namespace)?;\n        \
         let (start, end) = Self::RANGES[k];\n        \
         Self::NAMES[start..end]\n            .binary_search(&name)\n            .ok()\n            \
         .map(|i| Self::ALL[start + i])\n    }\n\n    \
         /// Create's block `name` (without `create:`).\n    \
         pub fn from_name(name: &str) -> Option<Block> {\n        \
         let (start, end) = Self::RANGES[0];\n        \
         Self::NAMES[start..end]\n            .binary_search(&name)\n            .ok()\n            \
         .map(|i| Self::ALL[start + i])\n    }\n\n    \
         /// The name without its namespace.\n    \
         pub fn name(self) -> &'static str {\n        Self::NAMES[self as usize]\n    }\n\n    \
         /// The full id (`create:shaft`).\n    \
         pub fn id(self) -> &'static str {\n        Self::IDS[self as usize]\n    }\n\n    \
         /// The namespace (`create`).\n    \
         pub fn namespace(self) -> &'static str {\n        \
         Self::NAMESPACES[Self::NAMESPACE[self as usize] as usize]\n    }\n\n    \
         /// Whether the block is Create's own, not an addon's.\n    \
         pub fn is_create(self) -> bool {\n        Self::NAMESPACE[self as usize] == 0\n    }\n\n    \
         pub fn impact(self) -> f32 {\n        Self::IMPACT[self as usize]\n    }\n\n    \
         pub fn capacity(self) -> f32 {\n        Self::CAPACITY[self as usize]\n    }\n\n    \
         /// Whether the block has a block entity.\n    \
         pub fn has_block_entity(self) -> bool {\n        \
         Self::WITH_ENTITY.binary_search(&self).is_ok()\n    }\n}\n",
    );
    Ok(rs)
}

/// Writes the table into the engine and formats it as rustfmt does, so regenerating it changes
/// nothing.
pub fn write(repo: &Path, rows: &[Row]) -> Result<(), String> {
    let generated = repo.join("create/src/engine/src/generated.rs");
    crate::write(&generated, render(rows)?.as_bytes());
    let formatted = std::process::Command::new("rustfmt")
        .args(["--edition", "2024"])
        .arg(&generated)
        .status();
    if !formatted.is_ok_and(|s| s.success()) {
        eprintln!("create-data: rustfmt failed on {}", generated.display());
    }
    Ok(())
}

pub fn camel(name: &str) -> String {
    let mut out = String::new();
    // An addon's namespace may hold `-` and `.` too (`create-dd`); Create's names hold neither.
    for part in name.split(['_', '-', '.']) {
        let mut c = part.chars();
        if let Some(f) = c.next() {
            if out.is_empty() && f.is_ascii_digit() {
                out.push('N');
            }
            out.push(f.to_ascii_uppercase());
            out.extend(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_ids_that_name_no_variant_or_the_same_one() {
        assert!(render(&[row("create", "shaft"), row("a-b", "c")]).is_ok());
        assert_eq!(camel("a-b.c_d"), "ABCD");
        assert!(render(&[row("create", "shaft"), row("create", "_")]).is_err());
        assert!(render(&[row("create", "shaft"), row("ab", "c_d"), row("ab", "c__d")]).is_err());
    }

    fn row(ns: &str, name: &str) -> Row {
        Row {
            namespace: ns.into(),
            name: name.into(),
            impact: 0.0,
            capacity: 0.0,
            entity: false,
        }
    }

    #[test]
    fn sorts_by_id_and_keeps_create_first() {
        let rs = render(&[
            row("createoreexcavation", "drilling_machine"),
            row("create", "shaft"),
            row("create", "zinc_ore"),
        ])
        .unwrap();
        let a = rs.find("    Shaft,").unwrap();
        let b = rs.find("    ZincOre,").unwrap();
        let c = rs.find("    CreateoreexcavationDrillingMachine,").unwrap();
        assert!(a < b && b < c);
        assert!(rs.contains("(0, 2),\n        (2, 3),"));
    }

    #[test]
    fn refuses_twice_declared_ids() {
        assert!(render(&[row("create", "shaft"), row("create", "shaft")]).is_err());
    }

    /// Create's rows and the addons' descriptions give the committed table exactly.
    #[test]
    fn the_committed_table_is_current() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut rows = read_create_rows(&repo).unwrap();
        for addon in crate::addons::read_all(&repo).unwrap() {
            rows.extend(addon.rows());
        }
        let committed =
            fs::read_to_string(repo.join("create/src/engine/src/generated.rs")).unwrap();
        let fresh = render(&rows).unwrap();
        // The committed file is rustfmt's layout of the same tokens.
        let squash = |s: &str| s.split_whitespace().collect::<String>().replace(",]", "]");
        assert_eq!(
            squash(&committed),
            squash(&fresh),
            "rerun create-data addons --out ../.."
        );
    }
}

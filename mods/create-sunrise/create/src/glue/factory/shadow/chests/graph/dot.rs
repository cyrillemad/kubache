//! Optional diagnostic stream. No item components or player data in labels.
use super::{Link, Snapshot};
use std::collections::BTreeSet;

pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("KUBACHE_MATH_GRAPH").is_ok_and(|v| v == "dot"))
}

fn render<'a>(dim: usize, lines: impl IntoIterator<Item = &'a Snapshot>) -> String {
    use std::fmt::Write;
    let mut edges = BTreeSet::new();
    let mut unknown = BTreeSet::new();
    for g in lines {
        edges.extend(g.edges.iter());
        unknown.extend(g.unknown.iter().copied());
    }
    let mut out = format!("digraph factory_{dim} {{\n");
    for (a, b, link) in edges {
        let (kind, key) = match link {
            Link::Power => ("power", ""),
            Link::Fluid(k) => ("fluid", k.as_str()),
            Link::Item(k) => ("item", k.as_str()),
        };
        let name = key.split('#').next().unwrap_or_default();
        let label = if name.is_empty() {
            kind.to_owned()
        } else {
            format!("{kind} {name}")
        };
        writeln!(out, "  \"{a:?}\" -> \"{b:?}\" [label={label:?}];").unwrap();
    }
    for n in unknown {
        writeln!(out, "  \"{n:?}\" [color=red];").unwrap();
    }
    out.push_str("}\n");
    out
}

pub(super) fn print<'a>(dim: usize, lines: impl IntoIterator<Item = &'a Snapshot>) {
    use std::io::Write;
    let _ = std::io::stderr()
        .lock()
        .write_all(render(dim, lines).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::super::Node;
    use super::*;
    #[test]
    fn stable_output_deduplicates_and_omits_components() {
        let mut g = Snapshot::default();
        g.path(
            &[Node::Inventory([0; 3]), Node::Belt([1; 3])],
            "minecraft:iron_ingot#secret",
        );
        g.unknown.insert(Node::Belt([1; 3]));
        let text = render(2, [&g, &g]);
        assert_eq!(text.matches("->").count(), 1);
        assert!(text.contains("minecraft:iron_ingot") && text.contains("color=red"));
        assert!(!text.contains("secret"));
    }
}

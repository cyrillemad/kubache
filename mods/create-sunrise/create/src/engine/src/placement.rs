//! Placement is a property of an action, never of the stored stack.
use std::collections::BTreeSet;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Bans(BTreeSet<String>);

impl Bans {
    pub fn from_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Result<Self, &'static str> {
        let mut names = BTreeSet::new();
        for id in ids {
            let part = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(&c);
            let valid = id.split_once(':').is_some_and(|(ns, path)| {
                !ns.is_empty()
                    && !path.is_empty()
                    && ns.bytes().all(part)
                    && path.bytes().all(|c| part(c) || c == b'/')
            });
            if !valid || id == "minecraft:air" {
                return Err("expected a namespaced block ID, excluding air");
            }
            names.insert(id.to_owned());
        }
        Ok(Self(names))
    }

    pub fn contains(&self, id: &str) -> bool {
        self.0.contains(id)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![1];
        for id in &self.0 {
            out.extend_from_slice(id.as_bytes());
            out.push(b'\n');
        }
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let body = std::str::from_utf8(data.strip_prefix(&[1])?).ok()?;
        if !body.is_empty() && !body.ends_with('\n') {
            return None;
        }
        Self::from_ids(body.lines()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_round_trip_without_partial_matches() {
        let bans = Bans::from_ids(["minecraft:tnt", "create:shaft", "minecraft:tnt"]).unwrap();
        assert!(bans.contains("minecraft:tnt"));
        assert!(!bans.contains("minecraft:tnt_minecart"));
        assert!(!bans.contains("other:tnt"));
        assert_eq!(Bans::decode(&bans.encode()), Some(bans));
        assert_eq!(Bans::decode(&[1]), Some(Bans::default()));
        for bad in [
            &b"\x02"[..],
            b"\x01minecraft:tnt",
            b"\x01bad\n",
            b"\x01minecraft:air\n",
            b"\x01a:b:c\n",
        ] {
            assert!(Bans::decode(bad).is_none());
        }
    }
}

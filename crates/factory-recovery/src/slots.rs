//! A journal image describes a single slot over the complete original NBT.
//! Only the count byte can differ between images. Replay cannot substitute
//! arbitrary block entities, terrain, or inventory contents.
use super::*;
use sunrise_core::nbt::{self, Limits, NamedTag, Tag};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
#[repr(u8)]
pub enum Material {
    IronIngot = 1,
    Andesite = 2,
    Cobblestone = 3,
}

impl Material {
    fn id(self) -> Tag {
        Tag::String(
            match self {
                Self::IronIngot => "minecraft:iron_ingot",
                Self::Andesite => "minecraft:andesite",
                Self::Cobblestone => "minecraft:cobblestone",
            }
            .into(),
        )
    }
}

/// A plain stack with a known capacity of 64. One edited slot per column.
#[derive(Clone, Copy)]
pub struct Change {
    pub pos: [i32; 3],
    pub slot: u8,
    pub material: Material,
    pub before: u8,
    pub after: u8,
}

impl Change {
    pub(super) fn column(&self) -> Column {
        [self.pos[0] >> 4, self.pos[2] >> 4]
    }

    pub(super) fn encode(&self, base: &NamedTag) -> io::Result<Vec<u8>> {
        let mut data = vec![self.before, self.slot, self.material as u8];
        for v in self.pos {
            data.extend(v.to_le_bytes());
        }
        data.extend(nbt::write_named(base, Limits::saved()).map_err(failure)?);
        Ok(data)
    }

    pub(super) fn decode(c: Column, a: &[u8], b: &[u8]) -> io::Result<(Self, NamedTag, NamedTag)> {
        if a.len() <= 15
            || a.len() != b.len()
            || a[1..] != b[1..]
            || a[0] == b[0]
            || a[0].max(b[0]) > 64
            || a[1] >= 27
        {
            return Err(invalid());
        }
        let change = Self {
            before: a[0],
            after: b[0],
            slot: a[1],
            material: match a[2] {
                1 => Material::IronIngot,
                2 => Material::Andesite,
                3 => Material::Cobblestone,
                _ => return Err(invalid()),
            },
            pos: std::array::from_fn(|i| {
                i32::from_le_bytes(a[3 + 4 * i..7 + 4 * i].try_into().unwrap())
            }),
        };
        let (old, n) = nbt::read_named(&a[15..], Limits::saved()).map_err(failure)?;
        if n != a.len() - 15
            || !["minecraft:full", "full"]
                .into_iter()
                .any(|status| old.tag.get("Status") == Some(&Tag::String(status.into())))
            || change.column() != c
            || old.tag.get("xPos") != Some(&Tag::Int(c[0]))
            || old.tag.get("zPos") != Some(&Tag::Int(c[1]))
        {
            return Err(invalid());
        }
        let mut new = old.clone();
        change.apply(&mut new)?;
        Ok((change, old, new))
    }

    fn apply(&self, tag: &mut NamedTag) -> io::Result<()> {
        let Some(Tag::List(entities)) = tag.tag.get_mut("block_entities") else {
            return Err(invalid());
        };
        let mut matches = entities.iter_mut().filter(|e| {
            ["x", "y", "z"]
                .into_iter()
                .zip(self.pos)
                .all(|(k, v)| e.get(k) == Some(&Tag::Int(v)))
        });
        let container = matches.next().ok_or_else(invalid)?;
        if matches.next().is_some()
            || !["minecraft:chest", "minecraft:barrel"]
                .into_iter()
                .any(|id| container.get("id") == Some(&Tag::String(id.into())))
            || container.get("LootTable").is_some()
        {
            return Err(invalid());
        }
        let Some(Tag::List(items)) = container.get_mut("Items") else {
            return Err(invalid());
        };
        let mut seen = [false; 27];
        let mut at = None;
        for (i, item) in items.iter().enumerate() {
            let Some(Tag::Byte(slot @ 0..=26)) = item.get("Slot") else {
                return Err(invalid());
            };
            if std::mem::replace(&mut seen[*slot as usize], true) {
                return Err(invalid());
            }
            if *slot as u8 == self.slot {
                at = Some(i);
            }
        }
        let stack = |n: u8| {
            Tag::compound([
                ("Slot", Tag::Byte(self.slot as i8)),
                ("id", self.material.id()),
                ("count", Tag::Int(i32::from(n))),
            ])
        };
        match at {
            Some(i) if self.before > 0 && items[i] == stack(self.before) => {
                if self.after == 0 {
                    items.remove(i);
                } else {
                    items[i] = stack(self.after);
                }
            }
            None if self.before == 0 => items.push(stack(self.after)),
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

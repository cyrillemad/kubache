//! AC-01. The level remains authoritative. Only the network projection is masked.
//! Cached sections assume closed borders. At send time only ores touching a
//! border can depend on another section, which may have changed independently.
use super::{BLOCKS, Chunk, ChunkEncoder, Section};
use crate::world::World;
use std::sync::Arc;

type Pos = (i32, i32, i32);
// Same order as World::cardinal_blocks.
const FACES: [Pos; 6] = [
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
    (-1, 0, 0),
    (1, 0, 0),
];

struct State {
    solid: bool,
    replacement: Option<u32>,
}

pub(super) struct OreMask(Vec<State>);

fn host(name: &str) -> Option<&'static str> {
    let name = name.strip_prefix("minecraft:")?;
    match name {
        "nether_gold_ore" | "nether_quartz_ore" | "ancient_debris" => Some("minecraft:netherrack"),
        _ => {
            let ore = name.strip_prefix("deepslate_").unwrap_or(name);
            if !matches!(
                ore,
                "coal_ore"
                    | "copper_ore"
                    | "iron_ore"
                    | "gold_ore"
                    | "redstone_ore"
                    | "lapis_ore"
                    | "diamond_ore"
                    | "emerald_ore"
            ) {
                return None;
            }
            Some(if ore == name {
                "minecraft:stone"
            } else {
                "minecraft:deepslate"
            })
        }
    }
}

impl ChunkEncoder {
    /// Install before warming or sharing this encoder. Registry state order,
    /// not block ids, is the index used by both chunk and delta packets.
    pub fn enable_ore_mask<'a>(
        &mut self,
        states: impl IntoIterator<Item = (&'a str, bool)>,
        default_state: impl Fn(&str) -> Option<u32>,
    ) {
        let mask: Vec<_> = states
            .into_iter()
            .map(|(name, solid)| State {
                solid,
                replacement: host(name).and_then(&default_state),
            })
            .collect();
        let coder = Arc::get_mut(&mut self.coder).expect("configure before sharing");
        assert_eq!(mask.len(), coder.flags.len());
        coder.ores = Some(OreMask(mask));
        self.cache.get_mut().unwrap().clear();
    }

    pub(in crate::lan) fn visible_block(&self, world: &World, p: Pos) -> u32 {
        let v = world.block(p.0, p.1, p.2).0;
        let Some(mask) = &self.coder.ores else {
            return v;
        };
        let Some(host) = mask.host(v) else { return v };
        if world
            .cardinal_blocks(p.0, p.1, p.2)
            .iter()
            .all(|v| mask.solid(v.0))
        {
            host
        } else {
            v
        }
    }

    /// The ore itself didn't change, so the ordinary block log would miss it.
    /// Never append a position just because a *hidden* ore is there.
    pub(in crate::lan) fn reveal_ores(
        &self,
        world: &World,
        log: &mut Vec<Pos>,
        bulk: &[(i32, i32)],
    ) {
        let Some(mask) = &self.coder.ores else { return };
        for i in 0..log.len() {
            let (x, y, z) = log[i];
            if mask.solid(world.block(x, y, z).0) {
                continue;
            }
            for ((dx, dy, dz), v) in FACES.into_iter().zip(world.cardinal_blocks(x, y, z)) {
                if mask.host(v.0).is_some() {
                    log.push((x + dx, y + dy, z + dz));
                }
            }
        }
        // Bulk edits resend the column itself, but may also expose an ore
        // just across its border. Only check the four adjacent faces.
        for &(cx, cz) in bulk {
            for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let key = (cx + dx, cz + dz);
                if bulk.binary_search(&key).is_ok() {
                    continue;
                }
                let Some(c) = world.chunk_at(key.0, key.1) else {
                    continue;
                };
                for (i, s) in c.sections.iter().enumerate() {
                    if !s.blocks.maybe_has(|v| mask.host(v).is_some()) {
                        continue;
                    }
                    for h in 0..16 {
                        let y = c.min_y() + 16 * i as i32 + h;
                        for t in 0..16 {
                            let edge = |d| match d {
                                -1 => 15,
                                1 => 0,
                                _ => t,
                            };
                            let (x, z) = (16 * key.0 + edge(dx), 16 * key.1 + edge(dz));
                            if mask.host(c.get(x, y, z)).is_some()
                                && !mask.solid(world.block(x - dx, y, z - dz).0)
                            {
                                log.push((x, y, z));
                            }
                        }
                    }
                }
            }
        }
    }
}

impl OreMask {
    fn host(&self, v: u32) -> Option<u32> {
        self.0.get(v as usize)?.replacement
    }
    fn solid(&self, v: u32) -> bool {
        self.0.get(v as usize).is_some_and(|s| s.solid)
    }

    /// Mask before building the network palette so even unused entries do
    /// not disclose ore types. Never mutate the shared section.
    pub(super) fn project(
        &self,
        section: &Section,
        mut outside: impl FnMut(Pos) -> bool,
    ) -> (Option<Section>, Vec<u16>) {
        let mut edges = Vec::new();
        if !section.blocks.maybe_has(|v| self.host(v).is_some()) {
            return (None, edges);
        }
        let mut raw = [0u32; BLOCKS];
        section.unpack(&mut raw);
        let mut masked = None;
        for (i, &v) in raw.iter().enumerate() {
            let Some(replacement) = self.host(v) else {
                continue;
            };
            let (x, y, z) = local(i as u16);
            let mut border = false;
            let hidden = FACES.iter().all(|&(dx, dy, dz)| {
                let (x, y, z) = (x + dx, y + dy, z + dz);
                if (x | y | z) & !15 != 0 {
                    border = true;
                    outside((x, y, z))
                } else {
                    self.solid(raw[((y << 8) | (z << 4) | x) as usize])
                }
            });
            if hidden {
                masked
                    .get_or_insert_with(|| section.clone())
                    .set(i, replacement);
                if border {
                    edges.push(i as u16)
                }
            }
        }
        (masked, edges)
    }

    pub(super) fn edge_wire(
        &self,
        chunk: &Chunk,
        i: usize,
        world: Option<&World>,
        edges: &[u16],
        coder: &super::SectionCoder,
    ) -> Option<Arc<[u8]>> {
        let outside = |(x, y, z): Pos| {
            let wy = chunk.min_y() + 16 * i as i32 + y;
            if (x | z) & !15 == 0 {
                return self.solid(chunk.get(x, wy, z));
            }
            world.is_some_and(|w| self.solid(w.block(chunk.x * 16 + x, wy, chunk.z * 16 + z).0))
        };
        let exposed = edges.iter().any(|&index| {
            let (x, y, z) = local(index);
            FACES.iter().any(|&(dx, dy, dz)| {
                let p = (x + dx, y + dy, z + dz);
                (p.0 | p.1 | p.2) & !15 != 0 && !outside(p)
            })
        });
        if !exposed {
            return None;
        }
        let section = &chunk.sections[i];
        let (masked, _) = self.project(section, outside);
        Some(coder.encode_section(masked.as_ref().unwrap_or(section)).0)
    }
}
fn local(i: u16) -> Pos {
    (i32::from(i & 15), i32::from(i >> 8), i32::from(i >> 4 & 15))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::MIN_Y;
    use sunrise_protocol::{buf::Reader, packets::play::Clientbound, registry::Builtin};
    use sunrise_world::registry::BlockStateId;

    const NAMES: [&str; 10] = [
        "minecraft:air",
        "minecraft:stone",
        "minecraft:iron_ore",
        "minecraft:deepslate",
        "minecraft:deepslate_redstone_ore",
        "minecraft:netherrack",
        "minecraft:nether_quartz_ore",
        "minecraft:glass",
        "minecraft:water",
        "create:shaft",
    ];

    fn encoder(enabled: bool) -> ChunkEncoder {
        let mut e = ChunkEncoder::new(
            NAMES.map(|n| (Arc::from(n), n == "minecraft:water")),
            &Builtin::default(),
            &[],
            &[],
            Default::default(),
        );
        if enabled {
            e.enable_ore_mask(
                NAMES
                    .iter()
                    .enumerate()
                    .map(|(i, &n)| (n, (1..=6).contains(&i))),
                |name| NAMES.iter().position(|&s| s == name).map(|id| id as u32),
            );
        }
        e
    }

    fn set(w: &mut World, (x, y, z): Pos, v: u32) {
        let k = (x >> 4, z >> 4);
        if !w.chunks.contains_key(&k) {
            w.chunks.insert(k, Arc::new(Chunk::empty(k.0, k.1)));
        }
        let c = w.chunks.get_mut(&k).unwrap();
        Arc::make_mut(c).set(x, y, z, v);
    }

    fn buried((x, y, z): Pos, v: u32) -> World {
        let mut w = World::new(BlockStateId(0), 0);
        set(&mut w, (x, y, z), v);
        for (dx, dy, dz) in FACES {
            set(&mut w, (x + dx, y + dy, z + dz), 1);
        }
        w
    }

    fn sent(e: &ChunkEncoder, w: &World, p: Pos) -> super::super::Paletted {
        let c = w.chunk_at(p.0 >> 4, p.2 >> 4).unwrap();
        let body = e.body_in(c, w).unwrap();
        let batch = e.bodies_with(&[c], w, &|_, _| None);
        assert_eq!(batch[0].as_ref().unwrap(), &body);
        let mut r = Reader::new(&body);
        let Clientbound::LevelChunkWithLight(packet) =
            Clientbound::decode(r.varint().unwrap(), r.rest()).unwrap()
        else {
            panic!()
        };
        let mut r = Reader::new(&packet.chunk.buffer);
        sunrise_protocol::chunk::Section::read(
            &mut r,
            crate::chunk::block_strategy().global_bits,
            0,
        )
        .unwrap()
        .states
    }

    #[test]
    fn ore_mask_wire_palette_and_level_are_independent() {
        let p = (7, MIN_Y + 5, 8);
        let i = crate::chunk::index(p.0, p.1, p.2);
        let e = encoder(true);
        for (ore, rock) in [(2, 1), (4, 3), (6, 5), (9, 9)] {
            let w = buried(p, ore);
            let palette = sent(&e, &w, p);
            assert_eq!(palette.get(i), rock);
            if rock != ore as i32 {
                assert!(!palette.palette.contains(&(ore as i32)))
            }
            assert_eq!(e.visible_block(&w, p), rock as u32);
            assert_eq!(sent(&encoder(false), &w, p).get(i), ore as i32);
            assert_eq!(w.block(p.0, p.1, p.2).0, ore);
        }
    }

    #[test]
    fn ore_mask_rechecks_borders_after_warming_and_bulk_edits() {
        let e = encoder(true);
        let p = (-1, MIN_Y + 15, 0);
        let i = crate::chunk::index(p.0, p.1, p.2);
        let mut w = buried(p, 2);
        e.warm(&[w.chunk_at(-1, 0).unwrap()]);
        assert_eq!(sent(&e, &w, p).get(i), 1);
        for q in [(0, p.1, 0), (-1, p.1 + 1, 0), (-1, p.1, -1)] {
            for opening in [0, 7, 8] {
                set(&mut w, q, opening);
                assert_eq!(sent(&e, &w, p).get(i), 2);
                assert_eq!(e.visible_block(&w, p), 2);
                let mut log = vec![q];
                e.reveal_ores(&w, &mut log, &[]);
                assert!(log.contains(&p));
                if q.1 == p.1 {
                    let mut bulk_log = Vec::new();
                    e.reveal_ores(&w, &mut bulk_log, &[(q.0 >> 4, q.2 >> 4)]);
                    assert!(bulk_log.contains(&p));
                }
                set(&mut w, q, 1);
                assert_eq!(sent(&e, &w, p).get(i), 1);
                assert_eq!(e.visible_block(&w, p), 1);
            }
        }
    }
}

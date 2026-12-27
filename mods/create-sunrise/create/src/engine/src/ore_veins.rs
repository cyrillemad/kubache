//! Create Ore Excavation's hidden ore veins (tom5454, MIT, "Copyright (c) 2022 tom5454"), as
//! plain rules with no game types: which vein a chunk holds, what is left of it, where the
//! nearest one is.
//!
//! A vein is data, not blocks: at most one per chunk, chosen from the world's seed and the
//! chunk's position the first time anything asks (`OreData.populate`), as structures are placed
//! (`RandomSpreadStructurePlacement`, linear spread) with a biome tag whitelist. Only the vein's
//! draw (`random_mul`) and what was extracted are kept per chunk; the vein itself is a function
//! of the seed, so the finder never loads a chunk to know it.
//!
//! The namespace is the caller's: vein ids come in whole (`builtin(ns)`), nothing here names
//! one. The biome lookup is the caller's too (`Biomes`): the rules only say where to sample.

/// `LegacyRandomSource`, which is `java.util.Random`'s generator: the one vanilla's world
/// generation and Create Ore Excavation draw from.
#[derive(Clone, Debug)]
pub struct JavaRandom {
    seed: i64,
}

const MULTIPLIER: i64 = 0x5DEE_CE66D;
const MASK: i64 = (1 << 48) - 1;

impl JavaRandom {
    pub fn new(seed: i64) -> Self {
        let mut r = JavaRandom { seed: 0 };
        r.set_seed(seed);
        r
    }

    pub fn set_seed(&mut self, seed: i64) {
        self.seed = (seed ^ MULTIPLIER) & MASK;
    }

    pub fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(MULTIPLIER).wrapping_add(0xB) & MASK;
        (self.seed >> (48 - bits)) as i32
    }

    /// `nextInt(bound)`; `bound` must be positive.
    pub fn next_int(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        if (bound as u32).is_power_of_two() {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let val = bits % bound;
            if bits.wrapping_sub(val).wrapping_add(bound - 1) >= 0 {
                return val;
            }
        }
    }

    pub fn next_long(&mut self) -> i64 {
        let hi = self.next(32) as i64;
        let lo = self.next(32) as i64;
        (hi << 32).wrapping_add(lo)
    }

    pub fn next_float(&mut self) -> f32 {
        self.next(24) as f32 * 5.960_464_5e-8_f32
    }

    /// `WorldgenRandom.setLargeFeatureSeed`.
    pub fn set_large_feature_seed(&mut self, seed: i64, x: i32, z: i32) {
        self.set_seed(seed);
        let a = self.next_long();
        let b = self.next_long();
        self.set_seed((x as i64).wrapping_mul(a) ^ (z as i64).wrapping_mul(b) ^ seed);
    }

    /// `WorldgenRandom.setLargeFeatureWithSalt`.
    pub fn set_large_feature_with_salt(&mut self, seed: i64, x: i32, z: i32, salt: i32) {
        self.set_seed(
            (x as i64)
                .wrapping_mul(341_873_128_712)
                .wrapping_add((z as i64).wrapping_mul(132_897_987_541))
                .wrapping_add(seed)
                .wrapping_add(salt as i64),
        );
    }
}

/// Java's `Math.round(double)`.
fn java_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// `RandomSpreadStructurePlacement` with the linear spread: one candidate chunk per square of
/// `spacing` chunks, kept `separation` chunks off the square's far edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub spacing: i32,
    pub separation: i32,
    pub salt: i32,
}

impl Placement {
    /// `getPotentialStructureChunk`: the candidate chunk of the square holding chunk `[x, z]`.
    pub fn potential_chunk(&self, seed: i64, x: i32, z: i32) -> [i32; 2] {
        let sx = x.div_euclid(self.spacing);
        let sz = z.div_euclid(self.spacing);
        let mut r = JavaRandom::new(0);
        r.set_large_feature_with_salt(seed, sx, sz, self.salt);
        let room = self.spacing - self.separation;
        let dx = r.next_int(room);
        let dz = r.next_int(room);
        [sx * self.spacing + dx, sz * self.spacing + dz]
    }
}

/// `ThreeState`: whether a vein runs out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finite {
    /// As the server's config says (`default_infinite`).
    Default,
    Always,
    Never,
}

/// One kind of vein (`VeinRecipe`, a `createoreexcavation:vein` recipe).
#[derive(Clone, Debug, PartialEq)]
pub struct VeinType {
    /// The recipe's id, namespace included.
    pub id: String,
    /// The translation key of its name.
    pub name_key: String,
    pub priority: i32,
    /// A biome tag (`minecraft:is_overworld`, no `#`) the sampled biome must be in.
    pub whitelist: Option<String>,
    /// A biome tag the sampled biome must not be in.
    pub blacklist: Option<String>,
    pub finite: Finite,
    pub amount_min: f32,
    pub amount_max: f32,
    pub placement: Placement,
    /// The item its icon shows, and how many.
    pub icon: (String, u32),
}

/// The 15 veins of Create Ore Excavation 1.6.8's data (`recipe/ore_vein_type/*.json`), with
/// ids in namespace `ns`.
pub fn builtin(ns: &str) -> Vec<VeinType> {
    #[allow(clippy::type_complexity)]
    const ROWS: [(&str, &str, &str, Finite, f32, f32, i32, i32, i32, &str, u32); 15] = [
        (
            "coal",
            "item.minecraft.coal",
            "minecraft:is_overworld",
            Finite::Default,
            15.0,
            40.0,
            128,
            8,
            1042639205,
            "minecraft:coal",
            1,
        ),
        (
            "copper",
            "item.minecraft.raw_copper",
            "minecraft:is_overworld",
            Finite::Default,
            10.0,
            30.0,
            128,
            8,
            277506605,
            "minecraft:raw_copper",
            1,
        ),
        (
            "diamond",
            "item.{ns}.raw_diamond",
            "minecraft:is_overworld",
            Finite::Default,
            0.5,
            2.0,
            256,
            64,
            2078084124,
            "{ns}:raw_diamond",
            1,
        ),
        (
            "emerald",
            "item.{ns}.raw_emerald",
            "minecraft:is_overworld",
            Finite::Default,
            0.2,
            1.0,
            256,
            64,
            551829032,
            "{ns}:raw_emerald",
            1,
        ),
        (
            "glowstone",
            "item.minecraft.glowstone_dust",
            "minecraft:is_nether",
            Finite::Default,
            5.0,
            12.0,
            128,
            8,
            642680510,
            "minecraft:glowstone_dust",
            1,
        ),
        (
            "gold",
            "item.minecraft.raw_gold",
            "minecraft:is_overworld",
            Finite::Default,
            2.0,
            4.0,
            128,
            32,
            1523235716,
            "minecraft:raw_gold",
            1,
        ),
        (
            "hardened_diamond",
            "ore.coe.hardenedDiamond",
            "minecraft:is_overworld",
            Finite::Default,
            1.0,
            3.0,
            512,
            128,
            244884670,
            "{ns}:raw_diamond",
            1,
        ),
        (
            "iron",
            "item.minecraft.raw_iron",
            "minecraft:is_overworld",
            Finite::Default,
            10.0,
            30.0,
            128,
            8,
            1544847576,
            "minecraft:raw_iron",
            1,
        ),
        (
            "lapis",
            "item.minecraft.lapis_lazuli",
            "minecraft:is_overworld",
            Finite::Default,
            8.0,
            24.0,
            128,
            8,
            551334445,
            "minecraft:lapis_lazuli",
            1,
        ),
        (
            "nether_gold",
            "item.minecraft.gold_nugget",
            "minecraft:is_nether",
            Finite::Default,
            3.0,
            8.0,
            256,
            64,
            148851665,
            "minecraft:gold_nugget",
            3,
        ),
        (
            "netherite",
            "block.minecraft.ancient_debris",
            "minecraft:is_nether",
            Finite::Default,
            0.5,
            0.8,
            512,
            128,
            408736440,
            "minecraft:ancient_debris",
            1,
        ),
        (
            "quartz",
            "item.minecraft.quartz",
            "minecraft:is_nether",
            Finite::Default,
            8.0,
            24.0,
            128,
            8,
            1434658661,
            "minecraft:quartz",
            1,
        ),
        (
            "redstone",
            "item.{ns}.raw_redstone",
            "minecraft:is_overworld",
            Finite::Default,
            10.0,
            30.0,
            128,
            16,
            473161052,
            "{ns}:raw_redstone",
            1,
        ),
        (
            "water",
            "block.minecraft.water",
            "minecraft:is_overworld",
            Finite::Never,
            1.0,
            2.0,
            64,
            8,
            1195889335,
            "minecraft:water_bucket",
            1,
        ),
        (
            "zinc",
            "item.create.raw_zinc",
            "minecraft:is_overworld",
            Finite::Default,
            8.0,
            24.0,
            128,
            8,
            1768524180,
            "create:raw_zinc",
            1,
        ),
    ];
    ROWS.iter()
        .map(
            |&(name, key, tag, finite, min, max, spacing, separation, salt, icon, count)| {
                VeinType {
                    id: format!("{ns}:ore_vein_type/{name}"),
                    name_key: key.replace("{ns}", ns),
                    priority: 0,
                    whitelist: Some(tag.to_owned()),
                    blacklist: None,
                    finite,
                    amount_min: min,
                    amount_max: max,
                    placement: Placement {
                        spacing,
                        separation,
                        salt,
                    },
                    icon: (icon.replace("{ns}", ns), count),
                }
            },
        )
        .collect()
}

/// Whether a biome is in a tag, asked by the glue of the level's generator.
pub trait Biomes {
    /// Whether the biome at block `pos` (a noise cell's corner) is in biome tag `tag`.
    fn in_tag(&mut self, pos: [i32; 3], tag: &str) -> bool;
}

/// A level's build range, in blocks: the lowest y and the height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Build {
    pub min_y: i32,
    pub height: i32,
}

impl Build {
    pub const OVERWORLD: Build = Build {
        min_y: -64,
        height: 384,
    };
}

/// The block where chunk `chunk`'s vein samples its biome (`RandomSpreadGenerator.pick`): a
/// noise cell drawn from the seed, as a block position on the cell's corner.
pub fn biome_sample(seed: i64, chunk: [i32; 2], build: Build) -> [i32; 3] {
    let min_q = build.min_y >> 2;
    let max_q = min_q + (build.height >> 2) - 1;
    let mut r = JavaRandom::new(0);
    r.set_large_feature_seed(seed, chunk[0], chunk[1]);
    let qx = r.next_int(4);
    let qy = min_q + if max_q > 0 { r.next_int(max_q) } else { 0 };
    let qz = r.next_int(4);
    let qy = qy.clamp(min_q, max_q);
    [(chunk[0] * 4 + qx) * 4, qy * 4, (chunk[1] * 4 + qz) * 4]
}

/// The veins a world can hold, in the order they claim a chunk: highest priority first, then
/// by id (`RandomSpreadGenerator.loadAll`).
#[derive(Clone, Debug)]
pub struct VeinTable {
    types: Vec<VeinType>,
}

impl VeinTable {
    pub fn new(mut types: Vec<VeinType>) -> Self {
        types.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        VeinTable { types }
    }

    pub fn types(&self) -> &[VeinType] {
        &self.types
    }

    pub fn get(&self, i: usize) -> &VeinType {
        &self.types[i]
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.types.iter().position(|t| t.id == id)
    }

    /// Whether `t` may sit where chunk `chunk`'s sample falls (`VeinRecipe.canGenerate`).
    fn can_generate(t: &VeinType, pos: [i32; 3], biomes: &mut dyn Biomes) -> bool {
        if let Some(tag) = &t.blacklist
            && biomes.in_tag(pos, tag)
        {
            return false;
        }
        match &t.whitelist {
            Some(tag) => biomes.in_tag(pos, tag),
            None => true,
        }
    }

    /// The vein chunk `chunk` gets, by index: the first type whose candidate chunk it is and
    /// whose biome rule its sample passes. Types after `last` are not tried.
    fn pick_until(
        &self,
        seed: i64,
        chunk: [i32; 2],
        build: Build,
        biomes: &mut dyn Biomes,
        last: Option<usize>,
    ) -> Option<usize> {
        let mut sample = None;
        for (i, t) in self.types.iter().enumerate() {
            if t.placement.potential_chunk(seed, chunk[0], chunk[1]) == chunk {
                let pos = *sample.get_or_insert_with(|| biome_sample(seed, chunk, build));
                if Self::can_generate(t, pos, biomes) {
                    return Some(i);
                }
            }
            if last == Some(i) {
                break;
            }
        }
        None
    }

    /// The vein a chunk is given when first asked, by index; None for no vein.
    pub fn pick(
        &self,
        seed: i64,
        chunk: [i32; 2],
        build: Build,
        biomes: &mut dyn Biomes,
    ) -> Option<usize> {
        self.pick_until(seed, chunk, build, biomes, None)
    }

    /// `getNearestGenerated`: on the ring `ring` of type `i`'s placement squares around chunk
    /// `center`, the first candidate chunk that really gets type `i`, as its middle block.
    fn nearest_generated(
        &self,
        seed: i64,
        center: [i32; 2],
        ring: i32,
        i: usize,
        build: Build,
        biomes: &mut dyn Biomes,
    ) -> Option<[i32; 2]> {
        let placement = self.types[i].placement;
        let spacing = placement.spacing;
        for j in -ring..=ring {
            let edge_x = j == -ring || j == ring;
            for k in -ring..=ring {
                if !(edge_x || k == -ring || k == ring) {
                    continue;
                }
                let c = placement.potential_chunk(
                    seed,
                    center[0] + spacing * j,
                    center[1] + spacing * k,
                );
                if self.pick_until(seed, c, build, biomes, Some(i)) == Some(i) {
                    return Some([c[0] * 16 + 8, c[1] * 16 + 8]);
                }
            }
        }
        None
    }

    /// The nearest vein of any type `filter` accepts, searched out to `radius` rings
    /// (`RandomSpreadGenerator.locate`, the finder's): its chunk's middle block and type.
    /// `known` answers for a chunk whose vein is already set (a loaded chunk): `Some(None)` for
    /// none there, `None` to trust the seed.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn locate_any(
        &self,
        seed: i64,
        from: [i32; 2],
        radius: i32,
        build: Build,
        biomes: &mut dyn Biomes,
        filter: &dyn Fn(usize) -> bool,
        known: &mut dyn FnMut([i32; 2]) -> Option<Option<usize>>,
    ) -> Option<([i32; 2], usize)> {
        let center = [from[0] >> 4, from[1] >> 4];
        for ring in 0..=radius {
            let mut found = None;
            let mut best = f32::MAX;
            for i in 0..self.types.len() {
                if !filter(i) {
                    continue;
                }
                let Some(pos) = self.nearest_generated(seed, center, ring, i, build, biomes) else {
                    continue;
                };
                let d = distance(pos, from);
                if d < best {
                    let mut kind = i;
                    if let Some(set) = known([pos[0] >> 4, pos[1] >> 4]) {
                        match set {
                            Some(k) if filter(k) => kind = k,
                            _ => continue,
                        }
                    }
                    found = Some((pos, kind));
                    best = d;
                }
            }
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The nearest vein of type `i` (`/coe locate`), out to `radius` rings.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn locate(
        &self,
        seed: i64,
        i: usize,
        from: [i32; 2],
        radius: i32,
        build: Build,
        biomes: &mut dyn Biomes,
        known: &mut dyn FnMut([i32; 2]) -> Option<Option<usize>>,
    ) -> Option<[i32; 2]> {
        let center = [from[0] >> 4, from[1] >> 4];
        for ring in 0..=radius {
            if let Some(pos) = self.nearest_generated(seed, center, ring, i, build, biomes) {
                if let Some(set) = known([pos[0] >> 4, pos[1] >> 4])
                    && set != Some(i)
                {
                    continue;
                }
                return Some(pos);
            }
        }
        None
    }
}

/// `RandomSpreadGenerator.distance2d`, between two block columns.
pub fn distance(a: [i32; 2], b: [i32; 2]) -> f32 {
    let dx = (b[0] - a[0]) as f32;
    let dz = (b[1] - a[1]) as f32;
    (dx * dx + dz * dz).sqrt()
}

/// `ChunkPos.toLong`.
pub fn chunk_long(chunk: [i32; 2]) -> i64 {
    (chunk[0] as u32 as i64) | ((chunk[1] as u32 as i64) << 32)
}

/// The vein's draw in `[0, 1)` (`OreVeinGenerator.rngFromChunk(..).nextFloat()`): where its
/// size falls between the type's least and most.
pub fn random_mul(seed: i64, chunk: [i32; 2]) -> f32 {
    JavaRandom::new(seed ^ chunk_long(chunk)).next_float()
}

/// The server's settings (`createoreexcavation-server.toml`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// What a finite vein holds at a size of 1, in drilling cycles.
    pub finite_amount_base: u32,
    /// Whether veins of type `Finite::Default` never run out.
    pub default_infinite: bool,
    /// The finder's "nearby" range, in chunks.
    pub finder_near: i32,
    /// The finder's distance rounding, in blocks.
    pub finder_far: i32,
    /// The finder's cooldown, in ticks.
    pub finder_cooldown: i32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            finite_amount_base: 1000,
            default_infinite: true,
            finder_near: 1,
            finder_far: 25,
            finder_cooldown: 100,
        }
    }
}

/// A line of a config file that was not understood, by line number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    pub line: usize,
    pub why: String,
}

impl Config {
    /// Reads `key = value` lines; `#` starts a comment. Unknown keys and values out of range
    /// are reported and leave the default.
    pub fn parse(text: &str) -> (Config, Vec<Bad>) {
        let mut c = Config::default();
        let mut bad = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                bad.push(Bad {
                    line: n + 1,
                    why: format!("not `key = value`: {line}"),
                });
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let int =
                |lo: i64, hi: i64| value.parse::<i64>().ok().filter(|v| (lo..=hi).contains(v));
            let ok = match key {
                "finite_amount_base" => {
                    int(1, i32::MAX as i64).map(|v| c.finite_amount_base = v as u32)
                }
                "default_infinite" => match value {
                    "true" => {
                        c.default_infinite = true;
                        Some(())
                    }
                    "false" => {
                        c.default_infinite = false;
                        Some(())
                    }
                    _ => None,
                },
                "finder_near" => int(1, 8).map(|v| c.finder_near = v as i32),
                "finder_far" => int(1, 1000).map(|v| c.finder_far = v as i32),
                "finder_cooldown" => int(10, 1000).map(|v| c.finder_cooldown = v as i32),
                _ => {
                    bad.push(Bad {
                        line: n + 1,
                        why: format!("unknown key `{key}`"),
                    });
                    continue;
                }
            };
            if ok.is_none() {
                bad.push(Bad {
                    line: n + 1,
                    why: format!("bad value for `{key}`: {value}"),
                });
            }
        }
        (c, bad)
    }

    /// The file written when there is none.
    pub fn text(&self) -> String {
        format!(
            "# Create Ore Excavation: server settings\n\
             # Veins of the default kind never run out (false: they hold finite_amount_base x their size).\n\
             default_infinite = {}\n\
             # What a finite vein of size 1 holds, in drilling cycles.\n\
             finite_amount_base = {}\n\
             # The vein finder: nearby range in chunks (1-8), distance rounding in blocks (1-1000), cooldown in ticks (10-1000).\n\
             finder_near = {}\n\
             finder_far = {}\n\
             finder_cooldown = {}\n",
            self.default_infinite,
            self.finite_amount_base,
            self.finder_near,
            self.finder_far,
            self.finder_cooldown
        )
    }
}

/// What is left of a vein.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Infinite,
    Some(u64),
    Depleted,
}

/// What a chunk keeps of its vein (`OreData`, once populated): the type, its draw and what was
/// taken from it.
#[derive(Clone, Debug, PartialEq)]
pub struct OreData {
    /// The vein's type id; None for a chunk with no vein.
    pub vein: Option<String>,
    pub random_mul: f32,
    pub extracted: u64,
}

impl OreData {
    /// The data a chunk is given when first asked (`OreData.populate`).
    pub fn populate(
        table: &VeinTable,
        seed: i64,
        chunk: [i32; 2],
        build: Build,
        biomes: &mut dyn Biomes,
    ) -> OreData {
        match table.pick(seed, chunk, build, biomes) {
            Some(i) => OreData {
                vein: Some(table.get(i).id.clone()),
                random_mul: random_mul(seed, chunk),
                extracted: 0,
            },
            None => OreData {
                vein: None,
                random_mul: 0.0,
                extracted: 0,
            },
        }
    }

    /// `getResourcesRemaining`.
    pub fn left(&self, t: &VeinType, config: &Config) -> Left {
        let finite = match t.finite {
            Finite::Never => false,
            Finite::Always => true,
            Finite::Default => !config.default_infinite,
        };
        if !finite {
            return Left::Infinite;
        }
        let size = (t.amount_max - t.amount_min) * self.random_mul + t.amount_min;
        let total = java_round(size as f64 * config.finite_amount_base as f64).max(0) as u64;
        if self.extracted >= total {
            Left::Depleted
        } else {
            Left::Some(total - self.extracted)
        }
    }

    /// Takes `amount` cycles from the vein if it has them: false for no vein or a vein that
    /// ran out, and nothing is taken.
    pub fn extract(&mut self, table: &VeinTable, config: &Config, amount: u32) -> bool {
        let Some(t) = self
            .vein
            .as_deref()
            .and_then(|id| table.index_of(id))
            .map(|i| table.get(i))
        else {
            return false;
        };
        match self.left(t, config) {
            Left::Depleted => false,
            Left::Infinite | Left::Some(_) => {
                self.extracted = self.extracted.saturating_add(amount as u64);
                true
            }
        }
    }
}

/// What the vein finder tells its user (`OreVeinFinderItem.detect`).
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// The chunk it was used in.
    pub chunk: [i32; 2],
    /// The vein of that chunk, by type index.
    pub here: Option<usize>,
    /// The veins of the chunks around it (`finder_near`), by type index, in scan order.
    pub nearby: Vec<usize>,
    /// The nearest vein in 16 rings and its distance rounded to `finder_far` blocks.
    pub far: Option<(usize, i32)>,
}

/// The finder's search depth, in placement rings.
pub const FINDER_RINGS: i32 = 16;

/// Runs the vein finder at block column `pos`. `vein_of` gives a chunk's vein (kept or from
/// the seed); `known` as for `locate_any`.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn find(
    table: &VeinTable,
    config: &Config,
    seed: i64,
    pos: [i32; 2],
    build: Build,
    biomes: &mut dyn Biomes,
    vein_of: &mut dyn FnMut([i32; 2], &mut dyn Biomes) -> Option<usize>,
    known: &mut dyn FnMut([i32; 2]) -> Option<Option<usize>>,
) -> Finding {
    let chunk = [pos[0] >> 4, pos[1] >> 4];
    let near = config.finder_near;
    let mut here = None;
    let mut nearby = Vec::new();
    for x in -near..=near {
        for z in -near..=near {
            let v = vein_of([chunk[0] + x, chunk[1] + z], biomes);
            if x == 0 && z == 0 {
                here = v;
            } else if let Some(v) = v {
                nearby.push(v);
            }
        }
    }
    let far = table
        .locate_any(seed, pos, FINDER_RINGS, build, biomes, &|_| true, known)
        .map(|(at, i)| {
            let step = config.finder_far;
            let rounded = (distance(at, pos) / step as f32 + 0.5).floor() as i32 * step;
            (i, rounded)
        });
    Finding {
        chunk,
        here,
        nearby,
        far,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every biome is in every tag: placement alone decides.
    struct Everywhere;
    impl Biomes for Everywhere {
        fn in_tag(&mut self, _: [i32; 3], _: &str) -> bool {
            true
        }
    }

    /// Overworld everywhere, counting the asks.
    struct Overworld(usize);
    impl Biomes for Overworld {
        fn in_tag(&mut self, _: [i32; 3], tag: &str) -> bool {
            self.0 += 1;
            tag == "minecraft:is_overworld"
        }
    }

    /// Nether west of x = 0, overworld east of it.
    struct Split;
    impl Biomes for Split {
        fn in_tag(&mut self, pos: [i32; 3], tag: &str) -> bool {
            if pos[0] < 0 {
                tag == "minecraft:is_nether"
            } else {
                tag == "minecraft:is_overworld"
            }
        }
    }

    fn table() -> VeinTable {
        VeinTable::new(builtin("coe"))
    }

    #[test]
    fn java_random_matches_java_util_random() {
        // Reference values from java.util.Random on OpenJDK 25.
        let mut r = JavaRandom::new(42);
        assert_eq!(r.next(32), -1170105035);
        let mut r = JavaRandom::new(0);
        assert_eq!(r.next(32), -1155484576);
        let mut r = JavaRandom::new(0);
        assert_eq!(r.next_long(), -4962768465676381896);
        let mut r = JavaRandom::new(0);
        assert_eq!(r.next_float(), 0.730_967_76);
        let mut r = JavaRandom::new(42);
        let ints: Vec<i32> = (0..5).map(|_| r.next_int(100)).collect();
        assert_eq!(ints, [30, 63, 48, 84, 70]);
    }

    #[test]
    fn placement_matches_the_java_reference() {
        // From java.util.Random on OpenJDK 25 with vanilla's getPotentialStructureChunk formula.
        let p = Placement {
            spacing: 128,
            separation: 8,
            salt: 1544847576,
        };
        for (seed, x, z, want) in REFERENCE {
            assert_eq!(
                p.potential_chunk(*seed, *x, *z),
                *want,
                "seed {seed} at {x},{z}"
            );
        }
    }

    /// (seed, chunk x, chunk z, candidate) for iron's placement, from java.util.Random.
    const REFERENCE: &[(i64, i32, i32, [i32; 2])] = &[
        (0, 0, 0, [19, 73]),
        (0, -1, -1, [-119, -36]),
        (0, 130, -260, [147, -371]),
        (0, -5000, 7777, [-5020, 7784]),
        (0, 29999, -29999, [29978, -29995]),
        (12345, 0, 0, [115, 106]),
        (12345, -1, -1, [-80, -50]),
        (12345, 130, -260, [155, -313]),
        (12345, -5000, 7777, [-5030, 7759]),
        (12345, 29999, -29999, [30007, -30006]),
        (-8765432123456789, 0, 0, [101, 95]),
        (-8765432123456789, -1, -1, [-29, -16]),
        (-8765432123456789, 130, -260, [160, -265]),
        (-8765432123456789, -5000, 7777, [-5057, 7752]),
        (-8765432123456789, 29999, -29999, [29986, -30078]),
        (i64::MAX, 0, 0, [91, 49]),
        (i64::MAX, -1, -1, [-105, -44]),
        (i64::MAX, 130, -260, [161, -379]),
        (i64::MAX, -5000, 7777, [-5068, 7760]),
        (i64::MAX, 29999, -29999, [29992, -30003]),
    ];

    #[test]
    fn large_feature_seed_and_draw_match_the_java_reference() {
        // WorldgenRandom.setLargeFeatureSeed(777, 3, -9), then nextInt(4), nextInt(79), nextInt(4).
        let mut r = JavaRandom::new(0);
        r.set_large_feature_seed(777, 3, -9);
        assert_eq!([r.next_int(4), r.next_int(79), r.next_int(4)], [3, 42, 3]);
        // new Random(777 ^ ChunkPos.toLong(5, -7)).nextFloat()
        assert_eq!(random_mul(777, [5, -7]), 0.606_053_6);
    }

    #[test]
    fn the_candidate_is_inside_its_square_and_off_its_far_edges() {
        for t in table().types() {
            let p = t.placement;
            for (x, z) in [(0, 0), (-1, -1), (500, -700), (-3000, 12345)] {
                let c = p.potential_chunk(99, x, z);
                let sx = x.div_euclid(p.spacing);
                let sz = z.div_euclid(p.spacing);
                assert_eq!(
                    [c[0].div_euclid(p.spacing), c[1].div_euclid(p.spacing)],
                    [sx, sz]
                );
                assert!(c[0] - sx * p.spacing < p.spacing - p.separation);
                assert!(c[1] - sz * p.spacing < p.spacing - p.separation);
            }
        }
    }

    #[test]
    fn the_table_holds_the_fifteen_veins_of_the_mod_in_id_order() {
        let t = table();
        assert_eq!(t.types().len(), 15);
        let ids: Vec<&str> = t.types().iter().map(|t| t.id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert_eq!(ids[0], "coe:ore_vein_type/coal");
        let iron = t.get(t.index_of("coe:ore_vein_type/iron").unwrap());
        assert_eq!(
            iron.placement,
            Placement {
                spacing: 128,
                separation: 8,
                salt: 1544847576
            }
        );
        assert_eq!(iron.name_key, "item.minecraft.raw_iron");
        let diamond = t.get(t.index_of("coe:ore_vein_type/diamond").unwrap());
        assert_eq!(diamond.icon.0, "coe:raw_diamond");
        let water = t.get(t.index_of("coe:ore_vein_type/water").unwrap());
        assert_eq!(water.finite, Finite::Never);
    }

    #[test]
    fn a_higher_priority_claims_a_chunk_first() {
        let mut types = builtin("coe");
        types[14].priority = 5;
        let t = VeinTable::new(types);
        assert_eq!(t.get(0).id, "coe:ore_vein_type/zinc");
    }

    #[test]
    fn the_same_seed_gives_the_same_veins_and_another_seed_others() {
        let t = table();
        let veins = |seed: i64| -> Vec<Option<usize>> {
            (-40..40)
                .flat_map(|x| (-40..40).map(move |z| [x * 7, z * 7]))
                .map(|c| t.pick(seed, c, Build::OVERWORLD, &mut Overworld(0)))
                .collect()
        };
        let a = veins(12345);
        assert_eq!(a, veins(12345));
        assert_ne!(a, veins(54321));
    }

    #[test]
    fn a_chunk_gets_a_vein_only_where_its_type_places_one() {
        let t = table();
        let seed = 777;
        let mut found = 0;
        for x in -300..300 {
            for z in -20..20 {
                if let Some(i) = t.pick(seed, [x, z], Build::OVERWORLD, &mut Overworld(0)) {
                    found += 1;
                    assert_eq!(t.get(i).placement.potential_chunk(seed, x, z), [x, z]);
                    assert_eq!(
                        t.get(i).whitelist.as_deref(),
                        Some("minecraft:is_overworld")
                    );
                }
            }
        }
        // 24 000 chunks, about 11 overworld types at one per 128² or 256² or 512² chunks.
        assert!(found > 5 && found < 200, "{found}");
    }

    #[test]
    fn the_biome_tag_decides_between_overworld_and_nether_veins() {
        let t = table();
        let seed = 31337;
        for x in -400..400 {
            for z in -10..10 {
                let Some(i) = t.pick(seed, [x, z], Build::OVERWORLD, &mut Split) else {
                    continue;
                };
                let tag = t.get(i).whitelist.clone().unwrap();
                let sample = biome_sample(seed, [x, z], Build::OVERWORLD);
                let want = if sample[0] < 0 {
                    "minecraft:is_nether"
                } else {
                    "minecraft:is_overworld"
                };
                assert_eq!(tag, want);
            }
        }
    }

    #[test]
    fn the_biome_sample_lies_in_the_chunk_and_the_build_range() {
        for c in [[0, 0], [-1, 5], [1000, -1000]] {
            let p = biome_sample(4, c, Build::OVERWORLD);
            assert_eq!([p[0] >> 4, p[2] >> 4], c);
            assert!(p[1] >= -64 && p[1] < 320);
            assert_eq!(p[0] % 4, 0);
            let n = biome_sample(
                4,
                c,
                Build {
                    min_y: 0,
                    height: 256,
                },
            );
            assert!(n[1] >= 0 && n[1] < 256);
        }
    }

    #[test]
    fn the_biome_is_sampled_once_per_chunk() {
        let t = table();
        let mut b = Overworld(0);
        for x in 0..2000 {
            let before = b.0;
            t.pick(5, [x, 3], Build::OVERWORLD, &mut b);
            assert!(b.0 - before <= 15);
        }
    }

    #[test]
    fn infinite_by_default_and_finite_when_the_server_says() {
        let t = table();
        let iron = t.get(t.index_of("coe:ore_vein_type/iron").unwrap());
        let water = t.get(t.index_of("coe:ore_vein_type/water").unwrap());
        let mut d = OreData {
            vein: Some(iron.id.clone()),
            random_mul: 0.5,
            extracted: 0,
        };
        let c = Config::default();
        assert_eq!(d.left(iron, &c), Left::Infinite);
        let finite = Config {
            default_infinite: false,
            ..c
        };
        // (30 - 10) * 0.5 + 10 = 20, times 1000.
        assert_eq!(d.left(iron, &finite), Left::Some(20_000));
        assert_eq!(d.left(water, &finite), Left::Infinite);
        assert!(d.extract(&t, &finite, 19_999));
        assert_eq!(d.left(iron, &finite), Left::Some(1));
        assert!(d.extract(&t, &finite, 1));
        assert_eq!(d.left(iron, &finite), Left::Depleted);
        assert!(!d.extract(&t, &finite, 1));
        assert_eq!(d.extracted, 20_000);
        // Infinite veins still count what was taken.
        assert!(d.extract(&t, &c, 5));
        assert_eq!(d.extracted, 20_005);
        let mut none = OreData {
            vein: None,
            random_mul: 0.0,
            extracted: 0,
        };
        assert!(!none.extract(&t, &c, 1));
    }

    #[test]
    fn populate_draws_the_size_from_the_chunk() {
        let t = table();
        let seed = 2024;
        let chunk = (0..100_000)
            .map(|x| [x, 0])
            .find(|&c| t.pick(seed, c, Build::OVERWORLD, &mut Everywhere).is_some())
            .unwrap();
        let d = OreData::populate(&t, seed, chunk, Build::OVERWORLD, &mut Everywhere);
        assert!(d.vein.is_some());
        assert_eq!(d.random_mul, random_mul(seed, chunk));
        assert!((0.0..1.0).contains(&d.random_mul));
        assert_eq!(
            d,
            OreData::populate(&t, seed, chunk, Build::OVERWORLD, &mut Everywhere)
        );
    }

    #[test]
    fn chunk_long_is_vanillas() {
        assert_eq!(chunk_long([1, 2]), 0x2_0000_0001);
        assert_eq!(chunk_long([-1, 0]), 0xFFFF_FFFF);
        assert_eq!(chunk_long([0, -1]), -0x1_0000_0000);
    }

    #[test]
    fn locate_finds_a_vein_that_pick_agrees_with() {
        let t = table();
        let seed = 99;
        let iron = t.index_of("coe:ore_vein_type/iron").unwrap();
        let at = t
            .locate(
                seed,
                iron,
                [100, -200],
                100,
                Build::OVERWORLD,
                &mut Overworld(0),
                &mut |_| None,
            )
            .unwrap();
        let chunk = [at[0] >> 4, at[1] >> 4];
        assert_eq!(
            t.pick(seed, chunk, Build::OVERWORLD, &mut Overworld(0)),
            Some(iron)
        );
        assert_eq!([at[0] & 15, at[1] & 15], [8, 8]);
    }

    #[test]
    fn locate_skips_a_chunk_whose_kept_vein_differs() {
        let t = table();
        let seed = 99;
        let iron = t.index_of("coe:ore_vein_type/iron").unwrap();
        let first = t
            .locate(
                seed,
                iron,
                [0, 0],
                100,
                Build::OVERWORLD,
                &mut Overworld(0),
                &mut |_| None,
            )
            .unwrap();
        let removed = [first[0] >> 4, first[1] >> 4];
        let second = t
            .locate(
                seed,
                iron,
                [0, 0],
                100,
                Build::OVERWORLD,
                &mut Overworld(0),
                &mut |c| (c == removed).then_some(None),
            )
            .unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn the_finder_reports_here_nearby_and_far_without_loading_anything() {
        let t = table();
        let seed = 4242;
        let c = Config::default();
        // A chunk with a vein, found by the seed alone.
        let chunk = (0..100_000)
            .map(|x| [x, 7])
            .find(|&ch| {
                t.pick(seed, ch, Build::OVERWORLD, &mut Overworld(0))
                    .is_some()
            })
            .unwrap();
        let pos = [chunk[0] * 16 + 3, chunk[1] * 16 + 12];
        let mut kept: HashMap<[i32; 2], Option<usize>> = HashMap::new();
        let mut vein_of = |ch: [i32; 2], b: &mut dyn Biomes| {
            *kept
                .entry(ch)
                .or_insert_with(|| t.pick(seed, ch, Build::OVERWORLD, b))
        };
        let f = find(
            &t,
            &c,
            seed,
            pos,
            Build::OVERWORLD,
            &mut Overworld(0),
            &mut vein_of,
            &mut |_| None,
        );
        assert_eq!(f.chunk, chunk);
        assert!(f.here.is_some());
        assert_eq!(kept.len(), 9);
        // The nearest vein is this chunk's own, at most a chunk diagonal away, rounded to 25.
        let (kind, dist) = f.far.unwrap();
        assert_eq!(Some(kind), f.here);
        assert!(dist == 0 || dist == 25, "{dist}");
    }

    #[test]
    fn the_finder_rounds_the_distance_to_its_step() {
        let t = table();
        let seed = 4242;
        let c = Config {
            finder_far: 100,
            ..Config::default()
        };
        let f = find(
            &t,
            &c,
            seed,
            [5_000, -9_000],
            Build::OVERWORLD,
            &mut Overworld(0),
            &mut |_, _| None,
            &mut |_| None,
        );
        let (_, dist) = f.far.expect("some vein within 16 rings of 128 chunks");
        assert_eq!(dist % 100, 0);
    }

    #[test]
    fn no_vein_in_a_level_with_no_matching_biome() {
        struct Nowhere;
        impl Biomes for Nowhere {
            fn in_tag(&mut self, _: [i32; 3], _: &str) -> bool {
                false
            }
        }
        let t = table();
        let f = find(
            &t,
            &Config::default(),
            1,
            [0, 0],
            Build::OVERWORLD,
            &mut Nowhere,
            &mut |_, _| None,
            &mut |_| None,
        );
        assert_eq!(f.far, None);
    }

    #[test]
    fn the_config_reads_its_keys_and_reports_the_rest() {
        let (c, bad) = Config::parse(
            "default_infinite = false\nfinite_amount_base=500 # half\nfinder_near = 9\nnope = 1\n",
        );
        assert!(!c.default_infinite);
        assert_eq!(c.finite_amount_base, 500);
        assert_eq!(c.finder_near, 1);
        assert_eq!(bad.iter().map(|b| b.line).collect::<Vec<_>>(), [3, 4]);
        let (d, bad) = Config::parse(&Config::default().text());
        assert_eq!(d, Config::default());
        assert!(bad.is_empty());
    }

    #[test]
    fn every_candidate_stays_in_its_square_and_off_the_far_edges() {
        for t in builtin("coe") {
            let p = t.placement;
            for seed in [-7_i64, 0, 123_456_789, i64::MIN, i64::MAX] {
                for sx in -3..3 {
                    for sz in -3..3 {
                        let first = p.potential_chunk(seed, sx * p.spacing, sz * p.spacing);
                        for c in first {
                            let lo = c.div_euclid(p.spacing) * p.spacing;
                            assert!(c - lo < p.spacing - p.separation, "{} {c}", t.id);
                        }
                        assert_eq!(first[0].div_euclid(p.spacing), sx);
                        assert_eq!(first[1].div_euclid(p.spacing), sz);
                        // Every chunk of the square names the same candidate.
                        for d in [[p.spacing - 1, 0], [0, p.spacing - 1], [3, 5]] {
                            let x = sx * p.spacing + d[0].min(p.spacing - 1);
                            let z = sz * p.spacing + d[1].min(p.spacing - 1);
                            assert_eq!(p.potential_chunk(seed, x, z), first);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn java_random_stays_in_range() {
        let bounds = [
            1,
            2,
            3,
            7,
            8,
            16,
            17,
            64,
            100,
            1 << 30,
            (1 << 30) + 1,
            i32::MAX,
        ];
        for seed in [-1_i64, 0, 42, i64::MIN, i64::MAX] {
            let mut r = JavaRandom::new(seed);
            for &bound in &bounds {
                for _ in 0..200 {
                    let v = r.next_int(bound);
                    assert!((0..bound).contains(&v), "{bound} {v}");
                }
            }
            for _ in 0..500 {
                let f = r.next_float();
                assert!((0.0..1.0).contains(&f), "{f}");
            }
        }
    }

    #[test]
    fn a_picked_chunk_is_its_veins_candidate_and_extraction_only_lowers_what_is_left() {
        let t = table();
        let config = Config {
            default_infinite: false,
            finite_amount_base: 3,
            ..Config::default()
        };
        let mut seen = 0;
        for cx in -40..40 {
            for cz in -40..40 {
                let Some(i) = t.pick(99, [cx, cz], Build::OVERWORLD, &mut Everywhere) else {
                    continue;
                };
                seen += 1;
                let v = t.get(i);
                assert_eq!(v.placement.potential_chunk(99, cx, cz), [cx, cz]);
                let mut d = OreData::populate(&t, 99, [cx, cz], Build::OVERWORLD, &mut Everywhere);
                assert_eq!(d.vein.as_deref(), Some(v.id.as_str()));
                assert!((0.0..1.0).contains(&d.random_mul));
                let mut before = d.left(v, &config);
                for _ in 0..50 {
                    let took = d.extract(&t, &config, 1);
                    let now = d.left(v, &config);
                    match (before, now) {
                        (Left::Infinite, Left::Infinite) => assert!(took),
                        (Left::Some(a), Left::Some(b)) => assert!(took && b + 1 == a),
                        (Left::Some(1), Left::Depleted) => assert!(took),
                        (Left::Depleted, Left::Depleted) => assert!(!took),
                        other => panic!("{} went {other:?}", v.id),
                    }
                    before = now;
                }
            }
        }
        assert!(seen > 0);
    }
}

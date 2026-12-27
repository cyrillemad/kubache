//! The oil in the chunks (`OilChunksSavedData`): a function of the seed and what is left in
//! each chunk, every field finite. Read by the pumpjack and the oil scanner. D2.
//!
//! No simulation: the amount of a chunk is computed when asked and stored only once drawn.
//!
//! - **The base** of a chunk is `getBaseOilAmount`: the mod's own Perlin noise of the seed at the
//!   chunk (`PerlinNoise.create(RandomSource.create(seed), [-2, -1, 0, 1])`, the new
//!   initialization), squared and scaled by the chunk's biomes. Computed here in `f64` and cut
//!   to `f32` where the mod does (the core's noise is `f32` throughout, which moves the
//!   threshold). Checked bit for bit against 1.21.1's own classes (`JAVA_POINTS`, `JAVA_GRID`).
//! - **No chunk is bottomless** (owner, 16.12): the original's `OIL_CHUNK_INFINITE_THRESHOLD`
//!   (10 000 000, then `Integer.MAX_VALUE`) is not carried over. A chunk above it is only
//!   richer.
//! - **What is left** after the first stroke is the chunk's own number (the glue's attachment);
//!   a drawn-out chunk holds 0 and its base is never asked again.

/// The settings of the oil (`oil.cfg`), the original's `CDGConfig` "Oil Config" less the
/// bottomless chunks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// `Normal oil chunks oil amount multiplier`.
    pub normal_multiplier: f64,
    /// `High oil chunks oil amount multiplier`: a chunk with a biome of `#oil_biomes`.
    pub high_multiplier: f64,
    /// `Oil chunk threshold`: a chunk under it holds none.
    pub threshold: u32,
    /// `Disable normal oil chunks`, `Disable high oil chunks`.
    pub disable_normal: bool,
    pub disable_high: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            normal_multiplier: 1.3,
            high_multiplier: 2.0,
            threshold: 4_000_000,
            disable_normal: false,
            disable_high: false,
        }
    }
}

/// A line of `oil.cfg` that was not understood, by line number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    pub line: usize,
    pub why: String,
}

impl Config {
    /// Reads `oil.cfg`: `key = value` lines, `#` comments; a line not understood keeps the
    /// default and is reported.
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
            let mul = || {
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|v| (0.0..=100.0).contains(v))
            };
            let flag = || match value {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            let ok = match key {
                "normal_multiplier" => mul().map(|v| c.normal_multiplier = v),
                "high_multiplier" => mul().map(|v| c.high_multiplier = v),
                "threshold" => value
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v <= i32::MAX as u32)
                    .map(|v| c.threshold = v),
                "disable_normal" => flag().map(|v| c.disable_normal = v),
                "disable_high" => flag().map(|v| c.disable_high = v),
                _ => {
                    bad.push(Bad {
                        line: n + 1,
                        why: format!("unknown setting `{key}`"),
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

    /// The file as written when there is none, with these values.
    pub fn text(&self) -> String {
        format!(
            "# Create: Diesel Generators: the oil in the chunks\n\
             # A chunk's oil is ((noise + 1) / 1.6)^2 x 7 000 000 x a multiplier: high when any biome of the\n\
             # chunk is in #createdieselgenerators:oil_biomes. Under the threshold a chunk holds none.\n\
             # Every chunk is finite: a drawn-out chunk stays empty (only /cdg oil set refills it).\n\
             normal_multiplier = {}\n\
             high_multiplier = {}\n\
             threshold = {}\n\
             disable_normal = {}\n\
             disable_high = {}\n",
            self.normal_multiplier,
            self.high_multiplier,
            self.threshold,
            self.disable_normal,
            self.disable_high
        )
    }
}

/// What a chunk's biomes make of its oil (`getBaseOilAmount`'s biome loop).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// No biome of the chunk is in `#oil_biomes`.
    Normal,
    /// One is (`isHighInOil`).
    High,
    /// One is in `#deny_oil_biomes`: none.
    Denied,
}

/// `getBaseOilAmount` for a chunk whose noise is `noise` and whose biomes make it `kind`, in mB.
pub fn base_amount(noise: f64, kind: Kind, cfg: &Config) -> u32 {
    let high = kind == Kind::High;
    if (high && cfg.disable_high) || (!high && cfg.disable_normal) || kind == Kind::Denied {
        return 0;
    }
    // `(float) (noise + 1) / 1.6f`: the cast binds to the sum.
    let a = ((noise + 1.0) as f32) / 1.6f32;
    let mul = if high {
        cfg.high_multiplier
    } else {
        cfg.normal_multiplier
    };
    // `(int) (7_000_000 * multiplier)`.
    let max = (7_000_000.0 * mul) as i32;
    // `(float) Math.pow(amount, 2)` (exact: a float squared fits a double), then `amount *= max`
    // in float.
    let a = ((a as f64) * (a as f64)) as f32;
    let a = a * max as f32;
    if a < cfg.threshold as f32 {
        return 0;
    }
    // `(int) amount`; the bottomless cut is not carried over.
    (a as i64).clamp(0, i32::MAX as i64) as u32
}

/// The oil scanner's reading (`OilScannerItem.inventoryTick`), without the bottomless one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    None,
    Low,
    High,
}

/// The original's bottomless threshold, kept for the scanner's "high" only: high from
/// `(threshold + 10 000 000) / 2` up.
pub const SCANNER_TOP: u32 = 10_000_000;

/// What the scanner shows for `amount` mB.
pub fn reading(amount: u32, cfg: &Config) -> Reading {
    if amount == 0 {
        Reading::None
    } else if amount as u64 >= (cfg.threshold as u64 + SCANNER_TOP as u64) / 2 {
        Reading::High
    } else {
        Reading::Low
    }
}

/// Takes up to `want` mB from a chunk holding `left`: what is taken and what stays.
pub fn draw(left: u32, want: u32) -> (u32, u32) {
    let taken = want.min(left);
    (taken, left - taken)
}

// ---- the mod's noise, as 1.21.1 computes it ----

/// `LegacyRandomSource`: Java's LCG.
struct Legacy(i64);

impl Legacy {
    const MUL: i64 = 0x5DEECE66D;
    const MASK: i64 = (1 << 48) - 1;

    fn new(seed: i64) -> Self {
        Legacy((seed ^ Self::MUL) & Self::MASK)
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(Self::MUL).wrapping_add(11)) & Self::MASK;
        (self.0 >> (48 - bits)) as i32
    }

    fn next_long(&mut self) -> i64 {
        let hi = self.next(32) as i64;
        let lo = self.next(32) as i64;
        (hi << 32).wrapping_add(lo)
    }

    /// `BitRandomSource.nextInt(bound)`.
    fn next_int(&mut self, bound: i32) -> i32 {
        if bound & bound.wrapping_neg() == bound {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let i = self.next(31);
            let j = i % bound;
            if i.wrapping_sub(j).wrapping_add(bound - 1) >= 0 {
                return j;
            }
        }
    }

    /// `BitRandomSource.nextDouble`: 53 bits times the float constant `1.110223E-16F`.
    fn next_double(&mut self) -> f64 {
        let hi = self.next(26) as i64;
        let lo = self.next(27) as i64;
        ((hi << 27) + lo) as f64 * (1.110_223e-16_f32 as f64)
    }
}

/// `String.hashCode`.
fn java_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

/// `SimplexNoise.GRADIENT`.
const GRADIENT: [[i32; 3]; 16] = [
    [1, 1, 0],
    [-1, 1, 0],
    [1, -1, 0],
    [-1, -1, 0],
    [1, 0, 1],
    [-1, 0, 1],
    [1, 0, -1],
    [-1, 0, -1],
    [0, 1, 1],
    [0, -1, 1],
    [0, 1, -1],
    [0, -1, -1],
    [1, 1, 0],
    [0, -1, 1],
    [-1, 1, 0],
    [0, -1, -1],
];

/// `ImprovedNoise`.
#[derive(Clone, Debug, PartialEq)]
struct Improved {
    origin: [f64; 3],
    p: [u8; 256],
}

impl Improved {
    fn new(r: &mut Legacy) -> Self {
        let origin = [
            r.next_double() * 256.0,
            r.next_double() * 256.0,
            r.next_double() * 256.0,
        ];
        let mut p = [0u8; 256];
        for (i, v) in p.iter_mut().enumerate() {
            *v = i as u8;
        }
        for k in 0..256 {
            let j = r.next_int(256 - k as i32) as usize;
            p.swap(k, k + j);
        }
        Improved { origin, p }
    }

    fn perm(&self, i: i32) -> i32 {
        self.p[(i & 0xFF) as usize] as i32
    }

    fn grad_dot(index: i32, x: f64, y: f64, z: f64) -> f64 {
        let g = GRADIENT[(index & 15) as usize];
        g[0] as f64 * x + g[1] as f64 * y + g[2] as f64 * z
    }

    /// `noise(x, y, z, 0, 0)`.
    fn noise(&self, x: f64, y: f64, z: f64) -> f64 {
        let (d0, d1, d2) = (x + self.origin[0], y + self.origin[1], z + self.origin[2]);
        let (i, j, k) = (floor(d0), floor(d1), floor(d2));
        let (dx, dy, dz) = (d0 - i as f64, d1 - j as f64, d2 - k as f64);
        self.sample_and_lerp([i, j, k], [dx, dy, dz])
    }

    /// `sampleAndLerp` with no y smear.
    fn sample_and_lerp(&self, grid: [i32; 3], d: [f64; 3]) -> f64 {
        let [gx, gy, gz] = grid;
        let [dx, dy, dz] = d;
        let i = self.perm(gx);
        let j = self.perm(gx.wrapping_add(1));
        let k = self.perm(i.wrapping_add(gy));
        let l = self.perm(i.wrapping_add(gy).wrapping_add(1));
        let i1 = self.perm(j.wrapping_add(gy));
        let j1 = self.perm(j.wrapping_add(gy).wrapping_add(1));
        let g = |a: i32, b: i32| self.perm(a.wrapping_add(gz).wrapping_add(b));
        let d0 = Self::grad_dot(g(k, 0), dx, dy, dz);
        let d1 = Self::grad_dot(g(i1, 0), dx - 1.0, dy, dz);
        let d2 = Self::grad_dot(g(l, 0), dx, dy - 1.0, dz);
        let d3 = Self::grad_dot(g(j1, 0), dx - 1.0, dy - 1.0, dz);
        let d4 = Self::grad_dot(g(k, 1), dx, dy, dz - 1.0);
        let d5 = Self::grad_dot(g(i1, 1), dx - 1.0, dy, dz - 1.0);
        let d6 = Self::grad_dot(g(l, 1), dx, dy - 1.0, dz - 1.0);
        let d7 = Self::grad_dot(g(j1, 1), dx - 1.0, dy - 1.0, dz - 1.0);
        let (sx, sy, sz) = (smoothstep(dx), smoothstep(dy), smoothstep(dz));
        lerp(
            sz,
            lerp2([sx, sy], [d0, d1, d2, d3]),
            lerp2([sx, sy], [d4, d5, d6, d7]),
        )
    }
}

/// `Mth.floor`.
fn floor(v: f64) -> i32 {
    let i = v as i32;
    if v < i as f64 { i - 1 } else { i }
}

fn smoothstep(x: f64) -> f64 {
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

fn lerp(d: f64, a: f64, b: f64) -> f64 {
    a + d * (b - a)
}

fn lerp2(d: [f64; 2], v: [f64; 4]) -> f64 {
    lerp(d[1], lerp(d[0], v[0], v[1]), lerp(d[0], v[2], v[3]))
}

/// `PerlinNoise.wrap`.
fn wrap(v: f64) -> f64 {
    const ROUND: f64 = 3.355_443_2e7;
    v - ((v / ROUND + 0.5).floor()) * ROUND
}

/// The octaves of the mod's noise, `OilChunksSavedData.OCTAVES`.
const OCTAVES: [i32; 4] = [-2, -1, 0, 1];

/// The mod's oil noise of one seed: `PerlinNoise.create(RandomSource.create(seed), OCTAVES)`.
#[derive(Clone, Debug, PartialEq)]
pub struct OilNoise {
    levels: Vec<Improved>,
}

impl OilNoise {
    pub fn new(seed: i64) -> Self {
        // `forkPositional()` of the level's random, then `fromHashOf("octave_" + o)` per octave.
        let positional = Legacy::new(seed).next_long();
        let levels = OCTAVES
            .iter()
            .map(|o| {
                let h = java_hash(&format!("octave_{o}"));
                Improved::new(&mut Legacy::new(h as i64 ^ positional))
            })
            .collect();
        OilNoise { levels }
    }

    /// `getValue(cx × scale, 0, cz × scale)` with the scale 1.
    pub fn value(&self, cx: i32, cz: i32) -> f64 {
        let (x, z) = (cx as f64, cz as f64);
        // `lowestFreqInputFactor` 2^-2 and `lowestFreqValueFactor` 2^3 / (2^4 - 1); every
        // amplitude is 1.
        let mut input = 0.25;
        let mut value = 8.0 / 15.0;
        let mut sum = 0.0;
        for level in &self.levels {
            let n = level.noise(wrap(x * input), wrap(0.0 * input), wrap(z * input));
            sum += 1.0 * n * value;
            input *= 2.0;
            value /= 2.0;
        }
        sum
    }
}

/// Counts for `/cdg oil stats`: chunks by kind, with oil, and what they hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub chunks: u64,
    pub high: u64,
    pub denied: u64,
    pub with_oil: u64,
    pub with_oil_high: u64,
    pub total: u64,
    pub drawn_out: u64,
    pub amounts: Vec<u32>,
}

impl Stats {
    /// Adds one chunk of `kind` holding `amount`; `drawn_out` when its own number says 0.
    pub fn add(&mut self, kind: Kind, amount: u32, drawn_out: bool) {
        self.chunks += 1;
        match kind {
            Kind::High => self.high += 1,
            Kind::Denied => self.denied += 1,
            Kind::Normal => {}
        }
        if drawn_out {
            self.drawn_out += 1;
        }
        if amount > 0 {
            self.with_oil += 1;
            if kind == Kind::High {
                self.with_oil_high += 1;
            }
            self.total += amount as u64;
            self.amounts.push(amount);
        }
    }

    /// The `p`-th percentile (0–100) of the chunks with oil, 0 when there are none.
    pub fn percentile(&mut self, p: u32) -> u32 {
        if self.amounts.is_empty() {
            return 0;
        }
        self.amounts.sort_unstable();
        let i = ((self.amounts.len() - 1) as u64 * p.min(100) as u64 / 100) as usize;
        self.amounts[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wipe's seed.
    const WIPE: i64 = 4876218737223884258;

    /// `OilRef.java` against 1.21.1's own `PerlinNoise` (NeoForge's named client jar): chunk,
    /// the noise's bits, the normal and the high amount.
    const JAVA_POINTS: &str = "\
0 2 3fb6887067278d4a 4207990 6473830
1 0 bfb81aefbd9bcf65 0 4487351
2 -1 3fcf89b782c933b6 5522167 8495643
0 0 bfe0226df12df0cd 0 0
100 -37 3f93fa035b4e4524 0 5684204
-250 250 3fb4ec2ecdaf57f0 4159472 6399188
1000 1000 bfce569e9fda0577 0 0
-30000 12345 3fcc1ff0eff7b409 5288409 8136015
1874999 -1874999 bfb3780c4fcf7c6d 0 4668576
-123456 654321 3fc84e96a09c92c6 5032933 7742974";

    /// The same for chunks -6..=6 by -6..=6.
    const JAVA_GRID: &str = include_str!("oil_java_grid.txt");

    fn check(seed: i64, table: &str) -> usize {
        let noise = OilNoise::new(seed);
        let cfg = Config::default();
        let mut n = 0;
        for line in table.lines().filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (cx, cz): (i32, i32) = (f[0].parse().unwrap(), f[1].parse().unwrap());
            let v = noise.value(cx, cz);
            let bits = u64::from_str_radix(f[2], 16).unwrap();
            assert_eq!(
                v.to_bits(),
                bits,
                "noise at ({cx}, {cz}): {v} vs {}",
                f64::from_bits(bits)
            );
            let normal: u32 = f[3].parse().unwrap();
            let high: u32 = f[4].parse().unwrap();
            assert_eq!(base_amount(v, Kind::Normal, &cfg), normal, "({cx}, {cz})");
            assert_eq!(base_amount(v, Kind::High, &cfg), high, "({cx}, {cz})");
            n += 1;
        }
        n
    }

    #[test]
    fn the_noise_and_amounts_are_java_s_bit_for_bit() {
        assert_eq!(check(WIPE, JAVA_POINTS), 10);
        assert_eq!(check(WIPE, JAVA_GRID), 169);
        // Another seed: the RNG, not one table.
        check(
            12345,
            "0 0 bfda0bd0d9a9c646 0 0\n7 -3 bf981d9a773f1baa 0 5214199",
        );
    }

    /// The whole ±250 square of the wipe, against a file `OilRef.java` wrote
    /// (`OIL_JAVA_REF=<file>`): run by hand, the file is 9 MB.
    #[test]
    #[ignore]
    fn the_wipe_square_is_java_s() {
        let path = std::env::var("OIL_JAVA_REF").expect("OIL_JAVA_REF");
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(check(WIPE, &text), 501 * 501);
    }

    #[test]
    fn a_denied_or_disabled_chunk_holds_none_and_none_is_bottomless() {
        let rich = 0.7; // above the wipe's highest noise
        let cfg = Config::default();
        assert_eq!(base_amount(rich, Kind::Denied, &cfg), 0);
        let high = base_amount(rich, Kind::High, &cfg);
        // Java's chunk here would be bottomless (> 10 000 000): ours is only richer.
        assert!(high > 10_000_000 && high < 16_000_000, "{high}");
        let off = Config {
            disable_high: true,
            ..cfg
        };
        assert_eq!(base_amount(rich, Kind::High, &off), 0);
        assert!(base_amount(rich, Kind::Normal, &off) > 0);
    }

    #[test]
    fn the_scanner_reads_as_the_original() {
        let cfg = Config::default();
        assert_eq!(reading(0, &cfg), Reading::None);
        assert_eq!(reading(4_207_990, &cfg), Reading::Low);
        assert_eq!(reading(6_999_999, &cfg), Reading::Low);
        assert_eq!(reading(7_000_000, &cfg), Reading::High);
    }

    #[test]
    fn a_stroke_takes_no_more_than_is_left() {
        assert_eq!(draw(5_000, 1_000), (1_000, 4_000));
        assert_eq!(draw(300, 1_000), (300, 0));
        assert_eq!(draw(0, 1_000), (0, 0));
    }

    #[test]
    fn the_settings_file_reads_back_what_it_writes() {
        let c = Config {
            normal_multiplier: 1.1,
            high_multiplier: 3.0,
            threshold: 3_000_000,
            disable_normal: true,
            disable_high: false,
        };
        let (back, bad) = Config::parse(&c.text());
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(back, c);
        let (d, bad) = Config::parse("threshold = lots\nwhat = 1\nnormal_multiplier = 2");
        assert_eq!(bad.len(), 2);
        assert_eq!(d.threshold, 4_000_000);
        assert_eq!(d.normal_multiplier, 2.0);
    }

    #[test]
    fn stats_count_and_rank() {
        let mut s = Stats::default();
        s.add(Kind::Normal, 0, false);
        s.add(Kind::High, 5_000_000, false);
        s.add(Kind::Normal, 4_000_000, false);
        s.add(Kind::Denied, 0, false);
        s.add(Kind::Normal, 0, true);
        assert_eq!(
            (s.chunks, s.high, s.denied, s.with_oil, s.drawn_out),
            (5, 1, 1, 2, 1)
        );
        assert_eq!(s.total, 9_000_000);
        assert_eq!(s.percentile(0), 4_000_000);
        assert_eq!(s.percentile(100), 5_000_000);
    }
}

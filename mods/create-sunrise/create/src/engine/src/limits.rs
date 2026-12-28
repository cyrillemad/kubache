//! Server placement limits: how many of Create's mechanisms a column (chunk) or the space
//! around a block may hold. Not Create's: a rule of this port's servers, for the tick budget
//! and against griefing (a thousand cogwheels in one spot).
//!
//! The rules ([`Rules`]) come from a small text file ([`Rules::parse`]); the counts
//! ([`Counts`]) are kept per column as blocks are placed, broken, loaded and unloaded, so a
//! placement asks only the columns its rules reach and never scans the world.

use crate::Block;
use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

/// A named group of blocks a rule can count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// Every block counted at all: those the world keeps state for (`world::keeps_state`:
    /// kinetic blocks, depots, funnels, chutes, belts, tracks, redstone parts...).
    Mechanisms,
    /// Every kinetic block (shafts, cogwheels, belts, machines...).
    Kinetic,
    Gears,
    Shafts,
    Gearboxes,
    Belts,
    Presses,
    Mixers,
    Saws,
    Drills,
    Deployers,
    Fans,
    Crushers,
    Millstones,
    Arms,
    Crafters,
    Funnels,
    Tunnels,
    Chutes,
    Depots,
    Pumps,
    Pipes,
    Motors,
}

impl Category {
    pub const ALL: [Category; 23] = [
        Category::Mechanisms,
        Category::Kinetic,
        Category::Gears,
        Category::Shafts,
        Category::Gearboxes,
        Category::Belts,
        Category::Presses,
        Category::Mixers,
        Category::Saws,
        Category::Drills,
        Category::Deployers,
        Category::Fans,
        Category::Crushers,
        Category::Millstones,
        Category::Arms,
        Category::Crafters,
        Category::Funnels,
        Category::Tunnels,
        Category::Chutes,
        Category::Depots,
        Category::Pumps,
        Category::Pipes,
        Category::Motors,
    ];

    /// Its name in the rules file.
    pub fn name(self) -> &'static str {
        match self {
            Category::Mechanisms => "mechanisms",
            Category::Kinetic => "kinetic",
            Category::Gears => "gears",
            Category::Shafts => "shafts",
            Category::Gearboxes => "gearboxes",
            Category::Belts => "belts",
            Category::Presses => "presses",
            Category::Mixers => "mixers",
            Category::Saws => "saws",
            Category::Drills => "drills",
            Category::Deployers => "deployers",
            Category::Fans => "fans",
            Category::Crushers => "crushers",
            Category::Millstones => "millstones",
            Category::Arms => "arms",
            Category::Crafters => "crafters",
            Category::Funnels => "funnels",
            Category::Tunnels => "tunnels",
            Category::Chutes => "chutes",
            Category::Depots => "depots",
            Category::Pumps => "pumps",
            Category::Pipes => "pipes",
            Category::Motors => "motors",
        }
    }

    pub fn from_name(name: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.name() == name)
    }

    fn bit(self) -> u32 {
        1 << self as u32
    }

    /// The blocks of a named group (the two broad ones are not lists: see [`mask`]).
    fn blocks(self) -> &'static [Block] {
        use Block as B;
        match self {
            Category::Mechanisms | Category::Kinetic => &[],
            Category::Gears => &[
                B::Cogwheel,
                B::LargeCogwheel,
                B::AndesiteEncasedCogwheel,
                B::BrassEncasedCogwheel,
                B::AndesiteEncasedLargeCogwheel,
                B::BrassEncasedLargeCogwheel,
            ],
            Category::Shafts => &[B::Shaft, B::AndesiteEncasedShaft, B::BrassEncasedShaft],
            Category::Gearboxes => &[B::Gearbox],
            Category::Belts => &[B::Belt],
            Category::Presses => &[B::MechanicalPress],
            Category::Mixers => &[B::MechanicalMixer],
            Category::Saws => &[B::MechanicalSaw],
            Category::Drills => &[B::MechanicalDrill],
            Category::Deployers => &[B::Deployer],
            Category::Fans => &[B::EncasedFan],
            Category::Crushers => &[B::CrushingWheel],
            Category::Millstones => &[B::Millstone],
            Category::Arms => &[B::MechanicalArm],
            Category::Crafters => &[B::MechanicalCrafter],
            Category::Funnels => &[B::AndesiteFunnel, B::BrassFunnel],
            Category::Tunnels => &[B::AndesiteTunnel, B::BrassTunnel],
            Category::Chutes => &[B::Chute, B::SmartChute],
            Category::Depots => &[B::Depot, B::WeightedEjector],
            Category::Pumps => &[B::MechanicalPump],
            Category::Pipes => &[B::FluidPipe, B::EncasedFluidPipe, B::GlassFluidPipe],
            Category::Motors => &[B::CreativeMotor],
        }
    }
}

/// The categories `block` is in, as bits of [`Category`]; 0 for a block never counted: one the
/// world keeps no state for (`world::keeps_state`: casings, girders, decoration). Built once.
pub fn mask(block: Block) -> u32 {
    static MASKS: OnceLock<Vec<u32>> = OnceLock::new();
    MASKS.get_or_init(|| {
        Block::ALL
            .iter()
            .map(|&b| {
                if !crate::world::keeps_state(b) {
                    return 0;
                }
                let kinetic = crate::parts::is_kinetic(b);
                let mut m = Category::Mechanisms.bit();
                if kinetic {
                    m |= Category::Kinetic.bit();
                }
                for c in Category::ALL {
                    if c.blocks().contains(&b) {
                        m |= c.bit();
                    }
                }
                m
            })
            .collect()
    })[block as usize]
}

/// What a rule counts: a category, or one block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Category(Category),
    Block(Block),
}

impl Target {
    fn parse(s: &str) -> Option<Target> {
        if s.contains(':') {
            Block::from_id(s).map(Target::Block)
        } else {
            Category::from_name(s).map(Target::Category)
        }
    }

    fn matches(self, block: Block) -> bool {
        match self {
            Target::Category(c) => mask(block) & c.bit() != 0,
            Target::Block(b) => b == block,
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::Category(c) => f.write_str(c.name()),
            Target::Block(b) => f.write_str(b.id()),
        }
    }
}

/// Where a rule counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The column (16x16, the whole height) the block is placed in.
    Chunk,
    /// The cube of side `2r + 1` centred on the block.
    Radius(u8),
}

/// One limit: at most `max` of `target` in `scope`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub target: Target,
    pub scope: Scope,
    pub max: u32,
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.scope {
            Scope::Chunk => write!(f, "at most {} {} per chunk", self.max, self.target),
            Scope::Radius(r) => write!(f, "at most {} {} within {r} blocks", self.max, self.target),
        }
    }
}

/// The largest radius a rule may have: a placement asks at most `(2 * 64 / 16 + 2)^2` = 100
/// columns.
pub const MAX_RADIUS: u8 = 64;

/// The rule set. Placements are refused only while `enabled`.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub enabled: bool,
    pub rules: Vec<Rule>,
}

/// The rules file a server starts with, and what it is when the file is missing. Generous:
/// a dense factory holds a few hundred mechanisms per chunk (the bench's 5x5x5 module grid at
/// most ~450); see `docs/fronts/gameplay.md` for the values proposed for the alpha.
pub const DEFAULT_FILE: &str = "\
# Create placement limits (server side). Read when the world opens and by
# `/create_limits reload`. Delete this file to get the defaults back.
#
#   enabled = true|false            false: no limits and no counting at all
#   chunk.<target> = <max>          at most <max> of <target> in one chunk column
#   radius.<target>.<r> = <max>     at most <max> within the cube of side 2r+1
#                                   around the placed block (r = 1..64)
#
# <target> is a category or one block id (create:cogwheel). Categories:
#   mechanisms (every block the server keeps state for: kinetic blocks, depots,
#   funnels, chutes, tracks, redstone parts...), kinetic,
#   gears, shafts, gearboxes, belts, presses, mixers, saws, drills, deployers,
#   fans, crushers, millstones, arms, crafters, funnels, tunnels, chutes, depots,
#   pumps, pipes, motors
# A placement that would go over any rule is refused, with a message naming it.

enabled = false
chunk.mechanisms = 4096
chunk.kinetic = 4096
chunk.gears = 2048
chunk.belts = 2048
radius.gears.8 = 1024
";

impl Default for Rules {
    fn default() -> Self {
        Rules::parse(DEFAULT_FILE).0
    }
}

/// A line of the rules file that was not understood, by its 1-based number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadLine {
    pub line: usize,
    pub why: &'static str,
}

impl Rules {
    /// Reads a rules file: `key = value` lines, `#` comments. A bad line is skipped and
    /// reported; the rest still apply. A rule given twice keeps the last value; a rule with
    /// `max` 0 forbids its target outright.
    pub fn parse(text: &str) -> (Rules, Vec<BadLine>) {
        let mut rules = Rules {
            enabled: true,
            rules: Vec::new(),
        };
        let mut bad = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let fail = |why| BadLine { line: i + 1, why };
            let Some((key, value)) = line.split_once('=') else {
                bad.push(fail("expected `key = value`"));
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if key == "enabled" {
                match value {
                    "true" => rules.enabled = true,
                    "false" => rules.enabled = false,
                    _ => bad.push(fail("`enabled` is true or false")),
                }
                continue;
            }
            let Ok(max) = value.parse::<u32>() else {
                bad.push(fail("the limit is a whole number"));
                continue;
            };
            let rule = if let Some(target) = key.strip_prefix("chunk.") {
                Target::parse(target).map(|target| Rule {
                    target,
                    scope: Scope::Chunk,
                    max,
                })
            } else if let Some(rest) = key.strip_prefix("radius.") {
                let Some((target, r)) = rest.rsplit_once('.') else {
                    bad.push(fail("expected `radius.<target>.<r>`"));
                    continue;
                };
                match r.parse::<u8>() {
                    Ok(r) if (1..=MAX_RADIUS).contains(&r) => {
                        Target::parse(target).map(|target| Rule {
                            target,
                            scope: Scope::Radius(r),
                            max,
                        })
                    }
                    _ => {
                        bad.push(fail("the radius is 1 to 64"));
                        continue;
                    }
                }
            } else {
                bad.push(fail("unknown key"));
                continue;
            };
            let Some(rule) = rule else {
                bad.push(fail("unknown category or block"));
                continue;
            };
            match rules
                .rules
                .iter_mut()
                .find(|r| r.target == rule.target && r.scope == rule.scope)
            {
                Some(r) => r.max = rule.max,
                None => rules.rules.push(rule),
            }
        }
        (rules, bad)
    }
}

/// What one column holds: each counted block by position, and the totals of each category
/// and each block.
#[derive(Default, Debug)]
struct Column {
    blocks: HashMap<[i32; 3], Block>,
    by_category: [u32; Category::ALL.len()],
    by_block: HashMap<Block, u32>,
}

impl Column {
    fn add(&mut self, block: Block, sign: i32) {
        let m = mask(block);
        for (i, n) in self.by_category.iter_mut().enumerate() {
            if m & (1 << i) != 0 {
                *n = n.saturating_add_signed(sign);
            }
        }
        let n = self.by_block.entry(block).or_default();
        *n = n.saturating_add_signed(sign);
        if *n == 0 {
            self.by_block.remove(&block);
        }
    }

    fn count(&self, target: Target) -> u32 {
        match target {
            Target::Category(c) => self.by_category[c as usize],
            Target::Block(b) => self.by_block.get(&b).copied().unwrap_or(0),
        }
    }
}

/// The counted blocks of every loaded column, by level.
#[derive(Default, Debug)]
pub struct Counts {
    dims: Vec<HashMap<(i32, i32), Column>>,
}

fn column_of(pos: [i32; 3]) -> (i32, i32) {
    (pos[0] >> 4, pos[2] >> 4)
}

impl Counts {
    fn dim(&mut self, dim: usize) -> &mut HashMap<(i32, i32), Column> {
        if self.dims.len() <= dim {
            self.dims.resize_with(dim + 1, HashMap::new);
        }
        &mut self.dims[dim]
    }

    /// `block` is at `pos` (placed, or its block entity loaded with its column); none for no
    /// counted block there any more. Telling the same thing twice changes nothing.
    pub fn set(&mut self, dim: usize, pos: [i32; 3], block: Option<Block>) {
        let block = block.filter(|&b| mask(b) != 0);
        let columns = self.dim(dim);
        let key = column_of(pos);
        let Some(column) = (match block {
            Some(_) => Some(columns.entry(key).or_default()),
            None => columns.get_mut(&key),
        }) else {
            return;
        };
        let old = match block {
            Some(b) => column.blocks.insert(pos, b),
            None => column.blocks.remove(&pos),
        };
        if old == block {
            return;
        }
        if let Some(old) = old {
            column.add(old, -1);
        }
        if let Some(new) = block {
            column.add(new, 1);
        }
        if column.blocks.is_empty() {
            columns.remove(&key);
        }
    }

    /// Column `chunk` of level `dim` left: its counts go with it.
    pub fn unload(&mut self, dim: usize, chunk: [i32; 2]) {
        if let Some(columns) = self.dims.get_mut(dim) {
            columns.remove(&(chunk[0], chunk[1]));
        }
    }

    pub fn clear(&mut self) {
        self.dims.clear();
    }

    /// How many of `target` column `chunk` of level `dim` holds.
    pub fn in_chunk(&self, dim: usize, chunk: [i32; 2], target: Target) -> u32 {
        self.dims
            .get(dim)
            .and_then(|c| c.get(&(chunk[0], chunk[1])))
            .map_or(0, |c| c.count(target))
    }

    /// How many of `target` the cube of side `2r + 1` around `pos` holds (loaded columns).
    pub fn within(&self, dim: usize, pos: [i32; 3], r: u8, target: Target) -> u32 {
        let Some(columns) = self.dims.get(dim) else {
            return 0;
        };
        let r = i32::from(r);
        let (lo, hi) = (
            [pos[0] - r, pos[1] - r, pos[2] - r],
            [pos[0] + r, pos[1] + r, pos[2] + r],
        );
        let mut n = 0;
        for cx in lo[0] >> 4..=hi[0] >> 4 {
            for cz in lo[2] >> 4..=hi[2] >> 4 {
                let Some(column) = columns.get(&(cx, cz)) else {
                    continue;
                };
                if column.count(target) == 0 {
                    continue;
                }
                n += column
                    .blocks
                    .iter()
                    .filter(|(p, b)| {
                        (0..3).all(|i| lo[i] <= p[i] && p[i] <= hi[i]) && target.matches(**b)
                    })
                    .count() as u32;
            }
        }
        n
    }

    /// The first rule placing `block` at `pos` in level `dim` would break, if any. A counted
    /// block already at `pos` (being replaced) is not counted against it.
    pub fn check(&self, rules: &Rules, dim: usize, pos: [i32; 3], block: Block) -> Option<Rule> {
        if !rules.enabled || mask(block) == 0 {
            return None;
        }
        let here = self
            .dims
            .get(dim)
            .and_then(|c| c.get(&column_of(pos)))
            .and_then(|c| c.blocks.get(&pos).copied());
        rules
            .rules
            .iter()
            .filter(|r| r.target.matches(block))
            .find(|r| {
                let have = match r.scope {
                    Scope::Chunk => self.in_chunk(dim, [pos[0] >> 4, pos[2] >> 4], r.target),
                    Scope::Radius(radius) => self.within(dim, pos, radius, r.target),
                };
                let replaced = u32::from(here.is_some_and(|b| r.target.matches(b)));
                have.saturating_sub(replaced) >= r.max
            })
            .copied()
    }

    /// How many blocks are counted in all (for the probe and `/create_limits`).
    pub fn total(&self) -> usize {
        self.dims
            .iter()
            .flat_map(HashMap::values)
            .map(|c| c.blocks.len())
            .sum()
    }

    /// The `n` columns holding the most mechanisms: level, column, count.
    pub fn busiest(&self, n: usize) -> Vec<(usize, [i32; 2], u32)> {
        let mut all: Vec<(usize, [i32; 2], u32)> = self
            .dims
            .iter()
            .enumerate()
            .flat_map(|(dim, columns)| {
                columns.iter().map(move |(&(x, z), c)| {
                    (dim, [x, z], c.count(Target::Category(Category::Mechanisms)))
                })
            })
            .collect();
        all.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));
        all.truncate(n);
        all
    }

    /// Every category's count in column `chunk` of level `dim`, those above zero.
    pub fn chunk_summary(&self, dim: usize, chunk: [i32; 2]) -> Vec<(Category, u32)> {
        Category::ALL
            .into_iter()
            .map(|c| (c, self.in_chunk(dim, chunk, Target::Category(c))))
            .filter(|&(_, n)| n > 0)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Rules {
        let (rules, bad) = Rules::parse(text);
        assert!(bad.is_empty(), "{bad:?}");
        rules
    }

    #[test]
    fn categories_name_round_trip_and_cover_their_blocks() {
        for c in Category::ALL {
            assert_eq!(Category::from_name(c.name()), Some(c));
            for &b in c.blocks() {
                assert!(mask(b) & c.bit() != 0, "{} in {}", b.name(), c.name());
                assert!(mask(b) & Category::Mechanisms.bit() != 0, "{}", b.name());
            }
        }
        assert!(mask(Block::Cogwheel) & Category::Kinetic.bit() != 0);
        assert!(mask(Block::Belt) & Category::Belts.bit() != 0);
        // A casing is neither kinetic nor a block entity: never counted.
        assert_eq!(mask(Block::AndesiteCasing), 0);
    }

    #[test]
    fn the_default_file_parses_cleanly() {
        let (r, bad) = Rules::parse(DEFAULT_FILE);
        assert!(bad.is_empty(), "{bad:?}");
        assert!(!r.enabled);
        assert!(r.rules.contains(&Rule {
            target: Target::Category(Category::Gears),
            scope: Scope::Radius(8),
            max: 1024,
        }));
        assert_eq!(Rules::default(), r);
    }

    #[test]
    fn bad_lines_are_reported_and_skipped() {
        let (r, bad) = Rules::parse(
            "enabled = maybe\n\
             chunk.gears = lots\n\
             chunk.sprockets = 4\n\
             radius.gears.0 = 4\n\
             radius.gears.65 = 4\n\
             radius.gears = 4\n\
             speed = 4\n\
             no equals\n\
             chunk.create:nothing = 3\n\
             chunk.belts = 7 # trailing comment\n\
             chunk.belts = 9\n",
        );
        assert_eq!(
            bad.iter().map(|b| b.line).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 7, 8, 9]
        );
        assert_eq!(
            r.rules,
            [Rule {
                target: Target::Category(Category::Belts),
                scope: Scope::Chunk,
                max: 9,
            }],
            "the last of a repeated rule wins"
        );
    }

    #[test]
    fn block_targets_and_disabling() {
        let r = rules("enabled = false\nchunk.create:cogwheel = 1\nradius.create:shaft.3 = 2");
        assert!(!r.enabled);
        assert_eq!(r.rules[0].target, Target::Block(Block::Cogwheel));
        assert_eq!(r.rules[1].scope, Scope::Radius(3));
        let mut c = Counts::default();
        c.set(0, [0, 0, 0], Some(Block::Cogwheel));
        assert_eq!(c.check(&r, 0, [1, 0, 0], Block::Cogwheel), None, "off");
    }

    #[test]
    fn chunk_rule_refuses_the_one_over() {
        let r = rules("chunk.gears = 3");
        let mut c = Counts::default();
        for x in 0..3 {
            assert_eq!(c.check(&r, 0, [x, 64, 0], Block::Cogwheel), None);
            c.set(0, [x, 64, 0], Some(Block::Cogwheel));
        }
        let hit = c.check(&r, 0, [5, 70, 5], Block::LargeCogwheel).unwrap();
        assert_eq!(hit.max, 3);
        assert_eq!(hit.to_string(), "at most 3 gears per chunk");
        // Another column, another level, or a block the rule doesn't count: allowed.
        assert_eq!(c.check(&r, 0, [16, 64, 0], Block::Cogwheel), None);
        assert_eq!(c.check(&r, 1, [5, 64, 5], Block::Cogwheel), None);
        assert_eq!(c.check(&r, 0, [5, 64, 5], Block::Shaft), None);
        // Replacing a counted gear in place doesn't add one.
        assert_eq!(c.check(&r, 0, [0, 64, 0], Block::LargeCogwheel), None);
        // Breaking one makes room.
        c.set(0, [1, 64, 0], None);
        assert_eq!(c.check(&r, 0, [5, 70, 5], Block::Cogwheel), None);
    }

    #[test]
    fn max_zero_forbids() {
        let r = rules("chunk.create:mechanical_drill = 0");
        let c = Counts::default();
        assert!(c.check(&r, 0, [0, 0, 0], Block::MechanicalDrill).is_some());
        assert!(c.check(&r, 0, [0, 0, 0], Block::MechanicalSaw).is_none());
    }

    #[test]
    fn radius_rule_counts_the_cube_across_columns() {
        let r = rules("radius.gears.2 = 4");
        let mut c = Counts::default();
        // Four gears around a column corner, two blocks from (0, 0, 0) at most.
        for p in [[-2, 0, -2], [1, 2, -1], [-1, -2, 1], [2, 0, 2]] {
            c.set(0, p, Some(Block::Cogwheel));
        }
        // Outside the cube: 3 away on one axis.
        c.set(0, [3, 0, 0], Some(Block::Cogwheel));
        c.set(0, [0, 3, 0], Some(Block::Cogwheel));
        assert_eq!(
            c.within(0, [0, 0, 0], 2, Target::Category(Category::Gears)),
            4
        );
        assert_eq!(c.check(&r, 0, [0, 0, 0], Block::Cogwheel).unwrap().max, 4);
        assert_eq!(
            c.check(&r, 0, [0, 0, 0], Block::Cogwheel)
                .unwrap()
                .to_string(),
            "at most 4 gears within 2 blocks"
        );
        assert_eq!(c.check(&r, 0, [10, 0, 10], Block::Cogwheel), None);
    }

    #[test]
    fn counting_is_idempotent_and_unload_drops_a_column() {
        let mut c = Counts::default();
        let g = Target::Category(Category::Gears);
        c.set(0, [1, 1, 1], Some(Block::Cogwheel));
        // The block entity loading after its placement tells the same thing again.
        c.set(0, [1, 1, 1], Some(Block::Cogwheel));
        assert_eq!(c.in_chunk(0, [0, 0], g), 1);
        // A state change to another counted block moves the count.
        c.set(0, [1, 1, 1], Some(Block::Shaft));
        assert_eq!(c.in_chunk(0, [0, 0], g), 0);
        assert_eq!(c.in_chunk(0, [0, 0], Target::Category(Category::Shafts)), 1);
        // Uncounted blocks are never kept; removing nothing changes nothing.
        c.set(0, [2, 1, 1], Some(Block::AndesiteCasing));
        c.set(0, [3, 1, 1], None);
        assert_eq!(c.total(), 1);
        c.set(0, [17, 1, 1], Some(Block::Cogwheel));
        c.unload(0, [0, 0]);
        assert_eq!(c.total(), 1);
        assert_eq!(c.in_chunk(0, [1, 0], g), 1);
        c.set(0, [17, 1, 1], None);
        assert_eq!(c.total(), 0);
        assert!(c.dims[0].is_empty(), "an emptied column is dropped");
    }

    /// One bench factory module (`tools/bench_gears.py`, `factory_blocks` and its belt): the
    /// Create blocks at their offsets from the module's corner.
    fn bench_module() -> Vec<([i32; 3], Block)> {
        use Block as B;
        let (a, b) = (1, 4);
        let mut m = vec![
            ([0, 0, a], B::Shaft),
            ([7, 0, a], B::Shaft),
            ([4, 2, a], B::MechanicalPress),
            ([11, 0, a], B::Basin),
            ([11, 2, a], B::MechanicalMixer),
            ([0, 0, b], B::AndesiteEncasedShaft),
            ([1, 0, b], B::Shaft),
            ([2, 0, b], B::Gearbox),
            ([2, 0, b - 1], B::MechanicalDrill),
            ([2, 0, b + 1], B::MechanicalSaw),
            ([3, 0, b], B::Clutch),
            ([4, 0, b], B::LargeCogwheel),
            ([5, 0, b], B::Cogwheel),
            ([6, 0, b], B::Gearshift),
            ([7, 0, b], B::Shaft),
            ([8, 0, b], B::EncasedFan),
            ([11, 0, b], B::Millstone),
            ([0, 0, a + 1], B::CreativeMotor),
            ([4, 2, a + 1], B::CreativeMotor),
            ([11, 3, a], B::CreativeMotor),
            ([-1, 0, b], B::CreativeMotor),
            ([11, -1, b], B::CreativeMotor),
        ];
        // The belt replaces its two end shafts and fills between them.
        m.retain(|(p, _)| *p != [0, 0, a] && *p != [7, 0, a]);
        m.extend((0..=7).map(|x| ([x, 0, a], B::Belt)));
        m
    }

    #[test]
    fn the_bench_factory_grid_builds_under_the_example_limits() {
        let rules = Rules {
            enabled: true,
            ..Rules::default()
        };
        let mut c = Counts::default();
        // `factory_modules(5)` with MODULE = (14, 5, 7), three factories side by side.
        for factory in 0..3 {
            let base = [-520 - 14 * 5 / 2 + 1 + 200 * factory, 251, 46];
            for i in 0..5 {
                for j in 0..5 {
                    for k in 0..5 {
                        let corner = [base[0] + 14 * i, base[1] + 5 * j, base[2] + 7 * k];
                        for (o, block) in bench_module() {
                            let pos = [corner[0] + o[0], corner[1] + o[1], corner[2] + o[2]];
                            assert_eq!(c.check(&rules, 0, pos, block), None, "{pos:?}");
                            c.set(0, pos, Some(block));
                        }
                    }
                }
            }
        }
        let busiest = c.dims[0]
            .values()
            .map(|col| col.count(Target::Category(Category::Mechanisms)))
            .max()
            .unwrap();
        assert!(busiest < 1024, "{busiest}");
    }

    /// What a check costs in the worst case the defaults allow: a column packed to its 4,096
    /// mechanisms (2,047 of them gears) with its eight neighbours as full, so the radius-8
    /// gear rule scans nine columns. `cargo test --release -p create-engine limits_cost --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn limits_cost() {
        let rules = Rules {
            enabled: true,
            ..Rules::default()
        };
        let mut c = Counts::default();
        let t = std::time::Instant::now();
        let mut n = 0;
        for cx in -1..=1 {
            for cz in -1..=1 {
                for i in 0..4095 {
                    let (x, z, y) = (cx * 16 + i % 16, cz * 16 + (i / 16) % 16, i / 256);
                    // 2,047 gears: under the chunk rule, so the radius rule is scanned too.
                    let b = if i % 2 == 1 {
                        Block::Cogwheel
                    } else {
                        Block::Shaft
                    };
                    c.set(0, [x, y, z], Some(b));
                    n += 1;
                }
            }
        }
        let fill = t.elapsed();
        let t = std::time::Instant::now();
        let rounds = 2000;
        let mut refused = 0;
        for i in 0..rounds {
            let pos = [i % 16, 8, (i / 16) % 16];
            refused += c.check(&rules, 0, pos, Block::Cogwheel).is_some() as u32;
        }
        let check = t.elapsed() / rounds as u32;
        let t = std::time::Instant::now();
        for i in 0..rounds {
            let pos = [i % 16, 8, (i / 16) % 16];
            std::hint::black_box(c.check(&rules, 0, pos, Block::Shaft));
        }
        let chunk_only = t.elapsed() / rounds as u32;
        println!(
            "limits_cost: {n} blocks counted in {fill:?} ({:?} each); gear check (chunk and \
             radius 8 over 9 full columns) {check:?}; shaft check (chunk rules only) \
             {chunk_only:?}; {refused}/{rounds} refused",
            fill / n as u32
        );
    }
}

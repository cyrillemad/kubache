//! Optional absolute game-time deadlines for cultivated plants. The chunk owns
//! the saved clocks. Only loaded clocks occupy the ordered wake queue.
//!
//! With a growth policy the clocks count towards the next stage instead: a plant is looked at now
//! and then, and the policy says how far it came since the last look, or that it died.
use super::{Behaviours, LevelAccess, Sim, classes::Class, update::above};
use crate::{chunk::BlockState, registry::BlockStateId};
use std::collections::{BTreeSet, HashSet};
use sunrise_core::{
    fast_hash::FxHashMap,
    position::{BlockPos, ChunkPos},
};

const CHECK_AGAIN: i64 = 100;
const PAUSED: i32 = -1;
const NEW: i32 = 0;
// Bound work even for a whole region of farms returning on the same tick.
const STEP_BUDGET: usize = 4096;
// Tree feature placement can touch hundreds of blocks. Charge the expensive
// second stage separately so a returning forest cannot place 4096 trees at once.
const TREE_COST: usize = 128;
// A dead plant is a block write with its neighbours, and a frost kills whole fields at once.
const DEATH_COST: usize = 16;
// The answer of a policy takes about as long as the stage that a plant grows after it.
const ASK_COST: usize = 2;
/// How often the policy is asked about a plant that waits for light.
const LOOK_IN_THE_DARK: i64 = 1200;
/// A plant that only waits is saved again after this long, not at every look. After a restart the
/// policy counts from there, and perhaps with less than it knew before: half a day keeps that well
/// below the day of harm that a plant survives.
const SAVE_AGAIN: i64 = 12_000;
/// `left` of a plant that does not grow now: it is ripe or its stage is blocked.
const NOT_GROWING: i64 = -1;

/// What a policy is asked: what became of a plant from `from` to `now`.
#[derive(Clone, Copy, Debug)]
pub struct GrowthAsk<'a> {
    pub dimension: &'a str,
    pub pos: [i32; 3],
    pub block: &'a str,
    pub from: i64,
    pub now: i64,
    /// Ticks of good growth to the next stage; `None` for a plant that only lives.
    pub left: Option<i64>,
    /// The policy's own numbers, as it returned them last; 0 for a new plant.
    pub harm: i64,
    pub note: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Growth {
    /// It has not reached the next stage; to be asked again at `look`.
    Still {
        left: Option<i64>,
        harm: i64,
        note: i32,
        look: i64,
    },
    /// It reached the next stage at `at`.
    Grown { at: i64, harm: i64, note: i32 },
    /// Asked again at this tick; nothing is counted.
    Wait { until: i64 },
    /// The block state that takes its place, as in commands, and one item that falls out.
    Dead { state: String, drop: Option<String> },
}

/// The clock of a plant under a policy, as it is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Life {
    pub pos: BlockPos,
    /// Everything until then is counted; MIN for a plant that has not been looked at.
    pub mark: i64,
    /// Ticks to the next stage, or -1.
    pub left: i64,
    /// The whole stage: 0 if not looked at, -1 if it does not grow.
    pub period: i32,
    pub harm: i64,
    pub note: i32,
}

impl Life {
    pub fn unseen(pos: BlockPos) -> Self {
        Life {
            pos,
            mark: i64::MIN,
            left: NOT_GROWING,
            period: NEW,
            harm: 0,
            note: 0,
        }
    }
}

/// A block state as commands write it, without a look at whether there is one.
pub fn state_text(text: &str) -> BlockState {
    let (name, rest) = text.split_once('[').unwrap_or((text, ""));
    let pairs = rest.trim_end_matches(']').split(',');
    let pairs = pairs.filter_map(|pair| pair.split_once('='));
    let own = |text: &str| text.trim().to_owned();
    let namespace = if name.contains(':') { "" } else { "minecraft:" };
    BlockState {
        name: format!("{namespace}{}", name.trim()),
        properties: pairs.map(|(k, v)| (own(k), own(v))).collect(),
    }
}

#[derive(Clone, Copy)]
struct Clock {
    /// When to look at the plant: without a policy the end of its stage.
    due: i64,
    period: i32,
    /// Only for a policy, like the rest; see `Life`.
    mark: i64,
    left: i64,
    harm: i64,
    note: i32,
    /// The mark that the chunk was last told to save.
    saved: i64,
}

impl Clock {
    fn new(due: i64, period: i32) -> Self {
        Self {
            due,
            period,
            mark: i64::MIN,
            left: NOT_GROWING,
            harm: 0,
            note: 0,
            saved: i64::MIN,
        }
    }

    /// It is looked at as soon as possible.
    fn of(life: Life) -> Self {
        Self {
            due: i64::MIN,
            period: life.period,
            mark: life.mark,
            left: life.left,
            harm: life.harm,
            note: life.note,
            saved: life.mark,
        }
    }

    fn life(self, pos: BlockPos) -> Life {
        Life {
            pos,
            mark: self.mark,
            left: self.left,
            period: self.period,
            harm: self.harm,
            note: self.note,
        }
    }

    /// Keep the completed fraction of a stage when the surrounding field changes.
    fn rescale(self, now: i64, period: i32) -> Self {
        if self.period <= 0 || self.due <= now || self.period == period {
            return self;
        }
        let remaining = self.due.saturating_sub(now).min(i64::from(self.period));
        let duration =
            (remaining * i64::from(period) + i64::from(self.period) - 1) / i64::from(self.period);
        Self::new(now.saturating_add(duration), period)
    }
}

#[derive(Default)]
struct Column {
    clocks: FxHashMap<BlockPos, Clock>,
    stages: BTreeSet<(i64, [i32; 3])>,
    retry: Option<i64>,
}

impl Column {
    fn wake(&self, pos: ChunkPos) -> Option<(i64, [i32; 2])> {
        let due = self.stages.first()?.0;
        Some((due.max(self.retry.unwrap_or(i64::MIN)), [pos.x, pos.z]))
    }
}

/// One wake per chunk. A column outside the simulation radius waits as a
/// whole, without changing any of its plants' absolute deadlines.
#[derive(Default)]
pub struct FarmTicks {
    enabled: bool,
    chunks: FxHashMap<ChunkPos, Column>,
    queue: BTreeSet<(i64, [i32; 2])>,
    remaining: usize,
    /// Whether a policy is asked how plants grow.
    has_policy: bool,
    /// States for dead plants that do not exist, once each is logged.
    unknown: HashSet<String>,
}

impl FarmTicks {
    pub fn enable(&mut self) {
        self.enabled = true;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// From now on the level is asked how plants grow.
    pub fn enable_policy(&mut self) {
        self.enabled = true;
        self.has_policy = true;
    }

    pub fn has_policy(&self) -> bool {
        self.has_policy
    }

    fn clock(&self, pos: BlockPos) -> Option<Clock> {
        self.chunks.get(&pos.chunk())?.clocks.get(&pos).copied()
    }

    fn edit(&mut self, pos: ChunkPos, change: impl FnOnce(&mut Column)) {
        let col = self.chunks.entry(pos).or_default();
        let old = col.wake(pos);
        change(col);
        let new = col.wake(pos);
        if old != new {
            if let Some(key) = old {
                self.queue.remove(&key);
            }
            if let Some(key) = new {
                self.queue.insert(key);
            } else {
                self.chunks.remove(&pos);
            }
        }
    }

    fn schedule(&mut self, pos: BlockPos, clock: Clock) {
        let key = [pos.x, pos.y, pos.z];
        self.edit(pos.chunk(), |col| {
            if let Some(old) = col.clocks.insert(pos, clock) {
                col.stages.remove(&(old.due, key));
            }
            col.stages.insert((clock.due, key));
        });
    }

    fn cancel(&mut self, pos: BlockPos) -> Option<Clock> {
        let old = self.clock(pos)?;
        self.edit(pos.chunk(), |col| {
            col.clocks.remove(&pos);
            col.stages.remove(&(old.due, [pos.x, pos.y, pos.z]));
        });
        Some(old)
    }

    pub(super) fn remove_chunk(&mut self, chunk: ChunkPos) {
        if let Some(col) = self.chunks.remove(&chunk)
            && let Some(key) = col.wake(chunk)
        {
            self.queue.remove(&key);
        }
    }

    /// Absolute deadline and stage duration, or (MIN, 0) for legacy plants
    /// waiting for their first light and soil sample, or (retry, -1) on hold.
    pub fn save_chunk(&self, chunk: ChunkPos) -> Vec<(BlockPos, i64, i32)> {
        let mut entries: Vec<_> = self
            .chunks
            .get(&chunk)
            .into_iter()
            .flat_map(|col| &col.clocks)
            .map(|(&p, c)| (p, c.due, c.period))
            .collect();
        entries.sort_unstable_by_key(|(p, _, _)| [p.x, p.y, p.z]);
        entries
    }

    pub fn load_chunk(
        &mut self,
        chunk: ChunkPos,
        entries: impl IntoIterator<Item = (BlockPos, i64, i32)>,
    ) {
        self.remove_chunk(chunk);
        for (pos, due, period) in entries {
            if pos.chunk() == chunk {
                self.schedule(pos, Clock::new(due, period));
            }
        }
    }

    /// The same for a farm with a policy.
    pub fn save_lives(&self, chunk: ChunkPos) -> Vec<Life> {
        let col = self.chunks.get(&chunk);
        let clocks = col.into_iter().flat_map(|col| &col.clocks);
        let mut lives: Vec<_> = clocks.map(|(&pos, clock)| clock.life(pos)).collect();
        lives.sort_unstable_by_key(|life| [life.pos.x, life.pos.y, life.pos.z]);
        lives
    }

    pub fn load_lives(&mut self, chunk: ChunkPos, lives: impl IntoIterator<Item = Life>) {
        self.remove_chunk(chunk);
        for life in lives {
            if life.pos.chunk() == chunk {
                self.schedule(life.pos, Clock::of(life));
            }
        }
    }

    pub(super) fn begin_tick(&mut self) {
        self.remaining = STEP_BUDGET;
    }

    fn pop_due(&mut self, now: i64, ready: impl Fn(BlockPos) -> bool) -> Option<(BlockPos, Clock)> {
        while self.remaining > 0 {
            let &(wake, [cx, cz]) = self.queue.first()?;
            if wake > now {
                break;
            }
            self.remaining -= 1;
            let chunk = ChunkPos::new(cx, cz);
            let &(_, [x, y, z]) = self.chunks.get(&chunk)?.stages.first()?;
            let pos = BlockPos::new(x, y, z);
            if ready(pos) {
                return self.cancel(pos).map(|clock| (pos, clock));
            }
            self.edit(chunk, |col| col.retry = Some(now.saturating_add(20)));
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Plant {
    Crop,
    Stem,
    Pitcher,
    Sapling,
    Mangrove,
    Cocoa,
    Wart,
}

impl Plant {
    fn field(self) -> bool {
        matches!(self, Self::Crop | Self::Stem | Self::Pitcher)
    }
}

impl Behaviours {
    fn farm_plant(&self, state: BlockStateId) -> Option<Plant> {
        let data = self.data(state);
        let p = self.props;
        match data.class {
            Class::Crop
            | Class::Carrot
            | Class::Potato
            | Class::Beetroot
            | Class::TorchflowerCrop => Some(Plant::Crop),
            Class::Stem => Some(Plant::Stem),
            Class::PitcherCrop if self.table.text(state, p.half) == "lower" => Some(Plant::Pitcher),
            Class::Sapling => Some(Plant::Sapling),
            Class::MangrovePropagule if !self.table.bool(state, p.hanging) => Some(Plant::Mangrove),
            Class::Cocoa => Some(Plant::Cocoa),
            Class::NetherWart => Some(Plant::Wart),
            _ => None,
        }
    }

    /// Includes mature crops and both halves of a pitcher. Neither may start
    /// another growth path through a random tick.
    pub fn is_farm_plant(&self, state: BlockStateId) -> bool {
        self.data(state).class == Class::PitcherCrop || self.farm_plant(state).is_some()
    }

    /// A mature crop or the upper half of a pitcher needs no saved clock.
    pub fn needs_farm_clock(&self, state: BlockStateId) -> bool {
        self.growing_plant(state).is_some()
    }

    /// Every plant that a policy may harm, ripe ones and stems with a fruit too.
    pub fn is_living_plant(&self, state: BlockStateId) -> bool {
        self.farm_plant(state).is_some() || self.data(state).class == Class::AttachedStem
    }

    fn growing_plant(&self, state: BlockStateId) -> Option<Plant> {
        let plant = self.farm_plant(state)?;
        let max = match plant {
            Plant::Crop => self.crop_max_age(state),
            Plant::Pitcher => 4,
            Plant::Wart => 3,
            Plant::Cocoa => 2,
            // A fully grown, unattached stem can still produce a fruit.
            Plant::Stem | Plant::Sapling | Plant::Mangrove => return Some(plant),
        };
        (self.table.int(state, self.props.age) < max).then_some(plant)
    }
}

// One random position per 4096 section cells per draw. Beetroot and torchflower
// discard a third of their hits before the ordinary crop roll.
fn expected_ticks(roll: i32, slow: bool, draws: i32) -> i32 {
    let numerator = 4096 * roll * if slow { 3 } else { 2 };
    let denominator = 2 * i64::from(draws.max(1));
    ((i64::from(numerator) + denominator - 1) / denominator) as i32
}

impl<L: LevelAccess + ?Sized> Sim<'_, L> {
    fn farm_period(&self, pos: BlockPos, state: BlockStateId, plant: Plant) -> i32 {
        let draws = self.level.game_rules().random_tick_speed;
        if draws <= 0 {
            return PAUSED;
        }
        let roll = match plant {
            Plant::Crop | Plant::Pitcher | Plant::Stem => {
                let speed = self.crop_growth_speed(self.b.block(state), pos);
                (25.0 / speed) as i32 + 1
            }
            Plant::Sapling | Plant::Mangrove => 7,
            Plant::Cocoa => 5,
            Plant::Wart => 10,
        };
        let slow = matches!(
            self.b.data(state).class,
            Class::Beetroot | Class::TorchflowerCrop
        );
        expected_ticks(roll, slow, draws)
    }

    fn farm_lit(&self, pos: BlockPos, plant: Plant) -> bool {
        match plant {
            Plant::Sapling => self.max_local_raw_brightness(above(pos)) >= 9,
            Plant::Crop | Plant::Stem => self.raw_brightness(pos, 0) >= 9,
            Plant::Pitcher => self.raw_brightness(pos, 0) >= 8,
            Plant::Mangrove | Plant::Wart | Plant::Cocoa => true,
        }
    }

    fn start_stage(&mut self, pos: BlockPos, state: BlockStateId, plant: Plant, start: i64) {
        let period = self.farm_period(pos, state, plant);
        let clock = if period > 0 && self.farm_lit(pos, plant) {
            Clock::new(start.saturating_add(i64::from(period)), period)
        } else {
            Clock::new(self.level.game_time().saturating_add(CHECK_AGAIN), PAUSED)
        };
        self.ticks.farm.schedule(pos, clock);
    }

    /// Whether nothing keeps the plant from growing.
    fn is_open(&self, pos: BlockPos, state: BlockStateId, plant: Plant) -> bool {
        self.farm_lit(pos, plant)
            && self.level.game_rules().random_tick_speed > 0
            && self.can_survive(state, pos)
    }

    /// The clock of a plant whose stage began at `start`, with a policy.
    fn start_life(&mut self, pos: BlockPos, state: BlockStateId, start: i64, harm: i64, note: i32) {
        let plant = self.b.growing_plant(state);
        let open = plant.filter(|&plant| self.is_open(pos, state, plant));
        let period = open.map_or(PAUSED, |plant| self.farm_period(pos, state, plant));
        let left = if period > 0 {
            i64::from(period)
        } else {
            NOT_GROWING
        };
        let clock = Clock {
            due: self.level.game_time(),
            period,
            mark: start,
            left,
            harm,
            note,
            saved: start,
        };
        self.ticks.farm.schedule(pos, clock);
        self.level.farm_deadline_changed(pos);
    }

    fn ask_growth(
        &mut self,
        pos: BlockPos,
        state: BlockStateId,
        clock: Clock,
        left: Option<i64>,
    ) -> Growth {
        let now = self.level.game_time();
        let ask = GrowthAsk {
            dimension: "",
            pos: [pos.x, pos.y, pos.z],
            block: "",
            from: clock.mark,
            now,
            left,
            harm: clock.harm,
            note: clock.note,
        };
        self.level.growth(state, ask)
    }

    /// Counts the time until now for a plant that did not grow. `None` if it died, or if that is
    /// not known yet and the clock waits on.
    fn live_on(&mut self, pos: BlockPos, state: BlockStateId, clock: Clock) -> Option<(i64, i32)> {
        let now = self.level.game_time();
        if clock.mark >= now {
            return Some((clock.harm, clock.note));
        }
        match self.ask_growth(pos, state, clock, None) {
            Growth::Still { harm, note, .. } | Growth::Grown { harm, note, .. } => {
                Some((harm, note))
            }
            Growth::Wait { until } => {
                let due = until.max(now + 1);
                self.ticks.farm.schedule(pos, Clock { due, ..clock });
                None
            }
            Growth::Dead { state: dead, drop } => {
                self.kill_plant(pos, state, &dead, drop);
                None
            }
        }
    }

    fn kill_plant(&mut self, pos: BlockPos, state: BlockStateId, dead: &str, drop: Option<String>) {
        let remaining = &mut self.ticks.farm.remaining;
        *remaining = remaining.saturating_sub(DEATH_COST - ASK_COST);
        let dead = self.level.state_named(dead).unwrap_or_else(|| {
            if self.ticks.farm.unknown.insert(dead.to_owned()) {
                log::error!("no block state {dead:?} for a dead plant: air takes its place");
            }
            self.b.air()
        });
        if self.b.farm_plant(state) == Some(Plant::Pitcher) {
            // Before the lower half, or it would break and drop its own.
            let upper = above(pos);
            if self.b.is_block(self.state(upper), self.b.block(state)) {
                let quiet = super::flags::UPDATE_CLIENTS | super::flags::UPDATE_KNOWN_SHAPE;
                self.set_block(upper, self.b.air(), quiet);
            }
        }
        self.set_block(pos, dead, super::flags::UPDATE_ALL);
        if let Some(item) = drop {
            self.level.drop_from_plant(pos, &item);
        }
    }

    /// Looks at a plant that is due, with a policy.
    fn step_life(&mut self, pos: BlockPos, state: BlockStateId, clock: Clock) {
        let remaining = &mut self.ticks.farm.remaining;
        *remaining = remaining.saturating_sub(ASK_COST - 1);
        let now = self.level.game_time();
        if !self.b.is_living_plant(state) {
            return self.level.farm_deadline_changed(pos);
        }
        if clock.period == NEW {
            return self.start_life(pos, state, now, 0, 0);
        }
        let plant = self.b.growing_plant(state);
        let growing = plant.filter(|_| clock.left >= 0);
        let is_blocked = plant.is_some() && growing.is_none();
        if is_blocked {
            if plant.is_some_and(|plant| self.is_open(pos, state, plant)) {
                if let Some((harm, note)) = self.live_on(pos, state, clock) {
                    self.start_life(pos, state, now, harm, note);
                }
                return;
            }
            if now - clock.mark < LOOK_IN_THE_DARK {
                let due = now + CHECK_AGAIN;
                return self.ticks.farm.schedule(pos, Clock { due, ..clock });
            }
        }
        let left = growing.map(|_| clock.left);
        match self.ask_growth(pos, state, clock, left) {
            Growth::Wait { until } => {
                let due = until.max(now + 1);
                self.ticks.farm.schedule(pos, Clock { due, ..clock });
            }
            Growth::Dead { state: dead, drop } => self.kill_plant(pos, state, &dead, drop),
            Growth::Grown { at, harm, note } if let Some(plant) = growing => {
                let at = at.clamp(clock.mark.min(now), now);
                self.end_stage(
                    pos,
                    state,
                    plant,
                    Clock {
                        mark: at,
                        harm,
                        note,
                        ..clock
                    },
                );
            }
            Growth::Grown { harm, note, .. } => {
                let look = now + CHECK_AGAIN;
                self.keep_life(pos, clock, clock.left, harm, note, look);
            }
            Growth::Still {
                left: rest,
                harm,
                note,
                look,
            } => {
                let left = if left.is_some() {
                    rest.unwrap_or(clock.left).max(0)
                } else {
                    NOT_GROWING
                };
                let look = if is_blocked {
                    look.min(now + CHECK_AGAIN)
                } else {
                    look
                };
                self.keep_life(pos, clock, left, harm, note, look);
            }
        }
    }

    fn keep_life(&mut self, pos: BlockPos, old: Clock, left: i64, harm: i64, note: i32, look: i64) {
        let now = self.level.game_time();
        let is_other = (left, harm, note) != (old.left, old.harm, old.note);
        let is_saved = is_other || now.saturating_sub(old.saved) >= SAVE_AGAIN;
        let clock = Clock {
            due: look.max(now + 1),
            period: old.period,
            mark: now,
            left,
            harm,
            note,
            saved: if is_saved { now } else { old.saved },
        };
        self.ticks.farm.schedule(pos, clock);
        if is_saved {
            self.level.farm_deadline_changed(pos);
        }
    }

    /// A stage is over at the mark of the clock.
    fn end_stage(&mut self, pos: BlockPos, state: BlockStateId, plant: Plant, clock: Clock) {
        let now = self.level.game_time();
        let Clock {
            mark, harm, note, ..
        } = clock;
        let held = Clock {
            due: now + CHECK_AGAIN,
            period: PAUSED,
            left: NOT_GROWING,
            ..clock
        };
        if !self.is_open(pos, state, plant) {
            self.ticks.farm.schedule(pos, held);
            return self.level.farm_deadline_changed(pos);
        }
        self.advance_plant(pos, state, plant);
        let next = self.state(pos);
        if next == state {
            // A failed tree, a veto or a blocked stem tries a whole stage again, from now.
            if let Some((harm, note)) = self.live_on(pos, state, held) {
                self.start_life(pos, state, now, harm, note);
            }
        } else if self.b.block(state) == self.b.block(next) {
            self.start_life(pos, next, mark, harm, note);
        }
    }

    pub(super) fn ensure_farm_clock(&mut self, pos: BlockPos, state: BlockStateId) {
        if self.ticks.farm.has_policy {
            if self.b.is_living_plant(state) && self.ticks.farm.clock(pos).is_none() {
                self.start_life(pos, state, self.level.game_time(), 0, 0);
            }
            return;
        }
        if let Some(plant) = self.b.growing_plant(state)
            && self.ticks.farm.clock(pos).is_none()
        {
            self.start_stage(pos, state, plant, self.level.game_time());
            self.level.farm_deadline_changed(pos);
        }
    }

    /// Called only on committed writes. A successful bone meal change starts a
    /// new stage. Removal, harvest, trampling and replanting cancel the old one.
    pub(super) fn farm_block_changed(
        &mut self,
        pos: BlockPos,
        old: BlockStateId,
        state: BlockStateId,
    ) {
        let b = self.b;
        let old_kind = b.farm_plant(old);
        let new_kind = b.farm_plant(state);
        let has_policy = self.ticks.farm.has_policy;
        let before = if old_kind.is_some() || (has_policy && b.is_living_plant(old)) {
            self.ticks.farm.cancel(pos)
        } else {
            None
        };
        if has_policy {
            if b.is_living_plant(state) {
                // Bone meal heals no frostbite.
                let same = before.filter(|_| b.block(old) == b.block(state));
                let (harm, note) = same.map_or((0, 0), |clock| (clock.harm, clock.note));
                self.start_life(pos, state, self.level.game_time(), harm, note);
            }
        } else if new_kind.is_some()
            && let Some(plant) = b.growing_plant(state)
        {
            self.start_stage(pos, state, plant, self.level.game_time());
        }

        // Only a crop entering/leaving a row, or an actual change in soil
        // fertility, can affect the neighbours' CropBlock.getGrowthSpeed.
        if (old_kind.is_some_and(Plant::field) || new_kind.is_some_and(Plant::field))
            && b.block(old) != b.block(state)
        {
            self.rescale_field(pos);
        }
        let soil = |s| b.in_set(s, &b.tags.grows_crops);
        if soil(old) != soil(state)
            || (soil(state)
                && (self.level.asks_is_fertile()
                    || (b.table.int(old, b.props.moisture) > 0)
                        != (b.table.int(state, b.props.moisture) > 0)))
        {
            self.rescale_field(above(pos));
        }
    }

    fn rescale_field(&mut self, center: BlockPos) {
        let now = self.level.game_time();
        for dx in -1..=1 {
            for dz in -1..=1 {
                let pos = center.offset(dx, 0, dz);
                let Some(old) = self.ticks.farm.clock(pos) else {
                    continue;
                };
                if old.period <= 0 || (old.due <= now && !self.ticks.farm.has_policy) {
                    continue;
                }
                let state = self.state(pos);
                if let Some(plant) = self.b.growing_plant(state).filter(|kind| kind.field()) {
                    let period = self.farm_period(pos, state, plant);
                    if period > 0 && period != old.period && self.ticks.farm.has_policy {
                        self.rescale_life(pos, state, old, period);
                    } else if period > 0 && period != old.period {
                        self.ticks.farm.schedule(pos, old.rescale(now, period));
                        self.level.farm_deadline_changed(pos);
                    }
                }
            }
        }
    }

    /// Another speed from now on: what is left of the stage gets longer or shorter.
    fn rescale_life(&mut self, pos: BlockPos, state: BlockStateId, old: Clock, period: i32) {
        let now = self.level.game_time();
        let mut clock = Clock { due: now, ..old };
        if old.mark < now {
            match self.ask_growth(pos, state, old, Some(old.left)) {
                Growth::Still {
                    left, harm, note, ..
                } => {
                    let left = left.unwrap_or(old.left).max(0);
                    clock = Clock {
                        mark: now,
                        left,
                        harm,
                        note,
                        ..clock
                    };
                }
                Growth::Wait { .. } => {}
                // It is over with the old speed: the next look sees to that.
                Growth::Grown { .. } | Growth::Dead { .. } => {
                    return self.ticks.farm.schedule(pos, clock);
                }
            }
        }
        let (whole, new) = (i64::from(old.period), i64::from(period));
        clock.left = (clock.left.min(whole) * new + whole - 1) / whole;
        clock.period = period;
        clock.saved = now;
        self.ticks.farm.schedule(pos, clock);
        self.level.farm_deadline_changed(pos);
    }

    fn advance_plant(&mut self, pos: BlockPos, state: BlockStateId, plant: Plant) {
        let b = self.b;
        match plant {
            Plant::Sapling | Plant::Mangrove => {
                if b.table.int(state, b.props.stage) != 0 {
                    let remaining = &mut self.ticks.farm.remaining;
                    *remaining = remaining.saturating_sub(TREE_COST - 1);
                }
                self.sapling_advance_tree(pos, state);
            }
            Plant::Pitcher => self.pitcher_grow(state, pos, 1),
            _ => {
                if !self.level.crop_grow_pre(pos, state, true) {
                    return;
                }
                if plant == Plant::Stem {
                    self.stem_grow(state, pos);
                } else {
                    let age = b.table.int(state, b.props.age) + 1;
                    let grown = if plant == Plant::Crop {
                        self.crop_state_for_age(state, age)
                    } else {
                        // Cocoa keeps its facing.
                        b.table.set_int(state, b.props.age, age)
                    };
                    self.set_block(pos, grown, 2);
                }
                self.level.crop_grow_post(pos, state);
            }
        }
    }

    /// Process one due stage so the usual server event drain runs between
    /// stages. Successful growth is timed from the old deadline, never from
    /// the player's return. A failed tree, veto or blocked stem retries from
    /// now instead of replaying unbounded failures for a long absence.
    pub(super) fn step_farm(&mut self) -> bool {
        let now = self.level.game_time();
        let level = &*self.level;
        let Some((pos, clock)) = self.ticks.farm.pop_due(now, |pos| {
            level.is_loaded(pos) && level.is_ticking_chunk(pos.chunk())
        }) else {
            return false;
        };
        let state = self.state(pos);
        if self.ticks.farm.has_policy {
            self.step_life(pos, state, clock);
            return true;
        }
        let Some(plant) = self.b.growing_plant(state) else {
            self.level.farm_deadline_changed(pos);
            return true;
        };
        if !self.farm_lit(pos, plant)
            || self.level.game_rules().random_tick_speed <= 0
            || !self.can_survive(state, pos)
        {
            // No accumulated credit while a stage is blocked. A paused
            // deadline is already safe to reload without writing every poll.
            self.ticks
                .farm
                .schedule(pos, Clock::new(now.saturating_add(CHECK_AGAIN), PAUSED));
            if clock.period != PAUSED {
                self.level.farm_deadline_changed(pos);
            }
            return true;
        }
        if clock.period <= NEW {
            self.start_stage(pos, state, plant, now);
            self.level.farm_deadline_changed(pos);
            return true;
        }

        self.advance_plant(pos, state, plant);
        let next = self.state(pos);
        if next == state {
            self.start_stage(pos, state, plant, now);
            self.level.farm_deadline_changed(pos);
        } else if self.b.block(state) == self.b.block(next)
            && let Some(next_plant) = self.b.growing_plant(next)
        {
            // set_block also handles ordinary external writes. Rebase that
            // new clock here only for this successful timed transition.
            self.start_stage(pos, next, next_plant, clock.due);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_stage_duration_and_irrigation_keep_fractional_progress() {
        assert_eq!(expected_ticks(3, false, 3), 4096);
        assert_eq!(expected_ticks(3, true, 3), 6144);
        assert_eq!(expected_ticks(7, false, 3), 9558);
        assert_eq!(expected_ticks(3, false, 6), 2048);
        let dry = Clock::new(5010, 5000);
        let wet = dry.rescale(2510, 3000);
        assert_eq!(wet.due, 4010);
        assert_eq!(wet.rescale(2510, 5000).due, dry.due);
        assert_eq!(dry.rescale(5011, 2000).due, dry.due);
    }

    #[test]
    fn unloading_parks_only_the_affected_chunk_and_preserves_original_deadlines() {
        let mut farm = FarmTicks::default();
        assert!(!farm.enabled());
        farm.enable();
        let a = BlockPos::new(-1, 65, 0);
        let b = BlockPos::new(0, 65, 0);
        farm.schedule(a, Clock::new(15, 5));
        farm.schedule(a, Clock::new(50, 40));
        farm.schedule(b, Clock::new(20, 10));
        assert_eq!(farm.queue.len(), 2);
        let saved = farm.save_chunk(a.chunk());
        assert_eq!(saved, [(a, 50, 40)]);
        farm.remove_chunk(a.chunk());
        farm.begin_tick();
        assert_eq!(farm.pop_due(1000, |_| true).unwrap().0, b);
        assert!(farm.pop_due(1000, |_| true).is_none());
        farm.load_chunk(a.chunk(), saved);
        assert!(farm.pop_due(49, |_| true).is_none());
        assert_eq!(farm.pop_due(50, |_| true).unwrap().0, a);
        assert!(farm.chunks.is_empty());
    }

    #[test]
    fn pending_budget_defers_due_entries_without_losing_them() {
        let mut farm = FarmTicks::default();
        for x in 0..=STEP_BUDGET {
            farm.schedule(BlockPos::new(x as i32, 70, 0), Clock::new(100, 25));
        }
        farm.begin_tick();
        for _ in 0..STEP_BUDGET {
            assert!(farm.pop_due(100, |_| true).is_some());
        }
        assert!(farm.pop_due(100, |_| true).is_none());
        farm.begin_tick();
        assert_eq!(farm.pop_due(101, |_| true).unwrap().1.due, 100);
    }

    #[test]
    fn one_readiness_check_parks_a_whole_field_until_next_retry() {
        let mut farm = FarmTicks::default();
        for x in 0..16 {
            farm.schedule(BlockPos::new(x, 70, 0), Clock::new(12, 4));
        }
        farm.begin_tick();
        assert!(farm.pop_due(50, |_| false).is_none());
        assert_eq!(farm.remaining, STEP_BUDGET - 1);
        assert!(farm.pop_due(69, |_| true).is_none());
        for _ in 0..16 {
            assert_eq!(farm.pop_due(70, |_| true).unwrap().1.due, 12);
        }
        assert!(farm.queue.is_empty());
    }
}

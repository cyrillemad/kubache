//! The pumpjack (`PumpjackHoleBlockEntity`, `PumpjackBearingBlockEntity`,
//! `PumpjackCrankBlockEntity`): the only source of crude oil, from the oil in its chunk. D2.
//!
//! Sleep rule for D2: it sleeps until a precomputed tick (its next stroke), not a turn a tick.
//!
//! **What Java does each tick** (`DIESEL-00` §3.2): the crank adds `min(|rpm|, 64) / 10`
//! degrees to its angle (back to 0 once at 359); the head on the bearing's contraption looks for
//! the well up to 32 blocks down and strokes when the crank's angle passes 90°; the well reads
//! its pipe column down to the bottom of the world every 20 ticks.
//!
//! **Here** the crank's angle is a function of time: the bearing knows how many ticks are left
//! to the next stroke ([`next_stroke`]) and its turn in the level's walk is a countdown, empty
//! until then. On the stroke the glue checks the structure and the pipe column once and draws
//! from the chunk. The same strokes, at the same ticks, as long as the crank's speed holds; a
//! change of speed settles the angle and sets the countdown again.
//!
//! The bearing gathers the arm by [`check_structure`]. Its moving blocks follow [`Swing`],
//! while the well stays below the head's resting position.

use crate::Block;
use crate::kinetics::Part;
use crate::parts::StateInfo;
use crate::tank::Fluid;

/// `PumpjackHoleBlockEntity`'s tank (`SmartFluidTankBehaviour.single(this, 8000)`).
pub const WELL_CAPACITY: u32 = 8_000;
/// What one stroke draws at a ratio of 1, in mB.
pub const STROKE: u32 = 1_000;
/// The crank's stress impact per rpm (`calculateStressApplied`).
pub const CRANK_STRESS: f32 = 16.0;
/// `PumpjackHeadMovementBehaviour`: no stroke below this crank speed.
pub const MIN_CRANK_SPEED: f32 = 8.0;
/// The arm's length from the bearing to the hinge (`assemble`).
pub const ARM_MIN: i32 = 4;
pub const ARM_MAX: i32 = 16;
/// How far below the head the well is looked for.
pub const HOLE_REACH: i32 = 32;
/// How far below the hinge the crank sits: normal and large.
pub const CRANK_BELOW: i32 = 3;
pub const LARGE_CRANK_BELOW: i32 = 4;

// ---- the crank ----

/// The crank's kinetic part (`PumpjackCrankBlock`, a `HorizontalKineticBlock`): a shaft along its
/// facing, at 16 stress units an rpm.
pub fn part(s: &StateInfo) -> Option<Part> {
    let f = s.facing?;
    Some(Part {
        impact: CRANK_STRESS,
        ..Part::shaft(f.axis())
    })
}

/// Degrees a tick at `rpm` (`Mth.clamp(Math.abs(getSpeed()), 0, 64) / 10`).
pub fn step(rpm: f32) -> f32 {
    rpm.abs().clamp(0.0, 64.0) / 10.0
}

/// One tick of `PumpjackCrankBlockEntity.tick` (not stalled): back to 0 from 359, then on.
pub fn tick_angle(angle: f32, rpm: f32) -> f32 {
    let a = if angle >= 359.0 || angle <= -359.0 {
        0.0
    } else {
        angle
    };
    if rpm != 0.0 { a + step(rpm) } else { a }
}

/// Java's float `%`: the sign of the dividend.
fn jmod(a: f32, b: f32) -> f32 {
    a % b
}

/// Whether the head strokes when the crank moves from `old` to `new`
/// (`(crankAngle + 270) % 360 < (OldCrankAngle + 270) % 360`).
pub fn strokes(old: f32, new: f32) -> bool {
    jmod(new + 270.0, 360.0) < jmod(old + 270.0, 360.0)
}

/// From crank angle `angle` at `rpm`: the ticks to the next stroke and the angle on that tick.
/// None when the crank strokes at no speed: under [`MIN_CRANK_SPEED`] (it still turns).
pub fn next_stroke(angle: f32, rpm: f32) -> Option<(u32, f32)> {
    if rpm.abs() < MIN_CRANK_SPEED {
        return None;
    }
    let mut a = angle;
    // Two turns at the slowest stroking speed (449 ticks each) always hold one stroke.
    for t in 1..=1_000u32 {
        let next = tick_angle(a, rpm);
        if strokes(a, next) {
            return Some((t, next));
        }
        a = next;
    }
    None
}

/// The crank's angle `ticks` ticks after `angle` at `rpm` (a turn is at most 449 ticks long, so
/// a long wait runs one turn at most past the first reset).
pub fn angle_after(angle: f32, rpm: f32, ticks: u64) -> f32 {
    if rpm == 0.0 {
        return angle;
    }
    let mut a = angle;
    let mut t = 0u64;
    // To the first reset, then whole turns are skipped.
    while t < ticks && !(a >= 359.0 || a <= -359.0) {
        a = tick_angle(a, rpm);
        t += 1;
    }
    if t == ticks {
        return a;
    }
    // `a` is at a reset: the turn from here is `period` ticks long.
    let mut period = 0u64;
    let mut b = a;
    loop {
        b = tick_angle(b, rpm);
        period += 1;
        if b >= 359.0 || b <= -359.0 {
            break;
        }
    }
    // Every turn after the first reset is the same, from 0 to `b`: whole turns end at `b`.
    if (ticks - t) >= period {
        a = b;
    }
    let rest = (ticks - t) % period;
    for _ in 0..rest {
        a = tick_angle(a, rpm);
    }
    a
}

/// What a stroke draws (`pumpjackRotation`): `1000 × |head / hinge|`, twice with a large crank.
pub fn stroke_amount(head: i32, hinge: i32, large: bool) -> u32 {
    if hinge == 0 {
        return 0;
    }
    let ratio = (head as f32 / hinge as f32).abs();
    let n = (STROKE as f32 * ratio) as i32;
    (n * if large { 2 } else { 1 }).max(0) as u32
}

// ---- the structure ----

/// A block of a gathered structure as the pumpjack bearing counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// `PumpjackHeadBlock`.
    Head,
    /// `PumpjackBearingBBlock` turning on `axis` (0 x, 2 z; its `FACING`'s axis).
    Hinge {
        axis: u8,
    },
    Other,
}

/// Why a pumpjack bearing would not assemble (`createdieselgenerators.gui.assembly.exception.*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    BearingMissing,
    TooManyBearings,
    HeadMissing,
    TooManyHeads,
    ArmTooShort,
    ArmTooLong,
    BackBearingNotCentered,
    /// The bearing faces up or down (`assemble` does nothing).
    Vertical,
}

impl Refused {
    /// The mod's translation key.
    pub fn key(self) -> &'static str {
        match self {
            Refused::BearingMissing => "bearing_missing",
            Refused::TooManyBearings => "too_many_bearings",
            Refused::HeadMissing => "head_missing",
            Refused::TooManyHeads => "too_many_heads",
            Refused::ArmTooShort => "arm_too_short",
            Refused::ArmTooLong => "arm_too_long",
            Refused::BackBearingNotCentered => "back_bearing_not_centered",
            Refused::Vertical => "vertical",
        }
    }
}

/// What an assembled pumpjack found: offsets from the bearing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub hinge: [i32; 3],
    pub head: [i32; 3],
}

/// `PumpjackBearingBlockEntity.assemble`'s checks for a bearing facing along `facing_axis`
/// (0 x, 2 z; 1 is refused) over its gathered structure: offsets from the bearing and pieces.
/// The arm runs across the facing (along z for a bearing facing along x).
pub fn check_structure(
    facing_axis: u8,
    blocks: impl IntoIterator<Item = ([i32; 3], Piece)>,
) -> Result<Found, Refused> {
    if facing_axis == 1 {
        return Err(Refused::Vertical);
    }
    // `getFacing().getClockWise().getAxis()`: the other horizontal axis.
    let across = 2 - facing_axis;
    let (mut hinges, mut heads) = (0, 0);
    let mut found = Found {
        hinge: [0; 3],
        head: [0; 3],
    };
    for (pos, piece) in blocks {
        match piece {
            Piece::Head => {
                heads += 1;
                found.head = pos;
            }
            Piece::Hinge { axis } if axis == across => {
                hinges += 1;
                found.hinge = pos;
            }
            _ => {}
        }
    }
    let arm = arm(facing_axis, found.hinge).abs();
    match () {
        _ if hinges == 0 => Err(Refused::BearingMissing),
        _ if hinges > 1 => Err(Refused::TooManyBearings),
        _ if heads == 0 => Err(Refused::HeadMissing),
        _ if heads > 1 => Err(Refused::TooManyHeads),
        _ if arm < ARM_MIN => Err(Refused::ArmTooShort),
        _ if arm > ARM_MAX => Err(Refused::ArmTooLong),
        _ if found.hinge[1] != 0 => Err(Refused::BackBearingNotCentered),
        _ => Ok(found),
    }
}

/// A position's coordinate along the arm of a bearing facing along `facing_axis`.
pub fn arm(facing_axis: u8, pos: [i32; 3]) -> i32 {
    if facing_axis == 2 { pos[0] } else { pos[2] }
}

// ---- the well ----

/// A block of the well's column as the well reads it, going down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Below {
    /// A fluid pipe, an encased one, a concrete-encased one: open up and down, or not.
    Pipe {
        through: bool,
    },
    /// A glass fluid pipe: along y, or not.
    Glass {
        vertical: bool,
    },
    /// `#createdieselgenerators:pumpjack_pipe`.
    Tagged,
    /// `#createdieselgenerators:oil_deposit` (bedrock).
    Deposit,
    Other,
}

/// The well's pipe column (`PumpjackHoleBlockEntity.tick`): its length down to the deposit, or
/// None when it breaks first. `below(i)` reads the block `i + 1` under the well; `depth` is how
/// far the world goes down from it.
pub fn column(depth: i32, mut below: impl FnMut(i32) -> Below) -> Option<u32> {
    let mut length = 0u32;
    for i in 0..depth.max(0) {
        length += 1;
        match below(i) {
            Below::Pipe { through: true } | Below::Glass { vertical: true } | Below::Tagged => {}
            Below::Deposit => return Some(length),
            _ => return None,
        }
    }
    None
}

/// The well's tank: a fill that takes what fits, as `fill(EXECUTE)` does.
pub fn fill(tank: &mut Option<(Fluid, u32)>, fluid: Fluid, amount: u32) -> u32 {
    let (f, have) = match *tank {
        Some((f, n)) if f == fluid => (f, n),
        Some((_, n)) if n > 0 => return 0,
        _ => (fluid, 0),
    };
    let put = amount.min(WELL_CAPACITY.saturating_sub(have));
    if put > 0 {
        *tank = Some((f, have + put));
    }
    put
}

/// The bearing's state once assembled.
#[derive(Clone, Debug, PartialEq)]
pub struct Rig {
    pub facing_axis: u8,
    pub found: Found,
    /// The crank under the hinge, in the world, and whether it is the large one.
    pub crank: [i32; 3],
    pub large: bool,
    /// The well under the head, in the world, when there is one.
    pub well: Option<[i32; 3]>,
}

impl Rig {
    /// The bearing's angle at crank angle `crank` (`PumpjackBearingBlockEntity.tick`).
    pub fn swing(&self, crank: f32) -> f32 {
        swing_angle(crank, self.found.hinge, self.facing_axis, self.large)
    }

    /// What one stroke of this rig draws.
    pub fn stroke(&self) -> u32 {
        stroke_amount(
            arm(self.facing_axis, self.found.head),
            arm(self.facing_axis, self.found.hinge),
            self.large,
        )
    }
}

/// `PumpjackBearingBlockEntity.tick`'s swing keyframes over one crank turn: the small crank's 12,
/// the large one's 24.
const SWING_SMALL: [f32; 12] = [
    0.0, 70.0, 130.0, 180.0, 220.0, 255.0, 280.0, 300.0, 260.0, 199.0, 127.0, 67.0,
];
const SWING_LARGE: [f32; 24] = [
    0.0, 27.0, 60.0, 90.0, 120.0, 145.0, 166.0, 189.0, 205.0, 220.0, 240.0, 260.0, 280.0, 305.0,
    330.0, 310.0, 290.0, 245.0, 200.0, 163.0, 127.0, 93.0, 60.0, 30.0,
];

/// The swing's height `b` for an arm reaching `f` blocks to its hinge (4 to 16; 0 off it).
fn swing_height(f: i32) -> f32 {
    match f {
        4 => 13.0,
        5 => 10.0,
        6 => 8.2,
        7 => 7.0,
        8 => 6.0,
        9 => 5.3,
        10 => 4.9,
        11 => 4.4,
        12 => 4.0,
        13 => 3.7,
        14 => 3.4,
        15 => 3.2,
        16 => 3.0,
        _ => 0.0,
    }
}

/// Catnip's `AngleHelper.getShortestAngleDiff`.
fn shortest_angle_diff(current: f64, target: f64) -> f64 {
    let (current, target) = (current % 360.0, target % 360.0);
    (((target - current) % 360.0) + 540.0) % 360.0 - 180.0
}

/// Catnip's `AngleHelper.angleLerp`.
fn angle_lerp(pct: f64, current: f64, target: f64) -> f32 {
    (current + shortest_angle_diff(current, target) * pct) as f32
}

/// `PumpjackBearingBlockEntity.tick`: the bearing's angle at crank angle `crank` for a bearing
/// facing along `facing_axis` (0 x, 2 z) whose hinge stands at `hinge` from it.
pub fn swing_angle(crank: f32, hinge: [i32; 3], facing_axis: u8, large: bool) -> f32 {
    let axis_z = facing_axis == 2;
    let across = if axis_z { hinge[0] } else { hinge[2] };
    let b = swing_height(across.abs());
    let table: &[f32] = if large { &SWING_LARGE } else { &SWING_SMALL };
    let len = table.len();
    let step = 360.0 / len as f64;
    let at = f64::from(crank) / step;
    let l = (at.floor() % len as f64).abs() as usize;
    let partial = (at.abs() - l as f64).abs();
    let reversed = (axis_z && hinge[0] < 0) || (!axis_z && hinge[2] > 0);
    let new_crank = if reversed {
        angle_lerp(
            partial,
            f64::from(table[(len - l) % len]),
            f64::from(table[(len - (l + 1)) % len]),
        )
    } else {
        angle_lerp(
            partial,
            f64::from(table[l]),
            f64::from(table[(l + 1) % len]),
        )
    };
    let mut a =
        ((f64::from(new_crank) / step / std::f64::consts::PI / if large { 4.4 } else { 2.2 })
            .sin()
            .powi(2)
            * 2.0
            + 1.0) as f32;
    if new_crank.abs() >= 359.5 {
        a = 0.99;
    }
    let sign = if axis_z { -1.0 } else { 1.0 } * if across < 0 { -1.0 } else { 1.0 };
    (a * b - b) * sign * if large { 1.5 } else { 1.0 }
}

/// What an assembled pumpjack's arm swings by, as its clients get it: its crank's angle at tick
/// `since` and the speed it turns at, and where the arm's hinge stands. The arm's angle at any
/// tick follows from it (`PumpjackBearingBlockEntity.tick` with the crank's
/// `PumpjackCrankBlockEntity.tick`), on the server and on each client alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swing {
    pub crank: f32,
    pub since: i64,
    pub rpm: f32,
    /// The hinge (`bearingBPos`) from the bearing, the bearing's facing axis (0 x, 2 z) and
    /// whether its crank is the large one.
    pub hinge: [i32; 3],
    pub facing_axis: u8,
    pub large: bool,
    /// The crank in the world.
    pub crank_pos: [i32; 3],
    /// Head offset from the bearing and the fixed well's world Y, when connected.
    pub rope: Option<([i32; 3], i32)>,
}

impl Swing {
    /// The swing of `rig` whose crank stood at `crank` on tick `since`, turning at `rpm`.
    pub fn of(rig: &Rig, crank: f32, since: i64, rpm: f32) -> Self {
        Swing {
            crank,
            since,
            rpm,
            hinge: rig.found.hinge,
            facing_axis: rig.facing_axis,
            large: rig.large,
            crank_pos: rig.crank,
            rope: rig.well.map(|well| (rig.found.head, well[1])),
        }
    }

    /// The crank's angle after its tick `tick`.
    pub fn crank_at_tick(&self, tick: i64) -> f32 {
        angle_after(self.crank, self.rpm, (tick - self.since).max(0) as u64)
    }

    /// The arm's angle after tick `tick`.
    pub fn angle_at_tick(&self, tick: i64) -> f32 {
        swing_angle(
            self.crank_at_tick(tick),
            self.hinge,
            self.facing_axis,
            self.large,
        )
    }

    /// The crank's angle between ticks (`AngleHelper.angleLerp` of the renderer).
    pub fn crank_at(&self, now: f64) -> f32 {
        let t = now.floor();
        let (a, b) = (
            self.crank_at_tick(t as i64),
            self.crank_at_tick(t as i64 + 1),
        );
        angle_lerp(now - t, f64::from(a), f64::from(b))
    }

    /// The arm's angle between ticks (`getInterpolatedAngle`).
    pub fn angle_at(&self, now: f64) -> f32 {
        let t = now.floor();
        let (a, b) = (
            self.angle_at_tick(t as i64),
            self.angle_at_tick(t as i64 + 1),
        );
        a + (b - a) * (now - t) as f32
    }
}

/// One pumpjack block's state: the well (`PumpjackHoleBlockEntity`), the bearing
/// (`PumpjackBearingBlockEntity`) or the crank, which keeps only its size here (its speed is
/// the kinetics', its angle the bearing's).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pumpjack {
    /// Which block: the well, the bearing or the crank (none of the three: no block's).
    pub well: bool,
    pub bearing: bool,
    pub crank: bool,
    // -- a crank --
    /// `PumpjackCrankBlockEntity.crankSize`: the large crank (`LARGE`), 4 under its hinge.
    pub large: bool,
    // -- a well --
    pub tank: Option<(Fluid, u32)>,
    /// What the chunk held at the last stroke (`oilAmount`, for goggles) and whether one came.
    pub oil_amount: u32,
    pub started: bool,
    /// The column at the last stroke: its length, None when broken (`valid`).
    pub pipe: Option<u32>,
    // -- a bearing --
    pub rig: Option<Rig>,
    /// The crank's angle at tick `since`, and the speed it turns at.
    pub angle: f32,
    pub since: i64,
    pub rpm: f32,
    /// Ticks to the next stroke; 0 sleeps (no stroke coming).
    pub countdown: u32,
    /// Saved as assembled: the structure is checked again on its first turn after loading.
    pub reassemble: bool,
    /// The next turn looks at the rig again and strokes not (its crank's size changed).
    pub recheck: bool,
    /// Turns a loaded rig has waited for its structure to come back.
    pub waited: u8,
}

impl Pumpjack {
    /// The state of a new pumpjack block `block`.
    pub fn of(block: Block) -> Self {
        Pumpjack {
            well: block == Block::CreatedieselgeneratorsPumpjackHole,
            bearing: block == Block::CreatedieselgeneratorsPumpjackBearing,
            crank: block == Block::CreatedieselgeneratorsPumpjackCrank,
            ..Pumpjack::default()
        }
    }

    /// Its block, for the save.
    pub fn block(&self) -> Option<Block> {
        if self.well {
            Some(Block::CreatedieselgeneratorsPumpjackHole)
        } else if self.bearing {
            Some(Block::CreatedieselgeneratorsPumpjackBearing)
        } else if self.crank {
            Some(Block::CreatedieselgeneratorsPumpjackCrank)
        } else {
            None
        }
    }

    /// Whether its turn has anything to do this tick: the bearing's countdown ran out (a
    /// stroke, or the check after loading). O(1); everything else sleeps.
    pub fn busy(&mut self) -> bool {
        if self.countdown == 0 {
            return false;
        }
        self.countdown -= 1;
        self.countdown == 0
    }

    /// The angle now at tick `now`, settled from `since`.
    pub fn settle(&mut self, now: i64) {
        let ticks = (now - self.since).max(0) as u64;
        self.angle = angle_after(self.angle, self.rpm, ticks);
        self.since = now;
    }

    /// Sets the countdown to the next stroke from tick `now` (the angle settled to `now`).
    pub fn schedule(&mut self, now: i64) {
        self.settle(now);
        self.countdown = match (&self.rig, next_stroke(self.angle, self.rpm)) {
            (Some(_), Some((t, _))) => t,
            _ => 0,
        };
    }

    /// The crank's speed changed to `rpm` at tick `now`.
    pub fn speed_changed(&mut self, now: i64, rpm: f32) {
        self.settle(now);
        self.rpm = rpm;
        self.schedule(now);
    }

    /// The next tick its turn has work, from `now`: `next_wake` for the timer wheel.
    pub fn next_wake(&self, now: i64) -> Option<i64> {
        (self.countdown > 0).then(|| now + self.countdown as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `PumpjackBearingBlockEntity.tick`'s angle, as Java computes it in doubles and floats.
    fn java_swing(crank: f32, hinge: [i32; 3], axis_z: bool, large: bool) -> f32 {
        let f = (if axis_z { hinge[0] } else { hinge[2] }).abs();
        let b: f32 = match f {
            4 => 13.0,
            5 => 10.0,
            6 => 8.2,
            7 => 7.0,
            8 => 6.0,
            9 => 5.3,
            10 => 4.9,
            11 => 4.4,
            12 => 4.0,
            13 => 3.7,
            14 => 3.4,
            15 => 3.2,
            16 => 3.0,
            _ => 0.0,
        };
        let t: &[f32] = if large { &SWING_LARGE } else { &SWING_SMALL };
        let n = t.len();
        let l = ((crank / (360.0 / n as f32)).floor() as i32 % n as i32).unsigned_abs() as usize;
        let partial = (crank / (360.0 / n as f32)).abs() - l as f32;
        let rev = (axis_z && hinge[0] < 0) || (!axis_z && hinge[2] > 0);
        let (from, to) = if rev {
            (t[(n - l) % n], t[(n - (l + 1)) % n])
        } else {
            (t[l], t[(l + 1) % n])
        };
        let new = angle_lerp(f64::from(partial), f64::from(from), f64::from(to));
        let mut a = ((f64::from(new)
            / (360.0 / n as f64)
            / std::f64::consts::PI
            / if large { 4.4 } else { 2.2 })
        .sin()
        .powi(2)
            * 2.0
            + 1.0) as f32;
        if new.abs() >= 359.5 {
            a = 0.99;
        }
        let across = if axis_z { hinge[0] } else { hinge[2] };
        (a * b - b)
            * if axis_z { -1.0 } else { 1.0 }
            * if across < 0 { -1.0 } else { 1.0 }
            * if large { 1.5 } else { 1.0 }
    }

    #[test]
    fn the_arm_swings_as_java_computes_it() {
        for large in [false, true] {
            for axis_z in [false, true] {
                for across in [-16, -9, -4, 4, 7, 16] {
                    let hinge = if axis_z {
                        [across, 2, 0]
                    } else {
                        [0, 2, across]
                    };
                    let mut crank = 0.0f32;
                    for _ in 0..600 {
                        let ours = swing_angle(crank, hinge, if axis_z { 2 } else { 0 }, large);
                        let java = java_swing(crank, hinge, axis_z, large);
                        assert!(
                            (ours - java).abs() < 1e-3,
                            "{large} {axis_z} {across} at {crank}: {ours} vs {java}"
                        );
                        crank = tick_angle(crank, 64.0);
                    }
                }
            }
        }
    }

    #[test]
    fn the_arm_rests_level_and_swings_by_its_height() {
        // At crank 0 the arm is level (a = 1); a short arm swings further than a long one.
        assert_eq!(swing_angle(0.0, [0, 2, -4], 0, false), 0.0);
        let most = |f: i32, large| {
            let mut c = 0.0f32;
            let mut m = 0.0f32;
            for _ in 0..500 {
                m = m.max(swing_angle(c, [0, 2, -f], 0, large).abs());
                c = tick_angle(c, 64.0);
            }
            m
        };
        assert!(most(4, false) > most(16, false));
        assert!(
            most(4, false) > 10.0 && most(4, false) < 30.0,
            "{}",
            most(4, false)
        );
        // The large crank's swing is half again as wide (its table and `* 1.5`).
        assert!(most(8, true) > most(8, false));
    }

    #[test]
    fn a_swing_follows_its_crank_tick_by_tick() {
        let rig = Rig {
            facing_axis: 0,
            found: Found {
                hinge: [0, 2, -6],
                head: [0, 1, 6],
            },
            crank: [5, 61, -6],
            large: false,
            well: None,
        };
        let s = Swing::of(&rig, 10.0, 100, 64.0);
        let mut crank = 10.0f32;
        for t in 100..800 {
            assert_eq!(s.crank_at_tick(t), crank, "tick {t}");
            assert_eq!(s.angle_at_tick(t), rig.swing(crank));
            crank = tick_angle(crank, 64.0);
        }
        // Between ticks it goes from one tick's angle to the next.
        let (a, b) = (s.angle_at_tick(150), s.angle_at_tick(151));
        assert!((s.angle_at(150.5) - (a + b) / 2.0).abs() < 1e-4);
        // Before its tick it stands where it was.
        assert_eq!(s.crank_at_tick(50), 10.0);
    }

    /// Java's crank and head, tick by tick: the ticks at which the head strokes.
    fn java_strokes(rpm: f32, ticks: u32) -> Vec<u32> {
        let (mut angle, mut old) = (0.0f32, 0.0f32);
        let mut out = Vec::new();
        for t in 1..=ticks {
            angle = tick_angle(angle, rpm);
            if rpm.abs() >= MIN_CRANK_SPEED && strokes(old, angle) {
                out.push(t);
            }
            old = angle;
        }
        out
    }

    #[test]
    fn a_turn_is_57_ticks_at_64_rpm_113_at_32_449_at_8() {
        for (rpm, period) in [(64.0, 57), (256.0, 57), (32.0, 113), (8.0, 449)] {
            let s = java_strokes(rpm, 3_000);
            assert!(s.len() > 3, "{rpm}");
            for w in s.windows(2).skip(1) {
                assert_eq!(w[1] - w[0], period, "{rpm}");
            }
        }
        assert!(java_strokes(7.9, 3_000).is_empty());
    }

    #[test]
    fn the_timer_strokes_at_java_s_ticks() {
        for rpm in [8.0, 12.0, 24.0, 32.0, 48.0, 64.0, -64.0, 100.0] {
            let java = java_strokes(rpm, 2_000);
            let mut p = Pumpjack {
                rig: Some(rig()),
                rpm,
                ..Pumpjack::default()
            };
            p.schedule(0);
            let mut ours = Vec::new();
            for t in 1..=2_000u32 {
                if p.busy() {
                    ours.push(t);
                    p.schedule(t as i64);
                }
            }
            assert_eq!(ours, java, "{rpm}");
        }
    }

    #[test]
    fn a_change_of_speed_keeps_the_angle_java_reached() {
        // Java: 300 ticks at 32 rpm, then 64.
        let mut a = 0.0f32;
        let mut old = 0.0f32;
        let mut java = Vec::new();
        for t in 1..=1_500u32 {
            let rpm = if t <= 300 { 32.0 } else { 64.0 };
            a = tick_angle(a, rpm);
            if strokes(old, a) {
                java.push(t);
            }
            old = a;
        }
        let mut p = Pumpjack {
            rig: Some(rig()),
            rpm: 32.0,
            ..Pumpjack::default()
        };
        p.schedule(0);
        let mut ours = Vec::new();
        for t in 1..=1_500u32 {
            if t == 301 {
                // The new speed holds from tick 301's turn on.
                p.speed_changed(300, 64.0);
            }
            if p.busy() {
                ours.push(t);
                p.schedule(t as i64);
            }
        }
        assert_eq!(ours, java);
    }

    #[test]
    fn a_slow_or_still_crank_sleeps() {
        let mut p = Pumpjack {
            rig: Some(rig()),
            rpm: 4.0,
            ..Pumpjack::default()
        };
        p.schedule(0);
        assert_eq!(p.countdown, 0);
        assert!((0..1_000).all(|_| !p.busy()));
        assert_eq!(p.next_wake(5), None);
        // Still it turned: 1 000 ticks at 0.4° (and resets).
        p.settle(1_000);
        assert_eq!(p.angle, angle_after(0.0, 4.0, 1_000));
    }

    fn rig() -> Rig {
        Rig {
            facing_axis: 0,
            found: Found {
                hinge: [1, 0, 6],
                head: [1, 2, -6],
            },
            crank: [0; 3],
            large: false,
            well: None,
        }
    }

    #[test]
    fn a_stroke_draws_1000_by_the_arms_ratio() {
        assert_eq!(rig().stroke(), 1_000);
        assert_eq!(stroke_amount(-8, 4, false), 2_000);
        assert_eq!(stroke_amount(3, 6, true), 1_000);
        assert_eq!(stroke_amount(1, 3, false), 333);
    }

    #[test]
    fn the_structure_by_the_original_s_rules() {
        let hinge = |p: [i32; 3]| (p, Piece::Hinge { axis: 2 });
        let head = |p: [i32; 3]| (p, Piece::Head);
        let ok = check_structure(
            0,
            [
                hinge([1, 0, 6]),
                head([1, 1, -6]),
                ([1, 0, 0], Piece::Other),
            ],
        );
        assert_eq!(
            ok,
            Ok(Found {
                hinge: [1, 0, 6],
                head: [1, 1, -6]
            })
        );
        assert_eq!(
            check_structure(0, [head([1, 0, 0])]),
            Err(Refused::BearingMissing)
        );
        // A hinge on the wrong axis is no hinge.
        assert_eq!(
            check_structure(0, [([1, 0, 6], Piece::Hinge { axis: 0 }), head([1, 0, 0])]),
            Err(Refused::BearingMissing)
        );
        assert_eq!(
            check_structure(0, [hinge([1, 0, 6]), hinge([1, 0, 7]), head([1, 0, 0])]),
            Err(Refused::TooManyBearings)
        );
        assert_eq!(
            check_structure(0, [hinge([1, 0, 6])]),
            Err(Refused::HeadMissing)
        );
        assert_eq!(
            check_structure(0, [hinge([1, 0, 6]), head([1, 0, 0]), head([1, 0, 1])]),
            Err(Refused::TooManyHeads)
        );
        assert_eq!(
            check_structure(0, [hinge([1, 0, 3]), head([1, 0, 0])]),
            Err(Refused::ArmTooShort)
        );
        assert_eq!(
            check_structure(0, [hinge([1, 0, -17]), head([1, 0, 0])]),
            Err(Refused::ArmTooLong)
        );
        assert_eq!(
            check_structure(0, [hinge([1, 1, 6]), head([1, 0, 0])]),
            Err(Refused::BackBearingNotCentered)
        );
        // Facing along z: the arm runs along x.
        assert!(
            check_structure(2, [([5, 0, 1], Piece::Hinge { axis: 0 }), head([-5, 0, 1])]).is_ok()
        );
        assert_eq!(check_structure(1, []), Err(Refused::Vertical));
    }

    #[test]
    fn the_column_runs_to_bedrock_or_breaks() {
        let col = |blocks: Vec<Below>| {
            let n = blocks.len() as i32;
            column(n, |i| blocks[i as usize])
        };
        use Below::*;
        assert_eq!(
            col(vec![
                Pipe { through: true },
                Glass { vertical: true },
                Tagged,
                Deposit
            ]),
            Some(4)
        );
        assert_eq!(col(vec![Deposit]), Some(1));
        assert_eq!(col(vec![Pipe { through: true }, Other, Deposit]), None);
        assert_eq!(col(vec![Pipe { through: false }, Deposit]), None);
        assert_eq!(col(vec![Glass { vertical: false }, Deposit]), None);
        // The world ends before a deposit.
        assert_eq!(col(vec![Pipe { through: true }; 3]), None);
    }

    #[test]
    fn the_well_s_tank_holds_8000_of_one_fluid() {
        let oil = Fluid::Water;
        let mut t = None;
        assert_eq!(fill(&mut t, oil, 1_000), 1_000);
        assert_eq!(fill(&mut t, oil, 7_500), 7_000);
        assert_eq!(t, Some((oil, 8_000)));
        assert_eq!(fill(&mut t, oil, 1_000), 0);
        assert_eq!(fill(&mut t, Fluid::Lava, 1), 0);
    }
}

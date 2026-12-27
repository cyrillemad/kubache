//! The tick of one line: the engine's `Inventory::tick_items` (`E/belt.rs`) on the pool, with
//! every change journaled when it happens and the world asked only at points of interest.

use super::{DEAD, HELD, LOCKED, Lines, MOVED_EVERY, NewItem};
use crate::ids::{Dir, LineId, Slope};
use crate::journal::{Journal, Record, RemoveReason};
use crate::surroundings::{Ending, Points, Process, Surroundings, TunnelStep};

/// What a line does after its tick.
pub(crate) enum After {
    Awake,
    Asleep,
    Dozing,
}

/// `BeltInventory.Ending`'s margin: how far short of the end items stop.
fn margin(e: Ending) -> f32 {
    match e {
        Ending::Eject => 0.0,
        Ending::Insert => 0.25,
        Ending::Blocked => 0.45,
    }
}

fn axis(d: Dir) -> u8 {
    match d {
        Dir::Down | Dir::Up => 1,
        Dir::North | Dir::South => 2,
        Dir::West | Dir::East => 0,
    }
}

fn is_positive(d: Dir) -> bool {
    matches!(d, Dir::Up | Dir::South | Dir::East)
}

fn opposite(d: Dir) -> Dir {
    match d {
        Dir::Down => Dir::Up,
        Dir::Up => Dir::Down,
        Dir::North => Dir::South,
        Dir::South => Dir::North,
        Dir::West => Dir::East,
        Dir::East => Dir::West,
    }
}

/// `getMovementFacing`: the way items go on a belt facing `facing` at a direction aware `speed`
/// (nonzero). It points the positive way of the facing's axis when the speed's sign agrees with
/// the facing's (`direction_aware_speed` flips the x axis, as `movement_facing` does).
pub(crate) fn movement(facing: Dir, speed: f32) -> Dir {
    let positive = (speed > 0.0) == is_positive(facing);
    match (axis(facing), positive) {
        (0, true) => Dir::East,
        (0, false) => Dir::West,
        (1, true) => Dir::Up,
        (1, false) => Dir::Down,
        (_, true) => Dir::South,
        (_, false) => Dir::North,
    }
}

/// What happened to an item at a stage of its step.
enum Step {
    /// Goes on to the next stage.
    Free,
    /// Stays where it is (or was put) this tick.
    Held,
    /// Left the line.
    Gone,
}

/// What a line's tick saw, to decide whether it sleeps.
#[derive(Default)]
struct Seen {
    /// Some item's position changed.
    moved: bool,
    /// An item was put back (funnel entry, tunnel stop, machine centre): the order is checked.
    reordered: bool,
    /// Something waits on a receiver that can't say it has room again (end, funnel).
    waits_receiver: bool,
    /// A tunnel holds or stops something, or a machine holds something: ask again next tick.
    busy: bool,
}

/// The parts of a line's tick that don't change while it runs.
struct Ctx {
    line: LineId,
    i: usize,
    length: u8,
    speed: f32,
    positive: bool,
    movement: Dir,
    horizontal: bool,
    /// The line's points of interest, from the cache or asked once at the line's tick.
    points: Points,
}

impl Lines {
    pub(crate) fn tick_line(
        &mut self,
        i: usize,
        world: &mut dyn Surroundings,
        journal: &mut Journal,
    ) -> After {
        let line = self.id(i);
        let records = journal.records.len();
        // Queued inserts go on before the speed check (`BeltInventory.tick`'s top).
        if !self.queued[i].is_empty() {
            let mut queued = std::mem::take(&mut self.queued[i]);
            for (uid, ni) in queued.drain(..) {
                self.land(i, uid, &ni);
                journal.push(Record::Inserted {
                    line,
                    uid,
                    item: ni.item,
                    count: ni.count,
                    pos: ni.pos,
                    tag: ni.tag,
                });
            }
            if self.queued[i].is_empty() {
                self.queued[i] = queued;
            }
        }
        let speed = self.speed[i];
        if speed == 0.0 || self.items_len[i] == 0 {
            return self.after(i, &Seen::default(), journal);
        }
        let shape = self.shape[i];
        let points = match self.points[i] {
            Some(p) => p,
            None => {
                let p = world.points(line);
                self.points[i] = Some(p);
                p
            }
        };
        let cx = Ctx {
            line,
            i,
            length: shape.length,
            speed,
            positive: speed > 0.0,
            movement: movement(shape.facing, speed),
            horizontal: shape.slope == Slope::Horizontal,
            points,
        };
        let mut seen = Seen::default();
        let mut ending: Option<Ending> = None;
        let mut front: Option<f32> = None;
        let s = self.items_start[i] as usize;
        let n = self.items_len[i] as usize;
        let mut dead = false;
        for k in 0..n {
            // Furthest along first, in the way the line moves.
            let j = if cx.positive { s + n - 1 - k } else { s + k };
            // Old saves can contain the spent input of a deployer. As in
            // BeltInventory.tick, discard it before any machine sees its recipe.
            if self.count[j] == 0 {
                self.leave(&cx, j, RemoveReason::Processed, journal);
                self.flags[j] |= DEAD;
                dead = true;
                front = None;
                continue;
            }
            if !self.step(&cx, j, front, &mut ending, world, journal, &mut seen) {
                self.flags[j] |= DEAD;
                dead = true;
            }
            // A stack that left this tick still holds the one behind it (`currentItem` stays).
            front = Some(self.pos[j]);
        }
        if dead {
            self.sweep_dead(i);
        }
        if seen.reordered {
            self.resort(i);
        }
        if journal.records.len() != records {
            seen.busy = true;
        }
        self.after(i, &seen, journal)
    }

    /// Whether the line stays awake, and its deferred `Moved`.
    fn after(&mut self, i: usize, seen: &Seen, journal: &mut Journal) -> After {
        let line = self.id(i);
        if seen.moved {
            self.moved_pending[i] = true;
            let last = self.moved_at[i];
            if last == u32::MAX || self.now.wrapping_sub(last) >= MOVED_EVERY {
                journal.push(Record::Moved { line });
                self.moved_at[i] = self.now;
                self.moved_pending[i] = false;
            }
        }
        if seen.moved || seen.busy || !self.queued[i].is_empty() {
            return After::Awake;
        }
        let s = self.items_start[i] as usize;
        let n = self.items_len[i] as usize;
        if self.speed[i] != 0.0 && self.flags[s..s + n].iter().any(|f| f & LOCKED != 0) {
            return After::Awake;
        }
        if self.moved_pending[i] {
            journal.push(Record::Moved { line });
            self.moved_at[i] = self.now;
            self.moved_pending[i] = false;
        }
        if seen.waits_receiver {
            After::Dozing
        } else {
            After::Asleep
        }
    }

    /// One item's step: false when it left the line.
    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        cx: &Ctx,
        j: usize,
        front: Option<f32>,
        ending: &mut Option<Ending>,
        world: &mut dyn Surroundings,
        journal: &mut Journal,
        seen: &mut Seen,
    ) -> bool {
        // Held still from outside: it stays, and still stops the one behind it.
        if self.flags[j] & HELD != 0 {
            return true;
        }
        let spacing = 1.0;
        let positive = cx.positive;
        let mut movement = cx.speed;
        let mut no_movement = false;
        let current = self.pos[j];
        if let Some(f) = front {
            let diff = f - current;
            if diff.abs() <= spacing {
                no_movement = true;
            }
            movement = if positive {
                movement.min(diff - spacing)
            } else {
                movement.max(diff + spacing)
            };
        }
        let length = f32::from(cx.length);
        let mut to_end = if positive { length - current } else { -current };
        if to_end.abs() < movement.abs() + 1.0 {
            let e = match ending {
                Some(e) => *e,
                None => {
                    let e = match self.ending[cx.i] {
                        Some(e) => e,
                        None => {
                            let e = world.ending(cx.line);
                            self.ending[cx.i] = Some(e);
                            e
                        }
                    };
                    *ending = Some(e);
                    e
                }
            };
            to_end += if positive { -margin(e) } else { margin(e) };
        }
        let limited = if positive {
            movement.min(to_end)
        } else {
            movement.max(to_end)
        };
        let next = current + limited;

        // Without machines a free item never meets one (a locked one is still let go).
        if cx.horizontal && (cx.points.machines != 0 || self.flags[j] & LOCKED != 0) {
            match self.process(cx, j, next, no_movement, world, journal, seen) {
                Step::Gone => return false,
                Step::Held => return true,
                Step::Free => {}
            }
        }
        if cx.points.funnels != 0 {
            match self.funnels(cx, j, next, world, journal, seen) {
                Step::Gone => return false,
                Step::Held => return true,
                Step::Free => {}
            }
        }
        if no_movement {
            return true;
        }
        // Tunnels, when the item enters another segment (one outside the line has none).
        let upcoming = if !positive && next == 0.0 {
            -1
        } else {
            next as i32
        };
        let current_segment = current as i32;
        if current_segment != upcoming
            && (0..i32::from(cx.length)).contains(&upcoming)
            && cx.points.tunnels >> upcoming & 1 != 0
        {
            let (step, took) = world.tunnel(cx.line, upcoming as u8, &self.view(j));
            if took > 0 && !self.shrink(cx, j, took, RemoveReason::ToWorld, journal) {
                return false;
            }
            match step {
                TunnelStep::Stuck => {
                    let at = current_segment as f32 + if positive { 0.99 } else { 0.01 };
                    if at != self.pos[j] {
                        self.pos[j] = at;
                        seen.moved = true;
                        seen.reordered = true;
                    }
                    seen.busy = true;
                    return true;
                }
                TunnelStep::Hold => {
                    seen.busy = true;
                    return true;
                }
                TunnelStep::Pass => {}
            }
        }
        let moved_to = self.pos[j] + limited;
        if moved_to != self.pos[j] {
            self.pos[j] = moved_to;
            // BeltInventory.tickItems: a stack entering from a perpendicular belt
            // starts outside the lane. Ease it in by distance actually travelled.
            let target = (self.uid[j].belt_angle() - 180) as f32 / 1080.0;
            let across = target - self.side[j];
            self.side[j] += (across * limited.abs() * 6.0).clamp(-across.abs(), across.abs());
            seen.moved = true;
            // Past the end's margin (a shorter shape, an insert there) it slides back to it,
            // possibly behind items that stand still.
            if (limited > 0.0) != positive {
                seen.reordered = true;
            }
        }
        if limited == movement {
            return true;
        }
        // The end is reached. An unresolved ending leaves the item where the limited movement
        // put it (Java's `Ending.UNRESOLVED`).
        match *ending {
            None | Some(Ending::Blocked) => true,
            Some(Ending::Insert) => {
                let took = world.insert_at_end(cx.line, &self.view(j));
                if took == 0 {
                    seen.waits_receiver = true;
                    return true;
                }
                self.shrink(cx, j, took, RemoveReason::ToWorld, journal)
            }
            Some(Ending::Eject) => {
                world.eject(cx.line, &self.view(j));
                self.leave(cx, j, RemoveReason::Ejected, journal);
                false
            }
        }
    }

    /// `took` of item `j` went to the world: false when nothing is left of it.
    fn shrink(
        &mut self,
        cx: &Ctx,
        j: usize,
        took: u8,
        reason: RemoveReason,
        journal: &mut Journal,
    ) -> bool {
        let left = self.count[j].saturating_sub(took);
        if left == 0 {
            self.leave(cx, j, reason, journal);
            return false;
        }
        self.count[j] = left;
        journal.push(Record::CountChanged {
            line: cx.line,
            uid: self.uid[j],
            count: left,
        });
        true
    }

    /// Item `j` leaves the line (the caller marks it `DEAD`).
    fn leave(&mut self, cx: &Ctx, j: usize, reason: RemoveReason, journal: &mut Journal) {
        let uid = self.uid[j];
        self.inserted_from.remove(&uid);
        journal.push(Record::Removed {
            line: cx.line,
            uid,
            reason,
        });
    }

    /// Queues what a machine turned an item into: `held` at the segment's centre, nudged back.
    fn queue_outputs(&mut self, cx: &Ctx, segment: i32, held: Option<NewItem>, outputs: Vec<NewItem>) {
        if let Some(mut h) = held.filter(|h| h.count != 0) {
            h.pos = super::held_position(segment, cx.positive);
            let uid = self.fresh_uid();
            self.queued[cx.i].push((uid, h));
        }
        for o in outputs.into_iter().filter(|o| o.count != 0) {
            let uid = self.fresh_uid();
            self.queued[cx.i].push((uid, o));
        }
    }

    /// `handleBeltProcessingAndCheckIfRemoved` for item `j` about to move to `next`.
    #[allow(clippy::too_many_arguments)]
    fn process(
        &mut self,
        cx: &Ctx,
        j: usize,
        next: f32,
        no_movement: bool,
        world: &mut dyn Surroundings,
        journal: &mut Journal,
        seen: &mut Seen,
    ) -> Step {
        let positive = cx.positive;
        let in_line = |s: i32| (0..i32::from(cx.length)).contains(&s);
        if self.flags[j] & LOCKED != 0 {
            let segment = self.pos[j] as i32;
            let machines = cx.points.machines;
            let result = if in_line(segment) && machines >> segment & 1 != 0 {
                world.process(cx.line, segment as u8, &self.view(j), true)
            } else {
                None
            };
            return match result {
                None | Some(Process::Pass) => {
                    self.flags[j] &= !LOCKED;
                    journal.push(Record::Unlocked {
                        line: cx.line,
                        uid: self.uid[j],
                        pos: self.pos[j],
                    });
                    Step::Free
                }
                Some(Process::Hold) => {
                    seen.busy = true;
                    Step::Held
                }
                Some(Process::Remove) => {
                    self.leave(cx, j, RemoveReason::Processed, journal);
                    Step::Gone
                }
                Some(Process::Convert { held, outputs }) => {
                    self.queue_outputs(cx, segment, held, outputs);
                    self.leave(cx, j, RemoveReason::Processed, journal);
                    Step::Gone
                }
            };
        }
        if no_movement {
            return Step::Free;
        }
        let at = self.pos[j];
        if !(at > 0.5 || positive) {
            return Step::Free;
        }
        let mut segment = (at + if positive { 0.5 } else { -0.5 }) as i32;
        let step = if positive { 1 } else { -1 };
        while if positive {
            segment as f32 + 0.5 <= next
        } else {
            segment as f32 + 0.5 >= next
        } {
            if in_line(segment) && cx.points.machines >> segment & 1 != 0 {
                match world.process(cx.line, segment as u8, &self.view(j), false) {
                    None | Some(Process::Pass) => {}
                    Some(Process::Remove) => {
                        self.leave(cx, j, RemoveReason::Processed, journal);
                        return Step::Gone;
                    }
                    Some(Process::Hold) | Some(Process::Convert { .. }) => {
                        let centre =
                            segment as f32 + 0.5 + if positive { 1.0 / 512.0 } else { -1.0 / 512.0 };
                        if centre != self.pos[j] {
                            self.pos[j] = centre;
                            seen.moved = true;
                            seen.reordered = true;
                        }
                        self.flags[j] |= LOCKED;
                        journal.push(Record::Locked {
                            line: cx.line,
                            uid: self.uid[j],
                            pos: centre,
                        });
                        return Step::Held;
                    }
                }
            }
            segment += step;
        }
        Step::Free
    }

    /// `BeltFunnelInteractionHandler.checkForFunnels` for item `j` about to move to `next`: each
    /// funnel it reaches takes what it can; one facing against the belt holds it at its entry.
    fn funnels(
        &mut self,
        cx: &Ctx,
        j: usize,
        next: f32,
        world: &mut dyn Surroundings,
        journal: &mut Journal,
        seen: &mut Seen,
    ) -> Step {
        let positive = cx.positive;
        let length = i32::from(cx.length);
        let mut segment = (self.pos[j].floor() as i32).clamp(0, (length - 1).max(0));
        let step = if positive { 1 } else { -1 };
        while (0..length).contains(&segment)
            && if positive {
                segment as f32 <= next
            } else {
                (segment + 1) as f32 >= next
            }
        {
            let s = segment;
            segment += step;
            if cx.points.funnels >> s & 1 == 0 {
                continue;
            }
            let Some(f) = world.funnel(cx.line, s as u8) else {
                continue;
            };
            if f.facing == cx.movement {
                continue;
            }
            let blocking = f.facing == opposite(cx.movement);
            let mut entry = s as f32 + 0.5;
            if f.extended {
                entry += 0.499 * if positive { -1.0 } else { 1.0 };
            }
            let crossed = if positive { next > entry } else { next < entry };
            if !crossed {
                break;
            }
            if blocking && self.pos[j] != entry {
                self.pos[j] = entry;
                seen.moved = true;
                seen.reordered = true;
            }
            if !f.powered {
                let took = world.funnel_insert(cx.line, s as u8, &self.view(j));
                if took > 0 {
                    if !self.shrink(cx, j, took, RemoveReason::ToWorld, journal) {
                        return Step::Gone;
                    }
                } else if blocking {
                    seen.waits_receiver = true;
                }
            } else if blocking {
                seen.waits_receiver = true;
            }
            if blocking {
                return Step::Held;
            }
        }
        Step::Free
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `E/belt.rs` `speeds_follow_the_facing`: 48 rpm facing east is -0.1 a tick and moves west.
    #[test]
    fn movement_follows_the_facing_and_the_sign() {
        assert_eq!(movement(Dir::South, 0.1), Dir::South);
        assert_eq!(movement(Dir::South, -0.1), Dir::North);
        assert_eq!(movement(Dir::East, -0.1), Dir::West);
        assert_eq!(movement(Dir::East, 0.1), Dir::East);
        assert_eq!(movement(Dir::North, 0.1), Dir::North);
        assert_eq!(movement(Dir::West, 0.1), Dir::West);
    }
}

//! Short, interruptible intervals between observable belt events. No item
//! leaves the pool. Read-only callers see the projected position; a write
//! first catches up the same pool entries through the last completed tick.
use super::*;

// Keep the exact sequence of f32 operations. Multiplication by elapsed time
// changes which tick a stack reaches the centre of a machine.
pub(super) fn advance(mut item: ItemView, ticks: u32, speed: f32) -> ItemView {
    let target = (item.uid.belt_angle() - 180) as f32 / 1080.0;
    for _ in 0..ticks {
        item.pos += speed;
        let across = target - item.side;
        item.side += (across * speed.abs() * 6.0).clamp(-across.abs(), across.abs());
    }
    item
}

impl Lines {
    /// Actual completed steps, free travel and stationary holds respectively.
    pub fn take_projected_steps(&mut self) -> [u64; 2] {
        std::mem::take(&mut self.projected_steps)
    }

    pub fn is_projected(&self, line: LineId) -> bool {
        self.index(line)
            .is_some_and(|i| self.state[i] == State::Projected)
    }

    fn stationary(&self, i: usize) -> bool {
        self.flags[self.front_index(i)] & LOCKED != 0
    }

    fn front_index(&self, i: usize) -> usize {
        let start = self.items_start[i] as usize;
        if self.speed[i] > 0. {
            start + self.items_len[i] as usize - 1
        } else {
            start
        }
    }

    /// On the first intermediate read, retain just the numeric trajectory
    /// through the alarm. Repeated gate, save and client reads are then O(1)
    /// per stack. An unread interval allocates nothing and stops on interrupt.
    pub(super) fn motion_view(&self, i: usize) -> Option<(usize, &[[f32; 2]])> {
        if self.state[i] != State::Projected || self.stationary(i) {
            return None;
        }
        let offset = self.now.wrapping_sub(self.projected_at[i]).checked_sub(1)? as usize;
        let start = self.items_start[i] as usize;
        let n = self.items_len[i] as usize;
        let frames = self.motion_views[i].get_or_init(|| {
            let duration = (self.alarm[i].wrapping_sub(self.projected_at[i]) - 1) as usize;
            let mut frames = vec![[0.; 2]; duration * n];
            for j in 0..n {
                let mut v = self.view(start + j);
                for frame in frames.chunks_exact_mut(n) {
                    v = advance(v, 1, self.speed[i]);
                    frame[j] = [v.pos, v.side];
                }
            }
            frames
        });
        Some((start, &frames[offset * n..(offset + 1) * n]))
    }

    pub(super) fn finish_motion(&mut self, i: usize, through: u32) {
        let ticks = through.wrapping_sub(self.projected_at[i]);
        debug_assert!(ticks < MOVED_EVERY);
        let held = self.stationary(i);
        self.projected_steps[usize::from(held)] += u64::from(ticks);
        if ticks != 0 && !held {
            let start = self.items_start[i] as usize;
            let n = self.items_len[i] as usize;
            let cache = self.motion_views[i].take();
            for j in start..start + n {
                let [pos, side] = if let Some(ref frames) = cache {
                    frames[(ticks as usize - 1) * n + j - start]
                } else {
                    let v = advance(self.view(j), ticks, self.speed[i]);
                    [v.pos, v.side]
                };
                self.pos[j] = pos;
                self.side[j] = side;
            }
            self.moved_pending[i] = true;
        }
        self.alarm[i] = u32::MAX;
        self.state[i] = State::Awake;
        self.awake.push(i as u32);
    }

    /// Called only between phases. The owner supplies a confirmed horizon
    /// in future ticks, zero on refusal. For a held stack it must also
    /// recheck the actual press before each phase and rouse on any change.
    /// The inlet must face along the belt, so its offer to a waiting
    /// follower is a no-op. An actual insertion wakes the entire line.
    /// No callback for unrelated shapes or for already projected lines.
    pub fn project_motion(
        &mut self,
        mut horizon: impl FnMut(LineId, Pos, Option<u8>, u32) -> u32,
    ) -> usize {
        self.project_awake(|lines, i| {
            let (limit, held) = lines.corridor(i)?;
            Some(limit.min(horizon(lines.id(i), lines.shape[i].controller, held, limit)))
        })
    }

    /// Free transport between actual Create hand-offs. Never speculate about
    /// the destination, its capacity, or which tick it will accept a stack.
    /// Call after landing inserts, once per completed belt phase.
    pub fn project_transport(&mut self) -> usize {
        self.project_awake(Self::transport_window)
    }

    /// A confirmed route may cross the final block with a known inserter.
    /// The actual insertion and every journal deadline still run on the host.
    pub fn project_routes(&mut self, mut skip: impl FnMut(LineId, Uid) -> Option<u32>) -> usize {
        self.project_awake(|lines, i| {
            if lines.items_len[i] != 1 || lines.ending[i] != Some(Ending::Insert) {
                return None;
            }
            let j = lines.items_start[i] as usize;
            let requested = skip(lines.id(i), lines.uid[j])?;
            let n = requested
                .min((MOVED_EVERY - 1).saturating_sub(lines.now.wrapping_sub(lines.moved_at[i])));
            let shape = lines.shape[i];
            let points = lines.points[i]?;
            let speed = lines.speed[i];
            let len = f32::from(shape.length);
            let mut pos = lines.pos[j];
            if n < 2
                || lines.moved_at[i] == u32::MAX
                || !lines.queued[i].is_empty()
                || lines.flags[j] != 0
                || lines.count[j] == 0
                || !lines.side[j].is_finite()
                || points.machines | points.funnels | points.tunnels != 0
                || shape.slope != Slope::Horizontal
                || !(2..=32).contains(&shape.length)
                || !(1.0 / 480.0..0.5).contains(&speed.abs())
                || !(-1.0..=len + 1.0).contains(&pos)
            {
                return None;
            }
            // A stale ETA must never skip an insertion. At most 39 additions,
            // each rounded by <2e-6. Replay only at the rounding boundary.
            let free = |p| (if speed > 0. { len - p } else { p }) - INSERT_MARGIN;
            if free(pos) - speed.abs() * (n as f32) < 0.0002 {
                for _ in 0..n {
                    if free(pos) < speed.abs() {
                        return None;
                    }
                    pos += speed;
                }
            }
            Some(n)
        })
    }

    fn project_awake(&mut self, mut window: impl FnMut(&Self, usize) -> Option<u32>) -> usize {
        let mut awake = std::mem::take(&mut self.awake);
        let mut armed = 0;
        awake.retain(|&slot| {
            let i = slot as usize;
            if self.state[i] != State::Awake {
                return false;
            }
            let Some(ticks) = window(self, i) else {
                return true;
            };
            if ticks < 2 {
                return true;
            }
            let at = self.now.wrapping_add(ticks + 1);
            self.projected_at[i] = self.now;
            self.alarm[i] = at;
            self.state[i] = State::Projected;
            self.alarms[(at % WHEEL) as usize].push(slot);
            armed += 1;
            false
        });
        self.awake = awake;
        armed
    }

    fn transport_window(&self, i: usize) -> Option<u32> {
        let points = self.points[i]?;
        let shape = self.shape[i];
        let speed = self.speed[i];
        if points.machines | points.funnels | points.tunnels != 0
            || shape.slope != Slope::Horizontal
            || !(2..=32).contains(&shape.length)
            || !(1.0 / 480.0..0.5).contains(&speed.abs())
            || self.items_len[i] == 0
            || !self.queued[i].is_empty()
            || self.moved_at[i] == u32::MAX
        {
            return None;
        }
        // tick::step may query ending *before* touching the insertion margin.
        // Leave the last block and the next journal deadline to a normal tick.
        let len = f32::from(shape.length);
        let head = self.pos[self.front_index(i)];
        let room = if speed > 0. { len - head } else { head };
        let limit = (MOVED_EVERY - 1)
            .saturating_sub(self.now.wrapping_sub(self.moved_at[i]))
            .min(((room - 1.0 - 0.0002) / speed.abs()) as u32);
        if limit < 2 {
            return None;
        }
        let start = self.items_start[i] as usize;
        // On this lattice both the leading step and the following spacing
        // subtraction are exact, including a train at precisely one block.
        let fixed = |x: f32| (x * 65536.).fract() == 0.;
        for j in start..start + self.items_len[i] as usize {
            let pos = self.pos[j];
            if self.flags[j] != 0
                || self.count[j] == 0
                || !self.side[j].is_finite()
                || !(0.0..len).contains(&pos)
            {
                return None;
            }
            if j > start {
                let prev = self.pos[j - 1];
                let gap = pos - prev;
                // Under 32 blocks <2e-6 rounding error per step, at most
                // 39 steps before Moved. Allow drift of both neighbours.
                if gap <= 1.001 && !(gap >= 1. && fixed(speed) && fixed(prev) && fixed(pos)) {
                    return None;
                }
            }
        }
        Some(limit)
    }

    fn corridor(&self, i: usize) -> Option<(u32, Option<u8>)> {
        let shape = self.shape[i];
        let len = shape.length;
        let speed = self.speed[i];
        if !(4..=20).contains(&len)
            || shape.slope != Slope::Horizontal
            || !(1.0 / 480.0..0.5).contains(&speed.abs())
            || self.items_len[i] == 0
            || !self.queued[i].is_empty()
        {
            return None;
        }
        let p = self.points[i]?;
        if p.tunnels != 0 || p.funnels != 1 | (1 << (len - 1)) || p.machines.count_ones() != 1 {
            return None;
        }
        let segment = p.machines.trailing_zeros() as u8;
        if segment == 0 || segment >= len - 1 {
            return None;
        }
        let start = self.items_start[i] as usize;
        let end = start + self.items_len[i] as usize;
        if self.stationary(i) {
            let front = self.front_index(i);
            if self.pos[front] as i32 != i32::from(segment) {
                return None;
            }
            // tick::step returns before moving each follower when its
            // predecessor is within one block. The held head cannot move
            // before the owner reports impact, release or a power change.
            for j in start..end {
                let flags = if j == front { LOCKED } else { 0 };
                if self.flags[j] != flags
                    || self.count[j] != 1
                    || !(0.0..f32::from(len)).contains(&self.pos[j])
                    || (j > start && !(0.0..=1.0).contains(&(self.pos[j] - self.pos[j - 1])))
                {
                    return None;
                }
            }
            return Some((MOVED_EVERY - 1, Some(segment)));
        }
        if self.moved_at[i] == u32::MAX {
            return None;
        }
        // The next deferred Moved must be emitted by the ordinary tick.
        let mut limit = (MOVED_EVERY - 1).saturating_sub(self.now.wrapping_sub(self.moved_at[i]));
        let centre = f32::from(segment) + 0.5;
        let far = f32::from(len) - 1.;
        for j in start..end {
            let pos = self.pos[j];
            if self.flags[j] != 0
                || self.count[j] != 1
                || !self.side[j].is_finite()
                || !(1.0..far).contains(&pos)
                || pos == centre
            {
                return None;
            }
            // At positions up to 20 a rounded f32 addition errs by less
            // than 2e-6. Leave more than two full intervals of drift.
            if j > start && pos - self.pos[j - 1] <= 1.001 {
                return None;
            }
            let distance = if speed > 0. {
                if pos < centre {
                    centre - pos
                } else {
                    far - pos
                }
            } else if pos > centre {
                pos - centre
            } else {
                pos - 1.
            };
            // Never include a possible machine, funnel or end query.
            limit = limit.min(((distance - 0.0002) / speed.abs()) as u32);
            if limit < 2 {
                return None;
            }
        }
        Some((limit, None))
    }
}

#[cfg(test)]
mod tests;

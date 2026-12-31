//! Optional timing data beside create:belts. The line itself owns all items.
use super::*;
use crate::{
    glue::factory::persist,
    platform::{Compound, Tag},
};
use create_engine::press::Mode;
use factory::{Slope, save::SavedLine};

pub(crate) const KEY: &str = "offline_v1";

impl Ticket {
    pub(super) fn metadata(&self, line: &SavedLine) -> Option<Tag> {
        if persist::to_saved(self.shape.controller, &self.belt.to_save()) != *line {
            return None;
        }
        let pending = line.items.len().checked_sub(self.belt.items.len())?;
        if pending > 1 {
            return None;
        }
        let mut data = self.shape.controller.to_vec();
        data.extend([
            self.shape.length.into(),
            self.segment.into(),
            self.moving.index(),
            self.route.extended as i32,
            self.speed.to_bits() as i32,
            self.rpm.to_bits() as i32,
            self.press.mode.index().into(),
            self.press.running as i32,
            self.press.finished as i32,
            self.press.ticks,
            self.cooldown as i32,
            self.supply as i32,
            self.space as i32,
            self.period as i32,
            pending as i32,
        ]);
        let mut fields = Compound::from([
            ("line".into(), Tag::IntArray(data)),
            ("tick".into(), Tag::Long(self.at.try_into().ok()?)),
            ("exit".into(), Tag::Long(self.next_exit.try_into().ok()?)),
            ("input".into(), Tag::String(self.input.as_str().into())),
            ("output".into(), Tag::String(self.output.as_str().into())),
        ]);
        if self.group_size > 1 {
            // A negative count makes older readers reject this clock
            // instead of treating a shared source as a private one.
            let mut count = i32::from(self.group_size);
            if let Some(turn) = self.input_turn {
                count = -count;
                fields.insert("input_turn".into(), Tag::Int(turn.into()));
            }
            if let Some(turn) = self.output_turn {
                fields.insert("output_turn".into(), Tag::Int(turn.into()));
            }
            fields.insert("outlets".into(), Tag::Int(count));
        }
        if let Some(power) = &self.power {
            fields.insert("power_v1".into(), Tag::IntArray(power.clone()));
        }
        Some(Tag::Compound(fields))
    }

    pub(super) fn decode(tag: &Tag, chunk: [i32; 2], lines: &[SavedLine]) -> Option<Self> {
        let t = Self::decode_linked(tag, chunk, lines)?;
        (column(t.route.source) == chunk && column(t.route.target) == chunk).then_some(t)
    }

    // Only the exclusive journal path may validate linked columns together.
    // The ordinary per-column checkpoint above still requires both endpoints.
    pub(super) fn decode_linked(tag: &Tag, chunk: [i32; 2], lines: &[SavedLine]) -> Option<Self> {
        let Tag::Compound(n) = tag else {
            return None;
        };
        let Tag::IntArray(data) = n.get(&"line".into())? else {
            return None;
        };
        let [
            x,
            y,
            z,
            len,
            seg,
            dir,
            extended,
            v,
            rpm,
            mode,
            running,
            finished,
            ticks,
            cd,
            supply,
            space,
            period,
            pending,
        ]: [i32; 18] = data.as_slice().try_into().ok()?;
        let c = [x, y, z];
        if !belt::in_world_bounds(c)
            || column(c) != chunk
            || !(4..=20).contains(&len)
            || !(1..len - 1).contains(&seg)
            || !(0..=8).contains(&cd)
            || !(0..=1728).contains(&space)
            || !(0..=1728).contains(&supply)
            || !(1..=1024).contains(&period)
            || !(0..=300).contains(&ticks)
            || !(0..=1).contains(&mode)
            || [pending, extended, running, finished]
                .iter()
                .any(|&v| v != 0 && v != 1)
        {
            return None;
        }
        let time = |k: &str| match n.get(&k.into())? {
            Tag::Long(v) => u64::try_from(*v).ok(),
            _ => None,
        };
        let key = |k: &str| match n.get(&k.into())? {
            Tag::String(s) => Some(s.to_string_lossy()),
            _ => None,
        };
        let (at, next_exit) = (time("tick")?, time("exit")?);
        let (input, output) = (key("input")?, key("output")?);
        let moving = Dir::from_index(dir)?;
        let speed = f32::from_bits(v as u32);
        let rpm = f32::from_bits(rpm as u32);
        if !rpm.is_finite()
            || rpm == 0.0
            || !(1.0 / 480.0..0.5 - 1.0 / 512.0).contains(&speed.abs())
            || (space > 0 && next_exit <= at)
            || input == output
            || input.contains('#')
            || matches!(moving, Dir::Up | Dir::Down)
        {
            return None;
        }
        let forward = speed > 0.0;
        let facing = if forward { moving } else { moving.opposite() };
        let [dx, _, dz] = facing.offset();
        let pos = |i, h| [x + dx * i, y + h, z + dz * i];
        let inlet_pos = pos(if forward { 0 } else { len - 1 }, 1);
        let press_pos = pos(seg, 2);
        let route = Route {
            source: pos(if forward { -1 } else { len }, 1),
            target: pos(if forward { len } else { -1 }, 1),
            extended: extended == 1,
        };
        if !belt::in_world_bounds(route.source)
            || !belt::in_world_bounds(route.target)
            || !belt::in_world_bounds(press_pos)
            || (if forward { len - 1 - seg } else { seg }) < 2
        {
            return None;
        }
        let mut found = lines.iter().filter(|l| l.controller == c);
        let line = found.next()?;
        if found.next().is_some()
            || line.positive != forward
            || line.items.is_empty()
            || line.items.len() > len as usize
            || line.items.iter().any(|i| {
                i.count != 1
                    || i.assembly.is_some()
                    || !i.side.is_finite()
                    || !(0.0..=len as f32).contains(&i.pos)
                    || (i.key != input && i.key != output)
            })
        {
            return None;
        }
        let mut belt = persist::to_inventory(line);
        if pending == 1 {
            let i = belt
                .items
                .iter()
                .position(|i| i.locked && i.item == output)?;
            if running != 1 || ticks != 120 {
                return None;
            }
            let out = belt.items.remove(i);
            belt.add(out);
        }
        let press = Press {
            running: running == 1,
            finished: finished == 1,
            ticks,
            mode: Mode::from_index(mode as u8),
            ..Default::default()
        };
        let power = match n.get(&"power_v1".into()) {
            None => None,
            Some(Tag::IntArray(v)) if !v.is_empty() && v.len() % drive::POWER_FIELDS == 0 => {
                Some(v.clone())
            }
            _ => return None,
        };
        let (group_size, input_turn) = match (n.get(&"outlets".into()), n.get(&"input_turn".into()))
        {
            (None, None) => (1, None),
            (Some(Tag::Int(v @ 2..=4)), None) => (*v as u8, None),
            (Some(Tag::Int(v @ -4..=-2)), Some(Tag::Int(turn))) if (0..-*v).contains(turn) => {
                ((-*v) as u8, Some(*turn as u8))
            }
            _ => return None,
        };
        let output_turn = match n.get(&"output_turn".into()) {
            None => None,
            Some(Tag::Int(turn))
                if group_size > 1
                    && input_turn.is_none()
                    && (0..i32::from(group_size)).contains(turn) =>
            {
                Some(*turn as u8)
            }
            _ => return None,
        };
        Some(Self {
            output_turn,
            group_size,
            input_turn,
            power,
            at,
            next_exit,
            shape: LineShape {
                controller: c,
                length: len as u8,
                facing: dir_to_core(facing),
                slope: Slope::Horizontal,
            },
            segment: seg as u8,
            moving,
            speed,
            rpm,
            route,
            inlet_pos,
            press_pos,
            belt,
            press,
            cooldown: cd as u32,
            input,
            output,
            supply: supply as u32,
            space: space as u32,
            period: period as u64,
        })
    }
}

pub(crate) fn write(dim: usize, chunk: [i32; 2], lines: &[SavedLine], out: &mut Compound) {
    if !super::super::super::enabled() || !applying() {
        return;
    }
    let tickets = snapshot(dim, chunk);
    if tickets.is_empty() {
        return;
    }
    let mut index = HashMap::with_capacity(lines.len());
    for line in lines {
        if index.insert(line.controller, line).is_some() {
            return;
        }
    }
    let tags: Vec<_> = tickets
        .iter()
        .filter(|t| t.power.is_some() && t.route.columns().len() == 1)
        .filter_map(|t| t.metadata(index.get(&t.shape.controller)?))
        .collect();
    if !tags.is_empty() {
        out.insert(KEY.into(), Tag::List(tags));
    }
}

pub(crate) fn read(dim: usize, chunk: [i32; 2], lines: &[SavedLine], tags: &[Tag]) {
    if tags.len() > lines.len() {
        return;
    }
    let mut tickets = Vec::new();
    for tag in tags {
        let Some(t) = Ticket::decode(tag, chunk, lines) else {
            // A partial list could omit a competing owner. The normal belt
            // attachment remains readable independently of the clocks.
            return;
        };
        tickets.push(t);
    }
    if !tickets.is_empty() {
        STATE.with_borrow_mut(|s| {
            if !s.owners.entry(dim).or_default().restore(chunk, tickets) {
                crate::glue::probe::count("factory.offline_restore_conflict", 1);
            }
        });
    }
}

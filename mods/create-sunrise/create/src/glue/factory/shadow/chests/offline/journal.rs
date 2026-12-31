//! An isolated replay of one confirmed iron press interval. The caller must
//! fence all participants and establish power, topology and recipe stability.
//! No world, item owner or global simulation is touched here.
use super::{Pos, Ticket, column};
use crate::{
    glue::factory::persist,
    platform::{Compound, Tag},
};
use factory::save::SavedLine;

pub use super::simulate::group::forecast::{Feed, SharedForecast, SharedLane, forecast_shared};

pub const INPUT: &str = "minecraft:iron_ingot";
pub const OUTPUT: &str = "create:iron_sheet";

/// Same line data and game clock as offline_v1. A linked witness is never
/// installed as a per-column checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub fields: [i32; 18],
    pub tick: u64,
    pub next_exit: u64,
    pub through: u64,
}

pub struct Projection {
    pub source: Pos,
    pub target: Pos,
    pub inlet: Pos,
    pub outlet: Pos,
    pub press: Pos,
    pub segments: Vec<Pos>,
    pub taken: u32,
    pub given: u32,
    pub line: SavedLine,
    pub mode: i32,
    pub running: bool,
    pub finished: bool,
    pub ticks: i32,
    pub cooldown: u32,
}

impl Window {
    pub fn controller(&self) -> Pos {
        [self.fields[0], self.fields[1], self.fields[2]]
    }

    pub(super) fn ticket(&self, line: &SavedLine) -> Option<Ticket> {
        if self.through > i64::MAX as u64 || self.through <= self.tick {
            return None;
        }
        let tag = Tag::Compound(Compound::from([
            ("line".into(), Tag::IntArray(self.fields.to_vec())),
            ("tick".into(), Tag::Long(self.tick.try_into().ok()?)),
            ("exit".into(), Tag::Long(self.next_exit.try_into().ok()?)),
            ("input".into(), Tag::String(INPUT.into())),
            ("output".into(), Tag::String(OUTPUT.into())),
        ]));
        let c = self.controller();
        Ticket::decode_linked(&tag, column(c), std::slice::from_ref(line))
    }

    pub fn project(&self, line: &SavedLine) -> Option<Projection> {
        let c = self.controller();
        let t = self.ticket(line)?;
        let r = t.project(self.through)?;
        let saved = r.belt.to_save();
        // A disk save flattens deferred insertions. Do not lose that phase
        // or move a converted item one tick early at restart.
        if r.belt.items.len() != saved.items.len() {
            return None;
        }
        let [dx, _, dz] = t.moving.offset();
        let sign = if t.speed > 0. { 1 } else { -1 };
        let [x, y, z] = t.route.target;
        let segments = (0..i32::from(t.shape.length))
            .map(|i| [c[0] + dx * sign * i, c[1], c[2] + dz * sign * i])
            .collect();
        Some(Projection {
            source: t.route.source,
            target: t.route.target,
            inlet: t.inlet_pos,
            outlet: [x - dx, y, z - dz],
            press: t.press_pos,
            segments,
            taken: r.taken,
            given: r.given,
            line: persist::to_saved(c, &saved),
            mode: r.press.mode.index().into(),
            running: r.press.running,
            finished: r.press.finished,
            ticks: r.press.ticks,
            cooldown: r.cooldown,
        })
    }
}

#[cfg(test)]
#[test]
fn linked_replay_agrees_with_ticket_and_does_not_weaken_local_restore() {
    let mut t = super::tests::sample();
    t.input = INPUT.into();
    t.output = OUTPUT.into();
    t.belt.items[0].item = INPUT.into();
    let c = t.shape.controller;
    let line = persist::to_saved(c, &t.belt.to_save());
    let tag = t.metadata(&line).unwrap();
    assert!(Ticket::decode(&tag, column(c), std::slice::from_ref(&line)).is_none());
    let Tag::Compound(map) = tag else { panic!() };
    let Some(Tag::IntArray(data)) = map.get(&"line".into()) else {
        panic!()
    };
    for through in [10, 23, 24, 43, 67, 122] {
        let w = Window {
            fields: data.as_slice().try_into().unwrap(),
            tick: t.at,
            next_exit: t.next_exit,
            through,
        };
        let r = t.project(through).unwrap();
        let p = w.project(&line);
        let saved = r.belt.to_save();
        if saved.items.len() != r.belt.items.len() {
            assert!(p.is_none());
            continue;
        }
        let p = p.unwrap();
        assert_eq!(p.line, persist::to_saved(c, &saved));
        assert_eq!(
            (p.taken, p.given, p.ticks, p.cooldown),
            (r.taken, r.given, r.press.ticks, r.cooldown)
        );
    }
}

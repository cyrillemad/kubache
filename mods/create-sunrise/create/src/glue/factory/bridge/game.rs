//! The game's side of the lines' tick: the old world (`side::OldWorld`) as the old path's own
//! `logistics::belt::BeltSide` answers it, belt by belt, and the passengers' ride.
//!
//! Live once the integrator's hooks (`logistics::{BeltSide, eject_item, tick_passengers}`) exist.

use super::side::OldWorld;
use crate::glue::logistics::{BeltSide, eject_item, tick_passengers};
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::belt::{self as eb, Item, Surroundings as _};
use create_engine::kinetics::Dir;
use std::collections::HashMap;

/// A belt as one tick sees it: its controller's segment, its length, its speed (rpm).
type Info = Option<(eb::Segment, i32, f32)>;

/// The old world for one phase of one level: each belt's `BeltSide`, its record read once.
pub(crate) struct GameWorld<'a, 'l> {
    lv: &'a mut ServerLevel<'l>,
    belts: HashMap<[i32; 3], Info>,
}

impl<'a, 'l> GameWorld<'a, 'l> {
    pub fn new(lv: &'a mut ServerLevel<'l>) -> Self {
        GameWorld {
            lv,
            belts: HashMap::new(),
        }
    }

    fn info(&mut self, c: [i32; 3]) -> Info {
        let dim = self.lv.dim;
        *self.belts.entry(c).or_insert_with(|| {
            with_world(|w| {
                let b = w.dims[dim].belts.get(&c)?;
                Some((
                    b.segment,
                    b.chain.len() as i32,
                    w.speed(dim, c).unwrap_or(0.0),
                ))
            })
            .flatten()
        })
    }

    fn side(&mut self, c: [i32; 3]) -> Option<BeltSide<'_, 'l>> {
        let (segment, length, rpm) = self.info(c)?;
        let speed = eb::direction_aware_speed(rpm, segment.facing);
        Some(BeltSide {
            lv: &mut *self.lv,
            controller: c,
            segment,
            length,
            rpm,
            positive: speed > 0.0,
        })
    }
}

impl OldWorld for GameWorld<'_, '_> {
    fn ending(&mut self, c: [i32; 3]) -> eb::Ending {
        self.side(c).map_or(eb::Ending::Blocked, |mut s| s.ending())
    }

    fn insert(&mut self, c: [i32; 3], item: &Item) -> Option<u8> {
        self.side(c)?.insert(item)
    }

    fn process(
        &mut self,
        c: [i32; 3],
        segment: i32,
        item: &mut Item,
        locked: bool,
    ) -> Option<eb::Process> {
        self.side(c)?.process(segment, item, locked)
    }

    fn tunnel(&mut self, c: [i32; 3], segment: i32, item: &mut Item) -> eb::TunnelStep {
        self.side(c)
            .map_or(eb::TunnelStep::Pass, |mut s| s.tunnel(segment, item))
    }

    fn funnel(
        &mut self,
        c: [i32; 3],
        segment: i32,
    ) -> Option<(create_engine::funnel::OnBelt, Dir)> {
        self.side(c)?.funnel(segment)
    }

    fn funnel_insert(&mut self, c: [i32; 3], segment: i32, item: &Item) -> Option<u8> {
        self.side(c)?.funnel_insert(segment, item)
    }

    fn eject(&mut self, c: [i32; 3], item: &Item) {
        let Some((seg, length, rpm)) = self.info(c) else {
            return;
        };
        eject_item(self.lv, c, &seg, length, rpm, item);
    }

    fn points(&mut self, c: [i32; 3]) -> factory::Points {
        if !create_engine::switches::machine_sleep() {
            return factory::Points::ALL;
        }
        match self.side(c).and_then(|s| s.interest()) {
            Some([machines, funnels, tunnels]) => factory::Points {
                machines,
                funnels,
                tunnels,
            },
            None => factory::Points::ALL,
        }
    }
}

/// The old world for the lines' tick of level `lv`.
pub(crate) fn world<'a>(lv: &'a mut ServerLevel<'_>) -> Option<Box<dyn OldWorld + 'a>> {
    Some(Box::new(GameWorld::new(lv)))
}

/// Every belt with passengers carries them (`tick_passengers`), as its controller's turn did
/// (`controller_turn`: items on it, or turning with passengers), whether its line sleeps or not.
pub(crate) fn carry_passengers(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let belts: Vec<([i32; 3], f32, bool)> = with_world(|w| {
        w.dims[dim]
            .belts
            .iter()
            .filter(|(_, b)| !b.passengers.is_empty())
            .map(|(c, b)| {
                let rpm = w.speed(dim, *c).unwrap_or(0.0);
                (*c, rpm, b.segment.slope == eb::Slope::Horizontal)
            })
            .filter(|(c, rpm, _)| *rpm != 0.0 || super::items::has_items(w, dim, *c))
            .collect()
    })
    .unwrap_or_default();
    for (c, rpm, horizontal) in belts {
        tick_passengers(lv, c, rpm, horizontal);
    }
}

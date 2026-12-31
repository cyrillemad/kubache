//! Replay only the transient parts. At consecutive identical delivery
//! boundaries we can skip entire periods, keeping both endpoints nonempty.
pub(super) mod group;

use super::Ticket;
use crate::glue::factory::bridge::{side::OldWorld, store::Store};
use create_engine::{
    belt::{self, Inventory, Item, Process},
    funnel::{BeltShape, EXTRACTION_COOLDOWN, OnBelt},
    kinetics::Dir,
    press::{self, Press},
};
use factory::math::component::Delivery;
use factory::{Points, Pos};

#[derive(Clone)]
pub(super) struct ResultLine {
    pub belt: Inventory,
    pub press: Press,
    pub cooldown: u32,
    pub taken: u32,
    pub given: u32,
    pub steps: u64,
    pub settled_at: Option<u64>,
}

struct Line<'a> {
    ticket: &'a Ticket,
    press: Press,
    given: u32,
    invalid: bool,
}

impl OldWorld for Line<'_> {
    fn points(&mut self, _: Pos) -> Points {
        Points {
            machines: 1 << self.ticket.segment,
            funnels: 1 | (1 << (self.ticket.shape.length - 1)),
            tunnels: 0,
        }
    }
    fn ending(&mut self, _: Pos) -> belt::Ending {
        belt::Ending::Blocked
    }
    fn insert(&mut self, _: Pos, _: &Item) -> Option<u8> {
        self.invalid = true;
        None
    }
    fn process(&mut self, _: Pos, segment: i32, item: &mut Item, locked: bool) -> Option<Process> {
        let t = self.ticket;
        if segment != i32::from(t.segment) {
            self.invalid = true;
            return None;
        }
        if !locked {
            if item.item != t.input || self.press.running {
                self.invalid = true;
                return None;
            }
            self.press.start(press::Mode::Belt);
        } else if !self.press.running {
            return Some(Process::Pass);
        } else if self.press.ticks == press::CYCLE / 2 {
            if item.item != t.input || item.count != 1 {
                self.invalid = true;
                return None;
            }
            let mut out = item.processing_copy();
            out.item = t.output.clone();
            out.locked = true;
            out.angle = 0;
            return Some(Process::Convert {
                held: None,
                outputs: vec![out],
            });
        }
        Some(Process::Hold)
    }
    fn tunnel(&mut self, _: Pos, _: i32, _: &mut Item) -> belt::TunnelStep {
        self.invalid = true;
        belt::TunnelStep::Pass
    }
    fn funnel(&mut self, _: Pos, segment: i32) -> Option<(OnBelt, Dir)> {
        let t = self.ticket;
        Some((
            OnBelt {
                facing: if segment == t.inlet() {
                    t.moving
                } else {
                    t.moving.opposite()
                },
                powered: false,
                shape: if t.route.extended {
                    BeltShape::Extended
                } else {
                    BeltShape::Retracted
                },
            },
            t.moving,
        ))
    }
    fn funnel_insert(&mut self, _: Pos, _: i32, item: &Item) -> Option<u8> {
        if item.item != self.ticket.output || item.count != 1 {
            self.invalid = true;
            return None;
        }
        if self.given == self.ticket.space {
            return Some(1);
        }
        self.given += 1;
        Some(0)
    }
    fn eject(&mut self, _: Pos, _: &Item) {
        self.invalid = true;
    }
}

impl Ticket {
    pub(super) fn inlet(&self) -> i32 {
        if self.speed > 0.0 {
            0
        } else {
            i32::from(self.shape.length) - 1
        }
    }

    pub(super) fn delivery(&self) -> Delivery {
        Delivery {
            next: self.next_exit,
            period: self.period,
            units: self.belt.to_save().items.len() as u64 + u64::from(self.supply),
        }
    }

    // Last possible delivery before either endpoint limits the run.
    pub(super) fn terminal_alarm(&self) -> Option<u64> {
        let d = self.delivery();
        let units = d.units.min(u64::from(self.space));
        if units == 0 {
            return self.at.checked_add(1);
        }
        d.next.checked_add((units - 1).checked_mul(d.period)?)
    }

    pub(super) fn project(&self, now: u64) -> Option<ResultLine> {
        self.project_tracking(now, |_| {})
    }

    // Called on actual intake, not on delivery. A repeated phase contains
    // exactly one intake, at the same offset in every skipped period.
    pub(super) fn project_tracking(
        &self,
        now: u64,
        mut feed: impl FnMut(Delivery),
    ) -> Option<ResultLine> {
        if self.period == 0 {
            return None;
        }
        let mut left = now.checked_sub(self.at)?;
        if left == 0 {
            return None;
        }
        let c = self.shape.controller;
        let mut s: Store = Store::default();
        s.attach_projected(c, self.belt.clone());
        let id = s.line_of(c)?;
        s.set_shape(c, self.shape);
        s.set_speed(c, self.speed);
        s.take_records();
        let mut line = Line {
            ticket: self,
            press: self.press,
            given: 0,
            invalid: false,
        };
        let mut steps = 0;
        let mut cooldown = self.cooldown;
        let mut taken = 0;
        let mut last_feed = 0;
        let mut previous: Option<(u64, u32, Press, u32, Inventory)> = None;
        // Even a completely packed belt must either deliver or come to
        // rest within one full traverse and one stroke per occupied slot.
        let len = u64::from(self.shape.length);
        let bound = (len * 481 + self.period + 250) * (len + 1);
        // Two deliveries one period apart and a further whole period
        // are necessary. The skipped cycle must leave stock and room.
        let search = left > self.period.saturating_mul(2) && self.supply >= 3 && self.space >= 4;
        let mut settled_at = None;
        let mut last_delivery = 0;
        while left > 0 {
            if steps - last_delivery > bound {
                return None;
            }
            let before = line.given;
            if cooldown > 0 {
                cooldown -= 1;
            } else if taken < self.supply
                && s.can_insert_at_from_side(c, self.inlet(), self.moving, self.moving)
            {
                let mut unit = Item::new(&self.input, 1, 0, false);
                unit.position = if self.speed > 0.0 {
                    0.0
                } else {
                    f32::from(self.shape.length)
                };
                unit.inserted_at = self.inlet();
                unit.inserted_from = Some(self.moving);
                s.add_all(c, vec![unit]);
                taken += 1;
                last_feed = now - left + 1;
                feed(Delivery {
                    next: last_feed,
                    period: self.period,
                    units: 1,
                });
                cooldown = EXTRACTION_COOLDOWN;
            }
            line.press.tick(self.rpm);
            s.tick(&mut line);
            if line.invalid {
                return None;
            }
            steps += 1;
            left -= 1;
            s.take_records();
            // Moved is throttled. Silence in the journal does not imply rest.
            if !s.lines.is_awake(id)
                && !line.press.running
                && cooldown == 0
                && (taken == self.supply
                    || !s.can_insert_at_from_side(c, self.inlet(), self.moving, self.moving))
            {
                settled_at = Some(now - left);
                break;
            }
            if before == line.given {
                continue;
            }
            last_delivery = steps;
            if !search {
                continue;
            }
            let mut inv = s.export(c)?;
            // UID-dependent lateral easing is cosmetic for this straight
            // line. Keep it in the actual result, not in the cycle key.
            for item in &mut inv.items {
                item.side_offset = 0.0;
            }
            // No pending conversion can be collapsed into a landed product.
            if inv.items.len() != inv.to_save().items.len() {
                previous = None;
                continue;
            }
            if let Some((then, n, p, cd, old)) = &previous
                && taken == n + 1
                && line.press == *p
                && cooldown == *cd
                && inv.saved_eq(old)
                && then - left == self.period
            {
                let cycles = (left / self.period).min(u64::from(
                    (self.supply - taken)
                        .min(self.space - line.given)
                        .saturating_sub(1),
                ));
                if cycles > 0 {
                    feed(Delivery {
                        next: last_feed + self.period,
                        period: self.period,
                        units: cycles,
                    });
                }
                taken += cycles as u32;
                line.given += cycles as u32;
                left -= cycles * self.period;
            }
            previous = Some((left, taken, line.press, cooldown, inv));
        }
        // The independent closed-form forecast starts at the last
        // confirmed handoff. Never publish a divergent delivery count.
        let delivery = self.delivery();
        let units = delivery.units - u64::from(self.supply);
        let expected = delivery.by(now)?.min(u64::from(self.space));
        if expected != u64::from(line.given) {
            return None;
        }
        let belt = s.export(c)?;
        let outstanding = belt.to_save();
        if units + u64::from(taken) != outstanding.items.len() as u64 + u64::from(line.given)
            || outstanding
                .items
                .iter()
                .any(|i| i.count != 1 || (i.item != self.input && i.item != self.output))
        {
            return None;
        }
        Some(ResultLine {
            belt,
            press: line.press,
            cooldown,
            taken,
            given: line.given,
            steps,
            settled_at,
        })
    }
}

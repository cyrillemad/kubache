use super::*;
use crate::glue::factory::bridge::side::OldWorld;
use create_engine::{
    belt::{Inventory, Item, Process},
    funnel::OnBelt,
    press,
};
use factory::{Points, Slope};

const C: Pos = [0, 64, 0];

struct Rig {
    route: Route,
    moving: Dir,
    press: press::Press,
    space: u8,
    sheets: u64,
    receipt: Option<Receipt>,
}

impl OldWorld for Rig {
    fn points(&mut self, _: Pos) -> Points {
        Points {
            machines: 4,
            funnels: 17,
            tunnels: 0,
        }
    }
    fn ending(&mut self, _: Pos) -> belt::Ending {
        belt::Ending::Blocked
    }
    fn insert(&mut self, _: Pos, _: &Item) -> Option<u8> {
        unreachable!()
    }
    fn process(&mut self, _: Pos, segment: i32, item: &mut Item, locked: bool) -> Option<Process> {
        assert_eq!(segment, 2);
        if !locked {
            assert!(!self.press.running);
            assert_eq!(item.item, "iron");
            self.press.start(press::Mode::Belt);
            return Some(Process::Hold);
        }
        if !self.press.running {
            return Some(Process::Pass);
        }
        if self.press.ticks != press::CYCLE / 2 {
            return Some(Process::Hold);
        }
        assert_eq!(item.count, 1);
        let mut out = item.processing_copy();
        out.item = "sheet".into();
        out.locked = true;
        Some(Process::Convert {
            held: item.left_after_one(),
            outputs: vec![out],
        })
    }
    fn tunnel(&mut self, _: Pos, _: i32, _: &mut Item) -> belt::TunnelStep {
        unreachable!()
    }
    fn funnel(&mut self, _: Pos, segment: i32) -> Option<(OnBelt, Dir)> {
        let start = if self.moving == Dir::South { 0 } else { 4 };
        let shape = if self.route.extended {
            BeltShape::Extended
        } else {
            BeltShape::Retracted
        };
        Some((
            OnBelt {
                facing: if segment == start {
                    self.moving
                } else {
                    self.moving.opposite()
                },
                powered: false,
                shape,
            },
            self.moving,
        ))
    }
    fn funnel_insert(&mut self, _: Pos, _: i32, item: &Item) -> Option<u8> {
        assert_eq!(item.item, "sheet");
        assert_eq!(item.count, 1);
        let outcome = if self.space == 0 {
            Transfer::Full
        } else {
            self.sheets += 1;
            self.space -= 1;
            Transfer::Delivered
        };
        assert!(self.receipt.is_none());
        self.receipt = Some(Receipt {
            target: self.route.target,
            key: item.item.clone(),
            outcome,
        });
        Some(u8::from(outcome != Transfer::Delivered))
    }
    fn eject(&mut self, _: Pos, _: &Item) {
        panic!("lost item")
    }
}

fn simulate(speed: f32, extended: bool, omit: bool) -> Chains {
    let forward = speed > 0.0;
    let moving = if forward { Dir::South } else { Dir::North };
    let route = Route {
        source: [0, 65, -1],
        target: [0, 65, 5],
        extended,
    };
    let mut rig = Rig {
        moving,
        route,
        press: press::Press::default(),
        space: 0,
        sheets: 0,
        receipt: None,
    };
    let mut s = Store::default();
    s.attach(C, Inventory::from_saved(Vec::new(), forward));
    s.set_shape(
        C,
        LineShape {
            controller: C,
            length: 5,
            facing: factory::Dir::South,
            slope: Slope::Horizontal,
        },
    );
    s.set_speed(C, speed);
    let mut observer = Chains::default();
    let mut supply = if omit { 1 } else { 3 };
    let mut total = supply;
    let mut next = 1;
    let segment = if forward { 0 } else { 4 };
    for now in 1..=1400 {
        let mut events = Events::default();
        if now == 180 {
            rig.space = 1;
        }
        if now == 280 {
            rig.space = 32;
        }
        if now == 600 && !omit {
            supply = 4;
            total += supply;
        }
        if now >= next && supply > 0 && s.can_insert_at_from_side(C, segment, moving, moving) {
            let mut item = Item::new("iron", 1, 0, false);
            item.position = if forward { 0.0 } else { 5.0 };
            item.inserted_at = segment;
            item.inserted_from = Some(moving);
            s.add_all(C, vec![item]);
            supply -= 1;
            events.feeds.insert(
                C,
                Feed {
                    route,
                    key: "iron".into(),
                    empty: supply == 0,
                },
            );
            next = now + 9;
        }
        rig.press.tick(96.0);
        s.tick(&mut rig);
        if let Some(r) = rig.receipt.take()
            && !(omit && r.outcome == Transfer::Delivered)
        {
            events.receipts.insert(C, r);
        }
        let records = s.take_records();
        observer.observe(now, &s, &records, &mut events, |_, _, _| {
            Some((96.0, "sheet".into()))
        });
        let inventory = s.export(C).unwrap().to_save();
        assert!(inventory.items.iter().all(|i| i.count == 1));
        assert_eq!(
            supply + inventory.items.len() as u64 + rig.sheets,
            total,
            "tick {now}"
        );
        if !omit {
            assert_eq!(observer.mismatch, 0, "tick {now} speed {speed}");
            assert_eq!(observer.delivered, rig.sheets, "tick {now}");
        }
    }
    assert!(s.is_empty(C));
    assert_eq!(rig.sheets, total);
    assert!(observer.sites.is_empty() && observer.deadlines.is_empty());
    observer
}

#[test]
fn overlapping_inputs_full_chest_partial_drain_and_refill() {
    for speed in [0.2, -0.2, 0.125, -0.125] {
        for wide in [false, true] {
            let o = simulate(speed, wide, false);
            assert_eq!((o.fed, o.delivered, o.exhausted, o.cancelled), (7, 7, 2, 0));
            assert_eq!((o.full, o.resumed, o.refills), (2, 2, 1));
        }
    }
}

#[test]
fn removal_without_chest_receipt_never_counts_as_delivery() {
    let o = simulate(0.2, false, true);
    assert_eq!((o.fed, o.delivered, o.mismatch), (1, 0, 1));
}

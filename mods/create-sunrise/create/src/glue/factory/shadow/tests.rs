use super::super::bridge::side::OldWorld;
use super::*;
use create_engine::{
    belt::{Inventory, Item, Process},
    kinetics::Dir,
    processing::{Output, Recipe},
};
use factory::{Points, Slope};

const C: Pos = [0, 64, 0];

struct Rig {
    press: press::Press,
    rpm: f32,
    output: &'static str,
    sent: Vec<String>,
    points: Points,
}

impl OldWorld for Rig {
    fn points(&mut self, _: Pos) -> Points {
        self.points
    }
    fn ending(&mut self, _: Pos) -> belt::Ending {
        belt::Ending::Eject
    }
    fn insert(&mut self, _: Pos, _: &Item) -> Option<u8> {
        unreachable!()
    }
    fn process(&mut self, _: Pos, segment: i32, item: &mut Item, locked: bool) -> Option<Process> {
        if segment != 2 {
            return None;
        }
        if !locked {
            self.press.start(press::Mode::Belt);
            return Some(Process::Hold);
        }
        if !self.press.running {
            return Some(Process::Pass);
        }
        if self.press.ticks != press::CYCLE / 2 {
            return Some(Process::Hold);
        }
        let mut out = item.processing_copy();
        out.item = self.output.into();
        out.locked = true;
        Some(Process::Convert {
            held: item.left_after_one(),
            outputs: vec![out],
        })
    }
    fn tunnel(&mut self, _: Pos, _: i32, _: &mut Item) -> belt::TunnelStep {
        belt::TunnelStep::Pass
    }
    fn funnel(&mut self, _: Pos, _: i32) -> Option<(create_engine::funnel::OnBelt, Dir)> {
        None
    }
    fn funnel_insert(&mut self, _: Pos, _: i32, _: &Item) -> Option<u8> {
        None
    }
    fn eject(&mut self, _: Pos, item: &Item) {
        self.sent.push(item.item.clone());
    }
}

fn run(speed: f32, rpm: f32, output: &'static str, obstacle: bool, miss: bool) -> Observer {
    let mut rig = Rig {
        press: press::Press::default(),
        rpm,
        output,
        sent: Vec::new(),
        points: Points {
            machines: 4,
            funnels: u32::from(obstacle),
            tunnels: 0,
        },
    };
    let mut input = Item::new("iron", 1, 0, false);
    input.position = if speed > 0.0 { 0.5 } else { 4.5 };
    let mut inventory = Inventory::default();
    inventory.add(input);
    let mut s = Store::default();
    s.attach(C, inventory);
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
    let mut observer = Observer::default();
    for now in 1..=450 {
        rig.press.tick(rig.rpm);
        s.tick(&mut rig);
        let mut records = s.take_records();
        if now == 3 && output == "interrupt" {
            records.push(Record::Speed {
                line: s.line_of(C).unwrap(),
                speed: 0.0,
            });
        }
        if miss {
            records.retain(|r| !matches!(r, Record::Locked { .. }));
        }
        observer.observe(0, now, &s, &records, |_, segment, key| {
            assert_eq!(segment, 2);
            assert_eq!(key, "iron");
            Some((rpm, "sheet".into()))
        });
    }
    assert_eq!(rig.sent, [output]);
    assert!(s.is_empty(C));
    assert!(observer.active.is_empty());
    assert!(observer.alarms.is_empty());
    observer
}

#[test]
fn predicts_real_store_press_clock_and_landing_lock() {
    for speed in [0.2, -0.2, 0.125, -0.125] {
        for rpm in [1.0, 32.0, 96.0, 256.0, -512.0] {
            let o = run(speed, rpm, "sheet", false, false);
            assert_eq!(
                (o.started, o.matched, o.mismatched, o.cancelled),
                (1, 1, 0, 0),
                "speed={speed} rpm={rpm}"
            );
        }
    }
}

#[test]
fn change_of_speed_cancels_the_old_deadline() {
    let o = run(0.2, 64.0, "interrupt", false, false);
    assert_eq!(
        (o.started, o.matched, o.mismatched, o.cancelled),
        (1, 0, 0, 1)
    );
}

#[test]
fn wrong_output_or_silent_deadline_is_reported_once_and_never_changes_delivery() {
    for (product, miss) in [("other", false), ("sheet", true)] {
        let o = run(0.2, 64.0, product, false, miss);
        assert_eq!((o.started, o.matched, o.mismatched), (1, 0, 1));
    }
}

#[test]
fn excludes_other_interactions_and_non_deterministic_recipes() {
    assert_eq!(run(0.2, 64.0, "sheet", true, false).started, 0);
    for (count, chance, yes) in [(1, 1.0, true), (2, 1.0, false), (1, 0.5, false)] {
        let book = Book::new(vec![Recipe {
            id: "press".into(),
            time: 0,
            ingredients: vec![vec!["iron".into()]],
            results: vec![Output {
                item: "sheet".into(),
                count,
                chance,
            }],
        }]);
        assert_eq!(result(&book, "iron").is_some(), yes);
    }
}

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Resume,
    MissingReceipt,
    FiveSlots,
    Restock,
    LateFeed,
}

#[test]
fn build_graph_from_live_belt_points_and_remove_on_cancel() {
    check_window(WindowCase::Cancel);
}

#[test]
fn shadow_continues_after_final_input_through_last_receipt() {
    check_window(WindowCase::Drain);
}

#[test]
fn edit_storage_mid_batch_keeps_each_in_flight_item_once() {
    check_window(WindowCase::Storage);
}

#[test]
fn broken_shaft_cancels_and_repair_rearms_only_after_retrace() {
    check_window(WindowCase::Shaft);
}

#[derive(Clone, Copy, PartialEq)]
enum WindowCase {
    Cancel,
    Drain,
    Live,
    Single,
    SingleLive,
    Interrupt,
    Storage,
    Shaft,
}

type LiveTrace = Vec<(
    factory::save::SavedLine,
    Vec<Record>,
    press::Press,
    u64,
    u64,
)>;

#[test]
fn live_projection_returns_before_each_contact_with_exact_views() {
    for (old, new) in [
        (WindowCase::Drain, WindowCase::Live),
        (WindowCase::Single, WindowCase::SingleLive),
    ] {
        let (reference, _) = check_window(old);
        let (actual, skipped) = check_window(new);
        assert_eq!(actual.len(), reference.len());
        for (i, (a, b)) in actual.iter().zip(&reference).enumerate() {
            assert_eq!(a, b, "tick {}", i + 2);
        }
        assert!(skipped[0] > 0);
        if new == WindowCase::SingleLive {
            assert!(skipped[1] > 0);
        }
        println!(
            "{} belt turns, {} motion and {} held turns skipped",
            actual.len(),
            skipped[0],
            skipped[1]
        );
    }
}

#[test]
fn graph_edit_returns_current_items_before_another_turn() {
    check_window(WindowCase::Interrupt);
}

#[test]
fn continuous_feed_can_skip_a_packed_press_queue() {
    let (reference, _) = check_speed(WindowCase::Drain, 16);
    let (actual, skipped) = check_speed(WindowCase::Live, 16);
    assert_eq!(actual.len(), reference.len());
    for (i, (a, b)) in actual.iter().zip(&reference).enumerate() {
        assert_eq!(a, b, "tick {}", i + 2);
    }
    println!(
        "{} dense turns, {} motion and {} held",
        actual.len(),
        skipped[0],
        skipped[1]
    );
    assert!(skipped[1] > 0);
}

fn check_window(case: WindowCase) -> (LiveTrace, [u64; 2]) {
    check_speed(case, 96)
}
fn check_speed(case: WindowCase, rpm: i32) -> (LiveTrace, [u64; 2]) {
    let live = matches!(
        case,
        WindowCase::Live | WindowCase::SingleLive | WindowCase::Interrupt
    );
    let single = matches!(case, WindowCase::Single | WindowCase::SingleLive);
    let total = if single { 1 } else { 4 };
    let mut trace = Vec::new();
    let mut skipped = [0; 2];
    let mut w = crate::glue::factory::bridge::parity::long_belt_world(5, rpm);
    let c = [0, 8, 0];
    let route = Route {
        source: [0, 9, -1],
        target: [0, 9, 5],
        extended: false,
    };
    let mut rig = Rig {
        moving: Dir::South,
        route,
        press: press::Press::default(),
        space: 4,
        sheets: 0,
        receipt: None,
    };
    use crate::glue::factory::bridge::parity;
    w.apply_block_change(0, [0, 10, 2], 0, 14, false);
    let shaft = [-1, 10, 2];
    let motor = if case == WindowCase::Shaft {
        w.apply_block_change(0, shaft, 0, 15, false);
        [-2, 10, 2]
    } else {
        shaft
    };
    w.apply_block_change(0, motor, 0, 10, false);
    parity::set_motor(&mut w, motor, rpm);
    parity::transport_walk(&mut w);
    w.tick(0, &mut Vec::new());
    assert_eq!(w.speed(0, [0, 10, 2]), Some(rpm as f32));
    let mut s = Store::default();
    s.attach(c, Inventory::from_saved(Vec::new(), true));
    s.set_shape(
        c,
        LineShape {
            controller: c,
            length: 5,
            facing: factory::Dir::South,
            slope: Slope::Horizontal,
        },
    );
    s.set_speed(c, rpm as f32 / 480.);
    let mut item = Item::new("iron", 1, 0, false);
    item.inserted_from = Some(Dir::South);
    s.add_all(c, vec![item]);
    let mut events = Events::default();
    events.feeds.insert(
        c,
        Feed {
            route,
            key: "iron".into(),
            empty: single,
            stock: Some(if case == WindowCase::Storage {
                (3, 2)
            } else {
                (total, 4)
            }),
        },
    );
    s.tick(&mut rig);
    let mut chains = Chains::default();
    let records = s.take_records();
    chains.observe(1, &s, &records, &mut events, |_, _, _| {
        Some((rpm as f32, "sheet".into()))
    });
    let line = chains.sites[&c].line;
    let sync = |w: &mut create_engine::world::CreateWorld, rig: &Rig, now: u64, next: u64| {
        if live || single || case == WindowCase::Drain {
            let d = &mut w.dims[0];
            d.clock = now as i64;
            d.presses.insert([0, 10, 2], rig.press);
            d.funnels.insert([0, 9, 0], next);
        }
    };
    sync(&mut w, &rig, 1, 10);
    // With live mode enabled the first real feed must admit the line even
    // without the probe. Other test configurations explicitly arm the graph.
    if !super::live::enabled() {
        chains.graph.request(c);
    }
    chains
        .graph
        .update(&w, 0, &s, &chains.sites, 1, &events.samples);
    assert!(chains.graph.contains_route(c, route.source, route.target));
    assert_eq!(
        chains.graph.deadline(c),
        if single {
            chains.sites[&c].run.as_ref().unwrap().batch.drained_at()
        } else {
            chains.sites[&c].run.as_ref().unwrap().batch.empty_at()
        }
    );
    assert!(chains.graph.deadline(c).is_some());
    if live || single || case == WindowCase::Drain {
        assert!(chains.graph.has_proof(c));
    }
    if case == WindowCase::Shaft {
        let deadline = chains.graph.deadline(c);
        chains.graph.changed([123, 10, 99]);
        assert_eq!(chains.graph.deadline(c), deadline);
        for (old, new) in [(15, 0), (0, 15)] {
            w.apply_block_change(0, shaft, old, new, false);
            parity::transport_walk(&mut w);
            w.tick(0, &mut Vec::new());
            chains.graph.speed_changed(shaft);
            assert!(chains.graph.deadline(c).is_none());
            chains.graph.changed(shaft);
            chains
                .graph
                .update(&w, 0, &s, &chains.sites, 1, &events.samples);
            assert_eq!(
                chains.graph.deadline(c),
                if new == 0 { None } else { deadline }
            );
            assert_eq!(chains.sites[&c].queue.len(), 1);
        }
    }
    if case == WindowCase::Cancel {
        chains.graph.changed(route.source);
        assert!(chains.graph.deadline(c).is_none());
        chains.cancel(line);
        assert!(!chains.graph.contains_route(c, route.source, route.target));
        return (trace, skipped);
    }
    let mut next = 10;
    let mut left = total - 1;
    let mut boundaries = None;
    for now in 2..=1200 {
        let mut events = Events::default();
        if case == WindowCase::Storage && now == 2 {
            chains.graph.changed([0, 9, 6]); // new neighbour of the target
            assert!(chains.graph.needs_stock(c));
            assert_eq!(chains.graph.deadline(c), None);
        }
        if left > 0 && now >= next && s.can_insert_at_from_side(c, 0, Dir::South, Dir::South) {
            let mut item = Item::new("iron", 1, 0, false);
            item.inserted_from = Some(Dir::South);
            s.add_all(c, vec![item]);
            left -= 1;
            events.feeds.insert(
                c,
                Feed {
                    route,
                    key: "iron".into(),
                    empty: left == 0,
                    stock: chains
                        .graph
                        .needs_stock(c)
                        .then_some((left + 1, rig.space.into())),
                },
            );
            next = now + 9;
        }
        rig.press.tick(rpm as f32);
        if live {
            sync(&mut w, &rig, now, next);
            chains.before_live(&w, 0, &mut s);
        }
        s.tick(&mut rig);
        if let Some(r) = rig.receipt.take() {
            events.receipts.insert(c, r);
        }
        let records = s.take_records();
        sync(&mut w, &rig, now, next);
        chains.graph.verify(now, &s, &events, &w, 0, &chains.sites);
        chains.observe(now, &s, &records, &mut events, |_, _, _| {
            Some((rpm as f32, "sheet".into()))
        });
        chains
            .graph
            .update(&w, 0, &s, &chains.sites, now, &events.samples);
        if live {
            for (dst, n) in skipped.iter_mut().zip(s.lines.take_projected_steps()) {
                *dst += n;
            }
            chains.after_live(&w, 0, &mut s, now);
            if case == WindowCase::Interrupt && now == 7 {
                assert!(s.lines.is_projected(line));
                let before = s.export(c).unwrap().to_save();
                chains.graph.changed(route.source);
                chains.before_live(&w, 0, &mut s);
                assert!(!s.lines.is_projected(line));
                assert!(before.saved_eq(&s.detach(c).unwrap().to_save()));
                assert!(s.export(c).is_none());
                return (trace, skipped);
            }
        }
        // A converted sheet is staged until the next belt phase. Count
        // exactly what would survive a save, including that deferred insert.
        let saved = s.export(c).unwrap().to_save();
        let in_flight = saved
            .items
            .iter()
            .map(|item| {
                assert!(matches!(item.item.as_str(), "iron" | "sheet"));
                u64::from(item.count)
            })
            .sum::<u64>();
        trace.push((
            crate::glue::factory::persist::to_saved(c, &saved),
            records,
            rig.press,
            left,
            rig.sheets,
        ));
        assert_eq!(total, left + rig.sheets + in_flight, "tick {now}");
        assert_eq!(in_flight, chains.fed - chains.delivered, "tick {now}");
        if chains.graph.needs_stock(c) {
            assert_eq!(chains.graph.deadline(c), None);
            continue;
        }
        if boundaries.is_none() {
            let run = chains.sites[&c].run.as_ref().unwrap();
            assert_eq!((run.supply, run.space), (total, 4));
            boundaries = Some((
                run.batch.empty_at().unwrap(),
                run.batch.drained_at().unwrap(),
            ));
        }
        let (empty, drained) = boundaries.unwrap();
        assert!(empty < drained);
        if now == drained {
            break;
        }
        if now >= empty {
            assert_eq!(chains.graph.deadline(c), Some(drained), "tick {now}");
        }
    }
    assert!(case != WindowCase::Interrupt);
    assert_eq!(rig.sheets, total);
    assert_eq!(chains.graph.results(), (if single { 1 } else { 2 }, 0));
    assert!(chains.graph.deadline(c).is_none());
    assert!(chains.sites.is_empty());
    (trace, skipped)
}

fn simulate(speed: f32, extended: bool, scenario: Scenario) -> Chains {
    let omit = scenario == Scenario::MissingReceipt;
    let five = scenario == Scenario::FiveSlots;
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
        space: if five { 5 } else { u8::from(omit) },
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
    let mut replay = None;
    let mut prefix = std::collections::BTreeMap::new();
    let mut supply = if omit {
        1
    } else if five {
        12
    } else {
        3
    };
    let mut total = supply;
    let mut next = 1;
    let segment = if forward { 0 } else { 4 };
    for now in 1..=1400 {
        let mut events = Events::default();
        if now == 5 && scenario == Scenario::Restock {
            supply += 1;
            total += 1;
        }
        if now == 180 {
            rig.space = 1;
        }
        if now == 280 {
            rig.space = 32;
        }
        if now == 600 && scenario == Scenario::Resume {
            supply = 4;
            total += supply;
        }
        if now == 10 && scenario == Scenario::LateFeed {
            next = 11;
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
                    stock: Some((supply + 1, rig.space.into())),
                },
            );
            next = now + 9;
        }
        rig.press.tick(96.0);
        s.tick(&mut rig);
        if five && now < 180 && speed == 0.2 && !extended {
            let expected = match now {
                43 | 68 | 93 | 118 | 143 => Some(Transfer::Delivered),
                168..=179 => Some(Transfer::Full),
                _ => None,
            };
            assert!(
                rig.receipt.as_ref().map(|r| r.outcome) == expected,
                "tick {now}"
            );
        }
        if let Some(r) = rig.receipt.take()
            && !(omit && r.outcome == Transfer::Delivered)
        {
            events.receipts.insert(C, r);
        }
        let records = s.take_records();
        observer.observe(now, &s, &records, &mut events, |_, _, _| {
            Some((96.0, "sheet".into()))
        });
        if now == 10 && scenario == Scenario::LateFeed {
            assert_eq!(observer.batches.changed, 1);
        }
        let inventory = s.export(C).unwrap().to_save();
        if five && now == 1 {
            let b = &observer.sites[&C].run.as_ref().unwrap().batch;
            use factory::math::component::{self, Line, Port};
            let one = Line {
                controller: C,
                input: Port {
                    pos: route.source,
                    key: "iron",
                    remaining: supply,
                },
                output: Port {
                    pos: route.target,
                    key: "sheet",
                    remaining: u64::from(rig.space),
                },
                fed: 1,
                delivered: 0,
                batch: b,
            };
            for tick in 2..180 {
                let p = component::project(1, std::slice::from_ref(&one), Some(tick + 1)).unwrap();
                if p.through != tick {
                    break;
                }
                prefix.insert(tick, (p.remaining[&route.source], p.lines[&C]));
            }
            replay = Some(offline::tests::reference(
                speed,
                extended,
                b,
                inventory.clone(),
            ));
        }
        if let Some((remaining, delta)) = prefix.get(&now) {
            assert_eq!(
                (*remaining, delta.given, delta.in_flight),
                (supply, rig.sheets, inventory.items.len() as u64),
                "component at {now}"
            );
        }
        if let Some(check) = &replay
            && matches!(
                now,
                2 | 13 | 22 | 23 | 24 | 35 | 43 | 78 | 100 | 125 | 155 | 168 | 179
            )
        {
            check(now, supply, rig.sheets, rig.press, &inventory);
        }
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
    assert!(
        observer.sites.is_empty() && observer.deadlines.is_empty() && observer.columns.is_empty()
    );
    observer
}

#[test]
fn overlapping_inputs_full_chest_partial_drain_and_refill() {
    for speed in [0.2, -0.2, 0.125, -0.125] {
        for wide in [false, true] {
            let o = simulate(speed, wide, Scenario::Resume);
            assert_eq!((o.fed, o.delivered, o.exhausted, o.cancelled), (7, 7, 2, 0));
            assert_eq!(
                (o.batches.started, o.batches.verified, o.batches.changed),
                (2, 2, 0)
            );
            assert_eq!((o.full, o.resumed, o.refills), (2, 2, 1));
        }
    }
}

#[test]
fn removal_without_chest_receipt_never_counts_as_delivery() {
    let o = simulate(0.2, false, Scenario::MissingReceipt);
    assert_eq!((o.fed, o.delivered, o.mismatch), (1, 0, 1));
    assert_eq!((o.batches.verified, o.batches.changed), (0, 1));
}

#[test]
fn projections_match_loaded_ticks_in_both_directions() {
    for speed in [0.2, -0.2, 0.125, -0.125] {
        for wide in [false, true] {
            simulate(speed, wide, Scenario::FiveSlots);
        }
    }
}

#[test]
fn first_refusal_ends_forecast_but_preserves_the_queue() {
    let o = simulate(0.2, false, Scenario::FiveSlots);
    assert_eq!(
        (o.batches.started, o.batches.verified, o.batches.changed),
        (1, 1, 0)
    );
    assert_eq!((o.delivered, o.full, o.resumed), (12, 2, 2));
}

#[test]
fn missed_feed_is_detected_before_the_next_receipt() {
    let o = simulate(0.2, false, Scenario::LateFeed);
    assert_eq!(
        (o.batches.started, o.batches.verified, o.batches.changed),
        (1, 0, 1)
    );
    assert_eq!((o.delivered, o.mismatch, o.cancelled), (3, 0, 0));
}

#[test]
fn restock_invalidates_only_the_batch() {
    let o = simulate(0.2, false, Scenario::Restock);
    assert_eq!(
        (o.batches.started, o.batches.verified, o.batches.changed),
        (1, 0, 1)
    );
    assert_eq!((o.delivered, o.mismatch, o.cancelled), (4, 0, 0));
}

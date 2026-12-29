use super::*;
use crate::{
    glue::world::with_test_world,
    platform::{HostTransaction, testing::FakeHost},
};
use factory::{Dir as Facing, Slope};

fn sample() -> Ticket {
    let c = [0, 8, 0];
    let mut item = belt::Item::new("iron", 1, 0, false);
    item.position = 0.2;
    item.inserted_from = Some(Dir::South);
    Ticket {
        at: 1,
        shape: LineShape {
            controller: c,
            facing: Facing::South,
            slope: Slope::Horizontal,
            length: 5,
        },
        segment: 2,
        moving: Dir::South,
        speed: 0.2,
        rpm: 96.0,
        route: Route {
            source: [0, 9, -1],
            target: [0, 9, 5],
            extended: false,
        },
        inlet_pos: [0, 9, 0],
        press_pos: [0, 10, 2],
        belt: Inventory::from_saved(vec![item], true),
        press: Press::default(),
        cooldown: 8,
        input: "iron".into(),
        output: "sheet".into(),
        supply: 1727,
        space: 1728,
        period: 25,
        next_exit: 43,
    }
}

#[test]
fn long_absence_drains_or_stops_without_spinning() {
    let mut t = sample();
    assert!(t.project(0).is_none() && t.project(1).is_none());
    t.next_exit += 1;
    assert!(t.project(43).is_none());
    t.next_exit -= 1;
    let last = 43 + 1727 * 25;
    let r = t.project(last - 1).unwrap();
    assert_eq!((r.taken, r.given), (1727, 1727));
    assert_eq!(r.belt.to_save().items.len(), 1);
    let r = t.project(1_000_000_000).unwrap();
    assert_eq!((r.taken, r.given), (1727, 1728));
    assert!(r.belt.is_empty() && !r.press.running);
    println!("full batch steps={} delivered={}", r.steps, r.given);
    assert!(r.steps < 300, "steps {}", r.steps);
    t.space = 5;
    let stalled = t.project(1_000_000_000).unwrap();
    let early = t.project(600).unwrap();
    assert_eq!(stalled.given, 5);
    assert_eq!(stalled.taken, early.taken);
    assert!(stalled.belt.saved_eq(&early.belt));
    assert_eq!(stalled.press, early.press);
    assert!(stalled.steps < 600);
    t.supply = 0;
    t.space = 0;
    let one = t.project(10000).unwrap();
    assert_eq!(one.belt.to_save().items[0].item, "sheet");
    assert!(one.steps < 100);
}

#[test]
fn compose_across_impact_landing_and_release() {
    for at in [10, 13, 22, 23, 24, 34, 35, 43, 120] {
        let mut t = sample();
        let mut end = t.project(321).unwrap();
        let mid = t.project(at).unwrap();
        t.belt = mid.belt;
        t.supply -= mid.taken;
        t.space -= mid.given;
        t.press = mid.press;
        t.cooldown = mid.cooldown;
        t.at = at;
        t.next_exit += u64::from(mid.given) * t.period;
        let mut r = t.project(321).unwrap_or_else(|| panic!("at {at}"));
        assert_eq!(
            (mid.taken + r.taken, mid.given + r.given),
            (end.taken, end.given),
            "at {at}"
        );
        assert_eq!((r.press, r.cooldown), (end.press, end.cooldown), "at {at}");
        for i in r.belt.items.iter_mut().chain(&mut end.belt.items) {
            i.side_offset = 0.0;
        }
        assert!(r.belt.saved_eq(&end.belt), "at {at}");
    }
}

#[test]
fn load_consumes_once_and_reset_drops_parked_work() {
    reset();
    let park = || STATE.with_borrow_mut(|s| s.parked.insert((4, [0, 0]), vec![sample()]));
    park();
    loaded(5, [0, 0]);
    loaded(4, [0, 0]);
    loaded(4, [0, 0]);
    STATE.with_borrow(|s| assert_eq!(s.ready[&4].len(), 1));
    park();
    reset();
    loaded(4, [0, 0]);
    STATE.with_borrow(|s| assert!(s.ready.is_empty() && s.parked.is_empty()));
}

#[test]
fn host_abort_restores_live_belt_press_and_funnel_then_one_commit() {
    let mut w = bridge::parity::long_belt_world(5, 96);
    let mut t = sample();
    let c = t.shape.controller;
    // Use the fixture's powered motor to supply the press speed check.
    t.press_pos = [-1, 8, 0];
    t.rpm = w.speed(0, t.press_pos).unwrap();
    t.speed = belt::direction_aware_speed(w.speed(0, c).unwrap(), Dir::South);
    assert_eq!(t.speed.abs(), 0.2);
    w.install_belt_items(0, bridge::new_port(0));
    w.read_belt_items(0, c, t.belt.clone());
    w.dims[0].presses.insert(t.press_pos, t.press);
    w.dims[0].funnels.insert(t.inlet_pos, 9);
    let r = sample().project(19).unwrap();
    let check = |w: &mut CreateWorld| {
        assert!(t.matches(w, 0));
        assert_eq!(w.dims[0].funnels[&t.inlet_pos], 9);
        assert!(w.column_belts(0, 0, 0)[0].1.saved_eq(&t.belt));
    };
    with_test_world(w, || {
        let mut host = FakeHost::new();
        with_world(check).unwrap();
        let rollback = host.transaction(|h, tx| {
            t.install(h, tx, 0, 27, &r).unwrap();
            with_world(|w| {
                assert_eq!(w.dims[0].presses[&t.press_pos], r.press);
                assert_eq!(w.dims[0].funnels[&t.inlet_pos], 27);
                assert!(w.column_belts(0, 0, 0)[0].1.saved_eq(&t.belt));
            });
            Err::<(), _>(())
        });
        assert!(rollback.is_err());
        with_world(check).unwrap();
        host.transaction(|h, tx| t.install(h, tx, 0, 27, &r))
            .unwrap();
        assert!(
            host.transaction(|h, tx| t.install(h, tx, 0, 27, &r))
                .is_err()
        );
        with_world(|w| {
            assert_eq!(w.dims[0].presses[&t.press_pos], r.press);
            assert_eq!(w.dims[0].funnels[&t.inlet_pos], 27);
            assert!(w.column_belts(0, 0, 0)[0].1.saved_eq(&r.belt));
        })
        .unwrap();
    });
    bridge::forget_all();
}

#[test]
fn chest_refusal_and_stale_belt_abort_all_writes() {
    use crate::platform::{Identifier, Tag};
    let mut t = sample();
    t.input = "minecraft:iron_ingot".into();
    t.output = "create:iron_sheet".into();
    t.belt.items[0].item = t.input.clone();
    t.supply = 65;
    let r = t.project(5000).unwrap();
    assert_eq!((r.taken, r.given), (65, 66));
    let c = t.shape.controller;
    let mut w = bridge::parity::long_belt_world(5, 96);
    t.press_pos = [-1, 8, 0];
    t.rpm = w.speed(0, t.press_pos).unwrap();
    t.speed = belt::direction_aware_speed(w.speed(0, c).unwrap(), Dir::South);
    w.install_belt_items(0, bridge::new_port(0));
    w.read_belt_items(0, c, t.belt.clone());
    w.dims[0].presses.insert(t.press_pos, t.press);
    w.dims[0].funnels.insert(t.inlet_pos, 9);
    with_test_world(w, || {
        let mut h = FakeHost::new();
        let names = [t.input.as_str(), t.output.as_str()];
        h.registries
            .resolve_items(names.map(|id| Identifier::parse(id).unwrap()))
            .unwrap();
        for name in names {
            h.registries
                .item_component(name, "minecraft:max_stack_size", Tag::Int(64));
        }
        let source = t.route.source;
        let target = t.route.target;
        let ingots = items::stack_of(&h, &t.input, 64).unwrap();
        let single = items::stack_of(&h, &t.input, 1).unwrap();
        let sheets = items::stack_of(&h, &t.output, 63).unwrap();
        let src = h
            .level
            .block_entity(source)
            .with_items(27)
            .items
            .as_mut()
            .unwrap();
        src.slots[0] = Some(ingots);
        src.slots[1] = Some(single);
        h.level
            .block_entity(target)
            .with_items(27)
            .items
            .as_mut()
            .unwrap()
            .slots[0] = Some(sheets);
        let counts = |h: &FakeHost| {
            let at = |p, key: &str| {
                h.level
                    .block_entity_at(p)
                    .unwrap()
                    .items
                    .as_ref()
                    .unwrap()
                    .count(key)
            };
            (at(source, &t.input), at(target, &t.output))
        };
        let attempt = |h: &mut FakeHost| {
            let mut lv = ServerLevel {
                level: h.level.level(),
                host: h,
                dim: 0,
                dimension: "minecraft:overworld",
            };
            let src = items::items_at(&mut lv, source, Some(items::face(t.moving))).unwrap();
            t.commit(&mut lv, &src, 5000, &r)
        };
        // Enough room to insert a few sheets, but not the entire batch.
        h.level.block_entity(target).items.as_mut().unwrap().limit = 1;
        assert!(attempt(&mut h).is_none());
        assert_eq!(counts(&h), (65, 63));
        h.level.block_entity(target).items.as_mut().unwrap().limit = 64;
        with_world(|w| w.dims[0].presses.get_mut(&t.press_pos).unwrap().ticks = 12);
        assert!(attempt(&mut h).is_none());
        assert_eq!(counts(&h), (65, 63));
        with_world(|w| w.dims[0].presses.get_mut(&t.press_pos).unwrap().ticks = 0);
        attempt(&mut h).unwrap();
        assert_eq!(counts(&h), (0, 129));
        assert!(with_world(|w| w.column_belts(0, 0, 0)[0].1.is_empty()).unwrap());
        assert!(attempt(&mut h).is_none());
        assert_eq!(counts(&h), (0, 129));
    });
    bridge::forget_all();
}

pub(in crate::glue::factory::shadow::chests) fn reference(
    speed: f32,
    extended: bool,
    b: &factory::math::Batch,
    initial: Inventory,
) -> impl Fn(u64, u64, u64, Press, &Inventory) + use<> {
    let mut t = sample();
    t.supply = 11;
    t.space = 5;
    t.belt = initial;
    t.moving = if speed > 0.0 { Dir::South } else { Dir::North };
    t.speed = speed;
    t.route.extended = extended;
    t.period = b.period();
    t.next_exit = b.attempt(0).unwrap();
    move |at, supply, delivered, press, inv| {
        let r = t
            .project(at)
            .unwrap_or_else(|| panic!("at {at} speed {speed} extended {extended}"));
        assert_eq!(
            (12 - supply, delivered, press),
            (u64::from(r.taken) + 1, u64::from(r.given), r.press)
        );
        let mut a = inv.clone();
        let mut b = r.belt.to_save();
        for i in a.items.iter_mut().chain(&mut b.items) {
            i.side_offset = 0.0;
        }
        assert!(
            a.saved_eq(&b),
            "at {at} speed {speed} extended {extended} {a:?} {b:?}"
        );
    }
}

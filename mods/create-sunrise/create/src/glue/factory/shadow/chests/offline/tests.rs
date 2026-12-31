use super::*;
use crate::{
    glue::world::with_test_world,
    platform::{HostTransaction, testing::FakeHost},
};
use factory::{Dir as Facing, Slope};

#[test]
fn projected_exchange_spans_debited_and_credited_columns() {
    let mut t = sample();
    t.route.target = [0, 9, 16];
    let r = t.project(600).unwrap();
    assert!(r.taken > 0 && r.given > 0);
    let b = t.preview_exchange(600, &r).unwrap().encode().unwrap();
    let x = factory::math::exchange::Exchange::decode(&b, "preview").unwrap();
    assert_eq!(x.columns().collect::<Vec<_>>(), [[0, -1], [0, 0], [0, 1]]);
}

pub(super) fn sample() -> Ticket {
    let c = [0, 8, 0];
    let mut item = belt::Item::new("iron", 1, 0, false);
    item.position = 0.2;
    item.inserted_from = Some(Dir::South);
    Ticket {
        group_size: 1,
        input_turn: None,
        output_turn: None,
        power: None,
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
fn simultaneous_drains_share_only_the_projection() {
    let lane = |x| {
        let mut t = sample();
        t.power = Some(vec![1; drive::POWER_FIELDS]);
        t.shape.controller = [x, 8, 2];
        t.inlet_pos = [x, 9, 2];
        t.press_pos = [x, 10, 4];
        t.route.source = [x, 9, 1];
        t.route.target = [x, 9, 7];
        t.supply = 6;
        t
    };
    let a = lane(1);
    let mut b = lane(3);
    b.belt.items[0].side_offset = 0.1;
    b.belt.items[0].angle = 90;
    b.press.operator.removed = true;
    let mut different = lane(5);
    different.cooldown -= 1;
    let mut blocked = lane(7);
    blocked.space = 1;
    let mut owners = parking::Owners::default();
    owners.unload([0, 0], vec![a, b, different, blocked]);
    assert_eq!(owners.settle_due(1000), 1);
    assert_eq!(owners.settle_due(1001), 0);
    owners.loaded([0, 0]);
    let ready = owners.take();
    assert_eq!(ready.len(), 4);
    for (t, frozen, result) in ready {
        assert!(frozen);
        let direct = t.project(1000).unwrap();
        let cached = result.unwrap();
        assert_eq!(
            (
                cached.taken,
                cached.given,
                cached.press,
                cached.cooldown,
                cached.settled_at
            ),
            (
                direct.taken,
                direct.given,
                direct.press,
                direct.cooldown,
                direct.settled_at
            )
        );
        assert!(cached.belt.saved_eq(&direct.belt));
    }
    assert!(owners.take().is_empty());
}

#[test]
fn unloaded_line_wakes_once_and_keeps_the_original_owner_until_return() {
    for space in [5, 1728] {
        let mut t = sample();
        t.route.source = [0, 9, 1];
        t.power = Some(vec![1; 10]);
        t.space = space;
        let mut owners = parking::Owners::default();
        let alarm = t.terminal_alarm().unwrap();
        for early in [true, false] {
            owners.unload([0, 0], vec![t.clone()]);
            owners.settle_due(alarm - 1);
            if !early {
                owners.settle_due(alarm);
            }
            owners.loaded([0, 0]);
            let (original, frozen, cache) = owners.take().pop().unwrap();
            assert!(frozen);
            assert_eq!(original.supply, t.supply);
            assert_eq!(original.at, t.at);
            owners.settle_due(u64::MAX);
            assert!(owners.take().is_empty());
            if early {
                assert!(cache.is_none());
                continue;
            }
            let r = cache.unwrap();
            let stop = r.settled_at.unwrap();
            assert!(stop >= alarm);
            let direct = original.project(stop + 1000).unwrap();
            assert_eq!(
                (r.taken, r.given, r.press, r.cooldown),
                (direct.taken, direct.given, direct.press, direct.cooldown)
            );
            assert!(r.belt.saved_eq(&direct.belt));
        }
    }
}

#[test]
fn load_consumes_once_and_reset_drops_parked_work() {
    reset();
    let park = || {
        STATE.with_borrow_mut(|s| {
            s.owners
                .entry(4)
                .or_default()
                .insert(sample(), Some([0, 0]))
        })
    };
    park();
    loaded(5, [0, 0]);
    loaded(4, [0, 0]);
    loaded(4, [0, 0]);
    STATE.with_borrow_mut(|s| assert_eq!(s.owners.get_mut(&4).unwrap().take().len(), 1));
    park();
    reset();
    loaded(4, [0, 0]);
    STATE.with_borrow(|s| assert!(s.owners.is_empty()));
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
fn shared_source_spends_once_in_registered_order() {
    use crate::glue::factory::persist;
    let mut a = sample();
    a.shape.controller = [8, 8, 7];
    a.inlet_pos = [8, 9, 7];
    a.press_pos = [8, 10, 9];
    a.route.source = [8, 9, 6];
    a.route.target = [8, 9, 12];
    a.power = Some(vec![1; drive::POWER_FIELDS]);
    a.supply = 18;
    let mut b = a.clone();
    b.shape.controller = [8, 8, 5];
    b.inlet_pos = [8, 9, 5];
    b.press_pos = [8, 10, 3];
    b.moving = Dir::North;
    b.shape.facing = Facing::North;
    b.belt.items[0].inserted_from = Some(b.moving);
    b.route.target = [8, 9, 0];
    b.supply = 17;
    let uses = HashMap::from([
        (a.route.source, 2),
        (a.route.target, 1),
        (b.route.target, 1),
    ]);
    let select = |at, stock| {
        shared::select(
            vec![b.clone(), a.clone()],
            &uses,
            &HashMap::from([
                (
                    a.shape.controller,
                    shared::Reading {
                        at: 1,
                        stock: 24,
                        fed: 6,
                        order: Some(7),
                        ..Default::default()
                    },
                ),
                (
                    b.shape.controller,
                    shared::Reading {
                        at,
                        stock,
                        fed: 6,
                        order: Some(9),
                        ..Default::default()
                    },
                ),
            ]),
        )
    };
    assert!(select(2, 23).is_empty());
    assert!(select(1, 24).is_empty());
    let mut group = select(1, 23);
    assert_eq!(group.len(), 2);
    assert!(
        group
            .iter()
            .all(|t| t.input_turn.is_some() && t.supply == 12)
    );
    let decoded = group
        .iter()
        .map(|t| {
            let line = persist::to_saved(t.shape.controller, &t.belt.to_save());
            Ticket::decode(&t.metadata(&line).unwrap(), [0, 0], &[line]).unwrap()
        })
        .collect();
    let mut owners = parking::Owners::default();
    assert!(!owners.restore([0, 0], vec![group[0].clone()]));
    let mut owners = parking::Owners::default();
    assert!(owners.restore([0, 0], decoded));
    let project = |g: &[Ticket], tick| shared::distribute(&[&g[0], &g[1]], tick);
    let results = project(&group, 5000).unwrap();
    assert!(
        results
            .iter()
            .all(|r| r.taken == 6 && r.given == 7 && r.belt.is_empty())
    );
    for t in &mut group {
        t.supply = 11;
    }
    assert!(project(&group, 20).is_some());
    let odd = project(&group, 5000).unwrap();
    assert_eq!((odd[0].taken, odd[1].taken), (5, 6));
    group.reverse();
    let odd = project(&group, 5000).unwrap();
    assert_eq!((odd[0].taken, odd[1].taken), (6, 5));
    group[1].input_turn = group[0].input_turn;
    assert!(!shared::valid(&[&group[0], &group[1]]));
}

#[test]
fn shared_output_claims_and_restores_only_complete_groups() {
    use crate::glue::factory::persist;
    let mut a = sample();
    a.shape.controller = [8, 8, 3];
    a.inlet_pos = [8, 9, 3];
    a.press_pos = [8, 10, 5];
    a.route.source = [8, 9, 2];
    a.route.target = [8, 9, 8];
    a.power = Some(vec![1; drive::POWER_FIELDS]);
    a.supply = 6;
    let mut b = a.clone();
    b.shape.controller = [3, 8, 8];
    b.inlet_pos = [3, 9, 8];
    b.press_pos = [5, 10, 8];
    b.moving = Dir::East;
    b.shape.facing = Facing::East;
    b.belt.items[0].inserted_from = Some(b.moving);
    b.route.source = [2, 9, 8];
    let uses = HashMap::from([
        (a.route.source, 1),
        (b.route.source, 1),
        (a.route.target, 2),
    ]);
    let select = |space, at| {
        shared::select(
            vec![a.clone(), b.clone()],
            &uses,
            &HashMap::from([
                (
                    a.shape.controller,
                    shared::Reading {
                        at: 1,
                        line_index: Some(9),
                        space,
                        given: 3,
                        ..Default::default()
                    },
                ),
                (
                    b.shape.controller,
                    shared::Reading {
                        at,
                        line_index: Some(3),
                        space,
                        given: 3,
                        ..Default::default()
                    },
                ),
            ]),
        )
    };
    let scarce = select(19, 1);
    assert_eq!(scarce.len(), 2);
    assert_eq!(scarce[0].shape.controller, b.shape.controller);
    let scarce = scarce
        .iter()
        .map(|t| {
            let line = persist::to_saved(t.shape.controller, &t.belt.to_save());
            Ticket::decode(&t.metadata(&line).unwrap(), [0, 0], &[line]).unwrap()
        })
        .collect::<Vec<_>>();
    let ordered = [&scarce[1], &scarce[0]];
    assert!(shared::valid(&ordered));
    let mut stale = scarce[1].clone();
    stale.output_turn = scarce[0].output_turn;
    assert!(!shared::valid(&[&stale, &scarce[0]]));
    let r = shared::outlets(&ordered, 5000).unwrap();
    assert_eq!((r[0].given, r[1].given), (6, 7));
    assert_eq!(r[0].belt.to_save().items.len(), 1);
    let early = shared::outlets(&ordered, 43).unwrap();
    assert_eq!((early[0].given, early[1].given), (1, 1));
    let full = select(6, 1);
    let r = shared::outlets(&[&full[0], &full[1]], 5000).unwrap();
    assert!(r.iter().all(|r| r.given == 0));
    assert!(select(20, 2).is_empty()); // inconsistent observation
    let group = select(20, 1);
    assert_eq!(group.len(), 2);
    assert!(group.iter().all(|t| t.space == 14 && t.group_size == 2));
    let mut owners = parking::Owners::default();
    assert!(!owners.restore([0, 0], vec![group[0].clone()]));
    let mut owners = parking::Owners::default();
    let decoded = group
        .iter()
        .map(|t| {
            let line = persist::to_saved(t.shape.controller, &t.belt.to_save());
            Ticket::decode(&t.metadata(&line).unwrap(), [0, 0], &[line]).unwrap()
        })
        .collect();
    assert!(owners.restore([0, 0], decoded));
    assert!(!owners.insert(a.clone(), None));
    owners.loaded([0, 0]);
    assert_eq!(owners.take().len(), 2);
    assert!(owners.take().is_empty());
    assert!(owners.insert(a, None));
}

#[test]
fn chest_refusal_and_stale_belt_abort_all_writes() {
    crate::glue::factory::persist::tests::with_key(|_| {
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
        t.press_pos = c;
        t.route.source = [1, 9, 0];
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
            // The second line goes stale after the first installed its
            // projected belt. Both input withdrawals, the common output
            // and the first line's machine clocks must roll back together.
            let mut first = t.clone();
            first.group_size = 2;
            let mut second = first.clone();
            second.shape.controller = [5, 8, 0];
            second.inlet_pos = [5, 9, 0];
            second.press_pos = [5, 10, 2];
            second.route.source = [6, 9, 0];
            let other = second.route.source;
            let stack = items::stack_of(&h, &t.input, 64).unwrap();
            let one = items::stack_of(&h, &t.input, 1).unwrap();
            let inv = h
                .level
                .block_entity(other)
                .with_items(27)
                .items
                .as_mut()
                .unwrap();
            inv.slots[0] = Some(stack);
            inv.slots[1] = Some(one);
            {
                let mut lv = ServerLevel {
                    level: h.level.level(),
                    host: &mut h,
                    dim: 0,
                    dimension: "minecraft:overworld",
                };
                let a = items::items_at(&mut lv, source, Some(items::face(t.moving))).unwrap();
                let b = items::items_at(&mut lv, other, Some(items::face(t.moving))).unwrap();
                assert!(
                    commit::commit_all(&mut lv, 5000, &[(&first, &a, &r), (&second, &b, &r)])
                        .is_none()
                );
            }
            assert_eq!(counts(&h), (65, 63));
            assert_eq!(
                h.level
                    .block_entity_at(other)
                    .unwrap()
                    .items
                    .as_ref()
                    .unwrap()
                    .count(&t.input),
                65
            );
            assert!(with_world(|w| t.matches(w, 0)).unwrap());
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
    });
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

#[test]
fn power_evidence_survives_the_codec_but_excludes_a_remote_drive() {
    use crate::glue::factory::persist;
    let world = bridge::parity::long_belt_world(5, 96);
    let motor = [-1, 8, 0];
    let belt = [0, 8, 0];
    assert!(drive::local_power(&world, 0, [belt, motor]).is_none());
    let motor = [1, 8, 0];
    let fresh = || {
        let mut w = bridge::parity::table("south", true);
        w.apply_block_change(0, motor, 0, 10, false);
        bridge::parity::set_motor(&mut w, motor, 96);
        w
    };
    let mut world = fresh();
    bridge::parity::transport_walk(&mut world);
    world.tick(0, &mut Vec::new());
    let power = drive::local_power(&world, 0, [motor, motor]).unwrap();
    assert_eq!(power.len(), drive::POWER_FIELDS);
    let saved = world.dims[0].kinetics.saved_state(motor).unwrap();
    let mut restored = fresh();
    assert!(restored.restore_kinetic_state(0, motor, saved));
    assert!(drive::matches_power(&restored, 0, [motor, motor], &power));
    let mut partial = saved;
    partial.network.as_mut().unwrap().size += 1;
    assert!(restored.restore_kinetic_state(0, motor, partial));
    assert!(!drive::matches_power(&restored, 0, [motor, motor], &power));
    let mut t = sample();
    t.shape.controller = [2, 8, 2];
    let line = persist::to_saved(t.shape.controller, &t.belt.to_save());
    let legacy = t.metadata(&line).unwrap();
    t.power = Some(power.clone());
    let tag = t.metadata(&line).unwrap();
    let (lines, tags) = persist::tests::round_trip_clock(line, tag);
    assert_eq!(
        Ticket::decode(&tags[0], [0, 0], &lines).unwrap().power,
        Some(power)
    );
    assert!(
        Ticket::decode(&legacy, [0, 0], &lines)
            .unwrap()
            .power
            .is_none()
    );
}

#[test]
fn repeated_restart_from_the_column_preserves_partial_strokes() {
    use crate::glue::factory::persist;
    let mut t = sample();
    t.shape.controller = [2, 8, 2];
    let end = t.project(5000).unwrap();
    let mut taken = 0;
    let mut given = 0;
    for tick in [10, 13, 22, 23, 24, 34, 35, 43, 120, 1000, 3200, 5000] {
        let r = t.project(tick).unwrap();
        taken += r.taken;
        given += r.given;
        t.advance(tick, r).unwrap();
        let line = persist::to_saved(t.shape.controller, &t.belt.to_save());
        let meta = t.metadata(&line).unwrap();
        let (lines, tags) = persist::tests::round_trip_clock(line, meta);
        reset();
        checkpoint::read(3, [0, 0], &lines, &tags);
        loaded(3, [0, 0]);
        loaded(3, [0, 0]);
        t = STATE.with_borrow_mut(|s| {
            let mut work = s.owners.get_mut(&3).unwrap().take();
            assert_eq!(work.len(), 1);
            work.pop().unwrap().0
        });
        assert!(t.project(tick - 1).is_none());
        assert_eq!(t.at, tick);
        assert_eq!(t.supply + t.belt.to_save().items.len() as u32 + given, 1728);
    }
    assert_eq!(
        (taken, given, t.press, t.cooldown),
        (end.taken, end.given, end.press, end.cooldown)
    );
    let mut actual = t.belt.to_save();
    let mut expected = end.belt.to_save();
    for i in actual.items.iter_mut().chain(&mut expected.items) {
        i.side_offset = 0.0;
    }
    assert!(actual.saved_eq(&expected));
    reset();
}

#[test]
fn restored_group_requires_every_clock_and_cannot_replay_after_return() {
    use crate::{glue::factory::persist, platform::Tag};
    reset();
    let mut lines = vec![];
    let mut tags = vec![];
    for x in [2, 6] {
        let mut t = sample();
        t.shape.controller = [x, 8, 2];
        let saved = persist::to_saved(t.shape.controller, &t.belt.to_save());
        tags.push(t.metadata(&saved).unwrap());
        lines.push(saved);
    }
    let bytes = persist::tests::write_clocks(lines, tags).unwrap();
    let (lines, tags) = persist::tests::read_clocks(&bytes).unwrap();
    let read = |clocks: &[Tag]| {
        checkpoint::read(3, [0, 0], &lines, clocks);
        loaded(3, [0, 0]);
        STATE.with_borrow_mut(|s| s.owners.entry(3).or_default().take().len())
    };
    assert_eq!(read(&[tags[0].clone(), Tag::Int(0)]), 0);
    assert_eq!(read(&tags), 2);
    assert_eq!(read(&tags), 0);
    STATE.with_borrow_mut(|s| s.owners.get_mut(&3).unwrap().unload([0, 0], vec![]));
    assert_eq!(read(&tags), 2);
    assert_eq!(lines.iter().map(|l| l.items.len()).sum::<usize>(), 2);
    reset();
}

#[test]
fn cached_unload_also_consumes_the_disk_admission() {
    let mut t = sample();
    t.shape.controller = [0, 8, 2];
    t.route.source = [0, 9, 1];
    let k = [0, 0];
    let mut owners = parking::Owners::default();
    assert!(owners.insert(t.clone(), Some(k)));
    assert!(!owners.restore(k, vec![t.clone()]));
    owners.loaded(k);
    assert_eq!(owners.take().len(), 1);
    assert!(!owners.restore(k, vec![t]));
}

#[test]
fn restore_rejects_overlapping_middle_segments_without_partial_claims() {
    let a = sample();
    let mut b = a.clone();
    b.shape.controller = [-2, 8, 2];
    b.moving = Dir::East;
    b.inlet_pos = [-2, 9, 2];
    b.route.source = [-3, 9, 2];
    b.route.target = [3, 9, 2];
    b.press_pos = [1, 10, 2];
    let mut owners = parking::Owners::default();
    assert!(owners.insert(a.clone(), Some([0, 0])));
    assert!(!owners.insert(b.clone(), Some([0, 0])));
    owners.loaded([0, 0]);
    assert_eq!(owners.take().len(), 1);
    assert!(owners.insert(b, None));
}

#[test]
fn invalid_clock_cannot_supply_an_inventory() {
    use crate::{glue::factory::persist, platform::Tag};
    let mut t = sample();
    t.shape.controller = [2, 8, 2];
    let l = persist::to_saved(t.shape.controller, &t.belt.to_save());
    let tag = t.metadata(&l).unwrap();
    let lines = std::slice::from_ref(&l);
    assert!(Ticket::decode(&tag, [0, 0], &[]).is_none());
    assert!(Ticket::decode(&tag, [1, 0], lines).is_none());
    let Tag::Compound(mut map) = tag else {
        panic!()
    };
    map.insert("tick".into(), Tag::Long(-1));
    assert!(Ticket::decode(&Tag::Compound(map), [0, 0], lines).is_none());
    let old = t.metadata(&l).unwrap();
    reset();
    checkpoint::read(0, [0, 0], lines, &[old.clone(), old]);
    assert!(STATE.with_borrow(|s| s.owners.is_empty()));
    assert_eq!(persist::to_inventory(&l).items.len(), 1);
}

#[test]
fn second_checkpoint_requires_the_live_belt_to_match() {
    reset();
    let mut w = bridge::parity::long_belt_world(5, 96);
    let mut t = sample();
    let c = t.shape.controller;
    t.press_pos = [-1, 8, 0];
    t.rpm = w.speed(0, t.press_pos).unwrap();
    t.speed = belt::direction_aware_speed(w.speed(0, c).unwrap(), Dir::South);
    if t.speed < 0.0 {
        t.moving = Dir::North;
        t.belt.positive = false;
        t.belt.items[0].position = 4.8;
        t.belt.items[0].inserted_from = Some(t.moving);
        t.belt.items[0].inserted_at = 4;
    }
    let partial = t.project(19).unwrap();
    t.advance(19, partial).unwrap();
    let live = t.project(35).unwrap();
    w.install_belt_items(0, bridge::new_port(0));
    w.read_belt_items(0, c, live.belt.clone());
    w.dims[0].presses.insert(t.press_pos, live.press);
    w.dims[0]
        .funnels
        .insert(t.inlet_pos, 36 + u64::from(live.cooldown));
    with_test_world(w, || {
        completed(0, 35);
        remember(0, t);
        let work = snapshot(0, [0, 0]);
        assert_eq!(work.len(), 1);
        assert_eq!(work[0].at, 35);
        assert_eq!(work[0].project(43).unwrap().given, 1);
        with_world(|w| w.read_belt_items(0, c, Inventory::default()));
        assert!(snapshot(0, [0, 0]).is_empty());
    });
    bridge::forget_all();
    reset();
}

#[test]
fn three_columns_one_owner_all_load_orders() {
    let mut t = sample();
    t.shape.controller = [0, 8, 14];
    t.shape.length = 20;
    t.route.source = [0, 9, 13];
    t.route.target = [0, 9, 34];
    t.inlet_pos = [0, 9, 14];
    t.press_pos = [0, 10, 16];
    let [a, b, c] = [[0, 0], [0, 1], [0, 2]];
    let orders = [
        [a, b, c],
        [a, c, b],
        [b, a, c],
        [b, c, a],
        [c, a, b],
        [c, b, a],
    ];
    for off in orders {
        for on in orders {
            let mut owners = parking::Owners::default();
            for k in off {
                owners.unload(k, vec![t.clone()]);
            }
            assert!(!owners.insert(t.clone(), Some(a)));
            for k in &on[..2] {
                owners.loaded(*k);
                owners.loaded(*k);
                assert!(owners.take().is_empty());
            }
            owners.loaded(on[2]);
            owners.unload(on[0], vec![]);
            assert!(owners.take().is_empty());
            owners.loaded(on[0]);
            assert_eq!(owners.take().len(), 1);
            for k in on {
                owners.loaded(k);
            }
            assert!(owners.take().is_empty());
            assert!(owners.insert(t.clone(), None));
        }
    }
}

#[test]
fn negative_column_and_shared_storage_are_not_independent() {
    let mut t = sample();
    let mut owners = parking::Owners::default();
    assert!(owners.insert(t.clone(), Some([0, -1])));
    let mut other = t.clone();
    other.shape.controller = [2, 8, 0];
    other.press_pos = [2, 10, 2];
    other.inlet_pos = [2, 9, 0];
    other.route.target = [2, 9, 5];
    assert!(!owners.insert(other, Some([0, 0])));
    assert!(!t.local_writes(1, 1));
    assert!(t.local_writes(0, 1));
    t.route.target = [0, 9, 16];
    assert!(!t.local_writes(0, 1));
    t.press_pos = [0, 10, 16];
    assert!(!t.local_writes(0, 0));
}

#[test]
fn only_a_continuously_absent_controller_can_publish() {
    let mut t = sample();
    t.route.source = [0, 9, 1];
    t.route.target = [0, 9, 16];
    let home = [0, 0];
    let far = [0, 1];
    for (first, last, allowed) in [
        (home, home, true),
        (far, home, false),
        (home, far, false),
        (far, far, false),
    ] {
        let other = |k| if k == home { far } else { home };
        let mut owners = parking::Owners::default();
        owners.unload(first, vec![t.clone()]);
        owners.unload(other(first), vec![]);
        owners.loaded(other(last));
        assert!(owners.take().is_empty());
        owners.loaded(last);
        let (ticket, frozen, _) = owners.take().pop().unwrap();
        assert_eq!(frozen, allowed);
        let partial = ticket.project(19).unwrap();
        assert!(ticket.local_writes(partial.taken, partial.given));
        let delivered = ticket.project(43).unwrap();
        assert!(!ticket.local_writes(delivered.taken, delivered.given));
    }
}

#[test]
fn detached_end_keeps_inventory_only_at_controller() {
    let mut w = bridge::parity::long_belt_world(20, 96);
    let c = [0, 8, 0];
    w.install_belt_items(0, bridge::new_port(0));
    let inv = sample().belt;
    w.read_belt_items(0, c, inv.clone());
    w.column_unloaded(0, 0, 1);
    assert!(!w.dims[0].belts.contains_key(&c));
    assert!(w.column_belts(0, 0, 1).is_empty());
    assert!(w.column_belts(0, 0, 0)[0].1.saved_eq(&inv));
    w.column_loaded(0, 0, 1);
    for z in 16..20 {
        w.block_loaded(0, [0, 8, z], if z == 19 { 13 } else { 12 });
    }
    bridge::parity::transport_walk(&mut w);
    assert_eq!(w.dims[0].belts[&c].chain.len(), 20);
    assert!(w.column_belts(0, 0, 1).is_empty());
    assert!(w.column_belts(0, 0, 0)[0].1.saved_eq(&inv));
    bridge::forget_all();
}

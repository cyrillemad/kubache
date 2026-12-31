use super::super::shared::Supply;
use super::{Stand, pair};
use crate::{
    glue::factory::persist,
    platform::Tag,
    press_journal::{Feed, INPUT, OUTPUT, Window, forecast_shared},
};
use factory::{math::runtime::Tank, save::SavedLine};

fn setup(stock: u32, room: u32, tank: Tank, through: u64) -> (Stand, Vec<(Window, SavedLine)>) {
    let mut g = pair(room);
    let mut lanes = Vec::new();
    for t in &mut g.0 {
        t.input = INPUT.into();
        t.output = OUTPUT.into();
        t.belt.items[0].item = INPUT.into();
        t.supply = 0;
        let line = persist::to_saved(t.shape.controller, &t.belt.to_save());
        let Tag::Compound(tag) = t.metadata(&line).unwrap() else {
            panic!()
        };
        let Some(Tag::IntArray(fields)) = tag.get(&"line".into()) else {
            panic!()
        };
        lanes.push((
            Window {
                fields: fields.as_slice().try_into().unwrap(),
                tick: t.at,
                next_exit: t.next_exit,
                through,
            },
            line,
        ));
    }
    (Stand::connected(g, Supply { stock, tank }).unwrap(), lanes)
}

fn compare(
    stock: u32,
    room: u32,
    tank: Tank,
    reserve: u32,
    feeds: &[Feed],
    until: u64,
) -> (u64, u64, crate::press_journal::SharedForecast) {
    use std::time::Instant;
    let (mut reference, lanes) = setup(stock, room, tank, until);
    let start = Instant::now();
    let result = forecast_shared(&lanes, stock, tank, reserve, feeds).unwrap();
    let fast = start.elapsed().as_nanos() as u64;
    let mut left = reserve;
    let start = Instant::now();
    for f in feeds.iter().take(result.feeds_processed) {
        assert!(reference.run(f.tick));
        reference.refuel(&mut left, f.limit_mb);
    }
    assert!(reference.run(result.through));
    let slow = start.elapsed().as_nanos() as u64;
    assert_eq!(result.power_boundary, result.through < until);
    assert_eq!(
        feeds.iter().filter(|f| f.tick <= result.through).count(),
        result.feeds_processed
    );
    assert_eq!(result.reserve_mb, left);
    assert_eq!(
        reference.supply().unwrap(),
        Supply {
            stock: result.stock,
            tank: result.tank
        }
    );
    let view = reference.view().unwrap();
    assert_eq!(result.space, view.0[0].space);
    assert_eq!(result.lanes.len(), 2);
    assert_eq!(
        result.lanes.iter().map(|l| l.taken).sum::<u32>(),
        stock - result.stock
    );
    assert_eq!(
        result.lanes.iter().map(|l| l.given).sum::<u32>(),
        room - result.space
    );
    for (lane, t) in result.lanes.iter().zip(view.0) {
        assert_eq!(
            (
                lane.cooldown,
                lane.ticks,
                lane.running,
                lane.finished,
                lane.next_exit
            ),
            (
                t.cooldown,
                t.press.ticks,
                t.press.running,
                t.press.finished,
                t.next_exit
            )
        );
        assert_eq!(
            lane.pending,
            t.belt.items.len() != t.belt.to_save().items.len()
        );
        assert_eq!(lane.mode, t.press.mode.index());
        let mut actual = persist::to_inventory(&lane.line);
        let mut expected = t.belt.to_save();
        for i in actual.items.iter_mut().chain(&mut expected.items) {
            i.side_offset = 0.;
            i.angle = 0;
        }
        assert!(actual.saved_eq(&expected));
    }
    if result.power_boundary {
        assert!(reference.run(result.through + 1));
        assert_eq!(reference.supply().unwrap().tank.amount, 0);
    }
    (slow, fast, result)
}

#[test]
fn single_budget_dispatch_and_refuel_order() {
    let tank = Tank {
        amount: 3,
        rate: 0.25,
        debt: 0.125,
    };
    let feed = Feed {
        tick: 12,
        limit_mb: 50,
    };
    for (stock, room) in [(1, 1728), (40, 1), (40, 0), (500, 500)] {
        compare(stock, room, tank, 37, &[feed], 200);
    }
    let (_, lanes) = setup(40, 1, tank, 200);
    let late = Feed { tick: 13, ..feed };
    let r = forecast_shared(&lanes, 40, tank, 37, &[late]).unwrap();
    assert_eq!((r.through, r.reserve_mb, r.feeds_processed), (12, 37, 0));
    let r = forecast_shared(&lanes, 40, tank, 37, &[feed]).unwrap();
    assert_eq!((r.through, r.space, r.reserve_mb), (160, 0, 0));
    assert_eq!((r.lanes[0].given, r.lanes[1].given), (1, 0));
    assert!(forecast_shared(&lanes, 40, tank, 37, &[feed, feed]).is_none());
    let dup = [lanes[0].clone(), lanes[0].clone()];
    assert!(forecast_shared(&dup, 40, tank, 37, &[feed]).is_none());
    compare(
        100,
        100,
        Tank {
            amount: 1000,
            ..tank
        },
        250,
        &[feed],
        200,
    );
}

#[test]
#[ignore = "manual shared inventory benchmark"]
fn measure_shared_supply() {
    let mut samples = Vec::new();
    for _ in 0..7 {
        let (slow, fast, result) = compare(
            801,
            641,
            Tank {
                amount: 500,
                rate: 0.15,
                debt: 0.3125,
            },
            1500,
            &[
                Feed {
                    tick: 3000,
                    limit_mb: 1000,
                },
                Feed {
                    tick: 8500,
                    limit_mb: 1000,
                },
            ],
            12001,
        );
        assert_eq!(result.through, 12001);
        assert_eq!(result.feeds_processed, 2);
        assert_eq!(result.space, 0);
        assert_eq!(result.reserve_mb, 0);
        samples.push((slow, fast, result.steps));
    }
    let mut tick = samples.iter().map(|s| s.0).collect::<Vec<_>>();
    let mut graph = samples.iter().map(|s| s.1).collect::<Vec<_>>();
    tick.sort();
    graph.sort();
    println!(
        "shared ticks=12000 reference_ns={} graph_ns={} steps={}",
        tick[3], graph[3], samples[0].2
    );
}

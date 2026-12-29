use super::*;
use crate::math::Stroke;
fn batch(start: u64, n: u64) -> Batch {
    Batch::predict(
        Stroke {
            feed: start,
            capture: start + 12,
            release: start + 34,
            exit: start + 42,
        },
        5,
        2,
        0.2,
        8,
        n,
        n,
    )
    .unwrap()
}
fn line(b: &Batch, x: i32, stock: u64, space: u64) -> Line<'_> {
    Line {
        controller: [x, 0, 0],
        input: Port {
            pos: [0; 3],
            key: "iron",
            remaining: stock,
        },
        output: Port {
            pos: [9; 3],
            key: "sheet",
            remaining: space,
        },
        batch: b,
        fed: 1,
        delivered: 0,
    }
}
#[test]
fn shared_stock_and_shared_space_have_one_owner() {
    let b = batch(1, 100);
    let next = b.feed(1).unwrap();
    let tied = project(1, &[line(&b, 1, 1, 40), line(&b, 2, 1, 40)], None).unwrap();
    assert_eq!(
        (tied.through, tied.stop, tied.remaining[&[0; 3]]),
        (next - 1, Stop::Contention, 1)
    );
    let full = project(1, &[line(&b, 1, 99, 2), line(&b, 2, 99, 2)], None).unwrap();
    assert_eq!(
        (full.through, full.stop, full.remaining[&[9; 3]]),
        (43, Stop::Stock, 0)
    );
    let blocked = project(1, &[line(&b, 2, 99, 1), line(&b, 1, 99, 1)], None).unwrap();
    assert_eq!((blocked.through, blocked.stop), (42, Stop::Contention));
    assert!(blocked.lines.values().all(|d| d.given == 0));
}
#[test]
fn power_change_precedes_same_tick_delivery() {
    let b = batch(1, 100);
    let r = project(1, &[line(&b, 1, 99, 100)], Some(43)).unwrap();
    assert_eq!((r.through, r.stop), (42, Stop::Power));
    assert_eq!(r.lines[&[1, 0, 0]].given, 0);
    assert!(project(1, &[line(&b, 1, 99, 100)], Some(1)).is_none());
}
#[test]
fn reject_ambiguous_stocks_and_stale_phases() {
    let b = batch(1, 100);
    let a = || line(&b, 1, 99, 40);
    assert!(project(1, &[a(), a()], None).is_none());
    assert!(project(1, &[a(), line(&b, 2, 98, 40)], None).is_none());
    let mut other = line(&b, 2, 99, 40);
    other.output.key = "gear";
    assert!(project(1, &[a(), other], None).is_none());
    assert!(project(100, &[a()], None).is_none());
}
#[test]
fn staggered_clocks_match_event_walk_and_balance() {
    let a = batch(1, 100);
    let b = batch(4, 100);
    for stock in 1..36 {
        for space in 1..24 {
            let r = project(
                4,
                &[line(&a, 1, stock, space), line(&b, 2, stock, space)],
                None,
            )
            .unwrap();
            let (mut supply, mut room) = (stock, space);
            let mut f = [1, 1];
            let mut g = [0, 0];
            let mut t = 4;
            while supply > 0 && room > 0 {
                t += 1;
                for (i, batch) in [&a, &b].into_iter().enumerate() {
                    if batch.feed(f[i]) == Some(t) {
                        supply -= 1;
                        f[i] += 1;
                    }
                    if batch.attempt(g[i]) == Some(t) {
                        room -= 1;
                        g[i] += 1;
                    }
                }
            }
            assert_eq!(r.through, t);
            assert_eq!((r.remaining[&[0; 3]], r.remaining[&[9; 3]]), (supply, room));
            for (i, d) in r.lines.values().enumerate() {
                assert_eq!(
                    (d.taken, d.given, d.in_flight),
                    (f[i] - 1, g[i], f[i] - g[i])
                );
            }
            assert_eq!(
                stock + 2,
                supply + space - room + r.lines.values().map(|d| d.in_flight).sum::<u64>()
            );
        }
    }
}
#[test]
fn billion_items_without_tick_replay() {
    let n = 1_000_000_000;
    let b = batch(1, n);
    let r = project(1, &[line(&b, 1, n - 1, n)], None).unwrap();
    assert_eq!(Some(r.through), b.empty_at());
    assert_eq!(r.lines[&[1, 0, 0]].taken, n - 1);
}

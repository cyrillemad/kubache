use super::super::{Index, Link, Node, Pos, Snapshot};
use std::collections::BTreeSet;

fn line(c: Pos, pipe: Pos) -> Snapshot {
    let mut g = Snapshot::default();
    g.edges
        .insert((Node::Pipe(pipe), Node::Belt(c), Link::Fluid("fuel".into())));
    g
}

#[test]
fn ten_thousand_lines_one_local_edit() {
    let mut index = Index::default();
    for i in 0..10_000 {
        let c = [4 * i, 0, 0];
        index.insert(c, line(c, [4 * i, 2, 0]));
    }
    for _ in 0..50 {
        index.changed([4001, 2, 0]);
        index.flow_changed([4000, 2, 0]);
    }
    assert_eq!(index.pending, BTreeSet::from([[4000, 0, 0]]));
    assert!(index.regroup.is_empty());
    assert!(index.stale_stock.is_empty());
}

#[test]
fn last_consumer_cannot_reuse_a_budget_from_before_the_split() {
    let mut index = Index::default();
    let chest = [0; 3];
    let [a, b] = [[3, 0, 0], [6, 0, 0]];
    for c in [a, b] {
        let mut g = Snapshot::default();
        g.path(&[Node::Inventory(chest), Node::Belt(c)], "iron");
        index.insert(c, g);
    }
    index.flow_changed([0, 1, 0]);
    assert!(index.stale_stock.is_empty());
    index.external_transfer(chest);
    assert!(index.needs_stock(a) && index.needs_stock(b));
    index.sampled(a);
    index.sampled(b);
    index.remove(b);
    assert!(index.needs_stock(a));
    assert!(!index.needs_stock(b));
    index.sampled(a);
    assert!(!index.needs_stock(a));
    assert_eq!(index.pending, BTreeSet::from([a]));
}

#[test]
fn branch_merge_split_and_cancel_only_reach_local_dependencies() {
    let mut index = Index::default();
    let [a, b, other] = [0, 10, 20].map(|x| [x, 0, 0]);
    let pipe = [5, 0, 0];
    let far = [20, 2, 0];
    index.insert(a, line(a, pipe));
    index.insert(b, line(b, [7, 0, 0]));
    index.insert(other, line(other, far));
    let branch = [6, 0, 0];
    index.speed_changed(branch);
    assert!(index.pending.is_empty());
    index.changed(branch);
    index.changed(branch);
    assert_eq!(std::mem::take(&mut index.pending), BTreeSet::from([a, b]));
    index.insert(b, line(b, pipe));
    assert_eq!(index.component(Node::Belt(a)), BTreeSet::from([a, b]));
    index.speed_changed([7, 0, 0]);
    assert!(index.pending.is_empty());
    index.insert(b, line(b, [9, 0, 0]));
    assert_eq!(index.component(Node::Belt(a)), BTreeSet::from([a]));
    assert_eq!(index.regroup, BTreeSet::from([a]));
    index.changed(branch);
    assert_eq!(index.pending, BTreeSet::from([a]));
    index.remove(a);
    index.changed(branch);
    assert!(index.pending.is_empty());
    assert_eq!(index.watches[&far], BTreeSet::from([other]));
}

#[test]
fn failed_traces_remain_watchable_without_creating_a_shared_supply() {
    let mut index = Index::default();
    let p = [9, 3, 5];
    for x in 0..2 {
        let c = [x, 0, 0];
        let mut g = line(c, [x, 1, 0]);
        g.watch.insert(p);
        g.unknown.insert(Node::Belt(c));
        index.insert(c, g);
    }
    index.speed_changed(p);
    assert_eq!(index.pending.len(), 2);
    assert_eq!(index.component(Node::Belt([0; 3])).len(), 1);
    index.remove([0; 3]);
    index.remove([1, 0, 0]);
    assert!(index.watches.is_empty());
}

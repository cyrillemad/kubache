use super::*;
use create_engine::fluids::{Cell, Gate};
use create_engine::kinetics::Axis;

fn moving(data: &str) -> Site<'_> {
    let mut site = Site::parse(data);
    for b in site.0.values_mut() {
        b.rpm = -96.;
    }
    site
}

#[test]
fn reverse_slope_keeps_saved_cargo_and_stops_at_basin() {
    for x in [-12, 0, 45] {
        let text=format!("{x} 3 2 create:belt part=end facing=south slope=downward
{x} 4 1 create:belt part=middle facing=south slope=downward
{x} 5 0 create:belt part=start facing=south slope=downward _cargo=minecraft:flint@2.25,minecraft:flint@0.25
{x} 5 -1 create:basin");
        let lane = moving(&text).lane([x, 3, 2], FLINT);
        assert_eq!((lane.end, lane.capacity(), lane.ticks), ([x, 5, -1], 3, 15));
        assert_eq!(lane.due, [2, 12]);
    }
}

const SPLIT:&str="0 0 0 create:belt part=start facing=east slope=horizontal
1 0 0 create:belt part=end facing=east slope=horizontal
1 1 0 create:brass_tunnel _mode=0 _left=0 _right=1 _index=1 _targets=1,1,0,5,1,1,1,5 _held=minecraft:gravel _minecraft:gravel=1
1 1 1 create:brass_tunnel _mode=0 _left=1 _right=0
2 0 0 create:belt part=start facing=east slope=horizontal
3 0 0 create:belt part=end facing=east slope=horizontal
1 0 1 create:belt part=start facing=east slope=horizontal
2 0 1 create:belt part=end facing=east slope=horizontal";

#[test]
fn splits_account_for_held_item_once() {
    let site = moving(SPLIT);
    let mut feed = site.lane([0; 3], GRAVEL);
    let ([a, b], idx) = site.split(&mut feed, GRAVEL);
    assert_eq!((idx, a.end, b.end), (1, [4, 0, 0], [3, 0, 1]));
    assert_eq!(feed.due, [1]);
    assert!(a.due.is_empty() && b.due.is_empty());
}

#[test]
#[should_panic(expected = "invalid tunnel target")]
fn duplicate_tunnel_target() {
    let data = SPLIT.replace("1,1,1,5", "1,1,0,5");
    let site = moving(&data);
    site.split(&mut site.lane([0; 3], GRAVEL), GRAVEL);
}

#[test]
#[should_panic(expected = "broken belt")]
fn refuses_gap_inside_line() {
    moving("0 0 0 create:belt part=start facing=east slope=horizontal").lane([0; 3], ROCK);
}

#[test]
#[should_panic(expected = "opposing belts")]
fn refuses_backwards_handoff() {
    let mut site = moving(SPLIT);
    site.0.remove(&[1, 1, 0]);
    site.0.get_mut(&[2, 0, 0]).unwrap().rpm = 96.;
    site.lane([0; 3], ROCK);
}

#[test]
fn vault_is_bounded_by_controller_not_adjacency() {
    let site = Site::parse(
        "0 0 0 create:item_vault _root=0,0,0 _size=1 _length=2 _minecraft:cobblestone=16
1 0 0 create:item_vault _root=0,0,0 _size=1 _length=2 _minecraft:cobblestone=20
2 0 0 create:item_vault _root=2,0,0 _size=1 _length=1 _minecraft:cobblestone=42",
    );
    assert_eq!(site.storage([1, 0, 0]), ([0; 3], 36, 2560));
}

#[test]
#[should_panic]
fn incomplete_vault_is_not_empty_space() {
    Site::parse("0 0 0 create:item_vault _root=0,0,0 _size=1 _length=2").storage([0; 3]);
}

#[test]
#[should_panic(expected = "incompatible output")]
fn refuses_wrong_output_filter() {
    Site::parse("0 0 0 create:smart_chute powered=false _filter=minecraft:gravel")
        .validate_output([0; 3]);
}

#[test]
#[should_panic(expected = "unsupported stock")]
fn mixed_barrel_is_not_free_capacity() {
    Site::parse("0 0 0 minecraft:barrel _minecraft:gravel=64").0[&[0; 3]].only(&[PRODUCT]);
}

#[test]
fn connected_requires_matching_faces_power_and_open_valves() {
    let path = |pump, gate, rpm, mid| {
        let cells = BTreeMap::from([
            ([0, 0, 0], Cell::Tank),
            ([1, 0, 0], Cell::Pump(pump)),
            ([2, 0, 0], Cell::Axis(Axis::X, gate)),
            ([3, 0, 0], mid),
            ([4, 0, 0], Cell::Tank),
        ]);
        replay::connected(
            &cells,
            &BTreeMap::from([([1, 0, 0], rpm)]),
            &BTreeMap::from([([4, 0, 0], [4, -1, 0])]),
            [0; 3],
            [4, -1, 0],
        )
    };
    let pipe = Cell::Pipe(Dir::East.bit() | Dir::West.bit());
    assert!(path(Dir::East, Gate::Open, -96., pipe));
    assert!(!path(Dir::West, Gate::Open, -96., pipe));
    assert!(!path(Dir::East, Gate::Closed, -96., pipe));
    assert!(!path(Dir::East, Gate::Open, 0., pipe));
    assert!(!path(
        Dir::East,
        Gate::Open,
        96.,
        Cell::Pipe(Dir::East.bit())
    ));
    assert!(!path(Dir::East, Gate::Open, 96., Cell::Tank));
}

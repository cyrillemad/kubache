use super::super::tests::fixture;
use super::*;

#[test]
fn idle_pump_does_not_sever_a_route() {
    let (site, g) = fixture();
    let (mut l, tr, _) = plumbing(&site, &g);
    let initial = discover(&l, &tr).unwrap();
    assert_eq!(initial.len(), 2);
    assert_eq!(
        initial.iter().map(|d| d.pipes.len()).sum::<usize>(),
        tr.pipes.len()
    );
    assert_eq!(initial.iter().map(|d| d.tanks.len()).sum::<usize>(), 6);
    l.rpm.values_mut().for_each(|n| *n = 0.);
    assert_eq!(discover(&l, &tr).unwrap(), initial);
    assert!(fuel_pipes(&l, &tr).unwrap().contains(&g.pump));
}

#[test]
fn disconnected_lines_with_the_same_fluid_only_merge_through_a_shared_controller() {
    let (site, g) = fixture();
    let (mut l, mut tr, _) = plumbing(&site, &g);
    let p = [21, 0, 0];
    let q = step(p, Dir::East);
    let pipe = Cell::Axis(Axis::X, Gate::Open);
    tr.register(p, pipe, 0.);
    l.cells.insert(p, pipe);
    l.cells.insert(q, Cell::Tank);
    l.stock.insert(q, (Fluid::Lava, 0, 1000));
    let groups = discover(&l, &tr).unwrap();
    assert_eq!(groups.len(), 3);
    assert!(
        groups
            .iter()
            .any(|d| d.tanks == [q].into() && d.pipes == [p].into())
    );
    l.stock.remove(&q);
    l.aliases.insert(q, g.vat);
    let groups = discover(&l, &tr).unwrap();
    assert_eq!(groups.len(), 2);
    let joined = groups.iter().find(|d| d.pipes.contains(&p)).unwrap();
    assert_eq!(joined.tanks, [g.mix, g.vat, g.press].into());
    assert!(fuel_pipes(&l, &tr).is_some());
}

#[test]
fn aliases_must_resolve_to_one_known_tank() {
    let (site, g) = fixture();
    let (mut l, tr, _) = plumbing(&site, &g);
    l.aliases.insert(g.vat, [32, 0, 0]);
    assert!(discover(&l, &tr).is_none());
    l.aliases.insert(g.vat, g.mix);
    l.aliases.insert(g.mix, g.vat);
    assert!(discover(&l, &tr).is_none());
}

#[test]
fn a_shared_pipe_blocks_the_fuel_projection_even_when_closed() {
    let (site, g) = fixture();
    let (mut l, mut tr, _) = plumbing(&site, &g);
    let p = step(g.mix, Dir::West);
    let pipe = Cell::Axis(Axis::Y, Gate::Closed);
    tr.register(p, pipe, 0.);
    l.cells.insert(p, pipe);
    assert_eq!(discover(&l, &tr).unwrap().len(), 1);
    assert!(fuel_pipes(&l, &tr).is_none());
}

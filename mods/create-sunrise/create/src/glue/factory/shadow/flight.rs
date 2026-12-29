//! Loaded-only first-contact probe. Does not certify rest, pickup or ownership.
use crate::glue::{probe, server::ServerLevel};
use factory::{
    Pos,
    math::air::{Flight, Point, Segment},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Empty,
    Full,
    Unknown,
}

fn contact(p: Point, v: Point, mut read: impl FnMut(Pos) -> Cell) -> Option<(u64, Point, usize)> {
    let mut cells = BTreeMap::new();
    let mut at = |pos| *cells.entry(pos).or_insert_with(|| read(pos));
    // Probe horizon only. Exhaustion means unknown, never an assumed floor.
    let f = Flight::trace(p, v, 128, |a, b| {
        let mut lo = [0; 3];
        let mut hi = [0; 3];
        for i in 0..3 {
            let (left, right) = if i == 1 { (0., 0.25) } else { (0.125, 0.125) };
            let min = (a[i].min(b[i]) - left).floor();
            let max = (a[i].max(b[i]) + right).ceil() - 1.;
            if min <= i32::MIN as f64 || max >= i32::MAX as f64 || max - min > 4. {
                return Segment::Unknown;
            }
            lo[i] = min as i32;
            hi[i] = max as i32;
        }
        let mut floor = None;
        for y in (lo[1]..=hi[1]).rev() {
            let mut solid = 0;
            let mut total = 0;
            for x in lo[0]..=hi[0] {
                for z in lo[2]..=hi[2] {
                    total += 1;
                    match at([x, y, z]) {
                        Cell::Empty => {}
                        Cell::Full => solid += 1,
                        Cell::Unknown => return Segment::Unknown,
                    }
                }
            }
            if solid > 0 {
                let top = f64::from(y + 1);
                if solid != total || a[1] < top || b[1] >= top {
                    return Segment::Unknown;
                }
                floor = Some(top);
                break;
            }
        }
        match floor {
            None => Segment::Clear,
            Some(y) => Segment::Rest([b[0], y, b[2]]),
        }
    })?;
    Some((f.ticks(), f.landing, cells.len()))
}

pub(crate) fn observe(lv: &ServerLevel<'_>, p: Point, v: Point) {
    if !super::enabled() || !super::super::enabled() || !probe::on() {
        return;
    }
    let hit = contact(p, v, |pos| match lv.block_name(pos).as_deref() {
        Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air") => Cell::Empty,
        Some(
            "minecraft:stone"
            | "minecraft:cobblestone"
            | "minecraft:iron_block"
            | "minecraft:andesite",
        ) => Cell::Full,
        _ => Cell::Unknown,
    });
    if let Some((ticks, _, cells)) = hit {
        probe::count("factory.drop_contact", 1);
        probe::count("factory.drop_ticks", ticks);
        probe::count("factory.drop_cells", cells as u64);
    } else {
        probe::count("factory.drop_unknown", 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_once_per_cell_and_reject_edges_and_unknown_neighbours() {
        let mut seen = std::collections::BTreeSet::new();
        let (ticks, p, n) = contact([-0.5, 2., 0.5], [0.; 3], |pos| {
            assert!(seen.insert(pos));
            if pos[1] == 0 { Cell::Full } else { Cell::Empty }
        })
        .unwrap();
        assert_eq!(n, seen.len());
        assert_eq!(p, [-0.5, 1., 0.5]);
        assert_eq!(ticks, 7);
        for edge in [Cell::Empty, Cell::Unknown] {
            assert!(
                contact([16., 2., 0.5], [0.; 3], |[x, y, _]| {
                    if x == 16 {
                        edge
                    } else if y == 0 {
                        Cell::Full
                    } else {
                        Cell::Empty
                    }
                })
                .is_none()
            );
        }
    }
    #[test]
    fn wall_or_unknown_path_cannot_be_a_floor() {
        assert!(
            contact([0.5, 2., 0.5], [1., 0., 0.], |[x, _, _]| if x == 1 {
                Cell::Full
            } else {
                Cell::Empty
            })
            .is_none()
        );
        assert!(contact([0.5, 2., 0.5], [0.; 3], |_| Cell::Empty).is_none());
    }
}

//! Conservative visual prediction for complete tank and vault boxes. Irregular
//! clusters, unknown cells and multiple candidate controllers wait for the server.
use crate::kinetics::{Axis, Dir};
use crate::{tank, vault};
use std::collections::HashSet;

type Pos = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Tank,
    Vault(Axis),
}

#[derive(Debug)]
pub struct Form {
    pub origin: Pos,
    pub width: u8,
    pub length: u8,
    pub cells: Vec<Pos>,
}

impl Form {
    pub fn tank_shape(&self, p: Pos) -> tank::BlockShape {
        tank::BlockShape {
            top: p[1] == self.origin[1] + i32::from(self.length) - 1,
            bottom: p[1] == self.origin[1],
            shape: tank::Shape::of(
                true,
                self.width,
                p[0] - self.origin[0],
                p[2] - self.origin[2],
            ),
        }
    }
}

/// Walk only the connected component, never the surrounding volume. Stop as
/// soon as any dimension exceeds the legal size of one multiblock.
pub fn form(kind: Kind, start: Pos, mut matches: impl FnMut(Pos) -> Option<bool>) -> Option<Form> {
    let (along, a, b, max_width, max_length) = match kind {
        Kind::Tank => (1, 0, 2, tank::MAX_WIDTH, tank::MAX_HEIGHT),
        Kind::Vault(Axis::X) => (
            0,
            1,
            2,
            vault::MAX_WIDTH,
            vault::max_length(vault::MAX_WIDTH),
        ),
        Kind::Vault(Axis::Z) => (
            2,
            0,
            1,
            vault::MAX_WIDTH,
            vault::max_length(vault::MAX_WIDTH),
        ),
        Kind::Vault(Axis::Y) => return None,
    };
    let mut lo = start;
    let mut hi = start;
    let mut pending = vec![start];
    let mut seen = HashSet::new();
    let mut cells = Vec::new();
    while let Some(p) = pending.pop() {
        if !seen.insert(p) || !matches(p)? {
            continue;
        }
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
            if hi[i] - lo[i] >= (if i == along { max_length } else { max_width }) {
                return None;
            }
        }
        cells.push(p);
        for d in Dir::ALL {
            let o = d.offset();
            pending.push([p[0] + o[0], p[1] + o[1], p[2] + o[2]]);
        }
    }
    let width = hi[a] - lo[a] + 1;
    let length = hi[along] - lo[along] + 1;
    if width != hi[b] - lo[b] + 1
        || cells.len() != (width * width * length) as usize
        || matches!(kind, Kind::Vault(_)) && length > vault::max_length(width)
    {
        return None;
    }
    Some(Form {
        origin: lo,
        width: width as u8,
        length: length as u8,
        cells,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_boxes_match_the_real_controllers() {
        for width in 1..=3 {
            for axis in [Axis::X, Axis::Z, Axis::Y] {
                let mut tanks = tank::Tanks::default();
                let mut vaults = vault::Vaults::default();
                let origin = [-2, 64, 15];
                let mut blocks = HashSet::new();
                for i in 0..3 {
                    for j in 0..width {
                        for k in 0..width {
                            let p = vault::offset(origin, axis, i, j, k);
                            blocks.insert(p);
                            if axis == Axis::Y {
                                tanks.place(p);
                            } else {
                                vaults.placed(p, axis, false);
                                vaults.tick();
                            }
                        }
                    }
                }
                let kind = if axis == Axis::Y {
                    Kind::Tank
                } else {
                    Kind::Vault(axis)
                };
                let f = form(kind, origin, |p| Some(blocks.contains(&p))).unwrap();
                assert_eq!(f.origin, origin);
                for &p in &blocks {
                    if axis == Axis::Y {
                        assert_eq!(tanks.controller(p), Some(origin));
                        assert_eq!(tanks.block_shape(p), Some(f.tank_shape(p)));
                    } else {
                        assert_eq!(vaults.controller_of(p), Some(origin));
                        assert_eq!(vaults.parts[&p].large, f.width > 2);
                    }
                }
            }
        }
    }

    #[test]
    fn incomplete_or_oversized_neighbors_are_not_joined() {
        assert!(form(Kind::Tank, [0; 3], |p| (p[0] != 1).then_some(p == [0; 3])).is_none());
        assert!(
            form(Kind::Tank, [0; 3], |p| Some(
                [[0; 3], [1, 0, 0], [1, 0, 1]].contains(&p)
            ))
            .is_none()
        );
        assert!(
            form(Kind::Vault(Axis::Z), [0; 3], |[x, y, z]| Some(
                x == 0 && y == 0 && (0..4).contains(&z)
            ))
            .is_none()
        );
        let mut reads = 0;
        assert!(
            form(Kind::Tank, [0; 3], |_| {
                reads += 1;
                Some(true)
            })
            .is_none()
        );
        assert!(reads < 300);
    }
}

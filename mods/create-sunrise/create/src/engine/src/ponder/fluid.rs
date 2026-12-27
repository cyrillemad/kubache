//! Water and other fluids in a scene, meshed as vanilla's `LiquidBlockRenderer` meshes them: the
//! engine's scenes draw block models, and a fluid has none.

use super::geom::{Face, Pos, Selection, V3, v3};
use super::plumbing::liquid;
use super::world::{State, World};
use crate::tank::Fluid;

/// Which of a fluid's two sprites a face shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sprite {
    Still,
    Flow,
}

/// One face of a fluid: corners in order, each corner's place in the sprite, and its shade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidFace {
    pub fluid: Fluid,
    pub corners: [V3; 4],
    pub uv: [[f32; 2]; 4],
    pub sprite: Sprite,
    pub shade: f32,
}

/// Whether the block is a fluid and nothing else.
pub fn is_liquid(s: &State) -> bool {
    liquid(s).is_some()
}

/// The fluid a block holds, its amount in eighths and whether it falls.
fn held(s: &State) -> Option<(Fluid, f32, bool)> {
    if let Some((fluid, level)) = liquid(s) {
        return Some(match level {
            0 => (fluid, 8.0, false),
            1..=7 => (fluid, f32::from(8 - level), false),
            _ => (fluid, 8.0, true),
        });
    }
    (s.get("waterlogged") == Some("true")).then_some((Fluid::Water, 8.0, false))
}

struct View<'a, F> {
    world: &'a World,
    solid: &'a F,
    /// The fluid being meshed: another is no part of it.
    fluid: Fluid,
}

impl<F: Fn(&State) -> bool> View<'_, F> {
    fn water(&self, p: Pos) -> Option<(f32, bool)> {
        let (fluid, amount, falls) = held(self.world.state(p)?)?;
        (fluid == self.fluid).then_some((amount, falls))
    }
    fn own(&self, p: Pos) -> f32 {
        self.water(p).map_or(0.0, |(amount, _)| amount / 9.0)
    }
    fn solid(&self, p: Pos) -> bool {
        self.world.state(p).is_some_and(self.solid)
    }
    /// `LiquidBlockRenderer.getHeight`.
    fn height(&self, p: Pos) -> f32 {
        if self.water(p).is_some() {
            if self.water(p.above()).is_some() {
                1.0
            } else {
                self.own(p)
            }
        } else if self.solid(p) {
            -1.0
        } else {
            0.0
        }
    }
    /// `calculateAverageHeight`, for the corner between the ways `a` and `b`.
    fn corner(&self, p: Pos, a: Face, b: Face) -> f32 {
        let own = self.height(p);
        let [ha, hb] = [a, b].map(|f| self.height(p.relative(f, 1)));
        if own >= 1.0 || ha >= 1.0 || hb >= 1.0 {
            return 1.0;
        }
        let (mut sum, mut weight) = (0.0, 0.0);
        let mut add = |h: f32| {
            if h >= 0.8 {
                sum += h * 10.0;
                weight += 10.0;
            } else if h >= 0.0 {
                sum += h;
                weight += 1.0;
            }
        };
        if ha > 0.0 || hb > 0.0 {
            let h = self.height(p.relative(a, 1).relative(b, 1));
            if h >= 1.0 {
                return 1.0;
            }
            add(h);
        }
        [own, ha, hb].into_iter().for_each(&mut add);
        sum / weight
    }
    /// `FlowingFluid.getFlow`, its level part: x and z, not both zero where the water runs.
    fn flow(&self, p: Pos) -> [f64; 2] {
        let own = self.own(p);
        let mut flow = [0.0; 2];
        for face in [Face::North, Face::East, Face::South, Face::West] {
            let q = p.relative(face, 1);
            let there = self.own(q);
            let drop = if there > 0.0 {
                own - there
            } else if self.solid(q) {
                0.0
            } else {
                match self.own(q.below()) {
                    below if below > 0.0 => own - (below - 8.0 / 9.0),
                    _ => 0.0,
                }
            };
            let [x, _, z] = face.normal();
            flow[0] += f64::from(x) * f64::from(drop);
            flow[1] += f64::from(z) * f64::from(drop);
        }
        flow
    }
}

/// The fluids of `selection` as faces. `solid` tells which blocks fill their cube.
pub fn faces(
    world: &World,
    selection: &Selection,
    solid: &impl Fn(&State) -> bool,
) -> Vec<FluidFace> {
    let mut out = Vec::new();
    for p in selection.positions() {
        if let Some((fluid, ..)) = world.state(p).and_then(held) {
            let view = View {
                world,
                solid,
                fluid,
            };
            block(&view, p, &mut out);
        }
    }
    out
}

fn block<F: Fn(&State) -> bool>(view: &View<'_, F>, p: Pos, out: &mut Vec<FluidFace>) {
    use Face::{Down, East, North, South, West};
    let hidden = |f: Face| {
        let q = p.relative(f, 1);
        view.water(q).is_some() || view.solid(q)
    };
    let [ne, nw, se, sw] = [(North, East), (North, West), (South, East), (South, West)]
        .map(|(a, b)| view.corner(p, a, b));
    // Vanilla draws the top under a solid block too, unless the water reaches it.
    let full = [ne, nw, se, sw].iter().all(|&h| h >= 1.0);
    let covered = view.water(p.above()).is_some() || (full && view.solid(p.above()));
    let o = p.corner();
    let at = |x: f64, y: f32, z: f64| o + v3(x, f64::from(y), z);
    if !covered {
        let [fx, fz] = view.flow(p);
        let (sprite, uv) = if fx == 0.0 && fz == 0.0 {
            (
                Sprite::Still,
                [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            )
        } else {
            let angle = (fz.atan2(fx) - std::f64::consts::FRAC_PI_2) as f32;
            let (s, c) = (angle.sin() * 0.25, angle.cos() * 0.25);
            let uv = [
                [-c - s, -c + s],
                [-c + s, c + s],
                [c + s, c - s],
                [c - s, -c - s],
            ];
            (Sprite::Flow, uv.map(|[u, v]| [0.5 + u, 0.5 + v]))
        };
        let e = 0.001;
        out.push(FluidFace {
            fluid: view.fluid,
            corners: [
                at(0.0, nw - e, 0.0),
                at(0.0, sw - e, 1.0),
                at(1.0, se - e, 1.0),
                at(1.0, ne - e, 0.0),
            ],
            uv,
            sprite,
            shade: 1.0,
        });
    }
    let floor = if hidden(Down) { 0.0 } else { 0.001 };
    if !hidden(Down) {
        out.push(FluidFace {
            fluid: view.fluid,
            corners: [
                at(0.0, floor, 1.0),
                at(0.0, floor, 0.0),
                at(1.0, floor, 0.0),
                at(1.0, floor, 1.0),
            ],
            uv: [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            sprite: Sprite::Still,
            shade: 0.5,
        });
    }
    let e = 0.001;
    for (face, h, a, b) in [
        (North, [nw, ne], [0.0, e], [1.0, e]),
        (South, [se, sw], [1.0, 1.0 - e], [0.0, 1.0 - e]),
        (West, [sw, nw], [e, 1.0], [e, 0.0]),
        (East, [ne, se], [1.0 - e, 0.0], [1.0 - e, 1.0]),
    ] {
        if hidden(face) {
            continue;
        }
        let v = |h: f32| (1.0 - h) * 0.5;
        out.push(FluidFace {
            fluid: view.fluid,
            corners: [
                at(a[0], h[0], a[1]),
                at(b[0], h[1], b[1]),
                at(b[0], floor, b[1]),
                at(a[0], floor, a[1]),
            ],
            uv: [[0.0, v(h[0])], [0.5, v(h[1])], [0.5, 0.5], [0.0, 0.5]],
            sprite: Sprite::Flow,
            shade: if matches!(face, North | South) {
                0.8
            } else {
                0.6
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::geom::at;
    use super::super::world::tests::structure;
    use super::*;

    fn world(water: &[([i32; 3], u8)]) -> World {
        let blocks: Vec<_> = water
            .iter()
            .map(|(p, _)| (*p, "minecraft:water", None))
            .collect();
        let mut w = World::new(&structure(&blocks));
        for (p, level) in water {
            w.put(
                at(p[0], p[1], p[2]),
                State::of("minecraft:water").with("level", level),
            );
        }
        w
    }
    fn mesh(w: &World) -> Vec<FluidFace> {
        let [x, y, z] = w.size();
        faces(w, &Selection::corners(at(0, 0, 0), at(x, y, z)), &|s| {
            s.name == "a:stone"
        })
    }

    #[test]
    fn a_lone_source_is_still_and_open_on_six_sides() {
        let faces = mesh(&world(&[([0, 0, 0], 0)]));
        assert_eq!(faces.len(), 6);
        assert_eq!(faces[0].sprite, Sprite::Still);
        // Its own height ten times over against two empty neighbours.
        let want = f64::from(8.0f32 / 9.0 * 10.0 / 12.0) - 0.001;
        assert!((faces[0].corners[0].y - want).abs() < 1e-5);
    }

    #[test]
    fn water_joined_to_water_has_no_face_between() {
        assert_eq!(mesh(&world(&[([0, 0, 0], 0), ([1, 0, 0], 0)])).len(), 10);
    }

    #[test]
    fn running_water_shows_the_flow_and_sinks_away_from_its_source() {
        let faces = mesh(&world(&[([0, 0, 0], 0), ([1, 0, 0], 1), ([2, 0, 0], 2)]));
        let tops: Vec<_> = faces.iter().filter(|f| f.shade == 1.0).collect();
        assert_eq!(tops[1].sprite, Sprite::Flow);
        assert!(
            tops[1].corners[3].y < tops[1].corners[0].y,
            "lower to the east"
        );
        // Flowing east, the sprite's down runs along x.
        assert!((tops[1].uv[2][1] - tops[1].uv[1][1]).abs() > 0.4);
    }

    #[test]
    fn a_fall_fills_its_block_under_more_water() {
        let faces = mesh(&world(&[([0, 0, 0], 8), ([0, 1, 0], 8)]));
        let side = faces
            .iter()
            .filter(|f| f.shade == 0.8)
            .map(|f| f.corners[0].y);
        assert!(side.into_iter().any(|y| y == 1.0));
        assert_eq!(
            faces.iter().filter(|f| f.shade == 1.0).count(),
            1,
            "one top"
        );
    }

    #[test]
    fn a_waterlogged_block_holds_a_source() {
        let mut w = world(&[([0, 0, 0], 0)]);
        w.put(
            at(0, 0, 0),
            State::of("create:shaft").with("waterlogged", true),
        );
        assert_eq!(mesh(&w).len(), 6);
        w.put(
            at(0, 0, 0),
            State::of("create:shaft").with("waterlogged", false),
        );
        assert!(mesh(&w).is_empty());
    }
}

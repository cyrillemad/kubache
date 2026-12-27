//! Catnip's `Outliner`: boxes, lines and block clusters drawn as thin cuboids that stay while
//! they are shown and then fade.

use super::geom::{Aabb, Face, Mat, Pos, Selection, V3, v3};
use crate::kinetics::Axis;
use std::collections::{BTreeMap, BTreeSet};

/// `OutlineEntry.FADE_TICKS`.
const FADE_TICKS: i32 = 8;

/// What an outline is kept under: a slot drawn again is moved, not added.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    /// `new Object()`.
    Unique(u32),
    Name(String),
    /// A `Vec3`, by its bits.
    At([u64; 3]),
    /// The outline of a text window's selection.
    Text(usize),
}

impl From<V3> for Slot {
    fn from(v: V3) -> Slot {
        Slot::At([v.x, v.y, v.z].map(f64::to_bits))
    }
}
/// `AABB.equals`: boxes are the same slot by their corners.
impl From<super::geom::Aabb> for Slot {
    fn from(bb: super::geom::Aabb) -> Slot {
        Slot::Name(format!("{bb:?}"))
    }
}
impl From<&str> for Slot {
    fn from(s: &str) -> Slot {
        Slot::Name(s.to_owned())
    }
}
impl From<Pos> for Slot {
    fn from(p: Pos) -> Slot {
        p.corner().into()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Box { prev: Aabb, now: Aabb, target: Aabb },
    Line(V3, V3),
    Cluster(Vec<Pos>),
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    shape: Shape,
    ticks: i32,
    width: f32,
    color: u32,
}

/// One flat side of an outline: corners in order, `0xAARRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub corners: [V3; 4],
    pub color: u32,
}

/// `Outliner`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outliner {
    entries: BTreeMap<Slot, Entry>,
}

impl Outliner {
    fn entry(&mut self, slot: Slot, fresh: Shape, width: f32, color: u32) -> &mut Shape {
        let e = self.entries.entry(slot).or_insert_with(|| Entry {
            shape: fresh.clone(),
            ticks: 1,
            width,
            color,
        });
        if std::mem::discriminant(&e.shape) != std::mem::discriminant(&fresh) {
            e.shape = fresh;
        }
        (e.ticks, e.width, e.color) = (1, width, color);
        &mut e.shape
    }
    /// `chaseAABB`.
    pub fn chase_box(&mut self, slot: Slot, bb: Aabb, width: f32, color: u32) {
        let fresh = Shape::Box {
            prev: bb,
            now: bb,
            target: bb,
        };
        if let Shape::Box { target, .. } = self.entry(slot, fresh, width, color) {
            *target = bb;
        }
    }
    /// `showLine`.
    pub fn show_line(&mut self, slot: Slot, a: V3, b: V3, width: f32, color: u32) {
        *self.entry(slot, Shape::Line(a, b), width, color) = Shape::Line(a, b);
    }
    /// `Selection.makeOutline`: a box for a box, a cluster for a set.
    pub fn show_selection(&mut self, slot: Slot, s: &Selection, width: f32, color: u32) {
        let shape = match s {
            Selection::Simple(a, b) => {
                let bb = Aabb::new(a.corner(), b.offset(1, 1, 1).corner());
                Shape::Box {
                    prev: bb,
                    now: bb,
                    target: bb,
                }
            }
            Selection::Compound(set) => Shape::Cluster(set.iter().copied().collect()),
        };
        let kept = self.entry(slot, shape.clone(), width, color);
        *kept = shape;
    }
    /// `tickOutlines`.
    pub fn tick(&mut self) {
        self.entries.retain(|_, e| {
            e.ticks -= 1;
            if let Shape::Box { prev, now, target } = &mut e.shape {
                *prev = *now;
                *now = now.lerp(*target, 0.5);
            }
            e.ticks >= -FADE_TICKS
        });
    }
    /// `renderOutlines`, as quads in scene space.
    pub fn quads(&self, pt: f32) -> Vec<Quad> {
        let mut out = Vec::new();
        for e in self.entries.values() {
            let mut alpha = 1.0;
            if e.ticks < 0 {
                let fade = FADE_TICKS as f32;
                let before = e.ticks + 1;
                let last = if before >= 0 {
                    1.0
                } else {
                    1.0 + before as f32 / fade
                };
                let now = 1.0 + e.ticks as f32 / fade;
                alpha = (last + (now - last) * pt).powi(3);
                if alpha < 1.0 / 8.0 {
                    continue;
                }
            }
            let width = f64::from(alpha * e.width);
            let color = ((alpha * 255.0) as u32) << 24 | (e.color & 0xFF_FFFF);
            match &e.shape {
                Shape::Box { prev, now, .. } => {
                    let bb = prev.lerp(*now, f64::from(pt)).inflate(
                        1.0 / 128.0,
                        1.0 / 128.0,
                        1.0 / 128.0,
                    );
                    box_edges(bb, width, color, &mut out);
                }
                Shape::Line(a, b) => line(*a, *b, width, color, &mut out),
                Shape::Cluster(set) => {
                    for (axis, p) in cluster_edges(set) {
                        edge(p.corner(), axis, 1.0, width, color, &mut out);
                    }
                }
            }
        }
        out
    }
}

/// An `AABBOutline` of its own: the edges of `bb` where `transform` puts them.
pub fn box_outline(bb: Aabb, transform: Mat, width: f64, color: u32) -> Vec<Quad> {
    let mut out = Vec::new();
    box_edges(
        bb.inflate(1.0 / 128.0, 1.0 / 128.0, 1.0 / 128.0),
        width,
        color,
        &mut out,
    );
    for q in &mut out {
        q.corners = q.corners.map(|p| transform.point(p));
    }
    out
}

/// The twelve edges of `bb` (`AABBOutline.renderBoxEdges`).
fn box_edges(bb: Aabb, width: f64, color: u32, out: &mut Vec<Quad>) {
    let size = bb.max - bb.min;
    for (i, (axis, len)) in [(Axis::X, size.x), (Axis::Y, size.y), (Axis::Z, size.z)]
        .into_iter()
        .enumerate()
    {
        for corner in 0..4 {
            let mut far = [corner & 1 != 0, corner & 2 != 0].into_iter();
            let mut pick = |k: usize, lo: f64, hi: f64| {
                if k != i && far.next() == Some(true) {
                    hi
                } else {
                    lo
                }
            };
            let origin = v3(
                pick(0, bb.min.x, bb.max.x),
                pick(1, bb.min.y, bb.max.y),
                pick(2, bb.min.z, bb.max.z),
            );
            edge(origin, axis, len, width, color, out);
        }
    }
}

/// A cuboid `width` thick from `origin` along `axis` (`bufferCuboidLine`).
fn edge(origin: V3, axis: Axis, len: f64, width: f64, color: u32, out: &mut Vec<Quad>) {
    let h = width / 2.0;
    let mut to = origin;
    match axis {
        Axis::X => to.x += len,
        Axis::Y => to.y += len,
        Axis::Z => to.z += len,
    }
    cuboid(
        Mat::IDENTITY,
        Aabb {
            min: origin - v3(h, h, h),
            max: to + v3(h, h, h),
        },
        color,
        out,
    );
}

/// A line between any two points: a cuboid along the south axis, turned.
fn line(a: V3, b: V3, width: f64, color: u32, out: &mut Vec<Quad>) {
    let d = b - a;
    let flat = d.x.hypot(d.z);
    let m = Mat::IDENTITY
        .translate(a)
        .rotate(Axis::Y, d.x.atan2(d.z).to_degrees())
        .rotate(Axis::X, flat.atan2(d.y).to_degrees() - 90.0);
    let h = width / 2.0;
    let bb = Aabb {
        min: v3(-h, -h, -h),
        max: v3(h, h, flat.hypot(d.y) + h),
    };
    cuboid(m, bb, color, out);
}

/// A cuboid's six sides under `m`, each shaded by its own way as a block's sides are.
fn cuboid(m: Mat, bb: Aabb, color: u32, out: &mut Vec<Quad>) {
    let (a, b) = (bb.min, bb.max);
    for face in Face::ALL {
        let corners = match face {
            Face::Down => [
                v3(a.x, a.y, b.z),
                v3(a.x, a.y, a.z),
                v3(b.x, a.y, a.z),
                v3(b.x, a.y, b.z),
            ],
            Face::Up => [
                v3(a.x, b.y, a.z),
                v3(a.x, b.y, b.z),
                v3(b.x, b.y, b.z),
                v3(b.x, b.y, a.z),
            ],
            Face::North => [
                v3(b.x, b.y, a.z),
                v3(b.x, a.y, a.z),
                v3(a.x, a.y, a.z),
                v3(a.x, b.y, a.z),
            ],
            Face::South => [
                v3(a.x, b.y, b.z),
                v3(a.x, a.y, b.z),
                v3(b.x, a.y, b.z),
                v3(b.x, b.y, b.z),
            ],
            Face::West => [
                v3(a.x, b.y, a.z),
                v3(a.x, a.y, a.z),
                v3(a.x, a.y, b.z),
                v3(a.x, b.y, b.z),
            ],
            Face::East => [
                v3(b.x, b.y, b.z),
                v3(b.x, a.y, b.z),
                v3(b.x, a.y, a.z),
                v3(b.x, b.y, a.z),
            ],
        };
        let n = m.point(face.vector()) - m.point(V3::ZERO);
        let shade = n.x * n.x * 0.6 + n.y * n.y * (3.0 + n.y) / 4.0 + n.z * n.z * 0.8;
        let part = |sh: u32| ((f64::from(color >> sh & 0xFF) * shade) as u32).min(255) << sh;
        out.push(Quad {
            corners: corners.map(|c| m.point(c)),
            color: color & 0xFF00_0000 | part(16) | part(8) | part(0),
        });
    }
}

/// `Cluster.include`: an edge met an even number of times is inside the shape.
fn cluster_edges(set: &[Pos]) -> Vec<(Axis, Pos)> {
    let mut edges: BTreeSet<(u8, Pos)> = BTreeSet::new();
    for p in set {
        for (i, j) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            for (axis, at) in [
                (0, p.offset(0, i, j)),
                (1, p.offset(i, 0, j)),
                (2, p.offset(i, j, 0)),
            ] {
                if !edges.remove(&(axis, at)) {
                    edges.insert((axis, at));
                }
            }
        }
    }
    let axes = [Axis::X, Axis::Y, Axis::Z];
    edges
        .into_iter()
        .map(|(a, p)| (axes[usize::from(a)], p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::geom::at;
    use super::*;

    fn unit(o: &mut Outliner) {
        o.chase_box("a".into(), Aabb::of(at(0, 0, 0)), 1.0 / 16.0, 0xFF0000);
    }

    #[test]
    fn a_box_has_twelve_edges_of_six_sides() {
        let mut o = Outliner::default();
        unit(&mut o);
        assert_eq!(o.quads(0.0).len(), 72);
    }

    #[test]
    fn a_box_goes_half_of_the_way_to_its_target_each_tick() {
        let mut o = Outliner::default();
        unit(&mut o);
        o.chase_box("a".into(), Aabb::of(at(2, 0, 0)), 0.1, 0);
        o.tick();
        let Shape::Box { now, .. } = o.entries.values().next().unwrap().shape else {
            panic!("a box");
        };
        assert_eq!(now.min.x, 1.0);
    }

    #[test]
    fn an_outline_no_longer_shown_fades_and_goes() {
        let mut o = Outliner::default();
        unit(&mut o);
        o.tick();
        assert_eq!(o.quads(1.0)[0].color >> 24, 255);
        (0..5).for_each(|_| o.tick());
        assert!(o.quads(1.0).is_empty(), "too faint to draw");
        (0..4).for_each(|_| o.tick());
        assert!(o.entries.is_empty());
    }

    #[test]
    fn a_cluster_has_no_edges_between_its_blocks() {
        assert_eq!(cluster_edges(&[at(0, 0, 0)]).len(), 12);
        // Two blocks in a row: the four edges round the shared side go, 12 + 12 - 8.
        assert_eq!(cluster_edges(&[at(0, 0, 0), at(1, 0, 0)]).len(), 16);
    }

    #[test]
    fn a_line_reaches_both_ends() {
        let mut out = Vec::new();
        let (a, b) = (v3(1.0, 2.0, 3.0), v3(4.0, 6.0, 3.0));
        line(a, b, 0.0, 0, &mut out);
        let near = |p: V3| {
            out.iter().flat_map(|q| q.corners).any(|c| {
                let d = c - p;
                d.x.abs() + d.y.abs() + d.z.abs() < 1e-9
            })
        };
        assert!(near(a) && near(b));
    }

    #[test]
    fn the_outline_of_a_block_goes_where_its_section_went() {
        let bb = Aabb::new(v3(0.0, 0.0, 0.0), v3(1.0, 1.0, 1.0));
        let moved = Mat::IDENTITY.translate(v3(0.0, 5.0, 0.0));
        let lowest = |t: Mat| {
            let quads = box_outline(bb, t, 1.0 / 64.0, 0);
            let ys = quads.iter().flat_map(|q| q.corners).map(|c| c.y);
            ys.fold(f64::MAX, f64::min)
        };
        assert!((lowest(moved) - lowest(Mat::IDENTITY) - 5.0).abs() < 1e-9);
    }
}

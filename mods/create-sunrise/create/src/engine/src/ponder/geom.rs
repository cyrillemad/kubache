//! Positions, directions, boxes, selections and the transforms of a Ponder scene.

use crate::kinetics::Axis;
use std::collections::BTreeSet;
use std::ops::{Add, Mul, Sub};

/// `Vec3`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// `new Vec3(x, y, z)`.
pub const fn v3(x: f64, y: f64, z: f64) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub const ZERO: V3 = v3(0.0, 0.0, 0.0);
    /// `Vec3.add(x, y, z)`.
    pub fn add(self, x: f64, y: f64, z: f64) -> V3 {
        self + v3(x, y, z)
    }
    pub fn lerp(self, to: V3, t: f64) -> V3 {
        self + (to - self) * t
    }
    pub fn array(self) -> [f32; 3] {
        [self.x as f32, self.y as f32, self.z as f32]
    }
}
impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f64> for V3 {
    type Output = V3;
    fn mul(self, s: f64) -> V3 {
        v3(self.x * s, self.y * s, self.z * s)
    }
}

/// `Direction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Face {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Face {
    pub const ALL: [Face; 6] = [
        Face::Down,
        Face::Up,
        Face::North,
        Face::South,
        Face::West,
        Face::East,
    ];
    pub fn normal(self) -> [i32; 3] {
        match self {
            Face::Down => [0, -1, 0],
            Face::Up => [0, 1, 0],
            Face::North => [0, 0, -1],
            Face::South => [0, 0, 1],
            Face::West => [-1, 0, 0],
            Face::East => [1, 0, 0],
        }
    }
    /// `Vec3.atLowerCornerOf(getNormal())`.
    pub fn vector(self) -> V3 {
        let [x, y, z] = self.normal();
        v3(f64::from(x), f64::from(y), f64::from(z))
    }
    pub fn opposite(self) -> Face {
        match self {
            Face::Down => Face::Up,
            Face::Up => Face::Down,
            Face::North => Face::South,
            Face::South => Face::North,
            Face::West => Face::East,
            Face::East => Face::West,
        }
    }
    pub fn axis(self) -> Axis {
        match self {
            Face::Down | Face::Up => Axis::Y,
            Face::North | Face::South => Axis::Z,
            Face::West | Face::East => Axis::X,
        }
    }
    /// The name a block state uses.
    pub fn name(self) -> &'static str {
        match self {
            Face::Down => "down",
            Face::Up => "up",
            Face::North => "north",
            Face::South => "south",
            Face::West => "west",
            Face::East => "east",
        }
    }
}

/// `BlockPos`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

/// `new BlockPos(x, y, z)`.
pub const fn at(x: i32, y: i32, z: i32) -> Pos {
    Pos { x, y, z }
}

macro_rules! steps {
    ($($one:ident $many:ident $face:ident),*) => {$(
        pub fn $one(self) -> Pos { self.relative(Face::$face, 1) }
        pub fn $many(self, n: i32) -> Pos { self.relative(Face::$face, n) }
    )*};
}

impl Pos {
    pub fn relative(self, face: Face, n: i32) -> Pos {
        let [x, y, z] = face.normal();
        at(self.x + x * n, self.y + y * n, self.z + z * n)
    }
    steps!(above above_by Up, below below_by Down, north north_by North, south south_by South,
        west west_by West, east east_by East);
    pub fn offset(self, x: i32, y: i32, z: i32) -> Pos {
        at(self.x + x, self.y + y, self.z + z)
    }
    pub fn array(self) -> [i32; 3] {
        [self.x, self.y, self.z]
    }
    /// `Vec3.atLowerCornerOf`.
    pub fn corner(self) -> V3 {
        v3(f64::from(self.x), f64::from(self.y), f64::from(self.z))
    }
    /// `VecHelper.getCenterOf`.
    pub fn center(self) -> V3 {
        self.corner().add(0.5, 0.5, 0.5)
    }
}

/// `AABB`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: V3,
    pub max: V3,
}

impl Aabb {
    /// `new AABB(from, to)`.
    pub fn new(a: V3, b: V3) -> Aabb {
        Aabb {
            min: v3(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
            max: v3(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
        }
    }
    /// `new AABB(pos)`.
    pub fn of(pos: Pos) -> Aabb {
        Aabb::new(pos.corner(), pos.offset(1, 1, 1).corner())
    }
    pub fn inflate(self, x: f64, y: f64, z: f64) -> Aabb {
        Aabb {
            min: self.min - v3(x, y, z),
            max: self.max + v3(x, y, z),
        }
    }
    pub fn moved(self, x: f64, y: f64, z: f64) -> Aabb {
        Aabb {
            min: self.min.add(x, y, z),
            max: self.max.add(x, y, z),
        }
    }
    /// `expandTowards`.
    pub fn expand_towards(self, x: f64, y: f64, z: f64) -> Aabb {
        let grow = |lo: &mut f64, hi: &mut f64, d: f64| if d < 0.0 { *lo += d } else { *hi += d };
        let mut b = self;
        grow(&mut b.min.x, &mut b.max.x, x);
        grow(&mut b.min.y, &mut b.max.y, y);
        grow(&mut b.min.z, &mut b.max.z, z);
        b
    }
    /// `contract`: a negative amount takes from the low side, a positive one from the high side.
    pub fn contract(self, x: f64, y: f64, z: f64) -> Aabb {
        let cut = |lo: &mut f64, hi: &mut f64, d: f64| if d < 0.0 { *lo -= d } else { *hi -= d };
        let mut b = self;
        cut(&mut b.min.x, &mut b.max.x, x);
        cut(&mut b.min.y, &mut b.max.y, y);
        cut(&mut b.min.z, &mut b.max.z, z);
        b
    }
    /// Where the way from `a` to `b` first meets the box, 0 to 1.
    pub fn clip(self, a: V3, b: V3) -> Option<f64> {
        let d = b - a;
        let (mut near, mut far) = (0.0f64, 1.0f64);
        for (o, d, lo, hi) in [
            (a.x, d.x, self.min.x, self.max.x),
            (a.y, d.y, self.min.y, self.max.y),
            (a.z, d.z, self.min.z, self.max.z),
        ] {
            if d == 0.0 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (t0, t1) = ((lo - o) / d, (hi - o) / d);
            near = near.max(t0.min(t1));
            far = far.min(t0.max(t1));
        }
        (near <= far).then_some(near)
    }
    pub fn lerp(self, to: Aabb, t: f64) -> Aabb {
        Aabb {
            min: self.min.lerp(to.min, t),
            max: self.max.lerp(to.max, t),
        }
    }
}

/// `Selection`: a box, or any set of positions.
#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    Simple(Pos, Pos),
    Compound(BTreeSet<Pos>),
}

impl Selection {
    /// `BoundingBox.fromCorners`.
    pub fn corners(a: Pos, b: Pos) -> Selection {
        Selection::Simple(
            at(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
            at(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
        )
    }
    pub fn contains(&self, p: Pos) -> bool {
        match self {
            Selection::Simple(a, b) => {
                (a.x..=b.x).contains(&p.x)
                    && (a.y..=b.y).contains(&p.y)
                    && (a.z..=b.z).contains(&p.z)
            }
            Selection::Compound(set) => set.contains(&p),
        }
    }
    /// Every position, in one fixed order.
    pub fn positions(&self) -> Vec<Pos> {
        match self {
            Selection::Simple(a, b) => {
                let mut out = Vec::new();
                for x in a.x..=b.x {
                    for y in a.y..=b.y {
                        for z in a.z..=b.z {
                            out.push(at(x, y, z));
                        }
                    }
                }
                out
            }
            Selection::Compound(set) => set.iter().copied().collect(),
        }
    }
    fn set(&self) -> BTreeSet<Pos> {
        self.positions().into_iter().collect()
    }
    /// `add`.
    pub fn add(&self, other: impl AsRef<Selection>) -> Selection {
        let mut set = self.set();
        set.extend(other.as_ref().positions());
        Selection::Compound(set)
    }
    /// `substract`, spelled right.
    pub fn subtract(&self, other: impl AsRef<Selection>) -> Selection {
        let mut set = self.set();
        set.retain(|p| !other.as_ref().contains(*p));
        Selection::Compound(set)
    }
    /// `getCenter`: the box's middle, or the mean of the set's block centres.
    pub fn center(&self) -> V3 {
        match self {
            Selection::Simple(a, b) => a.corner().lerp(b.offset(1, 1, 1).corner(), 0.5),
            Selection::Compound(set) if set.is_empty() => V3::ZERO,
            Selection::Compound(set) => {
                let sum = set.iter().fold(V3::ZERO, |sum, p| sum + p.corner());
                (sum * (1.0 / set.len() as f64)).add(0.5, 0.5, 0.5)
            }
        }
    }
}

impl AsRef<Selection> for Selection {
    fn as_ref(&self) -> &Selection {
        self
    }
}

/// A row-major 3x4 transform, built as a `PoseStack` is: each step is applied inside the last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat(pub [[f64; 4]; 3]);

impl Mat {
    pub const IDENTITY: Mat = Mat([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);
    pub fn then(self, o: Mat) -> Mat {
        let mut out = [[0.0; 4]; 3];
        for (row, a) in out.iter_mut().zip(self.0) {
            for (c, v) in row.iter_mut().enumerate() {
                *v =
                    (0..3).map(|k| a[k] * o.0[k][c]).sum::<f64>() + if c == 3 { a[3] } else { 0.0 };
            }
        }
        Mat(out)
    }
    pub fn translate(self, v: V3) -> Mat {
        let mut m = Mat::IDENTITY;
        (m.0[0][3], m.0[1][3], m.0[2][3]) = (v.x, v.y, v.z);
        self.then(m)
    }
    pub fn scale(self, x: f64, y: f64, z: f64) -> Mat {
        let mut m = Mat::IDENTITY;
        (m.0[0][0], m.0[1][1], m.0[2][2]) = (x, y, z);
        self.then(m)
    }
    /// `mulPose(Axis.P.rotationDegrees(degrees))`.
    pub fn rotate(self, axis: Axis, degrees: f64) -> Mat {
        let (s, c) = degrees.to_radians().sin_cos();
        let mut m = Mat::IDENTITY;
        let (a, b) = match axis {
            Axis::X => (1, 2),
            Axis::Y => (2, 0),
            Axis::Z => (0, 1),
        };
        (m.0[a][a], m.0[a][b], m.0[b][a], m.0[b][b]) = (c, -s, s, c);
        self.then(m)
    }
    pub fn point(&self, p: V3) -> V3 {
        let row = |r: [f64; 4]| r[0] * p.x + r[1] * p.y + r[2] * p.z + r[3];
        v3(row(self.0[0]), row(self.0[1]), row(self.0[2]))
    }
    /// The transform that undoes this one; the 3x3 part must be a rotation times a scale of one
    /// size for every axis (a flipped axis is allowed).
    pub fn inverse(&self) -> Mat {
        let m = self.0;
        let size = m[0][0].powi(2) + m[1][0].powi(2) + m[2][0].powi(2);
        let mut out = Mat::IDENTITY;
        for r in 0..3 {
            for c in 0..3 {
                out.0[r][c] = m[c][r] / size;
            }
        }
        for r in 0..3 {
            out.0[r][3] = -(0..3).map(|c| out.0[r][c] * m[c][3]).sum::<f64>();
        }
        out
    }
    pub fn floats(&self) -> [[f32; 4]; 3] {
        self.0.map(|row| row.map(|v| v as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_and_a_set_have_the_centres_java_gives_them() {
        let cuboid = Selection::corners(at(4, 1, 3), at(2, 1, 1));
        assert_eq!(cuboid.center(), v3(3.5, 1.5, 2.5));
        let set = Selection::corners(at(0, 0, 0), at(0, 0, 0))
            .add(Selection::corners(at(2, 0, 0), at(3, 0, 0)));
        let c = set.center();
        assert!((c.x - (5.0 / 3.0 + 0.5)).abs() < 1e-9 && c.y == 0.5);
    }

    #[test]
    fn subtracting_leaves_the_rest() {
        let layer = Selection::corners(at(0, 0, 0), at(1, 0, 1));
        let left = layer.subtract(Selection::corners(at(1, 0, 0), at(5, 0, 0)));
        assert_eq!(left.positions(), [at(0, 0, 0), at(0, 0, 1), at(1, 0, 1)]);
    }

    #[test]
    fn an_axis_turn_goes_the_way_the_pose_stack_turns() {
        let near = |a: V3, b: V3| (a.x - b.x).abs() + (a.y - b.y).abs() + (a.z - b.z).abs() < 1e-9;
        let turn = |axis| Mat::IDENTITY.rotate(axis, 90.0);
        assert!(near(
            turn(Axis::X).point(v3(0.0, 1.0, 0.0)),
            v3(0.0, 0.0, 1.0)
        ));
        assert!(near(
            turn(Axis::Y).point(v3(0.0, 0.0, 1.0)),
            v3(1.0, 0.0, 0.0)
        ));
        assert!(near(
            turn(Axis::Z).point(v3(1.0, 0.0, 0.0)),
            v3(0.0, 1.0, 0.0)
        ));
    }

    #[test]
    fn an_inverse_brings_a_point_back() {
        let m = Mat::IDENTITY
            .translate(v3(3.0, -2.0, 8.0))
            .rotate(Axis::X, -35.0)
            .rotate(Axis::Y, 145.0)
            .scale(30.0, -30.0, 30.0)
            .translate(v3(-2.5, -1.0, -2.5));
        let p = v3(1.25, 4.0, -7.0);
        let q = m.inverse().point(m.point(p));
        assert!((p.x - q.x).abs() + (p.y - q.y).abs() + (p.z - q.z).abs() < 1e-9);
    }

    #[test]
    fn contract_takes_from_the_side_its_sign_names() {
        let b = Aabb::of(at(0, 0, 0)).contract(0.0, 0.75, -0.25);
        assert_eq!((b.min, b.max), (v3(0.0, 0.0, 0.25), v3(1.0, 0.25, 1.0)));
    }
}

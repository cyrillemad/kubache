//! Create's voxel shapes (`AllShapes.java`), as the content mod's `shapes` lists: boxes in block
//! units, rotated from the orientation Create writes them in, as its `VoxelShaper` does.

use create_engine::belt::{Part, Segment, Slope};
use create_engine::kinetics::Dir;
use create_engine::shapes::belt_shape;
use serde_json::{Value, json};

/// A box `[x0, y0, z0, x1, y1, z1]`: in Create's pixels in this file's `AllShapes` tables
/// (`units` turns them to block units), in block units in the belt's, which `belt_shape` gives.
pub type Px = [f64; 6];

/// `AllShapes.SIX_VOXEL_POLE`, for the Y axis.
pub const SIX_VOXEL_POLE: Px = [5., 0., 5., 11., 16., 11.];
/// `AllShapes.SMALL_GEAR_SHAPE` (with the pole).
pub const SMALL_GEAR: Px = [2., 6., 2., 14., 10., 14.];
/// `AllShapes.LARGE_GEAR_SHAPE` (with the pole).
pub const LARGE_GEAR: Px = [0., 6., 0., 16., 10., 16.];
/// `AllShapes.MOTOR_BLOCK`, facing up.
pub const MOTOR_BLOCK: Px = [3., 0., 3., 13., 14., 13.];
/// `AllShapes.GAUGE_SHAPE_UP`: the plate and the dial box on it.
pub const GAUGE: [Px; 2] = [[1., 0., 0., 15., 2., 16.], [2., 2., 1., 14., 14., 15.]];
/// `AllShapes.CRANK`, facing up.
pub const CRANK: [Px; 2] = [[5., 0., 5., 11., 6., 11.], [1., 3., 1., 15., 8., 15.]];

/// A Y-axis box turned to `axis` (`VoxelShaper.forAxis`).
fn to_axis(b: Px, axis: &str) -> Px {
    match axis {
        "x" => [b[1], b[0], b[2], b[4], b[3], b[5]],
        "z" => [b[0], b[2], b[1], b[3], b[5], b[4]],
        _ => b,
    }
}

/// An up-facing box turned to `facing` (`VoxelShaper.forDirectional`), about the block's centre.
fn to_facing(b: Px, facing: &str) -> Px {
    let turn = |p: [f64; 3]| -> [f64; 3] {
        let [x, y, z] = [p[0] - 8., p[1] - 8., p[2] - 8.];
        let r = match facing {
            "down" => [x, -y, -z],
            "north" => [x, z, -y],
            "south" => [x, -z, y],
            "east" => [y, -x, z],
            "west" => [-y, x, z],
            _ => [x, y, z],
        };
        [r[0] + 8., r[1] + 8., r[2] + 8.]
    };
    let (a, c) = (turn([b[0], b[1], b[2]]), turn([b[3], b[4], b[5]]));
    [
        a[0].min(c[0]),
        a[1].min(c[1]),
        a[2].min(c[2]),
        a[0].max(c[0]),
        a[1].max(c[1]),
        a[2].max(c[2]),
    ]
}

fn units(b: Px) -> Value {
    json!(b.map(|v| v / 16.0))
}

/// A constant shape for a block whose geometry has no state selector.
pub fn fixed(boxes: &[Px]) -> Value {
    json!({ "default": boxes.iter().map(|b| units(*b)).collect::<Vec<_>>() })
}

/// A `shapes` object selecting by `axis`.
pub fn by_axis(boxes: &[Px]) -> Value {
    let values: serde_json::Map<String, Value> = ["x", "y", "z"]
        .iter()
        .map(|a| {
            (
                a.to_string(),
                json!(
                    boxes
                        .iter()
                        .map(|b| units(to_axis(*b, a)))
                        .collect::<Vec<_>>()
                ),
            )
        })
        .collect();
    json!({ "property": "axis", "values": values })
}

/// A `shapes` object giving every value of `property` the same boxes.
pub fn by_property(property: &str, values: &[&str], boxes: &[Px]) -> Value {
    let list: Vec<Value> = boxes.iter().map(|b| units(*b)).collect();
    let values: serde_json::Map<String, Value> = values
        .iter()
        .map(|v| (v.to_string(), json!(list)))
        .collect();
    json!({ "property": property, "values": values })
}

/// A `shapes` object giving each value of `property` its own boxes.
pub fn by_property_values(property: &str, values: &[(&str, &[Px])]) -> Value {
    let values: serde_json::Map<String, Value> = values
        .iter()
        .map(|(v, boxes)| {
            let list: Vec<Value> = boxes.iter().map(|b| units(*b)).collect();
            (v.to_string(), json!(list))
        })
        .collect();
    json!({ "property": property, "values": values })
}

/// A `shapes` object selecting by `facing`, from the up-facing boxes.
pub fn by_facing(boxes: &[Px]) -> Value {
    let values: serde_json::Map<String, Value> = ["down", "up", "north", "south", "west", "east"]
        .iter()
        .map(|f| {
            (
                f.to_string(),
                json!(
                    boxes
                        .iter()
                        .map(|b| units(to_facing(*b, f)))
                        .collect::<Vec<_>>()
                ),
            )
        })
        .collect();
    json!({ "property": "facing", "values": values })
}

/// A box written facing north turned to the horizontal `facing` about the block's centre
/// (`VoxelShaper.forHorizontal(NORTH).get(facing)`).
fn turn(b: &Px, facing: &str) -> Px {
    let (x0, z0, x1, z1) = (b[0], b[2], b[3], b[5]);
    let (a, c) = match facing {
        "east" => ([16. - z0, x0], [16. - z1, x1]),
        "south" => ([16. - x0, 16. - z0], [16. - x1, 16. - z1]),
        "west" => ([z0, 16. - x0], [z1, 16. - x1]),
        _ => ([x0, z0], [x1, z1]),
    };
    [
        a[0].min(c[0]),
        b[1],
        a[1].min(c[1]),
        a[0].max(c[0]),
        b[4],
        a[1].max(c[1]),
    ]
}

/// A `shapes` object selecting by a horizontal `facing`, from boxes written facing north
/// (`VoxelShaper.forHorizontal(NORTH)`), turned about the block's centre.
pub fn by_horizontal(boxes: &[Px]) -> Value {
    let values: serde_json::Map<String, Value> = ["north", "south", "west", "east"]
        .iter()
        .map(|f| {
            (
                f.to_string(),
                json!(boxes.iter().map(|b| units(turn(b, f))).collect::<Vec<_>>()),
            )
        })
        .collect();
    json!({ "property": "facing", "values": values })
}

/// The intersection of two boxes (in one unit), if they overlap in a volume.
fn and(a: Px, b: Px) -> Option<Px> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].max(b[2]),
        a[3].min(b[3]),
        a[4].min(b[4]),
        a[5].min(b[5]),
    ];
    (r[0] < r[3] && r[1] < r[4] && r[2] < r[5]).then_some(r)
}

/// The same union in fewer boxes: boxes inside another dropped, and pairs that make one box
/// together joined.
fn simplify(mut boxes: Vec<Px>) -> Vec<Px> {
    let inside = |a: &Px, b: &Px| (0..3).all(|i| a[i] >= b[i] && a[i + 3] <= b[i + 3]);
    loop {
        let mut changed = false;
        'outer: for i in 0..boxes.len() {
            for j in 0..boxes.len() {
                if i == j {
                    continue;
                }
                let (a, b) = (boxes[i], boxes[j]);
                if inside(&a, &b) {
                    boxes.remove(i);
                    changed = true;
                    break 'outer;
                }
                // Equal on two axes and touching or overlapping on the third.
                for axis in 0..3 {
                    let same = (0..3)
                        .filter(|k| *k != axis)
                        .all(|k| a[k] == b[k] && a[k + 3] == b[k + 3]);
                    if same && a[axis] <= b[axis + 3] && b[axis] <= a[axis + 3] {
                        let mut m = a;
                        m[axis] = a[axis].min(b[axis]);
                        m[axis + 3] = a[axis + 3].max(b[axis + 3]);
                        boxes[i] = m;
                        boxes.remove(j);
                        changed = true;
                        break 'outer;
                    }
                }
            }
        }
        if !changed {
            return boxes;
        }
    }
}

/// Create's `BeltShapes`: a belt's outline (`getShape`: the belt's part and its casing) and its
/// collision (`getCollisionShape`: the outline cut at 19 px, `AllShapes.BELT_COLLISION_MASK`), as
/// `shapes` tables over `facing`, `slope`, `part` and `casing`. The boxes are the engine's
/// `belt_shape`, the one port of `BeltShapes`, in block units and joined into fewer boxes.
pub fn belt_shapes() -> (Value, Value) {
    let mut outline = serde_json::Map::new();
    let mut collision = serde_json::Map::new();
    let facings = [
        ("north", Dir::North),
        ("south", Dir::South),
        ("west", Dir::West),
        ("east", Dir::East),
    ];
    let slopes = [
        Slope::Horizontal,
        Slope::Upward,
        Slope::Downward,
        Slope::Vertical,
        Slope::Sideways,
    ];
    let parts = [Part::Start, Part::Middle, Part::End, Part::Pulley];
    for (facing_name, facing) in facings {
        for slope in slopes {
            for part in parts {
                for casing in [false, true] {
                    let boxes = simplify(belt_shape(
                        &Segment {
                            facing,
                            slope,
                            part,
                        },
                        casing,
                    ));
                    let cut = simplify(
                        boxes
                            .iter()
                            .filter_map(|b| and(*b, [0., 0., 0., 1., 19. / 16., 1.]))
                            .collect(),
                    );
                    let key = format!("{facing_name},{},{},{casing}", slope.name(), part.name());
                    assert!(boxes.len() <= 16, "belt {key}: {} boxes", boxes.len());
                    outline.insert(key.clone(), json!(boxes));
                    collision.insert(key, json!(cut));
                }
            }
        }
    }
    let table =
        |values| json!({ "properties": ["facing", "slope", "part", "casing"], "values": values });
    (table(outline), table(collision))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poles_turn_to_their_axis_and_motors_to_their_facing() {
        assert_eq!(to_axis(SIX_VOXEL_POLE, "x"), [0., 5., 5., 16., 11., 11.]);
        assert_eq!(to_axis(SIX_VOXEL_POLE, "z"), [5., 5., 0., 11., 11., 16.]);
        // A motor facing north has its body at the south end, open to the north.
        assert_eq!(to_facing(MOTOR_BLOCK, "north"), [3., 3., 2., 13., 13., 16.]);
        assert_eq!(to_facing(MOTOR_BLOCK, "east"), [0., 3., 3., 14., 13., 13.]);
        assert_eq!(to_facing(MOTOR_BLOCK, "down"), [3., 2., 3., 13., 16., 13.]);
        // A belt funnel facing north has its body to the south; facing east, to the west.
        let v = by_horizontal(&[[0., -5., 8., 16., 16., 14.]]);
        let east: Vec<f64> = serde_json::from_value(v["values"]["east"][0].clone()).unwrap();
        assert_eq!(east, [2. / 16., -5. / 16., 0., 8. / 16., 1., 1.]);
    }

    /// RAIL-BUGS-02: the ramps' outlines were empty, so a ramp could be neither aimed at nor
    /// broken (the "ghost" track). Every shape has Java's outline; a ramp has no collision.
    #[test]
    fn every_track_shape_can_be_aimed_at_and_a_ramp_is_walked_through() {
        let outlines = track_outlines();
        assert_eq!(outlines.len(), 19);
        for (shape, boxes) in &outlines {
            assert!(!boxes.is_empty(), "{shape} has no outline");
        }
        let get = |s: &str| outlines.iter().find(|(n, _)| *n == s).unwrap().1.clone();
        assert_eq!(get("zo"), [[-14., 0., 0., 30., 4., 16.]]);
        assert_eq!(get("xo"), [[0., 0., -14., 16., 4., 30.]]);
        for (shape, boxes) in track_collisions() {
            let ramp = matches!(shape, "an" | "as" | "ae" | "aw");
            assert_eq!(boxes.is_empty(), ramp, "{shape}");
        }
    }

    #[test]
    fn belts_take_create_shapes_by_facing_slope_part_and_casing() {
        let (outline, collision) = belt_shapes();
        let px = |t: &Value, key: &str| -> Vec<Px> {
            serde_json::from_value::<Vec<Px>>(t["values"][key].clone())
                .unwrap()
                .into_iter()
                .map(|b| b.map(|v| v * 16.0))
                .collect()
        };
        assert_eq!(
            px(&outline, "north,horizontal,middle,false"),
            [[1., 3., 0., 15., 13., 16.]]
        );
        assert_eq!(
            px(&outline, "east,horizontal,pulley,false"),
            [[0., 3., 1., 16., 13., 15.]]
        );
        // A flat belt in its casing is the casing's 11 px and the belt over it.
        let cased = px(&outline, "south,horizontal,middle,true");
        assert!(cased.contains(&[0., 0., 0., 16., 11., 16.]));
        // Descending south: low at the south end, high at the north, past the block both ways.
        let slope = px(&outline, "south,downward,middle,false");
        assert_eq!(slope.len(), 16);
        assert!(slope.contains(&[1., -5., 15., 15., 6., 16.]));
        assert!(slope.contains(&[1., 10., 0., 15., 21., 1.]));
        // Ascending north rises toward the north, as descending south does.
        let mut up = px(&outline, "north,upward,middle,false");
        up.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut down = slope.clone();
        down.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(up, down);
        // Collision is cut at 19 px.
        assert!(
            px(&collision, "south,downward,middle,false")
                .iter()
                .all(|b| b[4] <= 19.)
        );
        // Vertical: a panel across the facing's axis.
        assert_eq!(
            px(&outline, "south,vertical,middle,false"),
            [[1., 0., 3., 15., 16., 13.]]
        );
        assert_eq!(
            px(&outline, "west,vertical,pulley,false"),
            [[3., 0., 1., 13., 16., 15.]]
        );
        // Every state fits the declaration's 16 boxes.
        for v in outline["values"].as_object().unwrap().values() {
            assert!(!v.as_array().unwrap().is_empty() && v.as_array().unwrap().len() <= 16);
        }
    }
}

/// `VoxelShaper.forHorizontal(SOUTH).get(facing)`: boxes written facing south, turned to
/// `facing` (the north-written turn to the opposite side).
fn turn_from_south(boxes: &[Px], facing: &str) -> Vec<Px> {
    let opposite = match facing {
        "north" => "south",
        "east" => "west",
        "west" => "east",
        _ => "north",
    };
    boxes.iter().map(|b| turn(b, opposite)).collect()
}

/// `forHorizontal(NORTH).get(facing)`.
fn turn_from_north(boxes: &[Px], facing: &str) -> Vec<Px> {
    boxes.iter().map(|b| turn(b, facing)).collect()
}

/// Flat boxes (all from y 0 to 4 px, whole pixels in x and z) as one shape: the union of `add`
/// less `cut`, then `add_after`, as `Shapes.or` / `Shapes.join(.., ONLY_FIRST)` leave it, in
/// rows of whole pixels merged into as few boxes as `simplify` makes of them.
fn flat_shape(add: &[Px], cut: &[Px], add_after: &[Px]) -> Vec<Px> {
    const LO: i32 = -40;
    const HI: i32 = 56;
    let n = (HI - LO) as usize;
    let mut cells = vec![false; n * n];
    let mut paint = |b: &Px, on: bool| {
        for x in (b[0] as i32).max(LO)..(b[3] as i32).min(HI) {
            for z in (b[2] as i32).max(LO)..(b[5] as i32).min(HI) {
                cells[(x - LO) as usize * n + (z - LO) as usize] = on;
            }
        }
    };
    for b in add {
        paint(b, true);
    }
    for b in cut {
        paint(b, false);
    }
    for b in add_after {
        paint(b, true);
    }
    // Runs along z in each x column, then equal runs of neighbouring columns joined.
    let mut boxes: Vec<Px> = Vec::new();
    for x in 0..n {
        let mut z = 0;
        while z < n {
            if !cells[x * n + z] {
                z += 1;
                continue;
            }
            let start = z;
            while z < n && cells[x * n + z] {
                z += 1;
            }
            let (x0, z0, z1) = (
                (x as i32 + LO) as f64,
                (start as i32 + LO) as f64,
                (z as i32 + LO) as f64,
            );
            match boxes
                .iter_mut()
                .find(|b| b[3] == x0 && b[2] == z0 && b[5] == z1)
            {
                Some(b) => b[3] = x0 + 1.,
                None => boxes.push([x0, 0., z0, x0 + 1., 4., z1]),
            }
        }
    }
    simplify(boxes)
}

/// `TrackVoxelShapes.diagonal()`, facing south.
fn track_diagonal() -> Vec<Px> {
    let mut add = vec![[0., 0., 0., 16., 4., 16.]];
    for i in 0..6 {
        let off = f64::from((i + 1) * 2);
        add.push([off, 0., off, 16. + off, 4., 16. + off]);
        add.push([-off, 0., -off, 16. - off, 4., 16. - off]);
    }
    let (far, near) = (20., 8.);
    flat_shape(
        &add,
        &[
            [far, 0., far, 16. + far, 4., 16. + far],
            [-far, 0., -far, 16. - far, 4., 16. - far],
        ],
        &[
            [near, 0., near, 16. + near, 4., 16. + near],
            [-near, 0., -near, 16. - near, 4., 16. - near],
        ],
    )
}

/// `TrackVoxelShapes.ascending()`, facing south: a 4 px slab and six more, each 2 px up and on.
fn track_ascending() -> Vec<Px> {
    let mut boxes = vec![[-14., 0., 0., 30., 4., 4.]];
    for i in 0..6 {
        let off = f64::from((i + 1) * 2);
        boxes.push([-14., off, off, 30., 4. + off, 4. + off]);
    }
    boxes
}

/// `TrackBlock.getShape` (`getFullShape`, also its interaction shape) for each track shape, from
/// `AllShapes`' `TRACK_ORTHO` (`orthogonal()`, facing north), `TRACK_ASC`, `TRACK_DIAG` and
/// `TRACK_ORTHO_LONG` (`longOrthogonalZOffset()`), all three facing south, their crossings and
/// `TRACK_FALLBACK`. Crossings and diagonals are flat unions, merged.
pub fn track_outlines() -> Vec<(&'static str, Vec<Px>)> {
    let ortho = |f: &str| turn_from_north(&[[-14., 0., 0., 30., 4., 16.]], f);
    let asc = |f: &str| turn_from_south(&track_ascending(), f);
    let diag = |f: &str| turn_from_south(&track_diagonal(), f);
    let long = |f: &str| turn_from_south(&[[-14., 0., 0., 30., 4., 24.]], f);
    let union = |a: Vec<Px>, b: Vec<Px>| flat_shape(&[a, b].concat(), &[], &[]);
    // TRACK_CROSS_ORTHO_DIAG and TRACK_CROSS_DIAG_ORTHO, both `forHorizontal(SOUTH)`.
    let ortho_diag = union(diag("south"), ortho("east"));
    let diag_ortho = union(diag("south"), ortho("south"));
    vec![
        ("zo", ortho("south")),
        ("none", vec![[0., 0., 0., 16., 4., 16.]]),
        ("xo", ortho("east")),
        ("pd", diag("east")),
        ("nd", diag("south")),
        ("an", asc("north")),
        ("as", asc("south")),
        ("ae", asc("east")),
        ("aw", asc("west")),
        ("tn", long("north")),
        ("ts", long("south")),
        ("te", long("east")),
        ("tw", long("west")),
        ("cr_o", union(ortho("south"), ortho("east"))),
        ("cr_d", union(diag("south"), diag("east"))),
        ("cr_pdx", turn_from_south(&diag_ortho, "east")),
        ("cr_pdz", turn_from_south(&ortho_diag, "east")),
        ("cr_ndx", ortho_diag),
        ("cr_ndz", diag_ortho),
    ]
}

/// `TrackBlock.getCollisionShape`: `AllShapes.TRACK_COLLISION` (2 px), none on a slope.
pub fn track_collisions() -> Vec<(&'static str, Vec<Px>)> {
    track_outlines()
        .into_iter()
        .map(|(s, _)| {
            let boxes = if matches!(s, "an" | "as" | "ae" | "aw") {
                Vec::new()
            } else {
                vec![[0., 0., 0., 16., 2., 16.]]
            };
            (s, boxes)
        })
        .collect()
}

/// A `shapes` object over `shape` from [`track_outlines`] or [`track_collisions`].
pub fn track_table(values: &[(&'static str, Vec<Px>)]) -> Value {
    let refs: Vec<(&str, &[Px])> = values.iter().map(|(s, b)| (*s, b.as_slice())).collect();
    by_property_values("shape", &refs)
}

//! Bounded hand placement. Both sides expand the same two-click selection.
pub type Pos = [i32; 3];
pub const LIMIT: usize = 16;
pub const SIDE: i32 = 4;
pub const REACH: f64 = 7.0;
pub const COMBAT: u64 = 30;
pub const UNDO: u64 = 10;
pub const DELAY_MS: u64 = 500;
pub const LINE: u8 = 0;
pub const PLANE: u8 = 1;
pub const VOLUME: u8 = 2;
pub const DIAGONAL: u8 = 3;
pub const SHAPES: usize = 4;
pub const PATTERNS: usize = 3;
pub const SLOTS: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub axis: usize,
    pub shape: u8,
    pub pattern: u8,
    pub u: i32,
    pub v: i32,
    pub depth: i32,
    pub seed: u32,
}

pub fn axes(axis: usize) -> [usize; 2] {
    match axis {
        0 => [2, 1],
        1 => [0, 2],
        _ => [0, 1],
    }
}
/// Intersect the centre plane of the selected cells, independent of a second surface.
pub fn aim(anchor: Pos, axis: usize, eye: [f64; 3], ray: [f64; 3]) -> Option<[i32; 2]> {
    let t = (anchor[axis] as f64 + 0.5 - eye[axis]) / ray[axis];
    if !t.is_finite() || t <= 0.0 {
        return None;
    }
    Some(axes(axis).map(|i| {
        (eye[i] + t * ray[i] - anchor[i] as f64)
            .floor()
            .clamp(-3., 3.) as i32
    }))
}
/// Prefer the surface being extended when it passes through the anchor. In
/// open air, rank the intersections before clamping to the four-block limit.
/// A shallow ray should not stretch the floor to its limit when looking up.
pub fn auto_aim(
    anchor: Pos,
    current: usize,
    eye: [f64; 3],
    ray: [f64; 3],
    surface: Option<(Pos, usize)>,
) -> Option<(usize, [i32; 2])> {
    if let Some((at, axis)) = surface
        && axis < 3
        && at[axis] == anchor[axis]
        && (0..3).all(|i| at[i].abs_diff(anchor[i]) < SIDE as u32)
    {
        return Some((axis, axes(axis).map(|i| at[i] - anchor[i])));
    }
    let mut best = None;
    let mut score = f64::NEG_INFINITY;
    for axis in 0..3 {
        let t = (anchor[axis] as f64 + 0.5 - eye[axis]) / ray[axis];
        if !t.is_finite() || t <= 0. || ray[axis].abs() < 0.001 {
            continue;
        }
        let [a, b] = axes(axis);
        let distance = |i: usize| (eye[i] + t * ray[i] - anchor[i] as f64 - 0.5).abs();
        let overflow = (distance(a).max(distance(b)) - (SIDE as f64 - 0.5)).max(0.);
        // Favour a front-on plane. Keep an established floor on a shallow
        // downward look, and require a clear change of intent at a corner.
        let mut weight = ray[axis].abs() - overflow.min(4.) * 0.45;
        if axis == current {
            weight += if axis == 1 { 0.75 } else { 0.22 };
        }
        if axis == 1 && ray[1].abs() > 0.72 {
            weight += 0.35;
        }
        if weight > score {
            best = Some(axis);
            score = weight;
        }
    }
    let axis = best?;
    Some((axis, aim(anchor, axis, eye, ray)?))
}

/// Each unit edge is shared by up to four cubes. Opposite corners touch
/// along an edge on a diagonal. Adjacent corners form a flat, internal seam.
pub fn preview_edges(cells: &[(Pos, usize)]) -> impl Iterator<Item = (Pos, usize, bool)> {
    let mut edges = std::collections::BTreeMap::<(Pos, usize), u8>::new();
    for &(pos, _) in cells {
        for axis in 0..3 {
            let [a, b] = axes(axis);
            for corner in 0..4 {
                let mut from = pos;
                from[a] += corner & 1;
                from[b] += corner >> 1;
                *edges.entry((from, axis)).or_default() |= 1 << corner;
            }
        }
    }
    edges.into_iter().filter_map(|((from, axis), mask)| {
        let outer = match mask {
            0b1111 => return None,
            0b0011 | 0b1100 | 0b0101 | 0b1010 => false,
            _ => true,
        };
        Some((from, axis, outer))
    })
}

fn random(seed: u32, p: Pos) -> u32 {
    let mut x = seed;
    for v in p {
        x = x.wrapping_add(v as u32).wrapping_mul(0x85ebca6b);
        x ^= x >> 16;
    }
    x
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub size: [usize; 3],
    pub cells: Vec<(Pos, usize)>,
}
impl Selection {
    pub fn plan(self, n: usize) -> Option<Plan> {
        let Self {
            anchor,
            axis,
            shape,
            pattern,
            mut u,
            mut v,
            mut depth,
            seed,
        } = self;
        let valid = |x: i32| (1 - SIDE..SIDE).contains(&x);
        if n == 0
            || n > SLOTS
            || axis > 2
            || shape as usize >= SHAPES
            || pattern as usize >= PATTERNS
            || !valid(u)
            || !valid(v)
            || !valid(depth)
        {
            return None;
        }
        if shape == LINE {
            if u.abs() >= v.abs() { v = 0 } else { u = 0 }
        }
        if shape != VOLUME && shape != DIAGONAL {
            depth = 0
        }
        let diagonal = shape == DIAGONAL;
        let width = if diagonal {
            u.abs().max(v.abs()) + 1
        } else {
            u.abs() + 1
        };
        let height = if diagonal { 1 } else { v.abs() + 1 };
        let layers = (depth.abs() + 1).min(LIMIT as i32 / (width * height));
        let [a, b] = axes(axis);
        let mut cells = Vec::with_capacity((width * height * layers) as usize);
        for z in 0..layers {
            for y in 0..height {
                for x in 0..width {
                    let mut p = anchor;
                    let sign = |x: i32| if x < 0 { -1 } else { 1 };
                    p[a] = p[a].checked_add(x * sign(u))?;
                    p[b] = p[b].checked_add((if diagonal { x } else { y }) * sign(v))?;
                    p[axis] = p[axis].checked_add(z * sign(depth))?;
                    let index = match pattern {
                        0 => cells.len(),
                        1 => random(seed, p) as usize,
                        _ => (x + y + z) as usize,
                    } % n;
                    cells.push((p, index));
                }
            }
        }
        Some(Plan {
            size: [width as usize, height as usize, layers as usize],
            cells,
        })
    }
}
pub fn near(eye: [f64; 3], p: Pos) -> bool {
    (0..3)
        .map(|i| {
            ((p[i] as f64 - eye[i]).clamp(0., f64::INFINITY) + (eye[i] - p[i] as f64 - 1.).max(0.))
                .powi(2)
        })
        .sum::<f64>()
        <= REACH * REACH
}
pub fn overlaps(p: Pos, bounds: [[f64; 3]; 2], margin: f64) -> bool {
    (0..3)
        .all(|i| p[i] as f64 + 1. + margin > bounds[0][i] && (p[i] as f64) - margin < bounds[1][i])
}
/// Explicit set of ordinary, inert building materials: whole cubes whose default state is the one
/// a hand would place, or a pillar standing up. Never a container, a machine, ore, a falling or
/// decaying block, one that gives a signal, or one whose placement creates other blocks.
pub fn material(id: &str) -> bool {
    match id.split_once(':') {
        Some(("minecraft", name)) => vanilla(name),
        Some(("create", name)) => create(name),
        Some(("createdieselgenerators", name)) => name == "asphalt_block",
        _ => false,
    }
}
/// `name` without its copper age and wax.
fn unaged(name: &str) -> &str {
    let name = name.strip_prefix("waxed_").unwrap_or(name);
    ["exposed_", "weathered_", "oxidized_"]
        .iter()
        .find_map(|age| name.strip_prefix(age))
        .unwrap_or(name)
}
fn create(name: &str) -> bool {
    const ROCKS: [&str; 14] = [
        "asurine",
        "crimsite",
        "limestone",
        "ochrum",
        "scoria",
        "scorchia",
        "veridium",
        "tuff",
        "calcite",
        "granite",
        "andesite",
        "diorite",
        "deepslate",
        "dripstone",
    ];
    matches!(
        name,
        "andesite_casing"
            | "brass_casing"
            | "copper_casing"
            | "railway_casing"
            | "refined_radiance_casing"
            | "shadow_steel_casing"
            | "industrial_iron_block"
            | "weathered_iron_block"
            | "andesite_alloy_block"
            | "brass_block"
            | "zinc_block"
            | "raw_zinc_block"
            | "experience_block"
            | "cardboard_block"
            | "bound_cardboard_block"
            | "rose_quartz_block"
            | "rose_quartz_tiles"
            | "small_rose_quartz_tiles"
            | "tiled_glass"
            | "framed_glass"
            | "horizontal_framed_glass"
            | "vertical_framed_glass"
    ) || matches!(unaged(name), "copper_shingles" | "copper_tiles")
        || name.ends_with("_window")
        || ROCKS.iter().any(|rock| {
            name == *rock
                || name == format!("cut_{rock}")
                || name == format!("cut_{rock}_bricks")
                || name == format!("small_{rock}_bricks")
                || name == format!("polished_cut_{rock}")
                || name == format!("layered_{rock}")
                || name == format!("{rock}_pillar")
        })
}
fn vanilla(name: &str) -> bool {
    if [
        "_planks",
        "_concrete",
        "_terracotta",
        "_wool",
        "_stained_glass",
        "_log",
        "_wood",
        "_hyphae",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
    {
        return true;
    }
    // Coppers of every age but the plain block, whose id alone ends in `_block`.
    if matches!(
        unaged(name),
        "copper" | "cut_copper" | "chiseled_copper" | "copper_grate"
    ) {
        return true;
    }
    matches!(
        name,
        "stone"
            | "stone_bricks"
            | "cracked_stone_bricks"
            | "mossy_stone_bricks"
            | "chiseled_stone_bricks"
            | "smooth_stone"
            | "cobblestone"
            | "mossy_cobblestone"
            | "bricks"
            | "mud_bricks"
            | "packed_mud"
            | "dirt"
            | "coarse_dirt"
            | "rooted_dirt"
            | "grass_block"
            | "clay"
            | "terracotta"
            | "glass"
            | "tinted_glass"
            | "granite"
            | "andesite"
            | "diorite"
            | "polished_granite"
            | "polished_andesite"
            | "polished_diorite"
            | "calcite"
            | "tuff"
            | "polished_tuff"
            | "tuff_bricks"
            | "deepslate"
            | "cobbled_deepslate"
            | "polished_deepslate"
            | "deepslate_bricks"
            | "deepslate_tiles"
            | "sandstone"
            | "smooth_sandstone"
            | "cut_sandstone"
            | "red_sandstone"
            | "smooth_red_sandstone"
            | "cut_red_sandstone"
            | "prismarine"
            | "prismarine_bricks"
            | "dark_prismarine"
            | "sea_lantern"
            | "glowstone"
            | "quartz_block"
            | "quartz_bricks"
            | "smooth_quartz"
            | "netherrack"
            | "nether_bricks"
            | "red_nether_bricks"
            | "blackstone"
            | "polished_blackstone"
            | "polished_blackstone_bricks"
            | "basalt"
            | "smooth_basalt"
            | "end_stone"
            | "end_stone_bricks"
            | "purpur_block"
            | "obsidian"
            | "iron_block"
            | "gold_block"
            | "diamond_block"
            | "emerald_block"
            | "coal_block"
            | "lapis_block"
            | "copper_block"
            | "waxed_copper_block"
            | "bamboo_block"
            | "bamboo_mosaic"
            | "crimson_stem"
            | "warped_stem"
            | "chiseled_sandstone"
            | "chiseled_red_sandstone"
            | "chiseled_quartz_block"
            | "quartz_pillar"
            | "purpur_pillar"
            | "polished_basalt"
            | "chiseled_tuff"
            | "chiseled_tuff_bricks"
            | "chiseled_deepslate"
            | "cracked_deepslate_bricks"
            | "cracked_deepslate_tiles"
            | "dripstone_block"
            | "cracked_polished_blackstone_bricks"
            | "chiseled_polished_blackstone"
            | "gilded_blackstone"
            | "chiseled_nether_bricks"
            | "cracked_nether_bricks"
            | "crying_obsidian"
            | "resin_block"
            | "resin_bricks"
            | "chiseled_resin_bricks"
            | "sulfur"
            | "polished_sulfur"
            | "sulfur_bricks"
            | "chiseled_sulfur"
            | "cinnabar"
            | "polished_cinnabar"
            | "cinnabar_bricks"
            | "chiseled_cinnabar"
            | "bookshelf"
            | "snow_block"
            | "packed_ice"
            | "blue_ice"
            | "mud"
            | "soul_soil"
            | "soul_sand"
            | "podzol"
            | "mycelium"
            | "moss_block"
            | "pale_moss_block"
            | "crimson_nylium"
            | "warped_nylium"
            | "muddy_mangrove_roots"
            | "mangrove_roots"
            | "nether_wart_block"
            | "warped_wart_block"
            | "shroomlight"
            | "ochre_froglight"
            | "verdant_froglight"
            | "pearlescent_froglight"
            | "bone_block"
            | "hay_block"
            | "dried_kelp_block"
            | "honeycomb_block"
            | "melon"
            | "pumpkin"
            | "amethyst_block"
            | "dead_tube_coral_block"
            | "dead_brain_coral_block"
            | "dead_bubble_coral_block"
            | "dead_fire_coral_block"
            | "dead_horn_coral_block"
            | "netherite_block"
            | "raw_iron_block"
            | "raw_copper_block"
            | "raw_gold_block"
            | "stripped_bamboo_block"
            | "stripped_crimson_stem"
            | "stripped_warped_stem"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Selection {
        Selection {
            anchor: [3, 7, 4],
            axis: 2,
            shape: PLANE,
            pattern: 0,
            u: 3,
            v: 3,
            depth: 0,
            seed: 34,
        }
    }
    #[test]
    fn all_gestures_fit_in_four_and_never_duplicate() {
        for axis in 0..3 {
            for shape in 0..4 {
                for u in -3..4 {
                    for v in -3..4 {
                        for depth in -3..4 {
                            let s = Selection {
                                axis,
                                shape,
                                u,
                                v,
                                depth,
                                ..sample()
                            };
                            let p = s.plan(3).unwrap();
                            assert!((1..=16).contains(&p.cells.len()));
                            assert_eq!(p.cells[0].0, s.anchor);
                            for (j, (at, k)) in p.cells.iter().enumerate() {
                                assert!(*k < 3);
                                assert!((0..3).all(|i| at[i].abs_diff(s.anchor[i]) <= 3));
                                assert!(!p.cells[..j].iter().any(|c| c.0 == *at));
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn alternating_rows_and_diagonal() {
        let s = sample();
        assert_eq!(s.plan(2).unwrap().cells[4].1, 0);
        assert_eq!(Selection { pattern: 2, ..s }.plan(2).unwrap().cells[4].1, 1);
        assert_eq!(
            Selection {
                shape: DIAGONAL,
                v: -3,
                depth: 3,
                ..s
            }
            .plan(1)
            .unwrap()
            .cells[15]
                .0,
            [6, 4, 7]
        );
    }
    #[test]
    fn random_does_not_shift_when_resized() {
        let s = Selection {
            pattern: 1,
            ..sample()
        };
        let a = s.plan(7).unwrap();
        assert!(
            Selection { u: 1, ..s }
                .plan(7)
                .unwrap()
                .cells
                .iter()
                .all(|c| a.cells.contains(c))
        )
    }
    #[test]
    fn reach_is_to_nearest_cube() {
        let eye = [14., 7., 4.];
        let s = sample();
        assert!(!near(eye, s.anchor));
        assert!(s.plan(1).unwrap().cells.iter().any(|c| near(eye, c.0)));
        assert!(!near([14.01, 7., 4.], [6, 7, 4]));
    }
    #[test]
    fn invalid_packets_are_not_clamped() {
        for x in [4, -4, i32::MIN, i32::MAX] {
            assert!(Selection { v: x, ..sample() }.plan(2).is_none())
        }
        assert!(sample().plan(10).is_none());
        assert!(
            Selection {
                axis: 3,
                ..sample()
            }
            .plan(2)
            .is_none()
        );
    }
    #[test]
    fn auto_orientation_tracks_surfaces_and_keeps_the_plane_near_a_corner() {
        let a = [0, 0, 0];
        let eye = [0.5, 1.62, -3.5];
        let floor = auto_aim(a, 2, eye, [0., -0.35, 0.94], Some(([2, 0, 3], 1)));
        assert_eq!(floor, Some((1, [2, 3])));
        assert_eq!(auto_aim(a, 1, eye, [0., 0.25, 1.], None), Some((2, [0, 2])));
        assert_eq!(auto_aim(a, 2, eye, [0., -0.9, 0.44], None).unwrap().0, 1);
        assert_eq!(auto_aim(a, 1, eye, [0., -0.27, 0.96], None).unwrap().0, 1);
        let corner = [-2.5, 1.62, -2.5];
        for current in [0, 2] {
            assert_eq!(
                auto_aim(a, current, corner, [0.71, 0., 0.70], None)
                    .unwrap()
                    .0,
                current
            );
        }
        assert_eq!(auto_aim(a, 2, eye, [0., 0., -1.], None), None);
    }
    #[test]
    fn preview_separates_the_outer_rim_from_seams_and_skips_buried_edges() {
        let plan = sample().plan(1).unwrap();
        assert_eq!(preview_edges(&plan.cells).filter(|e| e.2).count(), 36);
        let cube = Selection {
            shape: VOLUME,
            u: 1,
            v: 1,
            depth: 1,
            ..sample()
        }
        .plan(1)
        .unwrap();
        assert_eq!(preview_edges(&cube.cells).count(), 48);
        assert_eq!(preview_edges(&cube.cells).filter(|e| e.2).count(), 24);
        let diagonal = [([0, 0, 0], 0), ([1, 1, 0], 0)];
        assert_eq!(preview_edges(&diagonal).filter(|e| e.2).count(), 23);
    }
    #[test]
    fn plain_blocks_only() {
        for id in [
            "minecraft:shulker_box",
            "minecraft:red_shulker_box",
            "minecraft:chest",
            "minecraft:tnt",
            "create:brass_funnel",
            "minecraft:sand",
            "minecraft:redstone_block",
            "minecraft:oak_leaves",
            "minecraft:copper_bulb",
            "minecraft:oxidized_copper_chest",
            "create:rose_quartz_lamp",
            "create:oak_window_pane",
            "create:fluid_tank",
            "createdieselgenerators:diesel_engine",
            "createdieselgenerators:asphalt_slab",
        ] {
            assert!(!material(id), "{id}")
        }
        for id in [
            "minecraft:oak_planks",
            "minecraft:dirt",
            "minecraft:copper_block",
            "minecraft:waxed_copper_block",
            "minecraft:cut_copper",
            "minecraft:waxed_oxidized_cut_copper",
            "minecraft:exposed_copper",
            "minecraft:chiseled_sandstone",
            "create:andesite_casing",
            "create:brass_block",
            "create:layered_tuff",
            "create:limestone_pillar",
            "create:waxed_weathered_copper_tiles",
            "create:oak_window",
            "createdieselgenerators:asphalt_block",
        ] {
            assert!(material(id), "{id}")
        }
    }
}

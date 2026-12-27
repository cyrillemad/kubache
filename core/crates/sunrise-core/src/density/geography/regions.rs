//! Regional terrain. Spatial bins only enumerate sources. A source can affect
//! any neighbour and fades away before the search radius, never at a bin edge.
use super::{Column, SEA, blend, drainage, hash, mix, noise, ramp, signed, strip};

fn kind(key: u64, starter: bool) -> u8 {
    if starter {
        return 0;
    }
    match mix(key ^ 0x3991) % 100 {
        0..=3 => 1,   // open ocean
        4..=6 => 2,   // remote island
        7..=11 => 3,  // volcanic arc
        12..=19 => 4, // drowned shelf
        20..=27 => 5, // inland sea
        28..=39 => 6, // rift
        40..=45 => 7, // supercontinent
        46..=60 => 8, // peninsulas
        _ => 0,       // continental belt
    }
}

fn rotate(x: f64, z: f64, key: u64) -> (f64, f64) {
    let (sin, cos) = (signed(mix(key)) * std::f64::consts::PI).sin_cos();
    (x * cos + z * sin, z * cos - x * sin)
}

// The shoulders can expand on just one side. The southern lobe can turn,
// taper to a point or grow a second block of crust across an isthmus.
fn craton(key: u64, u: f64, v: f64) -> f64 {
    let r = |n| signed(mix(key ^ n));
    let tilt = r(44) * 0.56;
    let u = u - tilt * v * v.clamp(-1.3, 1.3);
    let top = [r(45) * 0.3, -0.48, 0.86 + 0.22 * r(46)];
    let foot = [r(47) * 0.36, 1.05 + 0.28 * r(48), 0.26 + 0.16 * r(49)];
    let mode = mix(key ^ 91) % 7;
    let mut d = match mode {
        // Long oval or curved, nearly parallel shores.
        0 => 0.73 - (u * 1.17).hypot(v * 0.44),
        1 => strip(u, v, [-0.22, -1.0, 0.46], [0.24, 1.1, 0.52]),
        // Broad north, one projecting shoulder, tapered southern tip.
        2 => strip(u, v, top, foot).max(strip(u, v, top, [-0.91, -0.58, 0.52])),
        // Twin cores, with a variable land bridge.
        3 => strip(u, v, top, [0.15, 0.18, 0.19 + 0.1 * r(23)]).max(strip(
            u,
            v,
            [0.15, 0.18, 0.20],
            [0.65, 0.84, 0.68],
        )),
        // Inland gulf, sometimes cut off by the rim.
        4 => (1.10 - u.hypot(0.88 * v)).min((u - 0.62).hypot(v * 1.23) - 0.62),
        5 => strip(u, v, [-0.97, -0.69, 0.49], [0.23, -0.37, 0.75]).max(strip(
            u,
            v,
            [0.23, -0.37, 0.75],
            [-0.52, 1.2, 0.29],
        )),
        _ => strip(u, v, top, foot).max(0.87 - (u * 0.86).hypot(v * 1.02)),
    };
    for j in 0..(mix(key ^ 102) % 4) {
        let a = 110 + 6 * j;
        let side = r(a).signum();
        let root = [0.26 * side, r(a + 1) * 0.67, 0.28 + 0.13 * r(a + 2)];
        let tip = [
            side * (1.08 + 0.47 * r(a + 3)),
            root[1] + 0.92 * r(a + 4),
            0.17 + 0.115 * r(a + 5),
        ];
        d = d.max(strip(u, v, root, tip));
    }
    if r(151) > -0.28 {
        let side = r(152).signum();
        let bay = strip(
            u,
            v,
            [side * 0.45, r(153) * 0.69, 0.23 + 0.09 * r(154)],
            [side * 1.55, r(155) * 0.75, 0.12],
        );
        d = d.min(-bay);
    }
    d
}

struct Province {
    id: u8,
    ocean: f64,
    shelf: f64,
    arc: f64,
    peninsula: f64,
    extra: f64,
    basin: f64,
    rift: f64,
}

fn province(seed: u64, x: f64, z: f64) -> Province {
    const P: f64 = 9750.0;
    let (x, z) = rotate(x, z, seed ^ 457);
    let (i, j) = ((x / P).round() as i64, (z / P).round() as i64);
    let mut p = Province {
        id: 0,
        ocean: 0.0,
        shelf: 0.0,
        arc: 0.0,
        peninsula: 0.0,
        extra: -4000.0,
        basin: 4000.0,
        rift: 4000.0,
    };
    let mut nearest = f64::INFINITY;
    for a in i - 2..=i + 2 {
        for b in j - 2..=j + 2 {
            let key = hash(seed ^ 0x7632, a, b);
            let r = |id| signed(mix(key ^ id));
            let home = a == 0 && b == 0;
            let jitter = if home { 0.0 } else { 0.445 };
            let dx = x - P * (a as f64 + jitter * r(1));
            let dz = z - P * (b as f64 + jitter * r(2));
            let distance = (dx * dx + dz * dz).sqrt();
            let kind = kind(key, home);
            if distance < nearest {
                nearest = distance;
                p.id = kind;
            }
            if kind == 0 || distance > P {
                continue;
            }
            let (u, v) = rotate(dx, dz, key ^ 5);
            let bend = u + (0.13 + 0.34 * r(101)) * v * (v / 5400.0).clamp(-1.0, 1.0);
            let elongation = 0.72 + 0.18 * r(102);
            let d = (bend * elongation).hypot(v / elongation);
            let w = ramp(P, 6500.0, distance) * ramp(8630.0, 2380.0, d);
            // Long distances here represent a lack of continental crust;
            // the regular land sources below are independent of these centres.
            match kind {
                1 | 2 => {
                    p.ocean = p.ocean.max(w);
                    if kind == 2 && distance < 3700.0 {
                        let s = 340.0 + 164.0 * r(12);
                        p.extra = p.extra.max(craton(key, u / s, v / s) * s);
                    }
                }
                3 => {
                    p.arc = p.arc.max(w);
                    let arc = 420.0 - (u - 0.000088 * v * v + 800.0).abs();
                    p.extra = p.extra.max(arc.min(4510.0 - v.abs()));
                }
                4 => p.shelf = p.shelf.max(w),
                5 => {
                    let sea = strip(u, v, [-2330.0, -470.0, 1160.0], [1470.0, 710.0, 1740.0]);
                    let passage = strip(
                        u,
                        v,
                        [1190.0, 820.0, 440.0],
                        [4930.0, 2070.0 * r(13), 240.0],
                    );
                    p.basin = p.basin.min(-sea.max(passage));
                    p.extra = p.extra.max(3560.0 - (u * 0.82).hypot(v));
                }
                6 => {
                    let spine = u - 840.0 * (v / 2110.0).sin();
                    p.rift = p
                        .rift
                        .min((spine.abs() - 460.0 - 300.0 * r(33)).max(v.abs() - 4550.0));
                    p.extra = p.extra.max(3210.0 - (u * 1.13).hypot(v * 0.8));
                }
                7 => {
                    let s = 3650.0 + 630.0 * r(47);
                    let arm = strip(u, v, [-2310.0, -600.0, 1950.0], [1930.0, 750.0, 2130.0]);
                    p.extra = p
                        .extra
                        .max((craton(key, u / s, v / s) * s).min(P - distance - 2550.0))
                        .max(arm);
                }
                8 => p.peninsula = p.peninsula.max(w),
                _ => {}
            }
        }
    }
    p
}

// A separate broad field divides groups of continents. Estimate distance to
// its zero contour in world blocks, so the water gap stays wide even where
// the field changes quickly. Low gradients open into broader seas.
fn ocean_divide(seed: u64, x: f64, z: f64) -> f64 {
    let field =
        |x: f64, z: f64| noise(seed ^ 311, x, z, 9300.0) + 0.45 * noise(seed ^ 312, z, x, 5570.0);
    let v = field(x, z);
    let span = 720.0;
    let dx = field(x + span, z) - field(x - span, z);
    let dz = field(x, z + span) - field(x, z - span);
    let gradient = dx.hypot(dz) / (2.0 * span);
    let distance = v.abs() / gradient.max(0.000105);
    let width = 875.0 + 220.0 * noise(seed ^ 313, x, z, 3200.0);
    distance - width
}

// Independent heat and moisture fields with broad air masses and smaller
// pockets. Warp their sampling coordinates so transitions bend across the
// terrain without following the coastline, a latitude or a province edge.
fn climate(seed: u64, x: f64, z: f64) -> (f64, f64) {
    // Scale the entire warped field, including its transition zones.
    const SCALE: f64 = 0.75;
    let (u, v) = rotate(x / SCALE, z / SCALE, seed ^ 410);
    let a = u + 1060.0 * noise(seed ^ 411, u, v, 2510.0) + 254.0 * noise(seed ^ 412, v, u, 710.0);
    let b = v + 1060.0 * noise(seed ^ 413, u, v, 2510.0) + 254.0 * noise(seed ^ 414, v, u, 710.0);
    let heat = 0.91 * noise(seed ^ 415, a, b, 3330.0)
        + 0.48 * noise(seed ^ 416, b, a, 1390.0)
        + 0.16 * noise(seed ^ 417, u, v, 470.0);
    let moisture = 0.65 * noise(seed ^ 418, b, a, 2370.0)
        + 0.36 * noise(seed ^ 419, a, b, 980.0)
        + 0.15 * noise(seed ^ 420, v, u, 320.0);
    // Favour temperate, slightly drier lowlands before applying local
    // mountain cooling, rain shadows and the moisture from shorelines.
    (0.84 * heat, 0.83 * moisture - 0.045)
}

/// Surface plan and dominant province for the browser and the native sampler.
pub fn regional_column(seed: i64, x: i32, z: i32) -> (Column, u8) {
    let seed = mix(seed as u64 ^ 0x62756b6163686501);
    let (x, z) = (x as f64, z as f64);
    let n = |id, scale| noise(seed ^ id, x, z, scale);
    let anchor = ramp(0.0, 3100.0, x.hypot(z));
    let px = x + anchor * (1230.0 * n(105, 4200.0) + 426.0 * n(1, 1520.0) + 83.0 * n(2, 372.0));
    let pz = z + anchor * (1230.0 * n(106, 4200.0) + 426.0 * n(3, 1520.0) + 83.0 * n(4, 372.0));
    let p = province(
        seed,
        px + anchor * (2360.0 * n(270, 5140.0) + 815.0 * n(271, 1850.0)),
        pz + anchor * (2080.0 * n(272, 5950.0) + 960.0 * n(273, 2210.0)),
    );
    let (wx, wz) = rotate(px, pz, seed ^ 773);
    let detail = n(9, 80.0) + 0.46 * n(10, 34.0) + 0.21 * n(11, 15.0);
    let hills = n(12, 260.0);
    let meander = 48.0 * n(32, 121.0) + 12.0 * n(33, 53.0);
    let mut coast: f64 = -1800.0;
    let mut channel: f64 = 800.0;
    const P: f64 = 4750.0;
    let (i, j) = ((wx / P).round() as i64, (wz / P).round() as i64);
    for a in i - 1..=i + 1 {
        for b in j - 1..=j + 1 {
            let key = hash(seed ^ 5, a, b);
            let r = |id| signed(mix(key ^ id));
            let home = a == 0 && b == 0;
            let shift = if home { 0.0 } else { 0.49 };
            let dx = wx - P * (a as f64 + shift * r(7));
            let dz = wz - P * (b as f64 + shift * r(8));
            let radial = (dx * dx + dz * dz).sqrt();
            if radial >= P {
                continue;
            }
            let (u, v) = rotate(dx, dz, key ^ 6);
            let scale = if home {
                2080.0
            } else if r(88) < -0.70 {
                920.0 + 430.0 * r(89)
            } else {
                1970.0 + 565.0 * r(89)
            };
            let aspect = 1.0 + 0.25 * r(90) + p.peninsula * 0.38;
            let d = craton(key, u * aspect / scale, v / (aspect * scale)) * scale;
            let reach = ramp(P, 0.77 * P, radial);
            let score = blend(-1800.0, d.max(-1800.0), reach);
            // Smooth union joins adjacent lobes without opening a strait.
            let seam = ramp(490.0, 0.0, (score - coast).abs());
            coast = coast.max(score) + 100.0 * seam * ramp(-1650.0, -500.0, score);
            if radial < 3880.0 {
                let stream = drainage(key, u * 0.62, v * 0.67, meander);
                channel = channel.min(stream.max(radial - 3360.0));
            }
        }
    }
    let bank = n(101, 835.0) + 0.46 * n(102, 391.0) + 0.18 * hills;
    let shape = 360.0 * n(17, 1830.0) + 215.0 * n(16, 570.0) + 116.0 * hills + 47.0 * detail;
    let basin = (p.basin.min(p.rift) + shape * 0.82).clamp(-2200.0, 3200.0);
    let cut = anchor * (p.ocean * 4900.0 + p.arc * 2550.0 + p.shelf * 1140.0);
    let islands = 1190.0 * (bank + 0.20 * n(103, 188.0) - 0.94 + 0.46 * p.shelf + 0.18 * p.arc)
        - 3100.0 * p.ocean;
    coast = (coast - cut + anchor * 480.0 * n(94, 4200.0))
        .max(p.extra)
        .min(basin);
    coast = (coast + shape * (1.0 - 0.60 * p.ocean)).max(islands);
    if p.arc > 0.0 {
        coast -= p.arc * 480.0 * ramp(0.0, -0.62, bank);
    }
    // Apply after all island and province uplifts. Leave the starting area
    // and the interiors of continental groups at their original density.
    let open = ramp(2600.0, 5400.0, x.hypot(z));
    let limit = ocean_divide(seed, x, z) + 0.74 * shape;
    coast = coast.min(limit + (1.0 - open) * 12000.0);
    let coast = coast.max(420.0 - 0.98 * x.hypot(z));
    let active = ramp(-0.63, 0.63, n(85, 3050.0));
    let shelf_width = (blend(810.0, 244.0, active) + 410.0 * p.shelf) * (1.0 + 0.35 * n(86, 570.0));
    let shelf = ramp(-shelf_width, -0.13 * shelf_width, coast);
    let trench = ramp(200.0, 0.0, (coast + 960.0 + 170.0 * hills).abs()) * active;
    let abyss = 12.0 + 11.0 * n(171, 610.0) + 4.0 * detail - 24.0 * trench;
    let offshore = blend(abyss, 53.0 + 3.0 * detail, shelf);
    // Uninterrupted folded belts run through more than one crustal block.
    let fold =
        |id, x, z| noise(seed ^ id, x, z, 1590.0) + 0.29 * noise(seed ^ (id + 2), x, z, 570.0);
    let fault = fold(187, px, pz);
    let across = 2250.0 * fault + 38.0 * detail;
    let distance = across.abs();
    let chain = (ramp(-0.45, 0.40, n(46, 2310.0)) + p.arc * 0.58).min(1.0);
    let foothills = ramp(770.0, 48.0, distance) * chain;
    let ridge = ramp(342.0 + 76.0 * hills, 0.0, distance) * chain;
    let pass = ramp(-0.62, 0.07, n(27, 420.0));
    let rock = (1.0 - (n(28, 132.0) + 0.3 * detail).abs()).max(0.0);
    let spur = ramp(0.21, 0.0, n(47, 620.0).abs()) * ramp(1160.0, 270.0, distance) * chain;
    let elevation = foothills * (34.0 + 16.0 * hills + 7.0 * detail)
        + spur * (39.0 + 43.0 * rock)
        + ridge * (0.14 + 0.86 * pass) * (68.0 + 40.0 * n(29, 245.0) + 63.0 * rock + 17.0 * detail);
    let cliff = ramp(0.1, 0.9, n(30, 405.0) + 0.34 * active);
    let plains = (10.0 + 5.0 * hills + 2.1 * detail + 6.0 * n(31, 570.0)).max(4.0);
    let rise = plains + elevation + 24.0 * cliff * ramp(280.0, 0.0, coast);
    let mut height = blend(
        offshore,
        SEA + rise,
        ramp(-84.0, 128.0 - 81.0 * cliff, coast),
    );
    let valley = ramp(185.0, 0.0, channel);
    height = blend(
        height,
        height.min(SEA + 2.0 + 0.09 * channel.max(0.0)),
        valley,
    );
    height = blend(
        height,
        height.min(SEA - 5.0 + 0.6 * detail),
        ramp(10.0, -4.0, channel),
    );
    let lake = (0.81 - n(34, 530.0) - 0.18 * hills) * 760.0 + 0.47 * elevation;
    height = blend(
        height,
        height.min(SEA - 11.0 + detail),
        ramp(88.0, -16.0, lake),
    )
    .clamp(-32.0, 288.0);
    let fresh = ramp(75.0, 250.0, coast) * ramp(15.0, 0.0, channel.min(lake));
    let sea = ramp(66.0, 53.0, height) * (1.0 - fresh);
    let land = ramp(62.0, 94.0, height);
    let continents = blend(
        -0.18 + 0.58 * land,
        -0.28 - 0.64 * ramp(54.0, 12.0, height),
        sea,
    )
    .max(fresh * 1.12 - 1.0);
    let alpine = ramp(98.0, 187.0, height);
    let wind = fold(187, px + 120.0, pz).abs() - fold(187, px - 120.0, pz).abs();
    let shadow = ramp(-0.08, 0.08, wind) * 2.0 - 1.0;
    let (heat, moisture) = climate(seed, x, z);
    let rain = moisture
        + 0.31 * (1.0 - ramp(0.0, 630.0, coast))
        + 0.46 * shadow * chain * ramp(1410.0, 350.0, distance)
        + 0.19 * fresh;
    // Keep hot, humid air in large monsoon regions. Elsewhere maritime
    // cooling favours temperate forest without cooling the dry savannas.
    let monsoon = ramp(0.04, 0.42, noise(seed ^ 421, px, pz, 5800.0));
    let summer_rain = monsoon * ramp(0.08, 0.28, heat);
    // Compress the dry tail more than the wet one so plains still have
    // room between very dry woodland and humid forests.
    let rainfall = rain * if rain < 0.0 { 0.70 } else { 0.76 };
    let humidity = blend(rainfall - 0.11 * (1.0 - summer_rain), rain, sea);
    let maritime = ramp(0.0, 0.10, humidity) * (1.0 - monsoon) * (1.0 - sea);
    let temperature =
        heat - 0.90 * maritime * (heat - 0.11).max(0.0) - 0.0067 * (height - 75.0).max(0.0);

    // High erosion selects swamps even in dry climates in the vanilla
    // surface table. Reserve it for damp banks and coastal lowlands.
    let water = ramp(560.0, 120.0, coast).max(ramp(340.0, 95.0, channel.min(lake)));
    let wetland = water
        * ramp(92.0, 74.0, height)
        * ramp(0.0, 0.13, humidity)
        * ramp(0.0, 0.24, n(422, 3700.0));
    let erosion = blend(0.37 + 0.16 * hills - 1.16 * alpine, 0.68, wetland);

    // The sign selects base vs. variant biomes. Keep the near-zero
    // river range for actual channels rather than variant boundaries.
    let variant = noise(seed ^ 423, px, pz, 1540.0) > 0.18;
    let magnitude = 0.32 + 0.34 * alpine + 0.14 * n(38, 365.0);
    let ridges = if variant { magnitude } else { -magnitude };
    let unit = |v: f64| v.clamp(-1.0, 1.0) as f32;
    (
        Column {
            height: height as f32,
            continents: unit(continents),
            erosion: unit(erosion),
            ridges: unit(blend(ridges, 0.0, fresh)),
            temperature: unit(temperature),
            vegetation: unit(humidity),
        },
        p.id,
    )
}

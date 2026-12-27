//! Pure coordinate sampling shared by the engine and standalone map frontends.
#[path = "regions.rs"]
mod regions;
pub use regions::regional_column;

/// Height is the intended solid/air boundary before caves, surface rules and structures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    pub height: f32,
    pub continents: f32,
    pub erosion: f32,
    pub ridges: f32,
    pub temperature: f32,
    pub vegetation: f32,
}

fn mix(mut n: u64) -> u64 {
    n = (n ^ (n >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    n = (n ^ (n >> 27)).wrapping_mul(0x94d049bb133111eb);
    n ^ (n >> 31)
}

fn hash(seed: u64, x: i64, z: i64) -> u64 {
    mix(seed
        ^ (x as u64).wrapping_mul(0x9e3779b97f4a7c15)
        ^ (z as u64).wrapping_mul(0xd1b54a32d192ed03))
}

fn signed(n: u64) -> f64 {
    (n >> 11) as f64 / 4503599627370496.0 - 1.0
}

fn blend(a: f64, b: f64, t: f64) -> f64 {
    a + t * (b - a)
}

fn ramp(a: f64, b: f64, v: f64) -> f64 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Rotate the lattice so that ridges do not follow chunk edges.
fn noise(seed: u64, x: f64, z: f64, span: f64) -> f64 {
    let a = (0.8 * x + 0.6 * z) / span;
    let b = (0.8 * z - 0.6 * x) / span;
    let i = a.floor() as i64;
    let j = b.floor() as i64;
    let t = ramp(0.0, 1.0, a - i as f64);
    let row = |k| blend(signed(hash(seed, i, k)), signed(hash(seed, i + 1, k)), t);
    blend(row(j), row(j + 1), ramp(0.0, 1.0, b - j as f64))
}

const PITCH: f64 = 6400.0;
// Calibrated against connected dry land in the map probe, in blocks squared.
const MAJOR_SCALE: f64 = 1.62;
const SEA: f64 = 63.0;

// Local u crosses the range, v follows its spine. Each side drains away
// from the divide. The same warp bends all the branches at a confluence.
fn drainage(key: u64, u: f64, v: f64, meander: f64) -> f64 {
    let mut distance = f64::INFINITY;
    for side in [-1.0, 1.0] {
        let s = if side > 0.0 { key } else { !key };
        let along = u * side;
        let start = 165.0 + 55.0 * signed(mix(s ^ 21));
        if along < start - 220.0 {
            continue;
        }
        let flow = ramp(start, 1450.0, along);
        let bend = 225.0 * noise(s ^ 22, along, 0.0, 440.0);
        let cross = v - 450.0 * signed(mix(s ^ 23)) + bend + meander;
        let width = 7.0 + 17.0 * flow;
        let main = cross.hypot((start - along).max(0.0)) - width;
        distance = distance.min(main);
        for sign in [-1.0, 1.0] {
            let branch = if sign > 0.0 { s ^ 24 } else { s ^ 25 };
            let join = 780.0 + 305.0 * signed(mix(branch));
            let head = 277.0 + 113.0 * signed(mix(branch ^ 73));
            let slope = 0.77 + 0.29 * signed(mix(branch ^ 77));
            let offset = (join - along).max(0.0) * slope
                + ramp(join, join - 190.0, along) * 98.0 * noise(branch, along, 0.0, 245.0);
            let tributary = (cross - sign * offset).hypot((head - along).max(0.0)) - 7.0;
            distance = distance.min(tributary);
            // Some mouths have one or two distributaries. Others stay narrow.
            if signed(mix(branch ^ 52)) > -0.12 {
                let split = 1120.0 + 184.0 * signed(mix(branch ^ 43));
                let spread = 0.39 + 0.14 * signed(mix(branch ^ 44));
                let delta = (cross - sign * spread * (along - split).max(0.0)).abs() - 9.0;
                distance = distance.min(delta);
            }
        }
    }
    distance
}

// Distance inside a strip whose width changes along its axis. Overlapping
// strips form a broad head, a neck and long oblique promontories.
fn strip(u: f64, v: f64, a: [f64; 3], b: [f64; 3]) -> f64 {
    let (du, dv) = (b[0] - a[0], b[1] - a[1]);
    let (x, y) = (u - a[0], v - a[1]);
    let t = ((du * x + dv * y) / (du * du + dv * dv)).clamp(0.0, 1.0);
    blend(a[2], b[2], t) - (x - du * t).hypot(y - dv * t)
}

fn outline(key: u64, u: f64, v: f64) -> f64 {
    let r = |id| signed(mix(key ^ id));
    let root = [145.0 * r(13), -455.0, 800.0 + 112.0 * r(14)];
    let elbow = [240.0 * r(15), 425.0, 566.0 + 172.0 * r(50)];
    let tail = [460.0 * r(51), 1370.0 + 125.0 * r(52), 177.0 + 114.0 * r(53)];
    let mut land = strip(u, v, root, elbow).max(strip(u, v, elbow, tail));
    for sign in [-1.0, 1.0] {
        let s = if sign > 0.0 { 60 } else { 70 };
        let shoulder = [
            sign * (767.0 + 170.0 * r(s)),
            -560.0 + 460.0 * r(s + 1),
            485.0 + 166.0 * r(s + 2),
        ];
        let cape = [
            sign * (1330.0 + 205.0 * r(s + 3)),
            shoulder[1] + 664.0 * r(s + 4),
            105.0 + 74.0 * r(s + 5),
        ];
        land = land
            .max(strip(u, v, root, shoulder))
            .max(strip(u, v, shoulder, cape));
        // A gulf cuts between the shoulder and a narrower peninsula.
        let fork = [
            sign * (940.0 + 310.0 * r(s + 6)),
            760.0 + 430.0 * r(s + 7),
            142.0 + 87.0 * r(s + 8),
        ];
        if r(s + 9) > -0.3 {
            land = land.max(strip(u, v, elbow, fork));
        }
    }
    // A long inlet with a broad inner basin and a narrower strait. It can
    // cut off the tips of the arms, leaving a fringe of offshore islands.
    if r(92) > -0.36 {
        let side = -r(84).signum();
        let gulf = strip(
            u,
            v,
            [side * 565.0, 190.0 + 260.0 * r(93), 285.0 + 90.0 * r(94)],
            [side * 1350.0, 265.0 + 315.0 * r(95), 103.0 + 48.0 * r(96)],
        );
        land = land.min(-gulf);
    }
    land
}

/// Stable at negative coordinates and far from the origin. Only the warped
/// regional coordinates wrap. Ocean floor and climate use world coordinates.
pub fn column(seed: i64, x: i32, z: i32) -> Column {
    let seed = mix(seed as u64 ^ 0x62756b6163686501);
    let (x, z) = (f64::from(x), f64::from(z));
    let n = |id, scale| noise(seed ^ id, x, z, scale);
    // Two shears bend the regional layout without stretching the area.
    // Anchor the origin so starter terrain stays within the central mass.
    let shear =
        |id, t| 1090.0 * (noise(seed ^ id, t, 0.0, 7000.0) - noise(seed ^ id, 0.0, 0.0, 7000.0));
    let sx = x + shear(105, z);
    let sz = z + shear(106, sx);
    let wx = sx + 426.0 * n(1, 2100.0) + 98.0 * n(2, 425.0);
    let wz = sz + 426.0 * n(3, 2100.0) + 98.0 * n(4, 425.0);
    let iz = (wz / PITCH).round();
    let stagger = 0.5 * (iz as i64 & 1) as f64;
    let ix = (wx / PITCH - stagger).round();
    let key = hash(seed ^ 5, ix as i64, iz as i64);
    let r = |id| signed(mix(key ^ id));
    let dx = wx - (ix + stagger) * PITCH;
    let dz = wz - iz * PITCH;
    // Fade all region-local contributions into global deep water *before*
    // changing frames. Neither shore nor climate jumps at a cell boundary.
    let edge = PITCH * 0.5 - dx.abs().max(dz.abs());
    let region = ramp(32.0, 462.0, edge);
    let angle = r(6) * std::f64::consts::PI;
    let (sin, cos) = angle.sin_cos();
    // Keep a major continent near the origin. Farther out, smaller
    // landmasses can drift further from the centre of their region.
    let scale = if (ix == 0.0 && iz == 0.0) || r(88) < 0.04 {
        MAJOR_SCALE + 0.05 * r(89)
    } else if r(88) < 0.66 {
        0.95 + 0.22 * r(89)
    } else {
        0.49 + 0.16 * r(89)
    };
    let drift = 330.0 + 1000.0 * (1.5 - scale).max(0.0);
    let dx = dx - drift * r(7);
    let dz = dz - drift * r(8);
    // Reciprocal axes change the aspect ratio without changing the area.
    let stretch = 1.04 + 0.27 * r(90);
    let u = (dx * cos + dz * sin) * stretch / scale;
    let v = (dz * cos - dx * sin) / (scale * stretch);
    let detail = n(9, 80.0) + 0.46 * n(10, 34.0) + 0.21 * n(11, 15.0);
    let hills = n(12, 260.0);
    // The long axis curves. Each craton, gulf and arm shares this deformation.
    let bend = 265.0 * r(81) * (v / 1150.0).clamp(-1.5, 1.5).powi(2)
        + 122.0 * noise(key ^ 82, v, 0.0, 710.0);
    let u = u - bend;
    let bays = 238.0 * ramp(0.23, 0.90, n(45, 390.0));
    let outline = outline(key, u + 110.0 * hills, v + 95.0 * n(83, 320.0));
    let coast = outline + 176.0 * n(16, 550.0) + 103.0 * hills + 56.0 * detail - bays;
    // A mountain belt follows one margin. The opposite, quieter side
    // carries a broad sedimentary shelf. Offshore ridges break into islands.
    let flank = r(84).signum();
    let edge_u = (650.0 + 184.0 * r(20)) - (v + 380.0) * 0.24;
    let margin = flank * u - edge_u;
    let active = ramp(-1080.0, -240.0, margin);
    let shelf_width = blend(541.0, 142.0, active) * (1.0 + 0.34 * n(85, 563.0));
    let shelf = ramp(-shelf_width, -0.14 * shelf_width, coast);
    let trench =
        ramp(136.0, 0.0, (margin - 802.0 + 98.0 * hills).abs()) * ramp(1520.0, 880.0, v.abs());
    let abyss = 13.0 + 10.0 * n(17, 470.0) + 3.0 * detail - 24.0 * region * trench;
    let arc = ramp(
        168.0,
        0.0,
        (margin - 534.0 - 109.0 * hills - 38.0 * detail).abs(),
    ) * ramp(1590.0, 980.0, v.abs());
    let islands = 24.0 * ramp(0.24, 0.91, n(19, 148.0) + 0.36 * detail) * ramp(10.0, -130.0, coast);
    let offshore = (blend(abyss, 53.0 + 3.0 * detail, shelf) + islands)
        .max(abyss + arc * (52.0 + 32.0 * n(86, 187.0) + 15.0 * detail));
    let spine = flank * (edge_u - 134.0 + 205.0 * r(87)) + 135.0 * noise(key ^ 26, v, 0.0, 510.0);
    let across = u - spine;
    let distance = (across + 47.0 * detail).abs();
    let chain = ramp(1580.0, 830.0, (v + 206.0 * r(46)).abs());
    let foothills = ramp(556.0, 75.0, distance) * chain;
    let ridge = ramp(261.0 + 72.0 * hills, 0.0, distance) * chain;
    let pass = ramp(0.0, 245.0, (v - 515.0 * r(27)).abs());
    let rock = (1.0 - (n(28, 132.0) + 0.3 * detail).abs()).max(0.0);
    // A secondary spur breaks off towards one coast.
    let spur = ramp(
        165.0,
        0.0,
        (v - 530.0 * r(47) + 0.52 * across + 87.0 * detail).abs(),
    ) * ramp(965.0, 320.0, distance)
        * ramp(0.0, 355.0, -across * flank);
    let elevation = foothills * (32.0 + 16.0 * hills + 7.0 * detail)
        + spur * (47.0 + 46.0 * rock)
        + ridge * (0.17 + 0.83 * pass) * (65.0 + 42.0 * n(29, 245.0) + 61.0 * rock + 17.0 * detail);
    let cliff = ramp(0.1, 0.9, n(30, 405.0) + 0.34 * active);
    let plains = 10.0 + 5.0 * hills + 2.1 * detail + 6.0 * n(31, 570.0);
    let rise =
        plains.max(4.0) + elevation * scale.min(1.0) + 26.0 * cliff * ramp(240.0, 0.0, coast);
    let shore = ramp(-62.0, 85.0 - 54.0 * cliff, coast);
    let mut height = blend(offshore, SEA + rise, shore);
    let meander = 48.0 * n(32, 121.0) + 12.0 * n(33, 53.0);
    let channel = drainage(key, across, v, meander);
    // Broad floodplains grade into narrow ravines near the headwaters.
    let valley = ramp(210.0, 0.0, channel);
    let bed = SEA - 5.0 + 0.6 * detail;
    let bank = SEA + 2.0 + 0.09 * channel.max(0.0);
    height = blend(height, height.min(bank), valley);
    height = blend(height, height.min(bed), ramp(10.0, -4.0, channel));
    // Basins on either side of the range. Some widen into inland seas.
    let lake = ((across + (780.0 + 185.0 * r(34)) * flank) * 1.28).hypot(v - 780.0 * r(35))
        - (116.0 + 85.0 * r(36) + 245.0 * ramp(0.64, 1.0, r(49)))
        - 30.0 * detail;
    let tarn = (across + 278.0 * flank).hypot((v - 705.0 * r(37)) * 1.55) - 56.0 - 18.0 * detail;
    let basin = lake.min(tarn);
    height = blend(
        height,
        height.min(SEA - 11.0 + detail),
        ramp(88.0, -16.0, basin),
    );
    height = blend(abyss, height, region);
    // An independent oceanic field crosses regional boundaries. Broad
    // banks carry large islands, broken ridges and much smaller skerries.
    let bank = n(101, 835.0) + 0.46 * n(102, 391.0) + 0.18 * hills;
    let crest = 0.76 * bank + 0.25 * n(103, 188.0) + 0.085 * detail;
    let archipelago = 10.0 + 39.0 * ramp(0.31, 0.85, bank) + 54.0 * ramp(0.56, 1.08, crest);
    let clearance = 1.0 - region * ramp(-390.0, -82.0, coast);
    height = blend(
        height,
        height.max(archipelago),
        clearance * ramp(0.22, 0.52, bank),
    )
    .clamp(-32.0, 288.0);

    // Keep fresh water inland in climate space, including river tiles
    // whose beds are below sea level. Near shores the ocean takes priority.
    let fresh = ramp(70.0, 180.0, coast) * region * ramp(15.0, 0.0, channel.min(basin));
    let sea = ramp(66.0, 53.0, height) * (1.0 - fresh);
    let land = ramp(62.0, 94.0, height);
    let continents = blend(
        -0.18 + 0.58 * land,
        -0.28 - 0.64 * ramp(54.0, 12.0, height),
        sea,
    )
    .max(fresh * 1.12 - 1.0);
    let alpine = ramp(98.0, 187.0, height);
    let erosion = 0.47 - 1.26 * alpine + 0.2 * hills;
    let ridges = blend(0.32 + 0.34 * alpine + 0.14 * n(38, 365.0), 0.0, fresh);
    // West wind: moisture rises on the upwind flank and decreases in the lee.
    let wind = -across * cos;
    let shadow = ramp(-65.0, 85.0, wind) * 2.0 - 1.0;
    let latitude = (z / 1320.0 + n(39, 2110.0) * 0.52).sin();
    let temperature = 0.65 * latitude + 0.25 * n(40, 650.0) - 0.0067 * (height - 75.0).max(0.0);
    let vegetation = 0.48 * n(41, 630.0)
        + 0.19 * n(42, 180.0)
        + 0.31 * (1.0 - region * ramp(0.0, 450.0, coast))
        + 0.46 * shadow * chain * region * ramp(1410.0, 350.0, distance)
        + 0.19 * fresh;
    let unit = |v: f64| v.clamp(-1.0, 1.0) as f32;
    Column {
        height: height as f32,
        continents: unit(continents),
        erosion: unit(erosion),
        ridges: unit(ridges),
        temperature: unit(temperature),
        vegetation: unit(vegetation),
    }
}

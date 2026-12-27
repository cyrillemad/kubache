//! What the screen draws round a scene besides its blocks: the shadow and the flash of the
//! platform (`PonderUI.renderScene`) and where a broken block's particles start
//! (`ParticleEngine.destroy`).

use super::geom::{Aabb, V3, v3};

/// A quad with a colour at each corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    pub corners: [V3; 4],
    pub colors: [u32; 4],
}

/// The shadow below the platform at `plate`, `size` blocks wide, and with `flash` the light over
/// it as the scene ends. `viewer` points from the scene at the viewer: Java culls the sides that
/// face away.
pub fn platform(plate: [i32; 2], size: i32, viewer: V3, flash: f32) -> Vec<Shade> {
    const OFF: f64 = 1.0 / 1024.0;
    const FLASH: u32 = 0xC6_FFC9;
    let [x, z] = plate.map(f64::from);
    let s = f64::from(size);
    // The sides as they turn: where each starts, the way it runs and its outward normal.
    let sides = [
        (v3(x, 0.0, z), v3(s, 0.0, 0.0), v3(0.0, 0.0, -1.0)),
        (v3(x + s, 0.0, z), v3(0.0, 0.0, s), v3(1.0, 0.0, 0.0)),
        (v3(x + s, 0.0, z + s), v3(-s, 0.0, 0.0), v3(0.0, 0.0, 1.0)),
        (v3(x, 0.0, z + s), v3(0.0, 0.0, -s), v3(-1.0, 0.0, 0.0)),
    ];
    let alpha = flash * 0.9;
    let wave = 1.0 - ((alpha * alpha * 2.0) - 1.0).powi(2);
    let mut out = Vec::new();
    for (from, along, out_of) in sides {
        let facing = out_of.x * viewer.x + out_of.y * viewer.y + out_of.z * viewer.z;
        if facing <= 0.0 {
            continue;
        }
        let mut side = |at: V3, y: f64, foot: u32, end: u32| {
            let up = v3(0.0, y, 0.0);
            out.push(Shade {
                corners: [at, at + along, at + along + up, at + up],
                colors: [foot, foot, end, end],
            });
        };
        if wave > 0.0 {
            let light = ((170.0 * alpha.clamp(0.0, 1.0)) as u32) << 24 | FLASH;
            let height = 0.5 + f64::from(wave) * 0.75;
            side(from + out_of * OFF, height, light, FLASH);
        }
        side(from + out_of * -OFF, -4.0, 0x6600_0000, 0);
    }
    out
}

/// Where the particles of a broken box `bb` of a block start, and how they fly.
pub fn break_points(bb: Aabb) -> Vec<(V3, V3)> {
    let size = bb.max - bb.min;
    let count = |d: f64| ((d.min(1.0) / 0.25).ceil() as i32).max(2);
    let [nx, ny, nz] = [count(size.x), count(size.y), count(size.z)];
    let mut out = Vec::new();
    for i in 0..nx {
        for j in 0..ny {
            for k in 0..nz {
                let part = |i: i32, n: i32| (f64::from(i) + 0.5) / f64::from(n);
                let p = v3(part(i, nx), part(j, ny), part(k, nz));
                let at = v3(p.x * size.x, p.y * size.y, p.z * size.z) + bb.min;
                out.push((at, p - v3(0.5, 0.5, 0.5)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_falls_four_blocks_from_the_sides_seen() {
        let s = platform([1, 2], 5, v3(1.0, 1.0, -1.0), 0.0);
        assert_eq!(s.len(), 2, "north and east face the viewer");
        for side in &s {
            assert_eq!(side.colors, [0x6600_0000, 0x6600_0000, 0, 0]);
            assert_eq!(side.corners.map(|c| c.y), [0.0, 0.0, -4.0, -4.0]);
        }
        let north = s[0].corners;
        assert_eq!((north[0].x, north[1].x), (1.0, 6.0));
        assert_eq!(north[0].z, 2.0 + 1.0 / 1024.0, "just inside");
    }

    #[test]
    fn the_flash_rises_and_fades() {
        let of = |flash| platform([0, 0], 5, v3(0.0, 0.0, -1.0), flash);
        let s = of(0.8);
        assert_eq!(s.len(), 2);
        let light = s[0];
        assert_eq!(light.colors[0] & 0xFF_FFFF, 0xC6_FFC9);
        assert_eq!(light.colors[0] >> 24, (170.0f32 * 0.8 * 0.9) as u32);
        assert_eq!(light.colors[2], 0x00C6_FFC9);
        // At .72 the wave is 1 - (2 * .5184 - 1)^2.
        assert!((light.corners[2].y - 1.249).abs() < 0.001);
        assert_eq!(of(0.0).len(), 1);
    }

    #[test]
    fn a_whole_block_breaks_into_64_and_a_shaft_into_16() {
        let whole = break_points(Aabb::new(v3(0.0, 0.0, 0.0), v3(1.0, 1.0, 1.0)));
        assert_eq!(whole.len(), 64);
        assert_eq!(
            whole[0],
            (v3(0.125, 0.125, 0.125), v3(-0.375, -0.375, -0.375))
        );
        let shaft = Aabb::new(v3(0.375, 0.375, 0.0), v3(0.625, 0.625, 1.0));
        assert_eq!(break_points(shaft).len(), 16);
    }
}

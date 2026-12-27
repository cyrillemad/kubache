//! Sample an opt-in geography plan without opening a world.
//! Arguments: seed, first x, first z, side in samples, stride in blocks.
//! Output: row-major little-endian f32 (height, continents, erosion, ridges,
//! temperature, vegetation), X runs fastest, positive Z is south.
use std::io::{self, Write};
use sunrise_core::density::geography::{column, regional_column};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let seed: i64 = args.next().ok_or("missing seed")?.parse()?;
    let mut number = || {
        args.next()
            .ok_or("missing integer")?
            .parse::<i32>()
            .map_err(|_| "invalid integer")
    };
    let (x, z, side, stride) = (number()?, number()?, number()?, number()?);
    let regional = match args.next().as_deref() {
        Some("--regions") => true,
        None => false,
        _ => return Err("unknown option".into()),
    };
    if args.next().is_some() || !(1..=4096).contains(&side) || stride < 1 {
        return Err("expected SEED X Z SIDE(1..4096) STRIDE(>0)".into());
    }
    let span = (side - 1).checked_mul(stride).ok_or("span overflow")?;
    x.checked_add(span).ok_or("x overflow")?;
    z.checked_add(span).ok_or("z overflow")?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for row in 0..side {
        for col in 0..side {
            let (a, b) = (x + col * stride, z + row * stride);
            let c = if regional {
                regional_column(seed, a, b).0
            } else {
                column(seed, a, b)
            };
            for v in [
                c.height,
                c.continents,
                c.erosion,
                c.ridges,
                c.temperature,
                c.vegetation,
            ] {
                out.write_all(&v.to_le_bytes())?;
            }
        }
    }
    Ok(out.flush()?)
}

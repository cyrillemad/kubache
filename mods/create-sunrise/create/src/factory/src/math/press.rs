//! First lowering from a belt shape. This covers one isolated item on a
//! horizontal line with an unobstructed exit and one stationary press.
//! The caller supplies the observed duration and the result of a fixed recipe.
//! No overlapping batches, side transfers or external effects.
use super::{Buffer, Error, Graph, Operation};
use crate::{Dir, LineShape, Slope};

/// Compile the two flights and the press into three operations. Buffer 0 is
/// the entrance, 1 the press input, 2 the press output and 3 the destination.
/// Seed one item at the entrance. No replenishment until the belt is drained.
pub fn isolated_press(
    shape: LineShape,
    speed: f32,
    segment: u8,
    held_ticks: u32,
    input: &str,
    output: &str,
) -> Result<Graph, Error> {
    let start = if speed > 0.0 {
        0.0
    } else {
        f32::from(shape.length)
    };
    isolated_press_at(shape, speed, segment, held_ticks, input, output, start)
}

/// As isolated_press, observed after an item entered and moved partway to the press.
pub fn isolated_press_at(
    shape: LineShape,
    speed: f32,
    segment: u8,
    held_ticks: u32,
    input: &str,
    output: &str,
    start: f32,
) -> Result<Graph, Error> {
    press_path(
        shape,
        speed,
        segment,
        held_ticks,
        [input, output],
        start,
        None,
    )
}

/// Stop at the opposing funnel on the last segment, before the belt end.
/// A funnel takes on the first strict crossing of its entry point.
pub fn press_path(
    shape: LineShape,
    speed: f32,
    segment: u8,
    held_ticks: u32,
    keys: [&str; 2],
    start: f32,
    extended: Option<bool>,
) -> Result<Graph, Error> {
    let [input, output] = keys;
    if shape.slope != Slope::Horizontal
        || matches!(shape.facing, Dir::Up | Dir::Down)
        || shape.length > 20
        || segment >= shape.length
        || !(1.0 / 480.0..=0.5).contains(&speed.abs())
    {
        return Err(Error::InvalidGraph);
    }
    let end = f32::from(shape.length);
    let centre = f32::from(segment) + 0.5;
    let forward = speed > 0.0;
    if !(0.0..=end).contains(&start) || (start - centre) * speed >= 0.0 {
        return Err(Error::InvalidGraph);
    }
    let mut pos = start;
    // Compute once during compilation. Preserve Lines' f32 accumulation:
    // ceil(distance / speed) would be off by a tick at some RPMs.
    let mut arrival = 0;
    while if forward { pos < centre } else { pos > centre } {
        pos += speed;
        arrival += 1;
    }
    // The product inherits the pressed stack's offset past the centre. Reaching the end exactly
    // consumes the movement, so ejection requires the next attempt.
    let mut exit = 1;
    pos = crate::lines::held_position(i32::from(segment), !forward);
    let entry = extended.map(|wide| {
        let middle = if forward { end - 0.5 } else { 0.5 };
        middle - if wide { speed.signum() * 0.499 } else { 0.0 }
    });
    if entry.is_some_and(|at| (at - pos) * speed <= 0.0) {
        return Err(Error::InvalidGraph);
    }
    while match entry {
        Some(at) if forward => pos + speed <= at,
        Some(at) => pos + speed >= at,
        None if forward => end - pos >= speed,
        None => -pos <= speed,
    } {
        pos += speed;
        exit += 1;
    }
    let bins = [input, input, output, output]
        .into_iter()
        .map(|key| Buffer {
            key: key.into(),
            capacity: 1,
        })
        .collect();
    let ops = [arrival, held_ticks, exit]
        .into_iter()
        .enumerate()
        .map(|(i, ticks)| Operation {
            inputs: vec![(i, 1)],
            output: (i + 1, 1),
            ticks,
        })
        .collect();
    Graph::new(bins, ops)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Ending, ItemId, Journal, Lines, NewItem,
        lines::fake::{Fake, Machine},
    };

    #[test]
    fn arrival_conversion_and_delivery_match_lines() {
        let item = |key, pos| NewItem {
            item: ItemId(key),
            count: 1,
            pos,
            side: 0.0,
            from: None,
            tag: 0,
        };
        for speed in [
            32.0 / 480.0,
            0.2,
            0.25,
            0.5,
            -32.0 / 480.0,
            -0.2,
            -0.25,
            -0.5,
        ] {
            for segment in 0..5 {
                let shape = LineShape {
                    controller: [0, 64, 0],
                    length: 5,
                    facing: Dir::South,
                    slope: Slope::Horizontal,
                };
                let mut p = isolated_press(shape, speed, segment, 4, "iron", "sheet")
                    .unwrap()
                    .start(0);
                p.insert(0, 1).unwrap();
                let mut lines = Lines::new();
                let mut journal = Journal::default();
                let l = lines.create(shape);
                lines.set_speed(l, speed, &mut journal);
                lines.queue_insert(l, item(1, if speed > 0.0 { 0.0 } else { 5.0 }));
                let mut world = Fake::new(Ending::Eject);
                world.machines.insert(
                    segment,
                    Machine::Press {
                        ticks: 4,
                        outputs: vec![item(2, f32::from(segment) + 0.5 + speed.signum() / 512.0)],
                    },
                );
                for t in 1..=100 {
                    lines.tick(&mut world, &mut journal);
                    p.advance_to(t).unwrap();
                    let made = world.gave.get(&ItemId(2)).copied().unwrap_or_default();
                    let held = lines.items(l).any(|v| v.locked);
                    let actual = [u64::from(held) + made, made, world.ejected.len() as u64];
                    let predicted = p.jobs().iter().map(|j| j.finished).collect::<Vec<_>>();
                    assert_eq!(
                        predicted, actual,
                        "speed={speed}, segment={segment}, tick={t}"
                    );
                }
                assert_eq!(p.stocks()[3].available, 1);
                assert_eq!(world.ejected[0].item, ItemId(2));
            }
        }
    }
}

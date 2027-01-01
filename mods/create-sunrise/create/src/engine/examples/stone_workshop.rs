//! Offline Alpha workshop. Input rows: end tick, water for NEXT interval (0/1),
//! cumulative clay deliveries observed at furnace. The fixture runs at 48 RPM.
//! No server state is mutated. This model is specific to the eight loaded bins.
use create_engine::{basin, crusher, fan, press, processing};
use factory::math::{Buffer, Graph, Operation, Plant};
use std::io::{self, BufRead};
use std::time::Instant;

const RPM: f32 = 48.0;

fn duration(mut done: impl FnMut() -> bool) -> u32 {
    (1..=1000)
        .find(|_| done())
        .expect("machine failed to cycle")
}

struct Layout {
    bins: Vec<Buffer>,
    ops: Vec<Operation>,
    seeds: Vec<(usize, u64)>,
}
impl Layout {
    fn bin(&mut self, key: &str, capacity: u64) -> usize {
        let i = self.bins.len();
        self.bins.push(Buffer {
            key: format!("{key}#{i}"),
            capacity,
        });
        i
    }
    fn feed(&mut self, count: u64) -> usize {
        let i = self.bin("minecraft:cobblestone", 64);
        self.seeds.push((i, count));
        i
    }
    fn step(&mut self, inputs: &[(usize, u64)], key: &str, count: u64, ticks: u32) -> usize {
        let out = self.bin(key, if key == "minecraft:lava" { 1000 } else { 64 });
        self.ops.push(Operation {
            inputs: inputs.to_vec(),
            output: (out, count),
            ticks,
        });
        out
    }
    fn one(&mut self, input: usize, key: &str, ticks: u32) -> usize {
        self.step(&[(input, 1)], key, 1, ticks)
    }
}

struct Workshop {
    initial: Plant,
    output: [usize; 7],
    wash: usize,
    clay: usize,
}

fn workshop() -> Workshop {
    // Use the physical machine rules for a single item. A mill spends a turn
    // selecting its recipe. The wheels emit on the turn after Apply.
    let mill = 1 + 250u32.div_ceil(processing::processing_speed(RPM) as u32);
    let mut wheel = crusher::Crusher::default();
    crusher::intake(&mut wheel, "minecraft:gravel", 1, Some(250));
    let crush = 1 + duration(|| {
        matches!(
            crusher::tick_inventory(&mut wheel, crusher::crushing_speed(RPM)),
            crusher::Step::Apply
        )
    });
    let mut fan = fan::Progress::default();
    let wash_ticks = duration(|| fan::advance(&mut fan, fan::Kind::Splashing, 1, true));
    let mut mixer = basin::Mixer::default();
    mixer.start(0);
    let first = duration(|| mixer.tick(RPM, 0) == basin::MixStep::Apply);
    assert!(mixer.continue_with_previous_recipe(true, true));
    let mix = duration(|| mixer.tick(RPM, 0) == basin::MixStep::Apply);
    let mut press = press::Press::default();
    press.start_in_basin(0);
    let strike = duration(|| matches!(press.tick(RPM), press::Tick::Down));

    let mut l = Layout {
        bins: vec![],
        ops: vec![],
        seeds: vec![],
    };
    let [
        stone_src,
        block_src,
        gravel_src,
        sand_src,
        wash_src,
        aggregate,
        grit,
        melt,
    ] = [16, 16, 16, 8, 32, 8, 16, 16].map(|n| l.feed(n));
    let stone_out = l.one(stone_src, "minecraft:stone", 200);
    let stone = l.one(stone_out, "minecraft:stone", 2);
    let blocks = l.one(block_src, "minecraft:stone", 200);
    let masonry = l.step(&[(blocks, 4)], "minecraft:stone_bricks", 4, 8);
    let [gravel, sand_in, wash_in, coarse, fine] =
        [gravel_src, sand_src, wash_src, aggregate, grit]
            .map(|i| l.one(i, "minecraft:gravel", mill));
    // Hopper paths are a latency approximation for this fixture, not a
    // general transfer rule. Independent handoffs can overlap processing.
    let gravel = l.one(gravel, "minecraft:gravel", 16);
    let ground = l.one(sand_in, "minecraft:sand", crush);
    let sand = l.one(ground, "minecraft:sand", 24);
    let crushed = l.one(wash_in, "minecraft:sand", crush);
    // Approximate logistics as an independently pipelined transfer.
    let depot = l.one(crushed, "minecraft:sand", 42);
    let wash = l.ops.len();
    l.one(depot, "washed", wash_ticks);
    // Random outcomes cross the model boundary as recorded deliveries.
    // The kiln and the second crafter run independently from that point.
    let clay = l.bin("minecraft:clay_ball", 64);
    let fired = l.one(clay, "minecraft:brick", 200);
    let brick = l.one(fired, "minecraft:brick", 2);
    let bricks = l.step(&[(brick, 4)], "minecraft:bricks", 1, 8);
    let flint = l.one(fine, "minecraft:flint", mill);
    // Calibrated effective handoffs: four west, one south, five down,
    // one north. Vertical pulls and the final insertion are folded in.
    let flint = l.one(flint, "minecraft:flint", 11 * 7);
    let warm = l.one(melt, "minecraft:cobblestone", first - mix);
    let lava = l.step(&[(warm, 1)], "minecraft:lava", 50, mix);
    let andesite = l.step(
        &[(coarse, 1), (flint, 2), (lava, 100)],
        "minecraft:andesite",
        1,
        strike,
    );
    let mut initial = Graph::new(l.bins, l.ops).unwrap().start(0);
    for (bin, n) in l.seeds {
        initial.insert(bin, n).unwrap();
    }
    Workshop {
        initial,
        output: [stone, masonry, gravel, sand, andesite, bricks, brick],
        wash,
        clay,
    }
}

fn main() {
    let tickwise = std::env::args().any(|arg| arg == "--tickwise");
    let w = workshop();
    let mut p = w.initial;
    let mut arrivals = 0;
    let mut intervals = 0u64;
    let mut elapsed = std::time::Duration::ZERO;
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let [t, water, delivered]: [u64; 3] = line
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert!(t > p.now() && water <= 1 && (arrivals..=32).contains(&delivered));
        let start = Instant::now();
        if tickwise {
            while p.now() < t {
                intervals += p.advance_to(p.now() + 1).unwrap().intervals;
            }
        } else {
            intervals += p.advance_to(t).unwrap().intervals;
        }
        elapsed += start.elapsed();

        if delivered > arrivals {
            p.insert(w.clay, delivered - arrivals).unwrap();
        }
        arrivals = delivered;
        p.set_power(w.wash, water == 1).unwrap();
        print!("{t}");
        for i in w.output {
            print!(" {}", p.stocks()[i].available);
        }
        println!(
            " {} {}",
            p.jobs()[w.wash].finished,
            p.jobs()[w.wash].remaining
        );
    }
    eprintln!(
        "{} ticks, {intervals} group intervals, {} ns in advance_to",
        p.now(),
        elapsed.as_nanos()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_steps_preserve_every_stock_and_job_at_the_boundaries() {
        let w = workshop();
        let mut fast = w.initial;
        let mut slow = workshop().initial;
        for (t, water, clay) in [
            (302, true, 1),
            (1014, false, 0),
            (2502, true, 0),
            (2557, true, 1),
            (3782, true, 1),
            (4100, true, 1),
            (6580, true, 0),
            (8830, true, 0),
        ] {
            fast.advance_to(t).unwrap();
            while slow.now() < t {
                slow.advance_to(slow.now() + 1).unwrap();
            }
            assert_eq!(fast.jobs(), slow.jobs(), "jobs at {t}");
            assert_eq!(fast.stocks(), slow.stocks(), "stocks at {t}");
            for p in [&mut fast, &mut slow] {
                p.set_power(w.wash, water).unwrap();
                if clay > 0 {
                    p.insert(w.clay, clay).unwrap();
                }
            }
        }
    }

    #[test]
    fn fourth_brick_is_reserved_as_a_block_before_the_crafter_fires() {
        let w = workshop();
        let mut p = w.initial;
        p.insert(w.clay, 3).unwrap();
        // The fourth furnace arrival in the independent trace (2450 - 3).
        p.advance_to(2447).unwrap();
        p.insert(w.clay, 1).unwrap();
        p.advance_to(2650).unwrap();
        assert_eq!(p.stocks()[w.output[6]].available, 0);
        assert_eq!(p.stocks()[w.output[5]].reserved, 1);
        assert_eq!(p.stocks()[w.output[5]].available, 0);
        p.advance_to(2750).unwrap();
        assert_eq!(p.stocks()[w.output[5]].available, 1);
        assert_eq!(p.stocks()[w.output[5]].reserved, 0);
    }

    #[test]
    fn frozen_depot_keeps_progress_and_does_not_stop_other_branches() {
        let w = workshop();
        let mut p = w.initial;
        p.advance_to(1000).unwrap();
        p.set_power(w.wash, false).unwrap();
        let held = p.jobs()[w.wash];
        assert!(held.remaining > 0);
        p.advance_to(2500).unwrap();
        assert_eq!(p.jobs()[w.wash], held);
        assert_eq!(p.stocks()[w.output[4]].available, 8);
        p.set_power(w.wash, true).unwrap();
        p.insert(w.clay, 9).unwrap();
        p.advance_to(8830).unwrap();
        assert_eq!(
            w.output.map(|i| p.stocks()[i].available),
            [16, 16, 16, 8, 8, 2, 1]
        );
        assert_eq!(p.jobs()[w.wash].finished, 32);
        assert_eq!(p.next_event(), None);
    }
}

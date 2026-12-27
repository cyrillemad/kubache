//! `/cdg`: the operator's commands of Create: Diesel Generators. D2 brings `/cdg oil`:
//!
//! - `info [pos]`: what the chunk holds, its own number or its base, its biome kind and what the
//!   scanner reads there;
//! - `set <pos> <mB>`: the chunk holds that much from now on (the one way to refill a drawn-out
//!   chunk);
//! - `stats <radius>`: the chunks within `radius` blocks of the caller, with their biomes: how
//!   many hold oil, how much, percentiles. Biomes cost the generator up to 416 samples a chunk
//!   the first time, so the radius stops at [`MAX_STATS_RADIUS`].

use super::super::server::ServerLevel;
use super::super::subsystem::CommandCall;
use super::oil;
use crate::platform::{Command, CommandArgumentValue, Flow, ServerHost, Text};
use create_engine::diesel::oil::{Kind, Stats};

/// The farthest `/cdg oil stats` reaches, in blocks (129 × 129 chunks).
pub(crate) const MAX_STATS_RADIUS: i32 = 1024;

pub(crate) fn register_commands(commands: &mut Vec<Command>) {
    for usage in [
        "cdg oil info",
        "cdg oil info <pos:block_pos>",
        "cdg oil set <pos:block_pos> <amount:integer>",
        "cdg oil stats <radius:integer>",
    ] {
        commands.push(Command::op(usage, 2));
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Normal => "normal",
        Kind::High => "high in oil",
        Kind::Denied => "denied",
    }
}

fn mb(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn info(lv: &mut ServerLevel<'_>, chunk: [i32; 2]) -> Vec<Text> {
    let Some((left, base_kind)) = oil::left(lv, chunk) else {
        return vec![Text::literal("No seed for this level: no oil.")];
    };
    let kind = base_kind.or_else(|| oil::kind(lv, chunk));
    let config = oil::with_state(|s| s.config).unwrap_or_default();
    let whose = match base_kind {
        Some(_) => "its base, never drawn",
        None if left == 0 => "drawn out, for good",
        None => "its own, drawn from",
    };
    vec![
        Text::literal(format!(
            "Chunk ({}, {}): {} mB of oil ({whose}); biomes: {}.",
            chunk[0],
            chunk[1],
            mb(left as u64),
            kind.map_or("?", kind_name),
        )),
        oil::reading_line(create_engine::diesel::oil::reading(left, &config)),
    ]
}

fn stats(lv: &mut ServerLevel<'_>, at: [i32; 3], radius: i32) -> Vec<Text> {
    let radius = radius.clamp(0, MAX_STATS_RADIUS);
    let (c0, c1) = (
        [(at[0] - radius) >> 4, (at[2] - radius) >> 4],
        [(at[0] + radius) >> 4, (at[2] + radius) >> 4],
    );
    let started = std::time::Instant::now();
    let mut s = Stats::default();
    for cx in c0[0]..=c1[0] {
        for cz in c0[1]..=c1[1] {
            let Some((left, base_kind)) = oil::left(lv, [cx, cz]) else {
                return vec![Text::literal("No seed for this level: no oil.")];
            };
            let own = base_kind.is_none();
            let kind = base_kind
                .or_else(|| oil::kind(lv, [cx, cz]))
                .unwrap_or(Kind::Normal);
            s.add(kind, left, own && left == 0);
        }
    }
    let pct = |a: u64, b: u64| {
        if b == 0 {
            0.0
        } else {
            a as f64 * 100.0 / b as f64
        }
    };
    let (p10, p50, p90, max) = (
        s.percentile(10),
        s.percentile(50),
        s.percentile(90),
        s.percentile(100),
    );
    vec![
        Text::literal(format!(
            "Oil within {radius} blocks of ({}, {}): chunks {}..{} by {}..{}, {} chunks.",
            at[0], at[2], c0[0], c1[0], c0[1], c1[1], s.chunks
        )),
        Text::literal(format!(
            "Biomes: {} high in oil ({:.1} %), {} denied (read only where they can matter).",
            s.high,
            pct(s.high, s.chunks),
            s.denied
        )),
        Text::literal(format!(
            "With oil: {} chunks ({:.1} %), {} of them high; in all {} mB, {} mB a chunk on average.",
            s.with_oil,
            pct(s.with_oil, s.chunks),
            s.with_oil_high,
            mb(s.total),
            mb(if s.chunks == 0 { 0 } else { s.total / s.chunks }),
        )),
        Text::literal(format!(
            "A chunk with oil, p10 / median / p90 / max: {} / {} / {} / {} mB. Drawn out: {}.",
            mb(p10 as u64),
            mb(p50 as u64),
            mb(p90 as u64),
            mb(max as u64),
            s.drawn_out
        )),
        Text::literal(format!("Counted in {} ms.", started.elapsed().as_millis())),
    ]
}

pub(crate) fn run_mod_command(host: &mut dyn ServerHost, call: &mut CommandCall<'_>) -> Flow {
    let cmd = call.command;
    let sub = match cmd.literals.as_slice() {
        [root, group, sub] if root == "cdg" && group == "oil" => sub.as_str(),
        _ => return Flow::Continue,
    };
    let here = [
        cmd.position[0].floor() as i32,
        cmd.position[1].floor() as i32,
        cmd.position[2].floor() as i32,
    ];
    let pos = match cmd.argument("pos") {
        Some(CommandArgumentValue::BlockPos(p)) => *p,
        _ => here,
    };
    let int = |name: &str| match cmd.argument(name) {
        Some(CommandArgumentValue::Integer(n)) => Some(*n),
        _ => None,
    };
    let (amount, radius) = (int("amount"), int("radius"));
    let dimension = cmd.dimension.id(&*host).map(str::to_owned);
    let lines: Vec<Text> = if oil::with_state(|_| ()).is_none() {
        vec![Text::literal("The world is closed.")]
    } else {
        let Some(mut lv) = dimension.as_deref().and_then(|d| ServerLevel::new(host, d)) else {
            let _ = host
                .commands()
                .feedback(Text::literal("No such level."), false);
            return Flow::Cancel;
        };
        let chunk = [pos[0] >> 4, pos[2] >> 4];
        match sub {
            "info" => info(&mut lv, chunk),
            "set" => {
                let n = amount.unwrap_or(0).max(0) as u32;
                if oil::set(&mut lv, chunk, n) {
                    info(&mut lv, chunk)
                } else {
                    vec![Text::literal("That chunk is not loaded.")]
                }
            }
            "stats" => stats(&mut lv, here, radius.unwrap_or(256).max(0)),
            _ => Vec::new(),
        }
    };
    for line in lines {
        let _ = host.commands().feedback(line, false);
    }
    Flow::Cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millibuckets_read_in_thousands() {
        assert_eq!(mb(0), "0");
        assert_eq!(mb(4_207_990), "4 207 990");
        assert_eq!(mb(115_000_000_000), "115 000 000 000");
    }
}

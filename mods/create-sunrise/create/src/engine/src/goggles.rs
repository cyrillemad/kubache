//! What the goggles show of a block whose tooltip needs the server's state
//! (`IHaveGoggleInformation.addToGoggleTooltip`, `IHaveHoveringInformation.addToTooltip`).
//!
//! In Create the client's block entity holds that state (a chute's fan push and pull, a brass
//! tunnel group's stacks, a deployer's overflow...) because `sendData` copies it each time it
//! changes. The port keeps it on the server only, so a client asks for it while its crosshair
//! rests on such a block: [`Request`] at once and then every [`REFRESH`] ticks, and the server
//! answers with the block's [`Facts`]. Nothing is read or sent for a block nobody looks at, and
//! the server's tick does no work for the tooltip.
//!
//! The client turns the facts into lines in its own language (`lines`), with the en_us text of
//! each key as the fallback; hints (`TooltipHelper.addHint`) are the glue's to wrap.

use crate::gauge::{Line, goggles, number};

/// The channel, both ways: a request (a position) from the client, [`Facts`] from the server.
pub const CHANNEL: &str = "create:goggles";

/// Client ticks between two requests for the same block while it is looked at.
pub const REFRESH: u64 = 10;

/// How far from the player's eyes a block may be to be answered (the crosshair's reach is far
/// less; more is a stale or forged request).
pub const MAX_DISTANCE: f64 = 16.0;

/// ChatFormatting colours.
pub const WHITE: u32 = 0xFFFFFF;
pub const GRAY: u32 = 0xAAAAAA;
pub const DARK_GRAY: u32 = 0x555555;
pub const YELLOW: u32 = 0xFFFF55;
pub const GREEN: u32 = 0x55FF55;
pub const GOLD: u32 = 0xFFAA00;

/// The blocks whose tooltip the server is asked for, and whether only a player wearing goggles
/// asks (`IHaveGoggleInformation` alone) or any player (`IHaveHoveringInformation`).
pub fn asked(block: crate::Block) -> Option<bool> {
    use crate::Block as B;
    match block {
        B::Chute
        | B::SmartChute
        | B::BrassTunnel
        | B::HosePulley
        | B::CreatedieselgeneratorsCanister
        | B::CopperBacktank
        | B::NetheriteBacktank => Some(true),
        B::Deployer | B::PackageFrogport | B::StockTicker => Some(false),
        _ => None,
    }
}

/// An item and how many (`ItemStack`'s item and count).
pub type Count = (String, u32);

/// A block's state its tooltip reads, as the server has it.
#[derive(Clone, Debug, PartialEq)]
pub enum Facts {
    /// `ChuteBlockEntity`: `pull`, `push`, `getItemMotion()` and `item`.
    Chute {
        pull: f32,
        push: f32,
        motion: f32,
        item: Option<Count>,
    },
    /// `BrassTunnelBlockEntity.grabAllStacksOfGroup(true)`: its own stack first.
    Tunnel { stacks: Vec<Count> },
    /// `DeployerBlockEntity`: its `mode` (punching or using), `heldItem` and whether
    /// `overflowItems` holds any.
    Deployer {
        punch: bool,
        held: Option<Count>,
        overflow: bool,
    },
    /// `HosePulleyBlockEntity.infinite`.
    HosePulley { infinite: bool },
    /// `FrogportBlockEntity.failedLastExport`.
    Frogport { failed: bool },
    /// `StockTickerBlockEntity.receivedPayments` summed by item, most first, when the asking
    /// player may administrate the ticker (`mayAdministrate`); empty otherwise.
    StockTicker { payments: Vec<Count> },
    Canister {
        contents: Option<(crate::tank::Fluid, u32)>,
        capacity: u32,
    },
    /// Seconds of air, including the Capacity bonus.
    Backtank { air: i32, capacity: i32 },
}

/// A client's request: the block it looks at.
pub fn encode_request(pos: [i32; 3]) -> Vec<u8> {
    pos.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub fn decode_request(data: &[u8]) -> Option<[i32; 3]> {
    let mut r = Reader(data);
    let pos = r.pos()?;
    r.0.is_empty().then_some(pos)
}

/// The server's answer for the block at `pos`.
pub fn encode(pos: [i32; 3], facts: &Facts) -> Vec<u8> {
    let mut out = encode_request(pos);
    let put_counts = |out: &mut Vec<u8>, list: &[Count]| {
        let n = list.len().min(u16::MAX as usize);
        out.extend_from_slice(&(n as u16).to_le_bytes());
        for c in &list[..n] {
            put_count(out, c);
        }
    };
    match facts {
        Facts::Chute {
            pull,
            push,
            motion,
            item,
        } => {
            out.push(0);
            for v in [pull, push, motion] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            put_option(&mut out, item.as_ref());
        }
        Facts::Tunnel { stacks } => {
            out.push(1);
            put_counts(&mut out, stacks);
        }
        Facts::Deployer {
            punch,
            held,
            overflow,
        } => {
            out.push(2);
            out.push(u8::from(*punch));
            put_option(&mut out, held.as_ref());
            out.push(u8::from(*overflow));
        }
        Facts::HosePulley { infinite } => {
            out.push(3);
            out.push(u8::from(*infinite));
        }
        Facts::Frogport { failed } => {
            out.push(4);
            out.push(u8::from(*failed));
        }
        Facts::StockTicker { payments } => {
            out.push(5);
            put_counts(&mut out, payments);
        }
        Facts::Canister { contents, capacity } => {
            out.push(6);
            out.extend_from_slice(&capacity.to_le_bytes());
            // A fluid key can include potion components, longer than an item id.
            if let Some((fluid, amount)) = contents {
                let key = fluid.key();
                out.extend_from_slice(&(key.len() as u32).to_le_bytes());
                out.extend_from_slice(key.as_bytes());
                out.extend_from_slice(&amount.to_le_bytes());
            } else {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
        }
        Facts::Backtank { air, capacity } => {
            out.push(7);
            out.extend_from_slice(&air.to_le_bytes());
            out.extend_from_slice(&capacity.to_le_bytes());
        }
    }
    out
}

pub fn decode(data: &[u8]) -> Option<([i32; 3], Facts)> {
    let mut r = Reader(data);
    let pos = r.pos()?;
    let facts = match r.byte()? {
        0 => Facts::Chute {
            pull: r.float()?,
            push: r.float()?,
            motion: r.float()?,
            item: r.option()?,
        },
        1 => Facts::Tunnel {
            stacks: r.counts()?,
        },
        2 => Facts::Deployer {
            punch: r.byte()? != 0,
            held: r.option()?,
            overflow: r.byte()? != 0,
        },
        3 => Facts::HosePulley {
            infinite: r.byte()? != 0,
        },
        4 => Facts::Frogport {
            failed: r.byte()? != 0,
        },
        5 => Facts::StockTicker {
            payments: r.counts()?,
        },
        6 => {
            let capacity = u32::from_le_bytes(r.four()?);
            let len = u32::from_le_bytes(r.four()?) as usize;
            let contents = if len == 0 {
                None
            } else {
                let key = std::str::from_utf8(r.take(len)?).ok()?;
                Some((
                    crate::tank::Fluid::of_key(key)?,
                    u32::from_le_bytes(r.four()?),
                ))
            };
            Facts::Canister { contents, capacity }
        }
        7 => Facts::Backtank {
            air: r.int()?,
            capacity: r.int()?,
        },
        _ => return None,
    };
    r.0.is_empty().then_some((pos, facts))
}

fn put_count(out: &mut Vec<u8>, (id, n): &Count) {
    let b = &id.as_bytes()[..id.len().min(255)];
    out.push(b.len() as u8);
    out.extend_from_slice(b);
    out.extend_from_slice(&n.to_le_bytes());
}

fn put_option(out: &mut Vec<u8>, c: Option<&Count>) {
    match c {
        Some(c) => {
            out.push(1);
            put_count(out, c);
        }
        None => out.push(0),
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn four(&mut self) -> Option<[u8; 4]> {
        self.take(4)?.try_into().ok()
    }
    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.four()?))
    }
    fn float(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.four()?))
    }
    fn pos(&mut self) -> Option<[i32; 3]> {
        Some([self.int()?, self.int()?, self.int()?])
    }
    fn count(&mut self) -> Option<Count> {
        let n = usize::from(self.byte()?);
        let id = String::from_utf8(self.take(n)?.to_vec()).ok()?;
        Some((id, u32::from_le_bytes(self.four()?)))
    }
    fn option(&mut self) -> Option<Option<Count>> {
        match self.byte()? {
            0 => Some(None),
            1 => Some(Some(self.count()?)),
            _ => None,
        }
    }
    fn counts(&mut self) -> Option<Vec<Count>> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().ok()?);
        (0..n).map(|_| self.count()).collect()
    }
}

/// The client's language: a key's text (its en_us text when the key is missing), and an item's
/// name (`Component.translatable(getDescriptionId())`).
pub trait Lang {
    fn tr(&self, key: &str, english: &str) -> String;
    fn item(&self, id: &str) -> String;
    /// A fluid's name (`FluidStack.getHoverName`).
    fn fluid(&self, fluid: crate::tank::Fluid) -> String {
        fluid.name()
    }
}

/// en_us, for tests.
#[cfg(test)]
pub(crate) struct En;
#[cfg(test)]
impl Lang for En {
    fn tr(&self, _key: &str, english: &str) -> String {
        english.to_owned()
    }
    fn item(&self, id: &str) -> String {
        match id {
            "minecraft:iron_ingot" => "Iron Ingot".into(),
            other => other.into(),
        }
    }
}

/// A language that answers every key with the key itself in brackets, for tests: whatever text
/// a tooltip shows outside them was never asked of the client's language.
#[cfg(test)]
pub(crate) struct Keys;
#[cfg(test)]
impl Lang for Keys {
    fn tr(&self, key: &str, _english: &str) -> String {
        format!("[{key}]")
    }
    fn item(&self, id: &str) -> String {
        format!("[{id}]")
    }
    fn fluid(&self, fluid: crate::tank::Fluid) -> String {
        format!("[{}]", fluid.id())
    }
}

/// The words of `lines` outside [`Keys`]' brackets: English a tooltip would show in any language.
#[cfg(test)]
pub(crate) fn untranslated(lines: &[Line]) -> Vec<String> {
    let mut out = Vec::new();
    for l in lines {
        let text: String = l.iter().map(|(t, _)| t.as_str()).collect();
        let mut depth = 0;
        let bare: String = text
            .chars()
            .map(|c| {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    c if depth == 0 => return c,
                    _ => {}
                }
                ' '
            })
            .collect();
        out.extend(
            bare.split(|c: char| !c.is_alphabetic())
                .filter(|w| w.len() > 1)
                .map(str::to_owned),
        );
    }
    out
}

/// `v` in `unit`s: Java's `LangNumberFormat` and the unit's translation right after it.
pub fn stress(v: f64, lang: &dyn Lang) -> String {
    format!(
        "{}{}",
        number(v),
        lang.tr("create.generic.unit.stress", "su")
    )
}

/// Millibuckets, as [`stress`].
pub fn millibuckets(v: f64, lang: &dyn Lang) -> String {
    format!(
        "{}{}",
        number(v),
        lang.tr("create.generic.unit.millibuckets", "mB")
    )
}

/// `gui.goggles.generator_stats`, the header over a generator's capacity.
pub fn generator_stats(lang: &dyn Lang) -> Line {
    let text = lang.tr("create.gui.goggles.generator_stats", "Generator Stats:");
    goggles(0, vec![(text, WHITE)])
}

/// `gui.goggles.kinetic_stats`, the header over a consumer's impact.
pub fn kinetic_stats(lang: &dyn Lang) -> Line {
    let text = lang.tr("create.gui.goggles.kinetic_stats", "Kinetic Stats:");
    goggles(0, vec![(text, WHITE)])
}

/// `KineticBlockEntity.addStressImpactStats` / `GeneratingKineticBlockEntity`'s two lines: the
/// stat's label, then its value and "at current speed".
pub fn stress_lines(capacity: bool, su: f64, lang: &dyn Lang) -> [Line; 2] {
    let label = if capacity {
        lang.tr(
            "create.tooltip.capacityProvided",
            "Kinetic Stress Capacity:",
        )
    } else {
        lang.tr("create.tooltip.stressImpact", "Kinetic Stress Impact:")
    };
    let now = lang.tr("create.gui.goggles.at_current_speed", "at current speed");
    [
        goggles(0, vec![(label, GRAY)]),
        goggles(
            1,
            vec![(stress(su, lang), 0x55FFFF), (format!(" {now}"), 0x555555)],
        ),
    ]
}

/// `gui.contraptions.not_fast_enough`: the hint under a block named `name` that turns too slow.
pub fn not_fast_enough(name: &str, lang: &dyn Lang) -> String {
    let text = lang.tr(
        "create.gui.contraptions.not_fast_enough",
        "It appears that this %1$s is _not_ rotating with _enough_ _speed_.",
    );
    fill(&text, &[name])
}

/// `%1$s`, `%2$s` (and a bare `%s` as the first) of a translation filled in.
pub fn fill(text: &str, args: &[&str]) -> String {
    let mut out = text.to_owned();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("%{}$s", i + 1), a);
    }
    if let Some(first) = args.first() {
        out = out.replacen("%s", first, 1);
    }
    out
}

/// A hint (`TooltipHelper.addHint`): its key; the title is `<key>.title`, gold, and the text
/// is wrapped grey and white by the glue (`cutTextComponent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hint {
    pub key: &'static str,
    pub title: &'static str,
    pub text: &'static str,
}

/// `createdieselgenerators.hint.distiller_full`: a tower waiting for room in an output.
pub const DISTILLER_FULL: Hint = Hint {
    key: "createdieselgenerators.hint.distiller_full",
    title: "Output Tank Full",
    text: "It appears this _Distillation Tower_ has a full output tank. Ensure every _Tank_ has \
           enough space for the outputs.",
};

pub const HOSE_PULLEY: Hint = Hint {
    key: "create.hint.hose_pulley",
    title: "Bottomless Supply",
    text: "The targeted body of fluid is considered infinite.",
};

pub const FULL_DEPLOYER: Hint = Hint {
    key: "create.hint.full_deployer",
    title: "Deployer cannot activate",
    text: "It appears this _Deployer_ contains _excess_ _items_ that need to be _extracted._ Use \
           a _hopper,_ _funnel_ or other means to free it from its overflow.",
};

pub const BLOCKED_FROGPORT: Hint = Hint {
    key: "create.hint.blocked_frogport",
    title: "Contains Packages",
    text: "A _Package_ caught by this _Frogport_ could not be transferred to the _inventory_ \
           _below._ Could it be full?",
};

pub const ARM_NO_TARGETS: Hint = Hint {
    key: "create.hint.mechanical_arm_no_targets",
    title: "No Targets",
    text: "It appears this _Mechanical_ _Arm_ has not been assigned any _targets._ Select belts, \
           depots, funnels and other blocks by _right-clicking_ them while _holding_ the \
           _Mechanical_ _Arm_ in your _hand_.",
};

/// What the goggles' tooltip shows of `facts` (`addToGoggleTooltip`), without the hint. A
/// deployer's lines end before its stress, which the overlay adds after a blank line
/// (`addStressImpactStats`).
pub fn goggle_lines(facts: &Facts, lang: &dyn Lang) -> Vec<Line> {
    let line = |text: String, rgb: u32| goggles(0, vec![(text, rgb)]);
    let mut lines = Vec::new();
    match facts {
        Facts::Canister { contents, capacity } => {
            let mut tank = crate::tank::Tank::default();
            if let Some((fluid, amount)) = contents {
                tank.fluid = Some(*fluid);
                tank.amount = *amount;
            }
            return crate::tank::tooltip(tank, *capacity, lang);
        }
        Facts::Backtank { air, capacity } => {
            let time = |s: i32| format!("{}:{:02}", s / 60, s % 60);
            lines.push(line(lang.tr("block.minecraft.air", "Air"), WHITE));
            lines.push(goggles(
                1,
                vec![
                    (time(*air), GOLD),
                    (" / ".into(), GRAY),
                    (time(*capacity), DARK_GRAY),
                ],
            ));
        }
        // `ChuteBlockEntity.addToGoggleTooltip`.
        Facts::Chute {
            pull,
            push,
            motion,
            item,
        } => {
            lines.push(line(
                lang.tr("create.tooltip.chute.header", "Chute Information"),
                WHITE,
            ));
            if *pull == 0.0 && *push == 0.0 {
                lines.push(line(
                    lang.tr("create.tooltip.chute.no_fans_attached", "No attached fans"),
                    GRAY,
                ));
            }
            if *pull != 0.0 {
                lines.push(line(
                    if *pull > 0.0 {
                        lang.tr("create.tooltip.chute.fans_pull_up", "Fans pull from Above")
                    } else {
                        lang.tr(
                            "create.tooltip.chute.fans_push_down",
                            "Fans push from Above",
                        )
                    },
                    GRAY,
                ));
            }
            if *push != 0.0 {
                lines.push(line(
                    if *push > 0.0 {
                        lang.tr("create.tooltip.chute.fans_push_up", "Fans push from Below")
                    } else {
                        lang.tr(
                            "create.tooltip.chute.fans_pull_down",
                            "Fans pull from Below",
                        )
                    },
                    GRAY,
                ));
            }
            let way = if *motion < 0.0 {
                lang.tr(
                    "create.tooltip.chute.items_move_down",
                    "Items move Downward",
                )
            } else {
                lang.tr("create.tooltip.chute.items_move_up", "Items move Upward")
            };
            lines.push(line(format!("-> {way}"), YELLOW));
            if let Some((id, n)) = item {
                let text = lang.tr("create.tooltip.chute.contains", "Contains: %1$s x%2$s");
                lines.push(line(fill(&text, &[&lang.item(id), &n.to_string()]), GREEN));
            }
        }
        // `BrassTunnelBlockEntity.addToGoggleTooltip`: nothing when the group holds nothing.
        Facts::Tunnel { stacks } => {
            if stacks.is_empty() {
                return lines;
            }
            lines.push(line(
                lang.tr(
                    "create.tooltip.brass_tunnel.contains",
                    "Currently distributing:",
                ),
                WHITE,
            ));
            let entry = lang.tr("create.tooltip.brass_tunnel.contains_entry", "> %1$s x%2$s");
            for (id, n) in stacks {
                lines.push(line(fill(&entry, &[&lang.item(id), &n.to_string()]), GRAY));
            }
            lines.push(line(
                lang.tr(
                    "create.tooltip.brass_tunnel.retrieve",
                    "Right-Click to retrieve",
                ),
                DARK_GRAY,
            ));
        }
        // `DeployerBlockEntity.addToGoggleTooltip`, before its stress.
        Facts::Deployer { punch, held, .. } => {
            lines.push(line(
                lang.tr("create.tooltip.deployer.header", "Deployer Information"),
                WHITE,
            ));
            lines.push(deployer_mode(*punch, lang));
            if let Some((id, n)) = held {
                let text = lang.tr("create.tooltip.deployer.contains", "Item: %1$s x%2$s");
                lines.push(line(fill(&text, &[&lang.item(id), &n.to_string()]), GREEN));
            }
        }
        Facts::HosePulley { .. } | Facts::Frogport { .. } => {}
        // `StockTickerBlockEntity.addToTooltip`, with or without goggles.
        Facts::StockTicker { .. } => {}
    }
    lines
}

/// `DeployerBlockEntity`'s mode line.
pub fn deployer_mode(punch: bool, lang: &dyn Lang) -> Line {
    let text = if punch {
        lang.tr("create.tooltip.deployer.punching", "Mode: Attack")
    } else {
        lang.tr("create.tooltip.deployer.using", "Mode: Use")
    };
    goggles(0, vec![(text, YELLOW)])
}

/// `StockTickerBlockEntity.addToTooltip`: its payments, none when there are none (or the
/// player may not take them).
pub fn ticker_lines(payments: &[Count], lang: &dyn Lang) -> Vec<Line> {
    if payments.is_empty() {
        return Vec::new();
    }
    let line = |text: String, rgb: u32| goggles(0, vec![(text, rgb)]);
    let mut lines = vec![line(
        lang.tr(
            "create.stock_ticker.contains_payments",
            "Contains payments:",
        ),
        WHITE,
    )];
    for (id, n) in payments {
        lines.push(line(format!("{} x{n}", lang.item(id)), GREEN));
    }
    lines.push(line(
        lang.tr("create.stock_ticker.click_to_retrieve", "Click to retrieve"),
        GRAY,
    ));
    lines
}

/// `InventorySummary.getStacksByCount`: the stacks summed by item, most first (equal counts in
/// the order first met).
pub fn by_count(stacks: impl IntoIterator<Item = Count>) -> Vec<Count> {
    let mut out: Vec<Count> = Vec::new();
    for (id, n) in stacks {
        if n == 0 {
            continue;
        }
        match out.iter_mut().find(|(i, _)| *i == id) {
            Some(c) => c.1 += n,
            None => out.push((id, n)),
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}

/// `BasinBlockEntity.addToGoggleTooltip`: its stacks (by slot) and fluids (by tank); nothing
/// when it holds neither.
pub fn basin_lines(items: &[Count], fluids: &[(String, u32)], lang: &dyn Lang) -> Vec<Line> {
    if items.is_empty() && fluids.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![goggles(
        0,
        vec![(
            lang.tr("create.gui.goggles.basin_contents", "Basin Contents:"),
            WHITE,
        )],
    )];
    for (id, n) in items {
        lines.push(goggles(
            1,
            vec![(lang.item(id), GRAY), (format!(" x{n}"), GREEN)],
        ));
    }
    let mb = lang.tr("create.generic.unit.millibuckets", "mB");
    for (name, amount) in fluids {
        lines.push(goggles(
            1,
            vec![
                (format!("{name} "), GRAY),
                (format!("{}{mb}", number(f64::from(*amount))), BLUE),
            ],
        ));
    }
    lines
}

/// ChatFormatting BLUE.
pub const BLUE: u32 = 0x5555FF;

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.iter().map(|(t, _)| t.as_str()).collect())
            .collect()
    }

    #[test]
    fn portable_tanks_use_goggles_and_their_enchanted_limits() {
        use crate::Block;
        use crate::tank::{Fluid, Tank, tooltip};
        for b in [
            Block::CopperBacktank,
            Block::NetheriteBacktank,
            Block::CreatedieselgeneratorsCanister,
        ] {
            assert_eq!(asked(b), Some(true));
        }
        let diesel = Fluid::of_key("createdieselgenerators:diesel").unwrap();
        for contents in [None, Some((diesel, 4931))] {
            let facts = Facts::Canister {
                contents,
                capacity: 6000,
            };
            let tank = Tank {
                fluid: contents.map(|v| v.0),
                amount: contents.map_or(0, |v| v.1),
            };
            assert_eq!(goggle_lines(&facts, &Keys), tooltip(tank, 6000, &Keys));
        }
        let air = Facts::Backtank {
            air: 477,
            capacity: 1500,
        };
        let lines = text(&goggle_lines(&air, &Keys));
        assert_eq!(lines[0].trim(), "[block.minecraft.air]");
        assert_eq!(lines[1].trim(), "7:57 / 25:00");
    }

    #[test]
    fn every_fact_survives_the_wire() {
        let all = [
            Facts::Canister {
                contents: None,
                capacity: 4000,
            },
            Facts::Canister {
                contents: Some((
                    crate::tank::Fluid::of_key("createdieselgenerators:diesel").unwrap(),
                    4931,
                )),
                capacity: 6000,
            },
            Facts::Backtank {
                air: 477,
                capacity: 1500,
            },
            Facts::Chute {
                pull: 0.0,
                push: -32.5,
                motion: -0.2,
                item: Some(("minecraft:iron_ingot".into(), 16)),
            },
            Facts::Chute {
                pull: 64.0,
                push: 0.0,
                motion: 0.4,
                item: None,
            },
            Facts::Tunnel {
                stacks: vec![("a:b".into(), 1), ("c:d".into(), 64)],
            },
            Facts::Tunnel { stacks: vec![] },
            Facts::Deployer {
                punch: true,
                held: Some(("minecraft:stone".into(), 3)),
                overflow: true,
            },
            Facts::Deployer {
                punch: false,
                held: None,
                overflow: false,
            },
            Facts::HosePulley { infinite: true },
            Facts::Frogport { failed: true },
            Facts::StockTicker {
                payments: vec![("minecraft:emerald".into(), 128)],
            },
        ];
        for f in all {
            let bytes = encode([-3, 70, 1 << 20], &f);
            assert_eq!(decode(&bytes), Some(([-3, 70, 1 << 20], f.clone())));
            // A cut message reads as nothing, not as other facts.
            assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        }
        assert_eq!(
            decode_request(&encode_request([1, -2, 3])),
            Some([1, -2, 3])
        );
        assert_eq!(decode_request(&[0; 11]), None);
        assert_eq!(decode_request(&[0; 13]), None);
    }

    #[test]
    fn a_chute_reads_as_in_create() {
        let still = Facts::Chute {
            pull: 0.0,
            push: 0.0,
            motion: -0.2,
            item: Some(("minecraft:iron_ingot".into(), 16)),
        };
        assert_eq!(
            text(&goggle_lines(&still, &En)),
            [
                "    Chute Information",
                "    No attached fans",
                "    -> Items move Downward",
                "    Contains: Iron Ingot x16",
            ]
        );
        let blown = Facts::Chute {
            pull: 0.0,
            push: 64.0,
            motion: 0.05,
            item: None,
        };
        assert_eq!(
            text(&goggle_lines(&blown, &En)),
            [
                "    Chute Information",
                "    Fans push from Below",
                "    -> Items move Upward",
            ]
        );
        let reversed = Facts::Chute {
            pull: -64.0,
            push: -64.0,
            motion: -0.4,
            item: None,
        };
        assert_eq!(
            text(&goggle_lines(&reversed, &En))[1..3],
            ["    Fans push from Above", "    Fans pull from Below"]
        );
    }

    #[test]
    fn a_tunnel_shows_its_group_only_when_it_holds_something() {
        assert!(goggle_lines(&Facts::Tunnel { stacks: vec![] }, &En).is_empty());
        let lines = goggle_lines(
            &Facts::Tunnel {
                stacks: vec![("minecraft:iron_ingot".into(), 3)],
            },
            &En,
        );
        assert_eq!(
            text(&lines),
            [
                "    Currently distributing:",
                "    > Iron Ingot x3",
                "    Right-Click to retrieve",
            ]
        );
        assert_eq!(lines[2][1].1, DARK_GRAY);
    }

    #[test]
    fn a_basin_lists_stacks_then_fluids_and_hides_when_empty() {
        assert!(basin_lines(&[], &[], &En).is_empty());
        let lines = basin_lines(
            &[("minecraft:iron_ingot".into(), 2)],
            &[("Water".into(), 1500)],
            &En,
        );
        assert_eq!(
            text(&lines),
            [
                "    Basin Contents:",
                "     Iron Ingot x2",
                "     Water 1,500mB",
            ]
        );
        assert_eq!(lines[1][2].1, GREEN);
        assert_eq!(lines[2][2].1, BLUE);
    }

    #[test]
    fn payments_sum_by_item_most_first() {
        let sum = by_count([
            ("a".to_string(), 3),
            ("b".to_string(), 10),
            ("a".to_string(), 64),
            ("c".to_string(), 0),
        ]);
        assert_eq!(sum, [("a".to_string(), 67), ("b".to_string(), 10)]);
        assert!(ticker_lines(&[], &En).is_empty());
        assert_eq!(
            text(&ticker_lines(&sum, &En)),
            [
                "    Contains payments:",
                "    a x67",
                "    b x10",
                "    Click to retrieve",
            ]
        );
    }

    #[test]
    fn a_deployer_names_its_item_and_count() {
        let f = Facts::Deployer {
            punch: false,
            held: Some(("minecraft:iron_ingot".into(), 5)),
            overflow: false,
        };
        assert_eq!(
            text(&goggle_lines(&f, &En)),
            [
                "    Deployer Information",
                "    Mode: Use",
                "    Item: Iron Ingot x5"
            ]
        );
        assert_eq!(text(&[deployer_mode(true, &En)]), ["    Mode: Attack"]);
    }

    #[test]
    fn fill_takes_numbered_and_bare_arguments() {
        assert_eq!(fill("> %1$s x%2$s", &["A", "2"]), "> A x2");
        assert_eq!(fill("%s!", &["A"]), "A!");
    }
}

//! The hand tools' glue (`create_engine::diesel::tools`): the chemical sprayer, the lighter
//! and the hammer. D6.
//!
//! The three are kept as the mod's own data components, registered in `component_types`
//! (`CDGDataComponents`): a tool's tank (`FLUID_CONTENTS`, a fluid stack's `{id, amount}`), the
//! lighter's lid (`LIGHTER_STATE`, its state's name) and the hammer's work piece
//! (`PROCESSING_ITEM`, the item's saved stack). The rules are the engine's; this reads the stacks
//! and the world and applies them. The spout and item drain fill and empty any item of
//! `create_engine::diesel::fluid_items::TANK_ITEMS` through [`item_tank`].
//!
//! - The sprayer (`ChemicalSprayerItem`): used while its tank holds anything, for up to 1000
//!   ticks; every other tick a shot (`spray`) leaves from its holder's feet and 1.5 up, aimed
//!   within 5° of the look; the tank is written back every 25th tick (Java's: a survival player
//!   loses 1 mB in 50 ticks). Create's mixing sound plays every other tick. It takes Create's
//!   Capacity (+100 mB a level).
//! - The lighter (`LighterItem`): a use opens it, lit when its fluid burns (1 mB), unlit when
//!   sneaking; an open one closes. A lit one used on a campfire, a candle, a candle cake or a
//!   `#createdieselgenerators:lighter_lightable` block lights it, else sets fire before the
//!   clicked face. Lit and dropped, water puts it out. Fuel blasts are disabled (CORE-EXPLODE-01).
//! - The hammer (`HammerItem`): used with a `createdieselgenerators:hammering` ingredient in the
//!   other hand, it takes one and beats it for 90 ticks, then gives the recipe's result and
//!   wears by one; let go early, it gives the piece back. Every 10th tick the anvil rings and 30
//!   crumbs of the piece fly.
//!
//! Java plays the sprayer's and hammer's sounds and crumbs on each client (`onUseTick` there);
//! here the server sends them to everyone near, which is what every client of a Java server sees.

use crate::glue::items::{creative, give_back, held, set_held, sneaking};
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedStack as _;
use crate::platform::text::TextStyle;
use crate::platform::{
    BlockState, ClientHost, Compound, Hand, Host, HostSide, HostTransaction, InteractionResult,
    ItemPart, ItemStack, ParticleKey, ParticleOptions, PlayerRef, ReleaseUsingEvent, ServerHost,
    SoundSource, Tag, Text, TooltipEvent, UseDurationEvent, UseItemEvent, UseOnEvent,
};
use create_engine::diesel::fluid_items;
use create_engine::diesel::fuel::fuels;
use create_engine::diesel::tools::{self as rules, LighterState};
use create_engine::tank::Fluid;
use std::sync::{Mutex, OnceLock};

/// `CDGDataComponents.FLUID_CONTENTS`.
pub(crate) const FLUID: &str = create_engine::diesel::fluid_items::COMPONENT;
/// `CDGDataComponents.LIGHTER_STATE`.
pub(crate) const LIGHTER_STATE: &str = "createdieselgenerators:lighter_state";
/// `CDGDataComponents.PROCESSING_ITEM`: the hammer's work piece.
pub(crate) const PROCESSING: &str = "createdieselgenerators:processing_item";
/// `CDGTags.LIGHTER_LIGHTABLE`.
const LIGHTABLE: &str = "createdieselgenerators:lighter_lightable";

/// The `minecraft:item` particle type, for the hammer's crumbs.
static ITEM_PARTICLE: OnceLock<ParticleKey> = OnceLock::new();

// ---- the mod's components ----

/// Every component of the mod's own, for `component_types` (`CDGDataComponents`).
pub(crate) const COMPONENTS: [&str; 3] = [FLUID, LIGHTER_STATE, PROCESSING];

/// `FLUID_CONTENTS` (`SimpleFluidContent`): a fluid stack, `{id, amount}`.
pub(crate) struct FluidContents;

impl crate::platform::Component for FluidContents {
    type Value = (Fluid, u32);
    fn id(&self) -> &str {
        FLUID
    }
    fn decode(&self, value: &Tag) -> Option<(Fluid, u32)> {
        tank_of(value)
    }
    fn encode(&self, value: (Fluid, u32)) -> Tag {
        tank_tag(Some(value)).unwrap_or_else(|| Tag::Compound(Compound::new()))
    }
}

/// `LIGHTER_STATE`: the lid's state by name.
pub(crate) struct LighterStateComponent;

impl crate::platform::Component for LighterStateComponent {
    type Value = LighterState;
    fn id(&self) -> &str {
        LIGHTER_STATE
    }
    fn decode(&self, value: &Tag) -> Option<LighterState> {
        lighter_state_of(value)
    }
    fn encode(&self, value: LighterState) -> Tag {
        Tag::String(value.name().into())
    }
}

/// `PROCESSING_ITEM`: the hammer's work piece, a saved stack.
pub(crate) struct ProcessingItem;

impl crate::platform::Component for ProcessingItem {
    type Value = Compound;
    fn id(&self) -> &str {
        PROCESSING
    }
    fn decode(&self, value: &Tag) -> Option<Compound> {
        match value {
            Tag::Compound(c) => Some(c.clone()),
            _ => None,
        }
    }
    fn encode(&self, value: Compound) -> Tag {
        Tag::Compound(value)
    }
}

// ---- the tank in the stack ----

/// The tank a saved `FLUID_CONTENTS` holds: none when empty.
pub(crate) fn tank_of(t: &Tag) -> Option<(Fluid, u32)> {
    let Tag::Compound(t) = t else {
        return None;
    };
    let Some(Tag::String(id)) = t.get(&"id".into()) else {
        return None;
    };
    let fluid = Fluid::of_key(&id.to_string_lossy())?;
    match t.get(&"amount".into()) {
        Some(Tag::Int(a)) if *a > 0 => Some((fluid, *a as u32)),
        _ => None,
    }
}

/// The tank `stack` holds (`readFluid`).
pub(crate) fn tank(stack: &ItemStack) -> Option<(Fluid, u32)> {
    stack.get(&FluidContents)
}

/// The saved tank: none for an empty one.
pub(crate) fn tank_tag(tank: Option<(Fluid, u32)>) -> Option<Tag> {
    let (fluid, amount) = tank.filter(|(_, a)| *a > 0)?;
    Some(Tag::Compound(Compound::from([
        ("id".into(), Tag::String(fluid.key().as_str().into())),
        (
            "amount".into(),
            Tag::Int(amount.min(i32::MAX as u32) as i32),
        ),
    ])))
}

/// `writeFluid`: an empty tank leaves no component (Java keeps an empty one; both read as
/// empty, `FluidHandlerItemStack.setContainerToEmpty` removes it).
pub(crate) fn set_tank(stack: &mut ItemStack, tank: Option<(Fluid, u32)>) {
    match tank.filter(|(_, a)| *a > 0) {
        Some(t) => {
            let _ = stack.set(&FluidContents, t);
        }
        None => stack.remove(&FluidContents),
    }
}

/// The tank of `stack` as the spout and drain see it, when its item is one of
/// `fluid_items::TANK_ITEMS`; None for any other item.
pub(crate) fn item_tank(host: &dyn Host, stack: &ItemStack) -> Option<fluid_items::Tank> {
    let item = fluid_items::tank_item(&stack.item().name(host))?;
    Some(fluid_items::Tank {
        fluid: tank(stack),
        capacity: item.capacity(enchantment_level(stack, rules::CAPACITY_ENCHANTMENT)),
        single: stack.count() == 1,
    })
}

/// One of `stack` with its tank holding `fluid` now (`FluidHandlerItemStack.getContainer`).
pub(crate) fn with_tank(stack: &ItemStack, fluid: Option<(Fluid, u32)>) -> Option<ItemStack> {
    let mut one = crate::glue::packages::body::with_count(stack, 1)?;
    set_tank(&mut one, fluid);
    Some(one)
}

/// A stack named as belts, depots and drains name it (`logistics::items::key_of`), when it is a
/// tank item: the stack and its tank.
pub(crate) fn keyed_tank(host: &dyn Host, key: &str) -> Option<(ItemStack, fluid_items::Tank)> {
    let id = key.split_once('#').map_or(key, |(id, _)| id);
    fluid_items::tank_item(id)?;
    let stack = crate::glue::logistics::items::stack_of(host, key, 1)?;
    let tank = item_tank(host, &stack)?;
    Some((stack, tank))
}

/// The spout filled `amount` of `fluid` into the tank item named `key`: what it is called now.
pub(crate) fn filled_key(host: &dyn Host, key: &str, fluid: Fluid, amount: u32) -> Option<String> {
    let (stack, mut t) = keyed_tank(host, key)?;
    (fluid_items::fill(&mut t, fluid, amount) == amount).then_some(())?;
    let filled = with_tank(&stack, t.fluid)?;
    Some(crate::glue::logistics::items::key_of(host, &filled))
}

/// `GenericItemEmptying.emptyItem` of the tank item named `key`: a bucket's worth at most of its
/// fluid, and the item left, named as it now is. None for another item or an empty tank.
pub(crate) fn tank_emptying(host: &dyn Host, key: &str) -> Option<create_engine::drain::Emptying> {
    let (stack, mut t) = keyed_tank(host, key)?;
    let (fluid, amount) = fluid_items::drain(&mut t, fluid_items::DRAIN_STEP)?;
    let left = with_tank(&stack, t.fluid)?;
    Some(create_engine::drain::Emptying {
        fluid,
        amount,
        leftover: Some(crate::glue::logistics::items::key_of(host, &left)),
    })
}

/// The level of `enchantment` on `stack` (`minecraft:enchantments`), 0 without it.
fn enchantment_level(stack: &ItemStack, enchantment: &str) -> u32 {
    let levels = stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:enchantments".into()).cloned());
    match levels {
        Some(Tag::Compound(c)) => match c.get(&enchantment.into()) {
            Some(Tag::Int(v)) => (*v).max(0) as u32,
            _ => 0,
        },
        _ => 0,
    }
}

/// `FueledToolItem.getCapacity`.
pub(crate) fn capacity(stack: &ItemStack) -> u32 {
    rules::capacity(enchantment_level(stack, rules::CAPACITY_ENCHANTMENT))
}

/// Whether a tank's fluid burns (`FuelType.getTypeFor(..).isFlammable`); an empty one doesn't.
fn burns(tank: Option<(Fluid, u32)>) -> bool {
    tank.is_some_and(|(f, _)| rules::flammable(f, &fuels()))
}

/// `CreateLang.number`: grouped by thousands.
fn number(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn style(color: &str) -> TextStyle {
    let mut s = TextStyle::default();
    s.color = Some(color.to_owned());
    s
}

/// `FueledToolItem.createTooltip`: the fluid and how much of the capacity it fills, or empty.
fn tank_tooltip(host: &dyn ClientHost, stack: &ItemStack, lines: &mut Vec<(Text, u32)>) {
    const GRAY: u32 = 0xFFAA_AAAA;
    let Some((fluid, amount)) = tank(stack) else {
        let empty = Text::translate("createdieselgenerators.tooltip.empty", Vec::new())
            .with_style(style("gray"));
        lines.push((empty, GRAY));
        return;
    };
    let name = {
        use create_engine::goggles::Lang as _;
        crate::glue::interaction::ClientLang(host).fluid(fluid)
    };
    let mb = || Text::translate("create.generic.unit.millibuckets", Vec::new());
    let line = Text::literal(name)
        .with_style(style("gray"))
        .append(Text::literal(" "))
        .append(Text::literal(number(amount)).with_style(style("gold")))
        .append(mb().with_style(style("gold")))
        .append(Text::literal(" / "))
        .append(Text::literal(number(capacity(stack))).with_style(style("gray")))
        .append(mb().with_style(style("gray")));
    lines.push((line, GRAY));
}

/// `isBarVisible` / `getBarWidth` / `getBarColor`.
fn tank_bar(stack: &ItemStack, bar: &mut Option<(i32, u32)>) {
    *bar = tank(stack)
        .and_then(|(_, amount)| rules::bar(amount, capacity(stack)))
        .map(|w| (i32::from(w), rules::BAR_COLOR));
}

/// The player using an item, by entity id, else the one holding `stack`.
fn user(host: &dyn ServerHost, entity: Option<i32>, stack: &ItemStack) -> Option<PlayerRef> {
    let players = host.players().server_players();
    if let Some(id) = entity
        && let Some(p) = players
            .iter()
            .find(|p| i64::from(p.entity().id()) == i64::from(id))
    {
        return Some(*p);
    }
    players.into_iter().find(|p| {
        [Hand::Main, Hand::Off]
            .into_iter()
            .any(|h| held(host, *p, h).as_ref() == Some(stack))
    })
}

/// The hand of `player` holding `stack`.
fn hand_of(host: &dyn Host, player: PlayerRef, stack: &ItemStack) -> Option<Hand> {
    [Hand::Main, Hand::Off]
        .into_iter()
        .find(|h| held(host, player, *h).as_ref() == Some(stack))
}

fn other(hand: Hand) -> Hand {
    match hand {
        Hand::Main => Hand::Off,
        Hand::Off => Hand::Main,
    }
}

/// A random float of the level, as `level.getRandom().nextFloat()`.
fn random(host: &mut dyn ServerHost, level: crate::platform::LevelRef) -> f32 {
    level.with_random(host, |r| r.next_float()).unwrap_or(0.5)
}

// ---- the chemical sprayer ----

pub(crate) struct Sprayer;

#[crate::platform::sunrise_part]
impl ItemPart for Sprayer {
    /// `getUseDuration`: 1000.
    fn use_duration(&self, _host: &dyn Host, event: &mut UseDurationEvent<'_>) {
        event.duration = rules::SPRAY_USE_DURATION;
    }

    /// `use`: the use starts only while the tank holds anything (`UseAnim.NONE`).
    fn use_item(&self, _host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        if tank(event.stack).is_none() {
            return Some(InteractionResult::Fail);
        }
        None
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut crate::platform::ItemBarEvent<'_>) {
        tank_bar(event.stack, event.bar);
    }

    fn tooltip(&self, host: &dyn ClientHost, event: &mut TooltipEvent<'_, '_>) {
        let mut lines = Vec::new();
        tank_tooltip(host, event.stack, &mut lines);
        for line in lines {
            let _ = event.lines.push(line);
        }
    }

    /// `supportsEnchantment`: Create's Capacity as well.
    fn supports_enchantment(
        &self,
        _host: &dyn Host,
        event: &mut crate::platform::SupportsEnchantmentEvent<'_>,
    ) -> Option<bool> {
        (event.enchantment == rules::CAPACITY_ENCHANTMENT).then_some(true)
    }
}

/// `ChemicalSprayerItem.onUseTick` on the server (`count` the ticks of use left).
fn spray_tick(host: &mut dyn ServerHost, stack: &ItemStack, entity: Option<i32>, count: i32) {
    let id = stack.item().name(&*host);
    let lighter = match id.as_str() {
        rules::SPRAYER => false,
        rules::SPRAYER_LIGHTER => true,
        _ => return,
    };
    let Some((fluid, amount)) = tank(stack) else {
        return;
    };
    let Some(player) = user(&*host, entity, stack) else {
        return;
    };
    let Some(tick) = rules::spray_tick(amount, count, creative(&*host, player)) else {
        return;
    };
    let e = player.entity();
    let Some(level) = e.level(&*host) else {
        return;
    };
    if tick.shoot {
        let shot = rules::shot(fluid, lighter, &fuels());
        super::spray::spray(host, level, player, fluid, shot);
        // `AllSoundEvents.MIXING.playAt(level, blockPosition, .75f, 1, true)`: Create's two
        // compounded breaking sounds at an eighth of the volume and half the pitch.
        if let Some(at) = e.block_position(&*host) {
            let at = at.map(|v| f64::from(v) + 0.5);
            for sound in [
                "minecraft:block.gilded_blackstone.break",
                "minecraft:block.netherrack.break",
            ] {
                let _ = level.play_sound(
                    &mut *host,
                    sound,
                    at,
                    SoundSource::Blocks,
                    0.75 * 0.125,
                    0.5,
                    None,
                );
            }
        }
    }
    if let Some(left) = tick.write {
        let Some(hand) = hand_of(&*host, player, stack) else {
            return;
        };
        let mut next = stack.clone();
        set_tank(&mut next, Some((fluid, left)));
        let _ = set_held(host, player, hand, Some(next));
    }
}

// ---- the lighter ----

/// The lighter's lid as `LIGHTER_STATE` saves it.
pub(crate) fn lighter_state_of(t: &Tag) -> Option<LighterState> {
    match t {
        Tag::String(s) => LighterState::of_name(&s.to_string_lossy()),
        _ => None,
    }
}

/// The lighter's lid, None when never set.
pub(crate) fn lighter_state(stack: &ItemStack) -> Option<LighterState> {
    stack.get(&LighterStateComponent)
}

fn set_lighter_state(stack: &mut ItemStack, state: LighterState) {
    let _ = stack.set(&LighterStateComponent, state);
}

pub(crate) struct Lighter;

/// `level.playSound(player, pos, FLINTANDSTEEL_USE, BLOCKS, 1, 0.8 + 0.4 r)`. Java leaves out
/// the player, whose client played it already; here the client plays nothing, so all hear it.
fn flint_sound(host: &mut dyn ServerHost, level: crate::platform::LevelRef, pos: [i32; 3]) {
    let pitch = random(host, level) * 0.4 + 0.8;
    let _ = level.play_sound(
        host,
        "minecraft:item.flintandsteel.use",
        pos.map(|v| f64::from(v) + 0.5),
        SoundSource::Blocks,
        1.0,
        pitch,
        None,
    );
}

/// `LighterItem.use` on the server: the lid toggled, the fluid paid.
fn lighter_toggle(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    let Some(mut stack) = held(&*host, player, hand) else {
        return false;
    };
    let e = player.entity();
    if let (Some(level), Some(pos)) = (e.level(&*host), e.block_position(&*host)) {
        flint_sound(host, level, pos);
    }
    let fluid = tank(&stack);
    let (state, taken) = rules::lighter_use(
        lighter_state(&stack),
        sneaking(&*host, player),
        burns(fluid),
    );
    set_lighter_state(&mut stack, state);
    if taken > 0
        && let Some((f, amount)) = fluid
    {
        set_tank(&mut stack, Some((f, amount.saturating_sub(taken))));
    }
    set_held(host, player, hand, Some(stack))
}

#[crate::platform::sunrise_part]
impl ItemPart for Lighter {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Client(_) => Some(InteractionResult::Success),
            HostSide::Server(host) => {
                let player = host.player(event.player)?;
                lighter_toggle(host, player, event.hand);
                Some(InteractionResult::Success)
            }
        }
    }

    /// `LighterItem.useOn`.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Client(_) => Some(InteractionResult::Success),
            HostSide::Server(host) => Some(lighter_on(host, event)),
        }
    }

    /// `LighterItem.inventoryTick`: a lit lighter whose fluid stopped burning goes out.
    fn inventory_tick(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::InventoryTickEvent<'_>,
    ) {
        let Some((lid, fluid)) = event.place.with_stack(host, |s| {
            (s.get(&LighterStateComponent), s.get(&FluidContents))
        }) else {
            return;
        };
        let Some(next) = rules::lighter_inventory_tick(lid, burns(fluid)) else {
            return;
        };
        let place = event.place.clone();
        let _ = host.transaction(|host, tx| {
            place
                .edit(host, tx, |stack| {
                    let _ = stack.set(&LighterStateComponent, next);
                })
                .map_err(|_| ())
        });
    }

    fn item_bar(&self, _host: &dyn ClientHost, event: &mut crate::platform::ItemBarEvent<'_>) {
        tank_bar(event.stack, event.bar);
    }

    fn tooltip(&self, host: &dyn ClientHost, event: &mut TooltipEvent<'_, '_>) {
        let mut lines = Vec::new();
        tank_tooltip(host, event.stack, &mut lines);
        for line in lines {
            let _ = event.lines.push(line);
        }
    }

    /// `onEntityItemUpdate`: the dropped lighter's tick goes on as usual (`false`).
    fn on_entity_item_update(
        &self,
        event: &mut crate::platform::OnEntityItemUpdateEvent<'_>,
    ) -> crate::platform::Flow {
        dropped_lighter(event);
        crate::platform::Flow::Continue
    }
}

/// Whether `state` is a campfire, candle or candle cake that could be lit, or lighter-lightable
/// (`CampfireBlock.canLight`, `CandleBlock.canLight`, `CandleCakeBlock.canLight`, the tag).
fn lightable(lv: &crate::glue::server::ServerLevel<'_>, pos: [i32; 3], state: BlockState) -> bool {
    let tags = lv.host.tags();
    let block = state.block();
    let is = |tag: &str| crate::glue::block_in_tag(tags, block, tag) == Some(true);
    let flag = |key: &str| {
        lv.level
            .block_property(&*lv.host, pos, key)
            .is_some_and(|v| v == "true")
    };
    if is(LIGHTABLE) {
        return true;
    }
    (is("minecraft:campfires") || is("minecraft:candles") || is("minecraft:candle_cakes"))
        && !flag("waterlogged")
        && !flag("lit")
}

/// `BaseFireBlock.getState` where it may go (`canBePlacedAt`): soul fire on
/// `#soul_fire_base_blocks`, else fire fitted to the blocks around it
/// (`FireBlock.getStateForPlacement`), so long as the cell is air and the fire would survive.
pub(crate) fn fire_for(
    lv: &mut crate::glue::server::ServerLevel<'_>,
    pos: [i32; 3],
) -> Option<BlockState> {
    let here = lv.block_state(pos)?;
    if lv.state_name(here).as_deref() != Some("minecraft:air") {
        return None;
    }
    let below = lv.block_state([pos[0], pos[1] - 1, pos[2]])?;
    let soul = crate::glue::block_in_tag(
        lv.host.tags(),
        below.block(),
        "minecraft:soul_fire_base_blocks",
    ) == Some(true);
    let name = if soul {
        "minecraft:soul_fire"
    } else {
        "minecraft:fire"
    };
    let fire = crate::glue::trains::default_state(&*lv.host, name)?;
    let fire = if soul {
        fire
    } else {
        lv.level
            .update_from_neighbour_shapes(&mut *lv.host, pos, fire)
            .ok()?
    };
    if lv
        .state_name(fire)
        .as_deref()
        .map(|n| n.split('[').next().unwrap_or(n))
        != Some(name)
    {
        return None;
    }
    lv.level
        .can_survive(&*lv.host, pos, fire)
        .ok()
        .filter(|ok| *ok)
        .map(|_| fire)
}

/// `LighterItem.useOn` on the server.
fn lighter_on(host: &mut dyn ServerHost, event: &UseOnEvent<'_>) -> InteractionResult {
    let Some(player) = host.player(event.player) else {
        return InteractionResult::Pass;
    };
    if lighter_state(event.stack) != Some(LighterState::OpenIgnited) {
        lighter_toggle(host, player, event.hand);
        return InteractionResult::Success;
    }
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return InteractionResult::Pass;
    };
    let lit = {
        let Some(mut lv) = crate::glue::server::ServerLevel::new(host, &dimension) else {
            return InteractionResult::Pass;
        };
        let Some(state) = lv.block_state(event.pos) else {
            return InteractionResult::Pass;
        };
        if lightable(&lv, event.pos, state) {
            flint_sound(lv.host, lv.level, event.pos);
            lv.set_property(event.pos, "lit", "true", crate::glue::server::update_all());
            true
        } else {
            let at = std::array::from_fn(|i| event.pos[i] + event.face[i]);
            match fire_for(&mut lv, at) {
                Some(fire) => {
                    flint_sound(lv.host, lv.level, at);
                    lv.set_state(at, fire, crate::glue::server::update_all());
                    true
                }
                None => false,
            }
        }
    };
    if !lit {
        lighter_toggle(host, player, event.hand);
        return InteractionResult::Success;
    }
    // The fluid paid for the flame, or the lighter going out on an empty tank.
    let fluid = tank(event.stack);
    let (state, taken, failed) = rules::lighter_lit(fluid.map_or(0, |(_, a)| a), burns(fluid));
    let mut stack = event.stack.clone();
    set_lighter_state(&mut stack, state);
    if taken > 0
        && let Some((f, a)) = fluid
    {
        set_tank(&mut stack, Some((f, a.saturating_sub(taken))));
    }
    let _ = set_held(host, player, event.hand, Some(stack));
    if failed {
        InteractionResult::Fail
    } else {
        InteractionResult::Success
    }
}

/// `LighterItem.onEntityItemUpdate`: a lit lighter lying in water goes out with the candle's
/// hiss. A blast in fuel also requires fuel explosions to be enabled.
pub(crate) fn dropped_lighter(event: &mut crate::platform::OnEntityItemUpdateEvent<'_>) {
    let Some((item, at)) = event.subject.with_view(|v| (v.handle(), v.position())) else {
        return;
    };
    let host = event.subject.host();
    let Some(stack) = item.stack(&*host) else {
        return;
    };
    if stack.item().name(&*host) != rules::LIGHTER
        || lighter_state(&stack) != Some(LighterState::OpenIgnited)
    {
        return;
    }
    let Some(level) = item.entity().level(&*host) else {
        return;
    };
    let cell = at.map(|v| v.floor() as i32);
    let Some(fluid) = level.fluid_state(&*host, cell).filter(|f| !f.is_empty()) else {
        return;
    };
    let id = fluid.fluid.name(&*host);
    if matches!(id.as_str(), "minecraft:water" | "minecraft:flowing_water") {
        let mut out = stack.clone();
        set_lighter_state(&mut out, LighterState::Open);
        let _ = item.set_stack(&mut *host, Some(out));
        let _ = level.play_sound(
            &mut *host,
            "minecraft:block.candle.extinguish",
            at,
            SoundSource::Blocks,
            1.0,
            1.0,
            None,
        );
    } else if Fluid::of_registry_id(&id).is_some_and(|f| rules::detonates(f, &fuels())) {
        let _ = level.explode(
            &mut *host,
            None,
            at,
            rules::LIGHTER_EXPLOSION,
            true,
            crate::platform::ExplosionInteraction::None,
            crate::platform::ExplosionSettings::default(),
        );
    }
}

// ---- the hammer ----

/// The hammering recipes of the last data load: the ingredient's items, the result's item and
/// count, in the recipe manager's order (`getRecipeFor` takes the first that matches).
type Hammering = Vec<(Vec<String>, String, u32)>;
static HAMMERING: Mutex<Hammering> = Mutex::new(Vec::new());

/// Reads the hammering recipes (`createdieselgenerators:hammering`) of a data load.
pub(crate) fn read_recipes(cx: &dyn crate::platform::ReloadContext) {
    let table: Hammering = cx
        .recipes_of_type("createdieselgenerators:hammering")
        .iter()
        .filter_map(|r| {
            let json = &*r.json;
            let input =
                crate::glue::processing::recipes::ingredient(cx, json["ingredients"].get(0)?)?;
            let out = crate::glue::processing::recipes::output(cx, json["results"].get(0)?)?;
            Some((input, out.item, u32::from(out.count.max(1))))
        })
        .collect();
    *HAMMERING.lock().unwrap_or_else(|e| e.into_inner()) = table;
}

/// `HammerRecipe` for `item`: the result's item and count (`assemble`, the first result whole:
/// Java rolls the chances and drops the roll).
fn hammered(item: &str) -> Option<(String, u32)> {
    HAMMERING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(input, _, _)| input.iter().any(|i| i == item))
        .map(|(_, out, n)| (out.clone(), *n))
}

/// The hammer's work piece, from its saved `PROCESSING_ITEM`.
pub(crate) fn processing_of(host: &dyn Host, saved: Option<Compound>) -> Option<ItemStack> {
    ItemStack::from_nbt(host, &saved?)
}

pub(crate) struct Hammer;

#[crate::platform::sunrise_part]
impl ItemPart for Hammer {
    /// `getUseDuration`: 90.
    fn use_duration(&self, _host: &dyn Host, event: &mut UseDurationEvent<'_>) {
        event.duration = rules::HAMMER_USE_DURATION;
    }

    /// `use`: one of the other hand's hammerable items goes into the hammer and the use starts;
    /// else nothing. The server decides (the client has no recipes).
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let player = host.player(event.player)?;
        let hand = other(event.hand);
        let Some(item) =
            held(&*host, player, hand).filter(|i| hammered(&i.item().name(&*host)).is_some())
        else {
            return Some(InteractionResult::Fail);
        };
        let one = crate::glue::packages::body::with_count(&item, 1)?;
        let nbt = one.to_nbt(&*host)?;
        let mut hammer = event.stack.clone();
        let _ = hammer.set(&ProcessingItem, nbt);
        if !set_held(host, player, event.hand, Some(hammer)) {
            return Some(InteractionResult::Fail);
        }
        if !set_held(host, player, hand, item.shrink(1))
            && !set_held(host, player, event.hand, Some(event.stack.clone()))
        {
            crate::create_log!("[createdieselgenerators] hammer: a refused piece was not put back");
        }
        None
    }

    /// `releaseUsing`: the piece goes back.
    fn release_using(&self, host: HostSide, event: &mut ReleaseUsingEvent<'_>) {
        let HostSide::Server(host) = host else {
            return;
        };
        if let Some(player) = user(&*host, event.entity, event.stack) {
            hammer_done(host, player, false);
        }
    }

    /// `onStopUsing`: as `releaseUsing`.
    fn on_stop_using(&self, host: HostSide, event: &mut crate::platform::OnStopUsingEvent<'_>) {
        let HostSide::Server(host) = host else {
            return;
        };
        if let Some(player) = user(&*host, event.entity, event.stack) {
            hammer_done(host, player, false);
        }
    }
}

/// The held hammer's piece, given back as it is or hammered (`finishUsingItem`, the hammer
/// wearing by one). The hammer left in the hand.
fn hammer_done(host: &mut dyn ServerHost, player: PlayerRef, finished: bool) -> Option<ItemStack> {
    let (hand, mut hammer, piece) = [Hand::Main, Hand::Off].into_iter().find_map(|h| {
        let s = held(&*host, player, h)?;
        if s.item().name(&*host) != rules::HAMMER {
            return None;
        }
        let piece = processing_of(&*host, s.get(&ProcessingItem))?;
        Some((h, s, piece))
    })?;
    hammer.remove(&ProcessingItem);
    let result = finished
        .then(|| hammered(&piece.item().name(&*host)))
        .flatten();
    let given = match &result {
        Some((out, n)) => crate::glue::packages::body::new_stack(&*host, out, *n),
        None => Some(piece),
    };
    let hammer = if result.is_some() && !creative(&*host, player) {
        // `hurtAndBreak(1)`.
        let damage = hammer.damage() + 1;
        if damage >= HAMMER_DURABILITY {
            None
        } else {
            hammer.set_damage(damage);
            Some(hammer)
        }
    } else {
        Some(hammer)
    };
    if !set_held(host, player, hand, hammer.clone()) {
        return None;
    }
    if let Some(g) = given {
        give_back(host, player, g);
    }
    hammer
}

/// `CDGItems.HAMMER`'s `durability(128)`.
const HAMMER_DURABILITY: u32 = 128;

/// `HammerItem.onUseTick`: every 10th tick the anvil rings (0.3) and 30 crumbs of the piece fly
/// round a point half a block before the holder and 1.3 up.
fn hammer_tick(host: &mut dyn ServerHost, stack: &ItemStack, entity: Option<i32>) {
    if stack.item().name(&*host) != rules::HAMMER {
        return;
    }
    let Some(player) = user(&*host, entity, stack) else {
        return;
    };
    let e = player.entity();
    let (Some(level), Some(at), Some([yaw, _])) =
        (e.level(&*host), e.position(&*host), e.rotation(&*host))
    else {
        return;
    };
    let Some(time) = level.game_time(&*host) else {
        return;
    };
    if time % rules::HAMMER_BEAT != 0 {
        return;
    }
    let _ = level.play_sound(
        &mut *host,
        "minecraft:block.anvil.place",
        at,
        SoundSource::Players,
        0.3,
        1.0,
        None,
    );
    let (Some(piece), Some(key)) = (
        processing_of(&*host, stack.get(&ProcessingItem)),
        ITEM_PARTICLE.get(),
    ) else {
        return;
    };
    let yaw = f64::from(-yaw) / 180.0 * std::f64::consts::PI;
    let centre = [
        at[0] + yaw.sin() / 2.0,
        at[1] + 1.3,
        at[2] + yaw.cos() / 2.0,
    ];
    let options = ParticleOptions::item_stack(*key, piece);
    for _ in 0..rules::HAMMER_CRUMBS {
        // `VecHelper.offsetRandomly(v, r, radius)`: each axis `(r.nextFloat() - .5) * 2 * radius`.
        let r: [f32; 6] = level
            .with_random(&mut *host, |r| std::array::from_fn(|_| r.next_float()))
            .unwrap_or([0.5; 6]);
        let off = |i: usize, radius: f64| (f64::from(r[i]) - 0.5) * 2.0 * radius;
        let from = [
            centre[0] + off(0, 0.3),
            centre[1] + off(1, 0.3),
            centre[2] + off(2, 0.3),
        ];
        let motion = [off(3, 0.1), off(4, 0.1), off(5, 0.1)];
        let _ = level.send_particles(&mut *host, &options, None, from, motion, 1.0, 0);
    }
}

/// `HammerItem.finishUsingItem`, from `living_entity_use_item_finish`.
fn hammer_finished(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
) {
    if event.stack.item().name(&*host) != rules::HAMMER
        || processing_of(&*host, event.stack.get(&ProcessingItem)).is_none()
    {
        return;
    }
    let Some(player) = user(&*host, event.entity, event.stack) else {
        return;
    };
    *event.result = hammer_done(host, player, true);
}

// ---- wiring ----

/// The tools' parts and the shot's entity.
pub(crate) fn register(r: &mut dyn crate::platform::Registrar) {
    let _ = ITEM_PARTICLE.set(r.particle_key("minecraft:item"));
    for id in [rules::SPRAYER, rules::SPRAYER_LIGHTER] {
        let key = r.item_key(id);
        r.item_part(key, Sprayer);
    }
    let key = r.item_key(rules::LIGHTER);
    r.item_part(key, Lighter);
    let key = r.item_key(rules::HAMMER);
    r.item_part(key, Hammer);
    super::spray::register(r);
}

/// Each server tick of an item's use.
pub(crate) fn use_item_tick(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::LivingEntityUseItemTickEvent<'_>,
) {
    spray_tick(host, event.stack, event.entity, event.duration);
    hammer_tick(host, event.stack, event.entity);
}

/// An item's use ran its time.
pub(crate) fn use_item_finished(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
) {
    hammer_finished(host, event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tank_saves_and_reads_back() {
        let tag = tank_tag(Some((Fluid::Lava, 150))).unwrap();
        assert_eq!(tank_of(&tag), Some((Fluid::Lava, 150)));
        assert_eq!(tank_tag(Some((Fluid::Water, 0))), None);
        assert_eq!(tank_tag(None), None);
    }

    #[test]
    fn an_empty_or_unreadable_tank_is_none() {
        let bad = Tag::Compound(Compound::from([
            ("id".into(), Tag::String("minecraft:water".into())),
            ("amount".into(), Tag::Int(0)),
        ]));
        assert_eq!(tank_of(&bad), None);
        assert_eq!(tank_of(&Tag::Compound(Compound::new())), None);
    }

    #[test]
    fn the_lighter_s_lid_reads_by_name() {
        let t = Tag::String("open_ignited".into());
        assert_eq!(lighter_state_of(&t), Some(LighterState::OpenIgnited));
        assert_eq!(lighter_state_of(&Tag::Int(0)), None);
    }

    #[test]
    fn numbers_group_by_thousands() {
        assert_eq!(number(0), "0");
        assert_eq!(number(200), "200");
        assert_eq!(number(1200), "1,200");
        assert_eq!(number(1_234_567), "1,234,567");
    }

    #[test]
    fn the_first_hammering_recipe_that_takes_the_item_wins() {
        *HAMMERING.lock().unwrap() = vec![
            (
                vec!["minecraft:iron_ingot".into()],
                "create:iron_sheet".into(),
                1,
            ),
            (
                vec!["minecraft:iron_ingot".into()],
                "minecraft:dirt".into(),
                1,
            ),
        ];
        assert_eq!(
            hammered("minecraft:iron_ingot"),
            Some(("create:iron_sheet".into(), 1))
        );
        assert_eq!(hammered("minecraft:gold_ingot"), None);
        HAMMERING.lock().unwrap().clear();
    }
}

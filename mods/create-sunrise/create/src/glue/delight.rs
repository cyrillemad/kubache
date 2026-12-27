//! Farmer's Delight crops with non-standard planting rules.
use crate::glue::{items, names::Named as _, states, subsystem::Subsystem};
use crate::platform::*;

mod cutting;
mod feast;
mod kitchen;
pub(crate) mod nutrition;
mod soil;

pub(super) struct Delight;

impl Subsystem for Delight {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        feast::register(r);
        kitchen::register(r);
        cutting::register(r);
        soil::register(r);
        let rice = r.block_key("farmersdelight:rice");
        r.block_part(rice, Rice);
        let seed = r.item_key("farmersdelight:rice");
        r.item_part(seed, RiceSeed(rice));
        let trellis = r.block_key("farmersdelight:tomatoes_on_rope");
        r.block_part(trellis, Trellis);
        let cabbage = r.block_key("farmersdelight:wild_cabbages");
        r.block_part(cabbage, WildCabbage);
    }

    fn level_tick(&self, lv: &mut crate::glue::server::ServerLevel<'_>) {
        soil::level_tick(lv);
    }

    fn tags_updated(&self, cx: &dyn ReloadContext) {
        kitchen::reload(cx);
    }

    fn world_closed(&self) {
        soil::world_closed();
        kitchen::clear();
    }
}

struct Rice;

#[crate::platform::sunrise_part]
impl BlockPart for Rice {
    fn can_survive(&self, side: LevelSide<'_>, event: &mut CanSurviveEvent) -> Option<bool> {
        let (level, _) = states::level_view(side);
        let p = event.pos;
        let water = level.block_state([p.x, p.y - 1, p.z])?;
        let text = level.state_string(water)?;
        let (id, props) = states::split(&text);
        if id != "minecraft:water" || props.iter().any(|&(k, v)| k == "level" && v != "0") {
            return Some(false);
        }
        let bed = level.block_state([p.x, p.y - 2, p.z])?;
        let text = level.state_string(bed)?;
        Some(rice_bed(states::split(&text).0))
    }
}

fn rice_bed(id: &str) -> bool {
    matches!(
        id,
        "minecraft:dirt"
            | "minecraft:grass_block"
            | "minecraft:mud"
            | "minecraft:clay"
            | "minecraft:coarse_dirt"
            | "minecraft:rooted_dirt"
            | "minecraft:farmland"
            | "farmersdelight:rich_soil"
            | "farmersdelight:rich_soil_farmland"
    )
}

struct Trellis;

#[crate::platform::sunrise_part]
impl BlockPart for Trellis {
    fn can_survive(&self, side: LevelSide<'_>, event: &mut CanSurviveEvent) -> Option<bool> {
        let (level, _) = states::level_view(side);
        let p = event.pos;
        let base = level.block_state([p.x, p.y - 1, p.z])?;
        let text = level.state_string(base)?;
        let (id, props) = states::split(&text);
        Some(
            id == "farmersdelight:tomatoes"
                && props
                    .iter()
                    .any(|&(k, v)| k == "age" && matches!(v, "4" | "5" | "6" | "7")),
        )
    }
}

struct WildCabbage;

#[crate::platform::sunrise_part]
impl BlockPart for WildCabbage {
    fn can_survive(&self, side: LevelSide<'_>, event: &mut CanSurviveEvent) -> Option<bool> {
        let (level, _) = states::level_view(side);
        let p = event.pos;
        let soil = level.block_state([p.x, p.y - 1, p.z])?;
        let text = level.state_string(soil)?;
        matches!(
            states::split(&text).0,
            "minecraft:sand" | "minecraft:gravel"
        )
        .then_some(true)
    }
}

// The normal block-item hit goes through water to the bed. Let the server
// pick the first fluid source with the player's actual interaction range.
struct RiceSeed(BlockKey);

#[crate::platform::sunrise_part]
impl ItemPart for RiceSeed {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        self.plant(host, event.player, event.hand, event.stack)
    }

    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        self.plant(host, event.player, event.hand, event.stack)
    }
}

impl RiceSeed {
    fn plant(
        &self,
        host: HostSide,
        id: u128,
        hand: Hand,
        stack: &ItemStack,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(id)?;
        let entity = player.entity();
        let level = entity.level(&*host)?;
        let reach = host
            .living(entity)?
            .attribute_value(&*host, "minecraft:block_interaction_range")
            .unwrap_or(4.5);
        let hit = entity.pick(&*host, reach, true)?;
        if hit.miss
            || player.is_spectator(&*host)?
            || !player.may_build(&*host)?
            || !level.fluid_state(&*host, hit.block)?.source
            || level.block_state(&*host, hit.block)?.block().name(&*host) != "minecraft:water"
        {
            return Some(InteractionResult::Pass);
        }
        let [x, y, z] = hit.block;
        let at = [x, y + 1, z];
        let state = host.block_state_default(self.0)?;
        let bed = level.block_state(&*host, [x, y - 1, z])?;
        // Check the substrate here as well as in can_survive. A nested
        // placement query may only see the vanilla wheat template.
        if !rice_bed(bed.block().id(&*host)?) {
            return Some(InteractionResult::Fail);
        }
        if level.block_state(&*host, at)?.block().name(&*host) != "minecraft:air"
            || player.may_interact_at(&*host, at) != Some(true)
            || player.may_use_item_at(&*host, at, BlockFace::Up, stack) != Some(true)
            || level.is_unobstructed(&*host, at, state) != Ok(true)
            || player
                .place_block(host, level, at, state, BlockFace::Up, true)
                .is_err()
        {
            return Some(InteractionResult::Fail);
        }
        if !items::use_one(host, player, hand) {
            return Some(InteractionResult::Fail);
        }
        let _ = level.play_sound(
            host,
            "minecraft:block.crop.plant",
            [x as f64 + 0.5, y as f64 + 1.0, z as f64 + 0.5],
            SoundSource::Blocks,
            1.0,
            1.0,
            None,
        );
        Some(InteractionResult::Success)
    }
}

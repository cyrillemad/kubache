//! Farmer's Delight compost and rich growing beds. The engine requests only
//! random ticks of these blocks. Crop clocks and bone meal stay with Sunrise.
use crate::glue::server::{ServerLevel, UPDATE_CLIENTS, update_all};
use crate::platform::*;
use std::sync::Mutex;

const STEPS: [&str; 8] = ["0", "1", "2", "3", "4", "5", "6", "7"];

pub(super) fn register(r: &mut dyn Registrar) {
    let compost = r.block_key("farmersdelight:organic_compost");
    let soil = r.block_key("farmersdelight:rich_soil");
    let field = r.block_key("farmersdelight:rich_soil_farmland");
    let water = Water([
        r.fluid_key("minecraft:water"),
        r.fluid_key("minecraft:flowing_water"),
    ]);
    r.block_part(compost, Compost { soil, water });
    r.block_part(soil, Soil(field));
    r.block_part(field, Field(water));
}

#[derive(Clone, Copy)]
struct Water([FluidKey; 2]);

impl Water {
    fn at(&self, level: &dyn LevelHost, p: [i32; 3]) -> bool {
        level
            .fluid_state(p)
            .is_some_and(|f| self.0.contains(&f.fluid))
    }
}

fn stage(level: &dyn LevelHost, state: BlockState, key: &str) -> Option<usize> {
    let facts = level.block_states();
    let value = state.property(&facts, key).ok()??;
    STEPS.iter().position(|&s| s == value)
}

struct Compost {
    soil: BlockKey,
    water: Water,
}

fn compost_chance(sky: bool, wet: bool, activators: u32) -> u32 {
    (if sky { 10 } else { 5 }) + if wet { 10 } else { 0 } + activators * 2
}

#[crate::platform::sunrise_part]
impl BlockPart for Compost {
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        // Even the best 3 x 3 x 3 neighbourhood gives at most 74%.
        let Some(roll) = level.with_random(|r| r.next_int_bound(100)) else {
            return Flow::Cancel;
        };
        if roll >= 74 {
            return Flow::Cancel;
        }
        let p = event.pos;
        let mut wet = false;
        let mut sky = false;
        let mut activators = 0;
        for x in p.x - 1..=p.x + 1 {
            for y in p.y - 1..=p.y + 1 {
                for z in p.z - 1..=p.z + 1 {
                    let at = [x, y, z];
                    wet |= !wet && self.water.at(level, at);
                    sky |= !sky && level.brightness(LightLayer::Sky, [x, y + 1, z]) > 12;
                    if matches!(
                        level.block_state(at).and_then(|b| level.state_block(b)),
                        Some(
                            "minecraft:brown_mushroom"
                                | "minecraft:red_mushroom"
                                | "minecraft:mycelium"
                                | "minecraft:podzol"
                                | "farmersdelight:organic_compost"
                                | "farmersdelight:rich_soil"
                                | "farmersdelight:rich_soil_farmland"
                        )
                    ) {
                        activators += 1;
                    }
                }
            }
        }
        if (roll as u32) < compost_chance(sky, wet, activators)
            && let Some(n) = stage(level, event.state, "composting")
        {
            let at = [p.x, p.y, p.z];
            if let Some(next) = STEPS.get(n + 1) {
                level.set_block_property(at, "composting", next, UPDATE_CLIENTS);
            } else if let Some(soil) = level.block_state_default(self.soil) {
                level.set_block(at, soil, update_all());
            }
        }
        Flow::Cancel
    }
}

struct Soil(BlockKey);

#[crate::platform::sunrise_part]
impl BlockPart for Soil {
    fn tool_modified_state(&self, host: &dyn Host, event: &mut ToolModifiedStateEvent<'_>) -> Flow {
        // The native hoe action checks permissions and handles wear, sounds
        // and the simulated transform used by machines.
        if event.tool.ability == ToolAbility::HoeTill && event.tool.face != [0, -1, 0] {
            let [x, y, z] = event.tool.pos;
            if let Some(player) = event.tool.player
                && host
                    .entity(player)
                    .and_then(|e| e.level(host))
                    .and_then(|lv| lv.block_state(host, [x, y + 1, z]))
                    .and_then(|s| host.block_states().is_air(s))
                    != Some(true)
            {
                return Flow::Continue;
            }
            *event.final_state = host.block_state_default(self.0);
        }
        Flow::Continue
    }

    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        try_boost(level, event);
        Flow::Cancel
    }
}

struct Field(Water);

#[crate::platform::sunrise_part]
impl BlockPart for Field {
    fn is_fertile(&self, level: &dyn LevelHost, event: &mut IsFertileEvent) {
        event.fertile = stage(level, event.state, "moisture").is_some_and(|m| m > 0);
    }

    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        let Some(moisture) = stage(level, event.state, "moisture") else {
            return Flow::Cancel;
        };
        let p = event.pos;
        let irrigated = level.is_raining_at([p.x, p.y + 1, p.z])
            || (p.x - 4..=p.x + 4).any(|x| {
                (p.y..=p.y + 1).any(|y| (p.z - 4..=p.z + 4).any(|z| self.0.at(level, [x, y, z])))
            });
        let next = if irrigated {
            7
        } else {
            moisture.saturating_sub(1)
        };
        if next != moisture {
            level.set_block_property([p.x, p.y, p.z], "moisture", STEPS[next], UPDATE_CLIENTS);
        } else if irrigated {
            try_boost(level, event);
        }
        // Unwatered beds remain tilled even without a crop.
        Flow::Cancel
    }
}

// LevelWriteHost cannot apply bone meal directly. Queue only successful
// random draws with a plant, and revalidate both states on the server level.
struct Boost {
    dim: usize,
    pos: [i32; 3],
    soil: BlockState,
    plant: BlockState,
}

static BOOSTS: Mutex<Vec<Boost>> = Mutex::new(Vec::new());

fn try_boost(level: &mut dyn LevelWriteHost, event: &RandomTickEvent) {
    if !level
        .with_random(|r| r.next_int_bound(5))
        .is_some_and(|n| n == 0)
    {
        return;
    }
    let p = event.pos;
    let above = [p.x, p.y + 1, p.z];
    let Some(plant) = level.block_state(above) else {
        return;
    };
    let facts = level.block_states();
    if !matches!(plant.property(&facts, "age"), Ok(Some(_)))
        && !matches!(plant.property(&facts, "stage"), Ok(Some(_)))
    {
        return;
    }
    if let Some(dim) = crate::glue::world::level_index(event.dimension.key().id()) {
        BOOSTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Boost {
                dim,
                pos: above,
                soil: event.state,
                plant,
            });
    }
}

pub(super) fn world_closed() {
    BOOSTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    let pending = {
        let mut all = BOOSTS.lock().unwrap_or_else(|e| e.into_inner());
        if all.is_empty() {
            return;
        }
        all.extract_if(.., |b| b.dim == lv.dim).collect::<Vec<_>>()
    };
    for b in pending {
        let [x, y, z] = b.pos;
        if lv.is_loaded(b.pos)
            && lv.block_state(b.pos) == Some(b.plant)
            && lv.block_state([x, y - 1, z]) == Some(b.soil)
        {
            let _ = lv.level.bone_meal(lv.host, b.pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compost_accelerates_in_sun_water_and_clusters() {
        assert_eq!(compost_chance(false, false, 1), 7);
        assert_eq!(compost_chance(true, false, 1), 12);
        assert_eq!(compost_chance(true, true, 1), 22);
        assert_eq!(compost_chance(true, true, 27), 74);
    }
}

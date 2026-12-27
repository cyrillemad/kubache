//! Whole sips between a survival player's vessel and an ordinary tank.
//! The click owns the item use even when there is nothing to transfer.

use super::{handler, machines};
use crate::glue::{drinks::catalog, items, server::ServerLevel, states, world::with_world};
use crate::platform::{
    BlockClick, Hand, Host, HostSide, HostTransaction as _, ItemStack, PlayerRef,
    RightClickBlockEvent, SoundSource, TriState,
};
use create_engine::{Block, fluid_handler::Reached, tank::Fluid};

const SIP: u32 = 50;

/// Sneaking usually bypasses the block part. Keep other listeners' denials intact.
pub(super) fn allow_sneak(side: HostSide, event: &mut RightClickBlockEvent<'_>) {
    let click = event.click;
    let host: &dyn Host = match &side {
        HostSide::Server(h) => &**h,
        HostSide::Client(h) => &**h,
    };
    if *event.use_block != TriState::Default
        || click
            .stack
            .and_then(|s| s.item().id(host))
            .and_then(catalog::vessel)
            .is_none()
        || !host.player(click.player).is_some_and(|p| {
            items::sneaking(host, p)
                && !items::creative(host, p)
                && p.is_spectator(host) == Some(false)
        })
    {
        return;
    }
    let state = match side {
        HostSide::Server(h) => h
            .level(click.dimension.key().id())
            .and_then(|l| l.block_state(&*h, click.pos)),
        HostSide::Client(h) => h
            .level(h.dimension())
            .and_then(|l| l.block_state(&*h, click.pos)),
    };
    if state.is_some_and(|s| s.block() == states::key(Block::FluidTank)) {
        *event.use_block = TriState::True;
    }
}

pub(super) fn handle(
    lv: &mut ServerLevel<'_>,
    click: &BlockClick<'_>,
    player: PlayerRef,
    held: &ItemStack,
) -> bool {
    let Some(vessel) = held.item().id(&*lv.host).and_then(catalog::vessel) else {
        return false;
    };
    if items::creative(&*lv.host, player) || player.is_spectator(&*lv.host) != Some(false) {
        return false;
    }
    let _ = serve(lv, click, player, held, vessel);
    true
}

/// Work on the controller's copy. A named fluid with extra components cannot
/// turn into the plain drink, even when both have the same registry id.
fn transfer(
    mut store: Reached,
    vessel: &catalog::Vessel,
    pour_back: bool,
) -> Option<(Reached, String)> {
    let Reached::Tank(_, tank, capacity) = store else {
        return None;
    };
    let drink = if pour_back {
        vessel.drink?
    } else {
        tank.fluid?.id()
    };
    let (_, hydration) = catalog::lookup(drink)?;
    let fluid = Fluid::of_registry_id(drink)?;
    if hydration == 0
        || tank.fluid.is_some_and(|f| f != fluid)
        || vessel.drink.is_some_and(|id| id != drink)
    {
        return None;
    }
    let (available, room) = if pour_back {
        (capacity.checked_sub(tank.amount)?, vessel.sips)
    } else {
        (tank.amount, vessel.capacity.checked_sub(vessel.sips)?)
    };
    let sips = (available / SIP).min(u32::from(room));
    if sips == 0 {
        return None;
    }
    let amount = sips * SIP;
    let after = if pour_back {
        (store.fill(fluid, amount) == amount).then_some(vessel.sips - sips as u8)?
    } else {
        (store.drain(Some(fluid), amount) == Some((fluid, amount)))
            .then_some(vessel.sips + sips as u8)?
    };
    Some((store, vessel.item(drink, after)?))
}

/// A single vessel changes in place. Split a stack only if its result fits in
/// the main inventory. Armour slots and the other hand are never overflow.
fn output_slot(source: u32, count: u32, empty: impl Fn(u32) -> bool) -> Option<u32> {
    if count == 1 {
        Some(source)
    } else {
        (0..36).find(|&i| i != source && empty(i))
    }
}

fn serve(
    lv: &mut ServerLevel<'_>,
    click: &BlockClick<'_>,
    player: PlayerRef,
    held: &ItemStack,
    vessel: catalog::Vessel,
) -> Option<()> {
    let (dim, pos, level) = (lv.dim, click.pos, lv.level);
    let pour_back = items::sneaking(&*lv.host, player);
    let before = with_world(|w| w.reach_fluids(dim, pos))??;
    let (after, id) = transfer(before, &vessel, pour_back)?;
    let output = machines::stack_of(&*lv.host, &id, 1)?;
    let source = match click.hand {
        Hand::Main => player.selected_slot(&*lv.host)? as u32,
        Hand::Off => 40,
    };
    // Refuse a stale hand or a full inventory before touching either store.
    let destination = player.with_inventory(&*lv.host, |slots| {
        if &slots.get(source)?.project()? != held {
            return None;
        }
        output_slot(source, held.count(), |i| slots.get(i).is_none())
    })??;
    lv.host
        .transaction(|host, tx| {
            handler::enlist(host, tx, dim, pos, before).map_err(|_| ())?;
            with_world(|w| w.put_fluids(dim, pos, after)).ok_or(())?;
            if source != destination {
                player
                    .set_inventory_slot(host, source, held.clone().shrink(1))
                    .map_err(|_| ())?;
            }
            player
                .set_inventory_slot(host, destination, Some(output))
                .map_err(|_| ())?;
            handler::at_commit(host, tx, move |host| {
                let sound = if pour_back {
                    "minecraft:item.bottle.empty"
                } else {
                    "minecraft:item.bottle.fill"
                };
                let at = pos.map(|x| f64::from(x) + 0.5);
                let _ = level.play_sound(host, sound, at, SoundSource::Blocks, 0.5, 1.0, None);
            })
            .map_err(|_| ())
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::tank::Tank;

    const CUP: &str = "kubache_drinks:glass_cup";
    const BEER: &str = "kubache_drinks:beer";
    const GLASS: &str = "kubache_drinks:beer_glass";

    #[test]
    fn either_hand_replaces_one_vessel_but_needs_space_to_split_a_stack() {
        for slot in [3, 40] {
            assert_eq!(output_slot(slot, 1, |_| false), Some(slot));
            assert_eq!(output_slot(slot, 4, |i| i == 35), Some(35));
            assert_eq!(output_slot(slot, 4, |i| i >= 36), None);
        }
    }

    fn tank(id: &str, amount: u32) -> Reached {
        let fluid = (amount > 0).then(|| Fluid::of_registry_id(id).unwrap());
        Reached::Tank([0; 3], Tank { fluid, amount }, 1000)
    }

    #[test]
    fn fill_and_top_up_keep_sub_sip_remainders_in_the_tank() {
        let empty = catalog::vessel(CUP).unwrap();
        assert!(transfer(tank(BEER, 49), &empty, false).is_none());
        assert_eq!(
            transfer(tank(BEER, 149), &empty, false),
            Some((tank(BEER, 49), format!("{GLASS}_2")))
        );
        let partial = catalog::vessel(&format!("{GLASS}_2")).unwrap();
        assert_eq!(
            transfer(tank(BEER, 200), &partial, false),
            Some((tank(BEER, 50), GLASS.into()))
        );
        assert!(transfer(tank(BEER, 200), &catalog::vessel(GLASS).unwrap(), false).is_none());
    }

    #[test]
    fn return_only_whole_sips_that_fit_and_keep_the_remainder_in_hand() {
        let full = catalog::vessel(GLASS).unwrap();
        assert!(transfer(tank(BEER, 951), &full, true).is_none());
        assert_eq!(
            transfer(tank(BEER, 851), &full, true),
            Some((tank(BEER, 951), format!("{GLASS}_3")))
        );
        assert_eq!(
            transfer(tank(BEER, 0), &full, true),
            Some((tank(BEER, 250), CUP.into()))
        );
        assert!(transfer(tank(BEER, 0), &catalog::vessel(CUP).unwrap(), true).is_none());
    }

    #[test]
    fn neither_direction_mixes_and_only_ordinary_tanks_serve_drinks() {
        let partial = catalog::vessel(&format!("{GLASS}_2")).unwrap();
        for back in [false, true] {
            assert!(transfer(tank("kubache_drinks:cider", 500), &partial, back).is_none());
            assert!(transfer(Reached::Boiler([0; 3]), &partial, back).is_none());
            assert!(transfer(Reached::Creative(None, 1000), &partial, back).is_none());
        }
        let empty = catalog::vessel(CUP).unwrap();
        for id in [
            "kubache_drinks:beer_wort",
            "kubache_drinks:carbon_dioxide",
            "minecraft:lava",
        ] {
            assert!(transfer(tank(id, 500), &empty, false).is_none());
        }
    }
}

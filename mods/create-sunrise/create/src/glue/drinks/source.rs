//! A crouching player can drink directly from a water source with an empty main hand.
//! Only the intent crosses the wire. The server checks reach and occlusion.
use crate::glue::{items, names::Named as _, net, subsystem::Subsystem};
use crate::platform::*;
use std::{cell::RefCell, collections::HashMap};

const CHANNEL: &str = "create:drink_from_source";
const INTERVAL: i64 = 20;
thread_local! {
    static NEXT: RefCell<HashMap<u128, i64>> = RefCell::new(HashMap::new());
}

fn source(host: &dyn ServerHost, player: PlayerRef) -> Option<[f64; 3]> {
    let entity = player.entity();
    if !items::sneaking(host, player)
        || player.is_creative(host)?
        || player.is_spectator(host)?
        || items::held(host, player, Hand::Main).is_some()
    {
        return None;
    }
    let level = entity.level(host)?;
    let reach = host
        .living(entity)?
        .attribute_value(host, "minecraft:block_interaction_range")
        .unwrap_or(4.5);
    let hit = entity.pick(host, reach, true)?;
    if hit.miss
        || !level.fluid_state(host, hit.block)?.source
        || level.block_state(host, hit.block)?.block().name(host) != "minecraft:water"
    {
        return None;
    }
    Some(hit.location)
}

fn try_drink(host: &mut dyn ServerHost, player: PlayerRef) -> Option<()> {
    let level = player.entity().level(&*host)?;
    let now = level.game_time(&*host)?;
    let id = player.uuid();
    if NEXT.with_borrow(|times| times.get(&id).is_some_and(|&next| now < next)) {
        return None;
    }
    let at = source(&*host, player)?;
    if super::hydrate(host, player, 25) {
        NEXT.with_borrow_mut(|times| times.insert(id, now + INTERVAL));
        let _ = level.play_sound(
            host,
            "minecraft:entity.generic.drink",
            at,
            SoundSource::Players,
            0.5,
            1.0,
            None,
        );
    }
    Some(())
}

pub(crate) struct Source;
impl Subsystem for Source {
    fn interaction_key(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        // EntityRef::pick is server-only. Keep normal empty-hand interactions
        // available when the player is looking at a block instead of a source.
        if event.key == InteractionKey::Use
            && event.hand == Hand::Main
            && let Some(player) = host.local_player()
            && items::sneaking(&*host, player)
            && items::held(&*host, player, Hand::Main).is_none()
        {
            let _ = net::send_to_server(host, CHANNEL, &[]);
        }
        Flow::Continue
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel != CHANNEL {
            return false;
        }
        if data.is_empty() {
            try_drink(host, player);
        }
        true
    }

    fn player_left(&self, id: u128) {
        NEXT.with_borrow_mut(|times| times.remove(&id));
    }

    fn world_closed(&self) {
        NEXT.with_borrow_mut(HashMap::clear);
    }
}

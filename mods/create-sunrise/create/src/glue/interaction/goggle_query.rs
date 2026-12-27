//! The goggles' questions to the server (`create_engine::goggles`): while the crosshair rests on
//! a block whose tooltip reads state only the server keeps (a chute's fans, a brass tunnel
//! group's stacks, a deployer's overflow...), the client asks for it at once and then every
//! `REFRESH` ticks; the server answers with the block's facts, read on the spot from the
//! subsystem that owns the block (`Subsystem::goggle_facts`). No block is read and nothing is
//! sent for a block nobody looks at.

use super::super::items::{self, Item};
use super::super::net;
use super::super::server::ServerLevel;
use crate::glue::owned::OwnedEquipment as _;
use crate::platform::{ClientHost, CrosshairTarget, EquipmentSlot, Host, PlayerRef, ServerHost};
use create_engine::goggles::{self, Facts};
use std::cell::RefCell;

#[derive(Default)]
struct Asked {
    /// The block last asked about and the client tick it was asked at.
    last: Option<([i32; 3], u64)>,
    /// The latest answer and the block it is for.
    answer: Option<([i32; 3], Facts)>,
    /// This client's ticks.
    ticks: u64,
}

thread_local! {
    static ASKED: RefCell<Asked> = RefCell::new(Asked::default());
}

pub(super) fn reset() {
    ASKED.with_borrow_mut(|a| *a = Asked::default());
}

/// Whether the local player wears goggles.
pub(super) fn wearing_goggles(host: &dyn ClientHost) -> bool {
    host.local_player().is_some_and(|p| {
        let head = host
            .living(p.entity())
            .and_then(|l| l.equipment(host, EquipmentSlot::Head));
        items::is(head.as_ref(), Item::Goggles)
    })
}

/// The client's tick: asks about the block looked at when its tooltip needs the server.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let now = ASKED.with_borrow_mut(|a| {
        a.ticks += 1;
        a.ticks
    });
    let Some(CrosshairTarget::Block { pos, state, .. }) = host.crosshair_target() else {
        ASKED.with_borrow_mut(|a| a.last = None);
        return;
    };
    let pos = [pos.x, pos.y, pos.z];
    let asked =
        super::super::client_state(&*host, state).and_then(|(block, _)| goggles::asked(block));
    let Some(goggles_only) = asked else {
        ASKED.with_borrow_mut(|a| a.last = None);
        return;
    };
    if goggles_only && !wearing_goggles(&*host) {
        ASKED.with_borrow_mut(|a| a.last = None);
        return;
    }
    let due = ASKED.with_borrow(|a| match a.last {
        Some((p, at)) => p != pos || now >= at + goggles::REFRESH,
        None => true,
    });
    if due && net::send_to_server(host, goggles::CHANNEL, &goggles::encode_request(pos)) {
        ASKED.with_borrow_mut(|a| a.last = Some((pos, now)));
    }
}

/// The server's answer.
pub(super) fn from_server(data: &[u8]) {
    if let Some(answer) = goggles::decode(data) {
        ASKED.with_borrow_mut(|a| a.answer = Some(answer));
    }
}

/// The latest facts for the block at `pos`, if the server has told them.
pub(super) fn facts(pos: [i32; 3]) -> Option<Facts> {
    ASKED.with_borrow(|a| {
        a.answer
            .as_ref()
            .filter(|(p, _)| *p == pos)
            .map(|(_, f)| f.clone())
    })
}

/// A client's question, on the server: the facts of the block, if it is one the goggles ask
/// about, in the player's level and near enough; nothing otherwise.
pub(super) fn from_client(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(pos) = goggles::decode_request(data) else {
        return;
    };
    let Some(dimension) = near(&*host, player, pos) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    if !lv.is_loaded(pos) {
        return;
    }
    let Some((block, _)) = super::super::logistics::info_at(&lv, pos) else {
        return;
    };
    if goggles::asked(block).is_none() {
        return;
    }
    let Some(facts) = super::super::SUBSYSTEMS
        .iter()
        .find_map(|s| s.goggle_facts(&mut lv, player, pos, block))
    else {
        return;
    };
    net::send_to_player(
        lv.host,
        player,
        goggles::CHANNEL,
        &goggles::encode(pos, &facts),
    );
}

/// The player's dimension when `pos` is within `MAX_DISTANCE` of their position.
fn near(host: &dyn Host, player: PlayerRef, pos: [i32; 3]) -> Option<String> {
    let dimension = player.dimension(host)?.to_string();
    super::super::world::level_index(&dimension)?;
    let at = player.entity().position(host)?;
    let center = pos.map(|v| f64::from(v) + 0.5);
    let d2: f64 = (0..3).map(|i| (at[i] - center[i]).powi(2)).sum();
    (d2 <= goggles::MAX_DISTANCE * goggles::MAX_DISTANCE).then_some(dimension)
}

/// The client's language for the goggles' lines.
pub(crate) struct ClientLang<'a>(pub &'a dyn ClientHost);

impl goggles::Lang for ClientLang<'_> {
    fn tr(&self, key: &str, english: &str) -> String {
        self.0.translate(key).unwrap_or_else(|| english.to_owned())
    }

    fn item(&self, id: &str) -> String {
        crate::platform::Identifier::parse(id)
            .ok()
            .and_then(|i| self.0.item_key(&i))
            .map(|k| crate::glue::item_name(self.0, &crate::platform::ItemStack::of(k)))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| crate::glue::display::item_name(id))
    }

    fn fluid(&self, fluid: create_engine::tank::Fluid) -> String {
        match fluid {
            // `PotionContents` names a bottle's fluid as the bottle.
            create_engine::tank::Fluid::Potion(p) => {
                let bottle = p.bottle.item().trim_start_matches("minecraft:");
                let suffix = p.contents.name_suffix();
                self.0
                    .translate(&format!("item.minecraft.{bottle}.effect.{suffix}"))
                    .unwrap_or_else(|| p.name())
            }
            f => self.0.fluid_name(f.id()),
        }
    }
}

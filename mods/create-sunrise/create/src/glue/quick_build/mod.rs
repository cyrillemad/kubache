//! Kubache hand building. Only the first click can establish a server anchor.
use super::{
    keys,
    names::Named as _,
    net,
    processing::{stacks, toolbelt},
    server::ServerLevel,
    subsystem::Subsystem,
};
use crate::platform::*;
use create_engine::quick_build::*;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
mod client;
mod server;
mod ui;
pub(crate) use server::{changed, damage};

const CHANNEL: &str = "create:quick_build_v1";
const KEY: &str = "quick_build";
const BEGIN: u8 = 0;
const PLACE: u8 = 1;
const REVERT: u8 = 2;
const COMBAT_LOCK: u8 = 3;
const REFUSED: u8 = 4;
const MISSING: u8 = 5;
const STALE: u8 = 6;
const SLOW: u8 = 7;

pub struct Builder;
impl Subsystem for Builder {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let mut k = KeyRegistration::new(KEY, "key.keyboard.b");
        k.label = "sunrise.build.toggle".into();
        r.register_key_mapping(k);
    }
    fn client_reset(&self) {
        client::reset()
    }
    fn world_closed(&self) {
        server::reset()
    }
    fn player_joined(&self, _: &mut dyn ServerHost, p: PlayerRef) {
        server::join(p)
    }
    fn player_entered_level(&self, _: &mut dyn ServerHost, p: PlayerRef) {
        server::join(p)
    }
    fn player_left(&self, id: u128) {
        server::leave(id)
    }
    fn player_tick(&self, h: HostSide, e: &mut PlayerTickPostEvent) {
        if let HostSide::Server(h) = h {
            server::tick(h, e.player)
        }
    }
    fn client_message(&self, h: &mut dyn ServerHost, p: PlayerRef, ch: &str, data: &[u8]) -> bool {
        if ch != CHANNEL {
            return false;
        }
        server::receive(h, p, data);
        true
    }
    fn server_message(&self, _: &mut dyn ClientHost, ch: &str, data: &[u8]) -> bool {
        if ch != CHANNEL {
            return false;
        }
        client::receive(data);
        true
    }
    fn client_tick(&self, h: &mut dyn ClientHost) {
        client::tick(h)
    }
    fn input_key(&self, h: &mut dyn ClientHost, e: &mut InputKeyEvent<'_>) {
        client::key(h, e)
    }
    fn interaction_key(
        &self,
        h: &mut dyn ClientHost,
        e: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        client::click(h, e)
    }
    fn mouse_scrolling(&self, _: &mut dyn ClientHost, e: &mut MouseScrollingEvent) -> Flow {
        client::wheel(e.scroll[1])
    }
    fn submit_custom_geometry(&self, h: &dyn ClientHost, e: &mut SubmitCustomGeometryEvent<'_>) {
        client::draw(h, e)
    }
    fn prepare_render_buffers(&self, _: &dyn ClientHost, e: &mut PrepareRenderBuffersEvent<'_>) {
        client::lines(e)
    }
    fn render_gui_post(&self, h: &dyn ClientHost, e: &mut RenderGuiPostEvent<'_>) {
        client::hud(h, e.draw)
    }
    fn screen_render_post(&self, h: &dyn ClientHost, e: &mut ScreenRenderPostEvent<'_>) {
        ui::draw(h, e)
    }
    fn screen_mouse_pressed(
        &self,
        h: &dyn ClientHost,
        e: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        ui::press(h, e.screen, e.button)
    }
    fn screen_mouse_scrolled(
        &self,
        h: &dyn ClientHost,
        e: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        ui::scroll(h, e.screen, e.scroll[1])
    }
    fn screen_key_released(
        &self,
        h: &dyn ClientHost,
        e: &mut ScreenKeyReleasedPreEvent<'_>,
    ) -> Flow {
        client::release(h, e.key)
    }
    fn screen_closing(&self, _: &dyn ClientHost, _: &mut ScreenClosingEvent<'_>) {
        client::closed()
    }
}

fn normal(face: BlockFace) -> Pos {
    match face {
        BlockFace::Down => [0, -1, 0],
        BlockFace::Up => [0, 1, 0],
        BlockFace::North => [0, 0, -1],
        BlockFace::South => [0, 0, 1],
        BlockFace::East => [1, 0, 0],
        BlockFace::West => [-1, 0, 0],
        _ => [0; 3],
    }
}
fn offset(p: Pos, d: Pos) -> Pos {
    [0, 1, 2].map(|i| p[i] + d[i])
}
fn plain(h: &dyn Host, id: &str) -> Option<(ItemStack, BlockState)> {
    if !material(id) {
        return None;
    }
    let item = stacks::stack(h, id, 1)?;
    let block = h.item_block(item.item())?;
    let state = h.block_state_default(block)?;
    if h.block_item(block) != Some(item.item())
        || h.block_states().has_block_entity(state) != Some(false)
    {
        return None;
    }
    Some((item, state))
}
fn air(h: &dyn Host, state: BlockState) -> bool {
    state.block().id(h).is_some_and(super::is_air)
}
fn tr(h: &dyn ClientHost, key: &str) -> String {
    h.translate(&format!("sunrise.build.{key}"))
        .unwrap_or_else(|| key.to_owned())
}

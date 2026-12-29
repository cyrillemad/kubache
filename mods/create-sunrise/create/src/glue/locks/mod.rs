//! Kubache block locks. The client never selects the target or supplies an item id.
use super::{items, net, persist, processing::stacks, server::ServerLevel, subsystem::Subsystem};
use crate::platform::*;
use create_engine::locks::{self, Access, Dial, Kind, Lock, Sessions};
use std::cell::RefCell;
mod cards;
mod model;
mod server;
mod ui;
pub(crate) use server::{chunk_sent, create_blocked, hopper_move, hopper_pickup, replaced};

const CHANNEL: &str = "create:kubache_locks_v1";
const AUTH: u8 = 0;
const SETUP: u8 = 1;
const MANAGE: u8 = 2;
const TAB: u8 = 3;
const ISSUE: u8 = 4;
const REVOKE: u8 = 5;
const TIMER: u8 = 6;
const REMOVE: u8 = 7;
const CHANGE: u8 = 8;
const DONE: u8 = 9;
const RETRY: u8 = 10;
const WAIT: u8 = 11;
const DISMISS: u8 = 12;
const TRANSPORT: u8 = 13;
const TOGGLE_HOPPERS: u8 = 14;
const TOGGLE_CREATE: u8 = 15;
const FULL: u8 = 16;
const EMPTY: u8 = 255;
const KEY: &str = "kubache_locks:key_cut";
const BLANK: &str = "kubache_locks:key_blank";
const CARD: &str = "kubache_locks:card_programmed";
const MAG: &str = "kubache_locks:card_blank";

pub(crate) fn item_tooltip(h: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
    if matches!(event.stack.item().id(h), Some(KEY | CARD))
        && let Some(stack) = event.stack.project()
        && let Some(label) = server::label(&stack)
    {
        let at = event.lines.len().min(1);
        let _ = event.lines.insert(at, Text::literal(label), 0xffaaaaaa);
    }
}

pub struct Locks;
impl Subsystem for Locks {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        cards::register(r);
    }
    fn world_closed(&self) {
        server::reset()
    }
    fn player_left(&self, id: u128) {
        server::leave(id)
    }
    fn player_joined(&self, h: &mut dyn ServerHost, p: PlayerRef) {
        server::entered(h, p)
    }
    fn player_entered_level(&self, h: &mut dyn ServerHost, p: PlayerRef) {
        server::leave(p.uuid());
        server::entered(h, p)
    }
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        server::publish(lv)
    }
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, c: [i32; 2], data: &Compound) {
        server::load(lv.dim, c, data)
    }
    fn chunk_unload(&self, dim: usize, c: [i32; 2]) {
        server::unload(dim, c)
    }
    fn chunk_data_save(&self, lv: &ServerLevel<'_>, c: [i32; 2], data: &mut Compound) {
        server::save(lv.dim, c, data)
    }
    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        server::breaking(host, event);
        Flow::Continue
    }
    fn block_drops(&self, _: &dyn LevelHost, event: &mut BlockDropsEvent<'_>) -> Flow {
        server::drops(event);
        Flow::Continue
    }
    fn right_click_block(&self, h: HostSide, e: &mut RightClickBlockEvent<'_>) -> Flow {
        let consume = match h {
            HostSide::Server(h) => server::click(h, e),
            // The normal use packet still goes out. Consume prediction so neither
            // the door nor the offhand acts before the server decides access.
            HostSide::Client(h) => {
                model::locked_target(h, e.click.pos)
                    || (e
                        .click
                        .stack
                        .and_then(|s| s.item().id(h))
                        .and_then(Kind::from_item)
                        .is_some()
                        && h.local_player().is_some_and(|p| items::sneaking(h, p)))
            }
        };
        if consume {
            *e.cancellation_result = InteractionResult::SuccessServer;
            return Flow::Cancel;
        }
        Flow::Continue
    }
    fn client_message(&self, h: &mut dyn ServerHost, p: PlayerRef, ch: &str, b: &[u8]) -> bool {
        if ch != CHANNEL {
            return false;
        }
        server::receive(h, p, b);
        true
    }
    fn server_message(&self, h: &mut dyn ClientHost, ch: &str, b: &[u8]) -> bool {
        if ch == model::CHANNEL {
            model::receive(b);
            return true;
        }
        if ch != CHANNEL {
            return false;
        }
        ui::receive(h, b);
        true
    }
    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(model::FILES.map(str::to_owned));
    }
    fn models_baked(&self, h: &mut dyn ClientHost) {
        model::bake(h)
    }
    fn submit_custom_geometry(&self, h: &dyn ClientHost, e: &mut SubmitCustomGeometryEvent<'_>) {
        model::draw(h, e)
    }
    fn client_chunk_unload(&self, c: [i32; 2]) {
        model::unload(c)
    }
    fn client_reset(&self) {
        model::reset();
        ui::reset()
    }
    fn client_tick(&self, h: &mut dyn ClientHost) {
        ui::tick(h)
    }
    fn screen_render_post(&self, h: &dyn ClientHost, e: &mut ScreenRenderPostEvent<'_>) {
        ui::draw(h, e)
    }
    fn screen_mouse_pressed(
        &self,
        _: &dyn ClientHost,
        e: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        ui::click(e.screen, e.button)
    }
    fn screen_mouse_released(
        &self,
        _: &dyn ClientHost,
        _: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        ui::release()
    }
    fn screen_mouse_scrolled(
        &self,
        _: &dyn ClientHost,
        e: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        ui::wheel(e.screen, e.scroll[1])
    }
    fn screen_key_pressed(&self, _: &dyn ClientHost, e: &mut ScreenKeyPressedPreEvent<'_>) -> Flow {
        ui::key(e.key, e.repeat)
    }
    fn screen_closing(&self, _: &dyn ClientHost, _: &mut ScreenClosingEvent<'_>) {
        ui::closed()
    }
}

//! Ponder, Create's scenes that teach its blocks (`net.createmod.ponder`): the rules are the
//! engine's `ponder`; here an item's scenes are loaded, drawn and played on their screen.

mod load;
mod paint;
mod scene_draw;
mod screen;
pub(crate) mod stage;
mod things;
mod tooltip;
mod ui;
mod view;

pub(crate) use tooltip::{border, item_tooltip};

use super::subsystem::Subsystem;
use crate::platform::{
    ClientHost, Flow, Registrar, RegistrationContext, ScreenClosingEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, Text,
};

fn colored(mut text: Text, color: &str) -> Text {
    text.style.color = Some(color.to_owned());
    text
}

pub(crate) struct Ponder;

impl Subsystem for Ponder {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        tooltip::register(r);
        things::register(r);
        let _ = scene_draw::PARTICLES.set([
            r.particle_key("minecraft:dust"),
            r.particle_key("minecraft:block"),
        ]);
    }
    fn client_reset(&self) {
        screen::reset();
    }
    fn client_tick(&self, host: &mut dyn ClientHost) {
        screen::tick(host);
    }
    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        screen::render(host, event);
    }
    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        screen::mouse_pressed(host, event)
    }
    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        screen::mouse_scrolled(host, event)
    }
    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        screen::key_pressed(host, event)
    }
    fn screen_closing(&self, _host: &dyn ClientHost, event: &mut ScreenClosingEvent<'_>) {
        screen::closing(event);
    }
}

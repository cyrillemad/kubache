//! A server's dialog or resource-pack prompt over one of the mod's own screens. The game shows it
//! as an overlay: the host still answers that the mod's screen is open, while the event names the
//! prompt and no mod. The screen under it must neither draw nor take a click, a key or the wheel.

use crate::platform::{
    self, ClientHost, ClientModifiers, DrawContext, Host, Identifier, ItemKey, MappingError,
    ModEntry, ModKeyMappingRef, ModKeyRefusal, PayloadAccepted, PayloadBytes, PayloadId,
    PayloadSendError, PlayerRef, ScreenView, SoundPlay, SoundRef, Text, VanillaKeyMappingRef,
    prelude::*, testing,
};

/// A client whose open screen is the mod's own, whatever shows over it.
pub(crate) struct Client;

crate::platform::__mod_api_impl_host_areas!(Client, except(items));
crate::platform::__mod_api_impl_client_host_areas!(
    Client,
    except(
        client_input,
        client_text,
        config,
        effects,
        menus,
        payloads,
        screens
    )
);
impl Host for Client {}
impl ClientHost for Client {}
impl ScreensClientHost for Client {
    fn mod_screen(&self) -> Option<&str> {
        Some("create")
    }
    fn mod_screen_open(&mut self, _: &str) -> bool {
        true
    }
    fn mod_screen_close(&mut self, _: &str) {}
    fn screen_pos(&self) -> Option<[i32; 3]> {
        None
    }
    fn screen_title(&self) -> Option<String> {
        None
    }
    fn apply_screen_blur(&self) -> bool {
        false
    }
}
impl ItemsHost for Client {
    fn item_key(&self, _: &Identifier) -> Option<ItemKey> {
        None
    }
}
impl MenusClientHost for Client {
    fn local_player(&self) -> Option<PlayerRef> {
        None
    }
}
impl ConfigClientHost for Client {
    fn translate(&self, _: &str) -> Option<String> {
        None
    }
}
impl ClientTextClientHost for Client {
    fn text_width(&self, _: &Text) -> i32 {
        6
    }
}
impl PayloadsClientHost for Client {
    fn send_payload_to_server(
        &mut self,
        _: &PayloadId,
        _: PayloadBytes,
    ) -> Result<PayloadAccepted, PayloadSendError> {
        Ok(PayloadAccepted::Queued)
    }
}
impl EffectsClientHost for Client {
    fn play_local_sound(&self, _: &SoundPlay, _: u32) -> Option<SoundRef> {
        None
    }
}
impl ClientInputClientHost for Client {
    fn playing(&self) -> bool {
        false
    }
    fn modifiers(&self) -> ClientModifiers {
        ClientModifiers::default()
    }
    fn clipboard_text(&self) -> Option<String> {
        None
    }
    fn is_mouse_grabbed(&self) -> bool {
        false
    }
    fn mod_key_mapping(&self, _: &str, _: &str) -> Result<ModKeyMappingRef, ModKeyRefusal> {
        Err(ModKeyRefusal::Unavailable)
    }
    fn vanilla_key_mapping(&self, _: &str) -> Result<VanillaKeyMappingRef, MappingError> {
        Err(MappingError::Unavailable)
    }
}

/// Whether anything was drawn.
#[derive(Default)]
struct Canvas(bool);

impl DrawContext for Canvas {
    fn size(&self) -> [f32; 2] {
        [427.0, 240.0]
    }
    fn text_width(&self, _: &str) -> f32 {
        6.0
    }
    fn draw_menu_background(&mut self, _: [f32; 4], _: bool) {
        self.0 = true;
    }
    fn quad(&mut self, _: [[f32; 2]; 4], _: u32) {
        self.0 = true;
    }
    fn fill(&mut self, _: [f32; 4], _: u32) {
        self.0 = true;
    }
    fn sprite(&mut self, _: &str, _: [f32; 4], _: [f32; 4], _: Option<u32>) -> bool {
        self.0 = true;
        true
    }
    fn text(&mut self, _: &str, _: [f32; 2], _: u32, _: bool) {
        self.0 = true;
    }
}

/// What the mod does with a frame and one input of each kind on the screen `id` of mod
/// `mod_screen`: `draw`, and the inputs it takes from the screen.
fn answers(id: &'static str, mod_screen: Option<&str>) -> Vec<&'static str> {
    let screen = &ScreenView::from(platform::__private::built::ScreenView {
        id,
        mod_screen,
        menu: None,
        title: None,
        rect: [0.0, 0.0, 427.0, 240.0],
        slots: 0,
        mouse: [213.0, 120.0],
        partial_tick: 0.0,
        regions: &[],
    });
    let host = &mut Client;
    let mut did = Vec::new();
    let mut canvas = Canvas::default();
    platform::dispatch_screen_render_post(host, &mut canvas, screen);
    if canvas.0 {
        did.push("draw");
    }
    let mut note = |what, taken: bool| {
        if taken {
            did.push(what);
        }
    };
    let mut taken = false;
    platform::dispatch_screen_mouse_scrolled_pre(host, screen, [0.0, 1.0], 0, &mut taken);
    note("wheel", taken);
    let mut taken = false;
    platform::dispatch_screen_char_typed_pre(host, screen, 'x', 0, &mut None, &mut taken);
    note("typing", taken);
    let mut taken = false;
    platform::dispatch_screen_mouse_button_pressed_pre(host, screen, 0, 0, false, &mut taken);
    note("press", taken);
    let mut taken = false;
    platform::dispatch_screen_mouse_button_released_pre(host, screen, 0, 0, &mut taken);
    note("release", taken);
    let mut taken = false;
    let alt = "key.keyboard.left.alt";
    platform::dispatch_screen_key_released_pre(host, screen, alt, 0, &mut taken);
    note("key release", taken);
    // Enter last: it closes some of the screens.
    for key in ["key.keyboard.1", "key.keyboard.e", "key.keyboard.enter"] {
        let mut taken = false;
        platform::dispatch_screen_key_pressed_pre(host, screen, key, false, 0, &mut taken);
        note("key", taken);
    }
    did
}

/// Checks that the screen `open` shows keeps out of a prompt over it, and that without one it
/// still draws and takes clicks.
pub(crate) fn keeps_out_of_a_prompt(open: impl Fn(&mut Client)) {
    testing::initialize_platform();
    let create = vec![ModEntry::new("create", Box::new(crate::Create))];
    testing::with_dispatch(create.into(), || {
        for prompt in ["dialog", "server_pack_prompt"] {
            open(&mut Client);
            assert_eq!(answers(prompt, None), [""; 0], "over the screen: {prompt}");
        }
        open(&mut Client);
        let own = answers("mod", Some("create"));
        assert!(own.contains(&"draw") && own.contains(&"press"), "{own:?}");
    });
}

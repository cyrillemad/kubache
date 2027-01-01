//! The Ponder screen (`PonderUI`, `ScreenOpener`): opening it from an item's tooltip, its clock,
//! pointer and keys, and the screens it goes back to.

use super::view::View;
use super::{load, scene_draw, tooltip, ui};
use crate::glue::items::gadget_gui;
use crate::platform::client::hud_layout::PoseOp;
use crate::platform::{
    ClientHost, Flow, ItemStack, ScreenClosingEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
};
use create_engine::ponder::geom::v3;
use create_engine::ponder::layout::{Button, Layout, keyframe_at};
use create_engine::ponder::session::Session;
use std::cell::{Cell, RefCell};

const MOD: &str = "create";
/// `ScreenOpener`: no deeper than this.
const DEEPEST: usize = 15;

/// What the next tick does with the screen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    /// `openPreviousScreen`: to the screen it was opened from.
    Back,
    /// `onClose`: to the game, past that screen too.
    All,
}

thread_local! {
    /// The open screen, last, and the Ponder screens before it.
    static OPEN: RefCell<Vec<View>> = const { RefCell::new(Vec::new()) };
    static LEAVE: Cell<Option<Leave>> = const { Cell::new(None) };
    /// The screen under ours goes too, once ours is gone.
    static UNDER: Cell<bool> = const { Cell::new(false) };
    /// Escape went to our screen since the last tick.
    static ESCAPE: Cell<bool> = const { Cell::new(false) };
    /// The player's inventory was open: it cannot wait under a mod's screen and opens anew.
    static INVENTORY: Cell<bool> = const { Cell::new(false) };
    /// `comfyReading` of the client's settings.
    static COMFY: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn reset() {
    OPEN.take();
    LEAVE.take();
    UNDER.take();
    ESCAPE.take();
    INVENTORY.take();
    tooltip::reset();
}

fn ours(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(MOD) && OPEN.with_borrow(|o| !o.is_empty())
}

/// Whether an event whose screen is mod `to`'s is for ours: a server's dialog or pack prompt over
/// it names none, while the host still answers that our screen is open.
fn told(to: Option<&str>) -> bool {
    // Only an open screen is busy: with drawing itself.
    let open = || OPEN.with(|o| o.try_borrow().map_or(true, |o| !o.is_empty()));
    to == Some(MOD) && open()
}

/// Whether a Ponder screen can open while mod `shown`'s screen is: only over none, or its own.
pub(super) fn free(shown: Option<&str>) -> bool {
    shown.is_none() || told(shown)
}

/// Shows `view` over `views` (`transitionTo`): going to what was shown just before goes back.
fn transition(views: &mut Vec<View>, mut view: View) {
    let n = views.len();
    if n >= 2 && views[n - 2].item == view.item {
        back(views);
        return;
    }
    if n > DEEPEST {
        views.remove(0);
        if let Some(first) = views.first_mut() {
            first.back = None;
        }
    }
    view.back = views.last().map(|v| v.stack.clone());
    views.push(view);
}

/// Whether there was a Ponder screen to go back to.
fn back(views: &mut Vec<View>) -> bool {
    if views.len() < 2 {
        return false;
    }
    views.pop();
    if let Some(v) = views.last_mut() {
        v.arrive(false);
    }
    true
}

fn tell_subject() {
    let item = OPEN.with_borrow(|o| o.last().map(|v| v.item.clone()));
    tooltip::set_subject(item);
}

/// The screens of the player's own menu, by their ids.
fn is_inventory(screen: Option<&str>) -> bool {
    matches!(screen, Some("inventory" | "creative"))
}

/// `ScreenOpener.transitionTo(PonderUI.of(stack))`.
fn open(host: &mut dyn ClientHost, stack: ItemStack) {
    let Some(item) = stack.item().id(host).map(str::to_owned) else {
        return;
    };
    let Some(mut session) = Session::new(load::scenes(host, &item)) else {
        return;
    };
    session.comfy = COMFY.get();
    let view = View::new(stack, item, session);
    if !free(host.mod_screen()) {
        return;
    }
    if ours(host) {
        OPEN.with_borrow_mut(|o| transition(o, view));
    } else {
        OPEN.set(vec![view]);
        let under = host.observed_screen_id();
        let under = is_inventory(under.as_ref().map(|s| s.id.as_str()));
        let kept = host.mod_screen_open_over_menu(MOD);
        let shown = kept || host.mod_screen_open_child(MOD) || host.mod_screen_open(MOD);
        INVENTORY.set(shown && !kept && under);
        if !shown {
            OPEN.take();
        }
    }
    tell_subject();
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    if UNDER.take() && host.mod_screen() != Some(MOD) {
        host.close_screen();
    }
    ESCAPE.take();
    if let Some(how) = LEAVE.take()
        && ours(host)
    {
        let stays = how == Leave::Back && OPEN.with_borrow_mut(back);
        if !stays {
            OPEN.take();
            host.mod_screen_close(MOD);
            let inventory = INVENTORY.take();
            if how == Leave::All {
                host.close_screen();
            } else if inventory {
                host.open_inventory();
            }
        }
        tell_subject();
    }
    if host.mod_screen() != Some(MOD) && OPEN.with_borrow(|o| !o.is_empty()) {
        OPEN.take();
        tell_subject();
    }
    if let Some(stack) = tooltip::tick(host) {
        open(host, stack);
    }
    if ours(host) {
        OPEN.with_borrow_mut(|o| {
            if let Some(v) = o.last_mut() {
                v.tick();
                identify(host, v);
            }
        });
    }
}

/// `updateIdentifiedItem`.
fn identify(host: &dyn ClientHost, v: &mut View) {
    (v.selected, v.identified) = (None, None);
    if !v.session.identifying() {
        return;
    }
    let scene = v.session.active();
    let back = scene.transform(v.size, 0.0, 1.0).inverse();
    let [x, y] = v.mouse.map(f64::from);
    let (from, to) = (back.point(v3(x, y, 1000.0)), back.point(v3(x, y, -100.0)));
    let hit = scene.block_at(from, to, 1.0, &|s| scene_draw::shape(host, s));
    let item = hit.and_then(|p| {
        let state = scene.world.state(p)?;
        let live = scene.live.as_ref().filter(|live| live.draws(state));
        if let Some(live) = live {
            return ui::stack_of(host, &live.item(&scene.world, p)?);
        }
        picked(&state.name).find_map(|name| ui::stack_of(host, &name))
    });
    (v.selected, v.identified) = (hit, item);
}

/// The items `getCloneItemStack` may give for block `name`, the likeliest first: its own, or
/// for an encased one what stands in the casing.
fn picked(name: &str) -> impl Iterator<Item = String> + use<> {
    let inner = ["andesite_encased_", "brass_encased_"]
        .iter()
        .find_map(|cased| Some(format!("create:{}", name.split_once(cased)?.1)));
    std::iter::once(name.to_owned()).chain(inner)
}

pub(super) fn render(host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
    if !told(event.screen.mod_screen) {
        return;
    }
    let (mouse, pt) = (event.screen.mouse, event.screen.partial_tick);
    let draw = &mut *event.draw;
    gadget_gui::dim(host, draw);
    OPEN.with_borrow_mut(|o| {
        let Some(v) = o.last_mut() else {
            return;
        };
        (v.mouse, v.size, v.pt) = (mouse, draw.size(), pt);
        let layout = Layout::new(v.size[0] as i32, v.size[1] as i32);
        let hovered = layout
            .button_at(mouse[0], mouse[1])
            .filter(|&b| ui::button_fade(v, b, pt) >= 0.1);
        v.hover(hovered, pt);

        let zoom = v.zoom(pt);
        let s = &v.session;
        for i in std::iter::once(s.index).chain(s.neighbour(pt)) {
            let active = i == s.index;
            let frame = scene_draw::Frame {
                id: v.clocks[i],
                tick: s.ticks,
                pt: s.scene_partial(pt),
                slide: s.slide(i, pt),
                zoom,
                flash: if active {
                    s.finishing_flash.value(s.partial(pt))
                } else {
                    0.0
                },
                selected: v.selected.filter(|_| active),
                spawns: &v.spawns[i],
            };
            scene_draw::draw(host, draw, &s.scenes[i], &frame);
        }
        let [cx, cy] = v.size.map(|v| (v / 2.0).trunc());
        let pose = [
            PoseOp::Translate(cx, cy),
            PoseOp::Scale(zoom, zoom),
            PoseOp::Translate(-cx, -cy),
        ];
        ui::window(host, draw, v, pt).show(draw, &pose);
        let free = v.hovered.is_none() && !layout.over_progress(mouse[0], mouse[1]);
        if v.session.identifying() && free && mouse[1] < v.size[1] - 80.0 {
            let _ = draw.gui_tooltip(&ui::identified(host, draw, v), mouse);
        }
        v.shown();
    });
}

fn act(v: &mut View, b: Button) {
    match b {
        Button::Identify => v.session.toggle_identify(v.pt),
        Button::Left => _ = v.scroll(false),
        Button::Right => _ = v.scroll(true),
        Button::Close => LEAVE.set(Some(Leave::All)),
        Button::Back => LEAVE.set(Some(Leave::Back)),
        Button::Replay => v.replay(),
        Button::SlowMode => {
            v.session.comfy = !v.session.comfy;
            COMFY.set(v.session.comfy);
        }
    }
}

pub(super) fn mouse_pressed(
    host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if !told(event.screen.mod_screen) {
        return Flow::Continue;
    }
    let [x, y] = event.screen.mouse;
    let hit = event.button == 0
        && OPEN.with_borrow_mut(|o| o.last_mut().is_some_and(|v| clicked(v, x, y)));
    if hit {
        gadget_gui::click_sound(host);
    }
    Flow::Cancel
}

/// A click at `x, y`: whether it hit something.
fn clicked(v: &mut View, x: f32, y: f32) -> bool {
    let layout = Layout::new(v.size[0] as i32, v.size[1] as i32);
    if layout.over_progress(x, y) {
        let scene = v.session.active();
        let bar = layout.progress;
        let keys = scene.keyframes();
        let time = match keyframe_at(keys, scene.total_time(), x - bar.x as f32, bar.w) {
            None => 0,
            Some(i) => keys.get(i).copied().unwrap_or(scene.total_time()),
        };
        v.seek(time);
        return true;
    }
    let pt = v.pt;
    let Some(b) = layout
        .button_at(x, y)
        .filter(|&b| ui::button_fade(v, b, pt) >= 0.1)
    else {
        return false;
    };
    v.click(b);
    act(v, b);
    true
}

pub(super) fn mouse_scrolled(
    _host: &dyn ClientHost,
    event: &mut ScreenMouseScrolledPreEvent<'_>,
) -> Flow {
    if !told(event.screen.mod_screen) {
        return Flow::Continue;
    }
    let wheel = event.scroll[1];
    if wheel != 0.0 {
        OPEN.with_borrow_mut(|o| o.last_mut().is_some_and(|v| v.scroll(wheel > 0.0)));
    }
    Flow::Cancel
}

pub(super) fn key_pressed(host: &dyn ClientHost, event: &mut ScreenKeyPressedPreEvent<'_>) -> Flow {
    if !told(event.screen.mod_screen) {
        return Flow::Continue;
    }
    if event.key == "key.keyboard.escape" {
        ESCAPE.set(true);
        return Flow::Continue;
    }
    if event.key == "key.keyboard.backspace" {
        LEAVE.set(Some(Leave::Back));
        return Flow::Cancel;
    }
    let bound = |b: &Button| {
        ui::shortcut(*b).is_some_and(|k| {
            host.vanilla_key_mapping(k)
                .and_then(|m| m.binding(host).map(|key| key == event.key))
                .unwrap_or(false)
        })
    };
    if let Some(b) = Button::ALL.into_iter().find(bound) {
        OPEN.with_borrow_mut(|o| {
            if let Some(v) = o.last_mut() {
                v.click(b);
                act(v, b);
            }
        });
    }
    Flow::Cancel
}

/// Escape, or another screen in its place.
pub(super) fn closing(event: &mut ScreenClosingEvent<'_>) {
    closed(event.screen.mod_screen);
}

/// The screen of mod `of` closes.
fn closed(of: Option<&str>) {
    if told(of) {
        OPEN.take();
        UNDER.set(ESCAPE.take());
        tell_subject();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{Identifier, prelude::ItemsHost, testing::FakeHost};
    use create_engine::ponder::{builder::compile, world::World};
    use create_engine::schematic::Structure;

    #[test]
    fn only_the_player_s_own_menu_opens_anew() {
        assert!(is_inventory(Some("inventory")) && is_inventory(Some("creative")));
        assert!(!is_inventory(Some("chest")) && !is_inventory(None));
    }

    fn show_shafts() {
        let mut host = FakeHost::new();
        let shaft = Identifier::parse("create:shaft").unwrap();
        host.registries.resolve_items([shaft.clone()]).unwrap();
        let structure = Structure {
            data_version: None,
            size: [1; 3],
            palette: Vec::new(),
            blocks: Vec::new(),
            entities: Vec::new(),
        };
        let scene = compile(World::new(&structure), |scene, _| scene.idle(5));
        let session = Session::new(vec![scene]).unwrap();
        let stack = ItemStack::new(host.item_key(&shaft).unwrap(), 1).unwrap();
        OPEN.set(vec![View::new(stack, "create:shaft".to_owned(), session)]);
    }

    #[test]
    fn a_prompt_over_the_screen_keeps_its_clicks_and_its_picture() {
        reset();
        show_shafts();
        assert!(told(Some(MOD)));
        assert!(!told(None), "a server's dialog or pack prompt names no mod");
        reset();
        assert!(!told(Some(MOD)));
    }

    #[test]
    fn another_screen_of_a_mod_s_lets_none_open_over_it() {
        reset();
        assert!(free(None));
        assert!(!free(Some(MOD)), "another of Create's screens");
        show_shafts();
        assert!(free(Some(MOD)));
        assert!(!free(Some("other")));
        reset();
    }

    #[test]
    fn a_tooltip_drawn_by_the_screen_itself_finds_it_open() {
        // The name of a block under the pointer is asked for while the screen draws.
        let free = OPEN.with_borrow_mut(|_| free(Some(MOD)));
        assert!(free);
    }

    #[test]
    fn only_escape_closes_what_was_under_the_screen() {
        reset();
        show_shafts();
        closed(Some(MOD));
        assert!(!UNDER.take(), "a server's menu came in its place");
        assert!(OPEN.with_borrow(Vec::is_empty));
        show_shafts();
        ESCAPE.set(true);
        closed(Some(MOD));
        assert!(UNDER.take());
        reset();
    }

    #[test]
    fn an_encased_shaft_is_a_shaft() {
        let of = |name| picked(name).collect::<Vec<_>>();
        assert_eq!(
            of("create:andesite_encased_shaft"),
            ["create:andesite_encased_shaft", "create:shaft"]
        );
        assert_eq!(of("create:shaft"), ["create:shaft"]);
    }
}

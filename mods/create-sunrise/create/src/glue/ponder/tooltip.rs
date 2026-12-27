//! "Hold [W] to Ponder" (`PonderTooltipHandler`): the line in the tooltip of an item with
//! scenes, the bar it turns into while the key is held, and the tooltip's border meanwhile.

use super::{colored, load, screen};
use crate::glue::keys;
use crate::platform::{
    ClientHost, ItemStack, ItemTooltipEvent, KeyConflictContext, KeyRegistration, Registrar,
    RenderTooltipTextureEvent, Text,
};
use create_engine::ponder::gui::Hold;
use create_engine::ponder::registry;
use std::cell::RefCell;
use std::time::Instant;

const MOD: &str = "create";
/// `PonderKeybinds.PONDER`.
const KEY: &str = "ponder";
const W: &str = "key.keyboard.w";

#[derive(Default)]
struct Track {
    /// `trackingStack`, and whether a tooltip showed it since the last tick.
    stack: Option<(String, ItemStack)>,
    hovered: bool,
    /// Its scenes can open from here.
    opens: bool,
    /// The item is the one the open screen is about.
    subject: bool,
    hold: Hold,
    /// When the last tick was: a tooltip is not told the frame's partial tick.
    at: Option<Instant>,
}

thread_local! {
    static TRACK: RefCell<Track> = RefCell::default();
    /// What the open Ponder screen is about.
    static SUBJECT: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(super) fn register(r: &mut dyn Registrar) {
    // Walking forward is on the same key, and never in a screen.
    let k = KeyRegistration::new(KEY, W)
        .label("key.ponder.ponder")
        .category("key.categories.ponder")
        .context(KeyConflictContext::Gui);
    r.register_key_mapping(k);
}

pub(super) fn reset() {
    TRACK.take();
    SUBJECT.take();
}

pub(super) fn set_subject(item: Option<String>) {
    SUBJECT.set(item);
}

/// How far into the next tick it is, `at` the last.
fn partial(at: Option<Instant>) -> f32 {
    at.map_or(1.0, |at| (at.elapsed().as_secs_f32() * 20.0).min(1.0))
}

/// The line for an item whose hold stands at `progress`; `width` measures a text.
fn line(key: Text, subject: bool, progress: f32, width: impl Fn(&Text) -> i32) -> Text {
    if subject {
        return colored(Text::translate("ponder.ui.subject", Vec::new()), "green");
    }
    let hold = colored(
        Text::translate("ponder.ui.hold_to_ponder", vec![colored(key, "gray")]),
        "dark_gray",
    );
    if progress <= 0.0 {
        return hold;
    }
    let bar = width(&Text::literal("|")).max(1);
    let total = (width(&hold) / bar).max(0);
    let full = ((progress * total as f32) as i32).clamp(0, total);
    let bars = |n: i32, color| colored(Text::literal("|".repeat(n as usize)), color);
    bars(full, "gray").append(bars(total - full, "dark_gray"))
}

/// `addToTooltip`.
pub(crate) fn item_tooltip(host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
    let Some(id) = event.stack.item().id(host).map(str::to_owned) else {
        return;
    };
    if registry::scenes_for(&id).next().is_none() {
        return;
    }
    let Some(stack) = ItemStack::new(event.stack.item(), 1) else {
        return;
    };
    let subject = SUBJECT.with_borrow(|s| s.as_deref() == Some(id.as_str()));
    let free = screen::free(host.mod_screen());
    let progress = TRACK.with_borrow_mut(|t| {
        if t.stack.as_ref().is_none_or(|(of, _)| *of != id) {
            t.hold = Hold::default();
            // Asked once per item: it reads the resource packs.
            t.opens = free && load::present(host, &id);
        }
        t.stack = Some((id, stack));
        t.hovered = true;
        t.subject = subject;
        (t.opens || subject).then(|| t.hold.progress(partial(t.at)))
    });
    let Some(progress) = progress else {
        return;
    };
    let key = host
        .mod_key_mapping(MOD, KEY)
        .ok()
        .and_then(|m| m.translated_key_message(host).ok())
        .unwrap_or_else(|| Text::literal("W"));
    let text = line(key, subject, progress, |t| host.text_width(t));
    if event.lines.len() < 2 {
        let _ = event.lines.push(text, u32::MAX);
    } else {
        let _ = event.lines.insert(1, text, u32::MAX);
    }
}

/// `handleTooltipColor`.
pub(crate) fn border(host: &dyn ClientHost, event: &mut RenderTooltipTextureEvent<'_>) {
    let Some(id) = event.stack.and_then(|s| s.item().id(host)) else {
        return;
    };
    TRACK.with_borrow(|t| {
        if t.stack.as_ref().is_some_and(|(of, _)| of == id)
            && let Some(c) = t.hold.border(partial(t.at))
        {
            (event.border_top, event.border_bottom) = (c, c);
        }
    });
}

impl Track {
    /// `deferredTick`: the item whose scenes open now.
    fn tick(&mut self, down: bool) -> Option<ItemStack> {
        if !std::mem::take(&mut self.hovered) {
            self.stack = None;
            self.hold = Hold::default();
            return None;
        }
        if !self.hold.tick(down && self.opens && !self.subject) {
            return None;
        }
        self.stack.as_ref().map(|(_, s)| s.clone())
    }
}

pub(super) fn tick(host: &dyn ClientHost) -> Option<ItemStack> {
    let in_screen = host.observed_screen_id().is_some() || host.mod_screen().is_some();
    let down = in_screen
        && keys::mod_binding(host, MOD, KEY).is_some_and(|k| !k.is_empty() && host.is_key_down(&k));
    TRACK.with_borrow_mut(|t| {
        t.at = Some(Instant::now());
        t.tick(down)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(t: &Text) -> i32 {
        // Ten bars' worth of text.
        if matches!(&t.content, crate::platform::text::TextContent::Literal(s) if s == "|") {
            2
        } else {
            20
        }
    }

    #[test]
    fn the_line_fills_up_as_the_key_is_held() {
        let of = |subject, progress| line(Text::literal("W"), subject, progress, wide);
        let bar = |n: usize, color: &str| colored(Text::literal("|".repeat(n)), color);
        assert_eq!(of(false, 0.5), bar(5, "gray").append(bar(5, "dark_gray")));
        assert_eq!(of(false, 1.0), bar(10, "gray").append(bar(0, "dark_gray")));
        assert_eq!(of(true, 0.5).style.color.as_deref(), Some("green"));
        assert_eq!(of(false, 0.0).style.color.as_deref(), Some("dark_gray"));
    }

    #[test]
    fn a_hold_ends_when_the_pointer_leaves() {
        let mut t = Track::default();
        (t.hovered, t.opens) = (true, true);
        t.tick(true);
        assert!(t.hold != Hold::default());
        assert!(t.tick(true).is_none());
        assert!(t.hold == Hold::default(), "no tooltip since the last tick");
    }

    #[test]
    fn the_subject_of_the_screen_does_not_open_again() {
        let mut t = Track::default();
        for _ in 0..40 {
            (t.hovered, t.opens, t.subject) = (true, true, true);
            t.tick(true);
        }
        assert!(t.hold == Hold::default());
    }

    #[test]
    fn an_item_that_cannot_open_does_not_fill_the_bar() {
        let mut t = Track::default();
        t.hovered = true;
        t.tick(true);
        assert!(t.hold == Hold::default());
    }
}

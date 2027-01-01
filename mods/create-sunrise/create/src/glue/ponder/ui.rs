//! What stands on the Ponder screen (`PonderUI.renderWidgets` and the elements over a scene):
//! the title, texts, input windows, buttons and the progress bar. The scenes are drawn before
//! it by [`super::scene_draw`].

use super::colored;
use super::paint::Paint;
use super::view::View;
use crate::glue::keys;
use crate::platform::client::hud_layout::PoseOp;
use crate::platform::{ClientHost, DrawContext, Identifier, ItemStack, Text};
use create_engine::ponder::gui::{
    FLAT, IDLE, TEXT, TEXT_DARKER, TRANSPARENT, WINDOW, arrow, boxed, faded, faded_text, flashing,
    mix, pointer, progress_bar, speech, streak, text_x,
};
use create_engine::ponder::layout::{Button, Layout, keyframe_at};
use create_engine::ponder::scene::{Icon, Input, Pointing, Scene, Words};

const LINE: f32 = 9.0;
/// `maxTitleWidth`.
const TITLE: f32 = 180.0;

/// `PonderLocalization`: a text of scene `id` of a mod, as the player's language has it.
fn words(namespace: &str, id: &str, w: &Words) -> Text {
    match w {
        Words::Scene(n, en) => Text::translate_with_fallback(
            format!("{namespace}.ponder.{id}.text_{n}"),
            en,
            Vec::new(),
        ),
        Words::Shared(key) => Text::translate(format!("create.ponder.shared.{key}"), Vec::new()),
    }
}

pub(super) fn title(s: &Scene) -> Text {
    let key = format!("{}.ponder.{}.header", s.namespace, s.id);
    Text::translate_with_fallback(key, &s.title, Vec::new())
}

fn ui(key: &str) -> Text {
    Text::translate(format!("ponder.ui.{key}"), Vec::new())
}

/// The vanilla key a button answers to (`withShortcut`).
pub(super) fn shortcut(b: Button) -> Option<&'static str> {
    Some(match b {
        Button::Identify => "key.drop",
        Button::Left => "key.left",
        Button::Close => "key.inventory",
        Button::Right => "key.right",
        Button::Replay => "key.back",
        Button::SlowMode | Button::Back => return None,
    })
}

/// Lines no wider than `width`.
fn wrapped(draw: &dyn DrawContext, text: &Text, width: f32) -> Vec<Text> {
    draw.wrap_text(text, width.max(1.0))
        .unwrap_or_else(|_| vec![text.clone()])
}

fn centred(p: &mut Paint, draw: &dyn DrawContext, text: &Text, x: f32, y: f32, argb: u32) {
    let w = draw.text_width_styled(text) as i32;
    p.text(text, [x - (w / 2) as f32, y], argb, true);
}

/// How visible button `b` is: all fade in with the screen, and the arrows go where there is no
/// scene to go to.
pub(super) fn button_fade(v: &View, b: Button, pt: f32) -> f32 {
    let s = &v.session;
    let (lazy, index, len) = (s.lazy_index.value(pt), s.index, s.scenes.len());
    let at = index as f32;
    match b {
        Button::Left if index == 0 || index == 1 && lazy < at => lazy,
        Button::Right if index + 1 == len || index + 2 == len && lazy > at => {
            len as f32 - lazy - 1.0
        }
        Button::Back => 1.0,
        _ => s.fade_in.value(pt),
    }
}

/// `renderSceneInformation`.
fn information(p: &mut Paint, draw: &dyn DrawContext, v: &View, pt: f32) {
    let s = &v.session;
    let fade = s.fade_in.value(pt);
    let diff = s.lazy_index.value(pt) - s.index as f32;
    let apart = diff.abs();
    let turning = s.scenes.len() != 1 && apart >= 0.01;
    let other = if !turning {
        Some(s.index)
    } else if diff > 0.0 {
        Some(s.index + 1).filter(|&i| i < s.scenes.len())
    } else {
        s.index.checked_sub(1)
    };
    let Some(other) = other else {
        return;
    };
    let lines = |i: usize| wrapped(draw, &title(&s.scenes[i]), TITLE);
    let (own, other) = (lines(s.index), lines(other));
    let size = |lines: &[Text]| {
        let w = lines
            .iter()
            .map(|l| draw.text_width_styled(l))
            .fold(0.0, f32::max);
        [w.min(TITLE), LINE * lines.len() as f32]
    };
    let ([w0, h0], [w1, h1]) = (size(&own), size(&other));
    let ease = |a: f32, b: f32| (a + (b - a) * apart) as i32;
    let (h, w) = (26 + ease(h0, h1), 70 + ease(w0, w1));
    p.posed(&[PoseOp::Translate(55.0, 19.0)], |p| {
        let half = (h / 2) as f32;
        p.shapes(streak([0.0, half], h, (w as f32 * fade) as i32));
        let turned = [
            PoseOp::Translate(0.0, half),
            PoseOp::Rotate(std::f32::consts::PI),
        ];
        p.posed(&turned, |p| {
            p.shapes(streak([0.0, 0.0], h, (30.0 * fade) as i32));
        });
        p.shapes(boxed([-34.0, 2.0, 30.0, 30.0], FLAT, IDLE, 1.0));
        p.item(&v.stack, [-35.0, 1.0], 2.0);
        p.text(&ui("pondering"), [4.0, 6.0], TEXT_DARKER, false);
        let mut heading = |lines: &[Text], turn: f32, alpha: f32| {
            // The titles turn about the middle of their first line.
            let ops = [
                PoseOp::Translate(4.0, 26.0),
                PoseOp::Scale(1.0, turn.to_radians().cos()),
            ];
            p.posed(&ops, |p| {
                for (i, l) in lines.iter().enumerate() {
                    let at = [0.0, i as f32 * LINE - 6.0];
                    p.text(l, at, faded_text(TEXT, alpha), false);
                }
            });
        };
        if turning {
            heading(&other, 90.0 * (1.0 - apart), apart);
            heading(&own, 90.0 * apart, 1.0 - apart);
        } else {
            heading(&own, 0.0, fade);
        }
    });
}

/// `TextWindowElement.render`.
fn text_window(
    p: &mut Paint,
    draw: &dyn DrawContext,
    scene: &Scene,
    slide: f64,
    pt: f32,
    text: &create_engine::ponder::scene::Text,
    fade: f32,
) {
    if fade < 1.0 / 16.0 {
        return;
    }
    let size = draw.size();
    let at = match text.target {
        Some(v) => {
            let at = scene.transform(size, slide, pt).point(v);
            [at.x as f32, at.y as f32]
        }
        None => [size[0] / 2.0, (size[1] - 200.0) / 2.0 + text.y as f32 - 8.0],
    };
    let settled = scene.settled();
    let y = if settled { at[1].trunc() } else { at[1] };
    let x = text_x(size, at, text.near, settled);
    let lines = wrapped(
        draw,
        &words(scene.namespace, &scene.id, &text.words),
        (size[0] - x).min(180.0).trunc(),
    );
    let w = lines
        .iter()
        .map(|l| draw.text_width_styled(l))
        .fold(0.0, f32::max);
    let h = LINE * lines.len() as f32;
    p.shapes(boxed([x - 10.0, y + 3.0, w, h - 1.0], FLAT, WINDOW, 1.0));
    let color = mix(0xFF00_0000 | text.palette.rgb(), 0xFFFF_FFDD, 0.5);
    if text.target.is_some() {
        p.shapes(pointer(at[0], x, y, color, fade));
    }
    for (i, l) in lines.iter().enumerate() {
        let at = [(x - 10.0).trunc(), y + 3.0 + LINE * i as f32];
        p.text(l, at, faded_text(color, fade), false);
    }
}

/// `InputWindowElement.render`.
#[allow(clippy::too_many_arguments)]
fn input_window(
    p: &mut Paint,
    host: &dyn ClientHost,
    draw: &dyn DrawContext,
    scene: &Scene,
    slide: f64,
    pt: f32,
    input: &Input,
    fade: f32,
) {
    if fade < 1.0 / 16.0 {
        return;
    }
    let at = scene.transform(draw.size(), slide, pt).point(input.target);
    let off = 10.0 * (1.0 - fade);
    let [dx, dy] = match input.pointing {
        Pointing::Right => [-off, 0.0],
        Pointing::Left => [off, 0.0],
        Pointing::Down => [0.0, -off],
        Pointing::Up => [0.0, off],
    };
    let key = input
        .key
        .map(|k| Text::translate(format!("ponder.ponder.shared.{k}"), Vec::new()));
    let item = input.item.as_deref().and_then(|i| stack_of(host, i));
    let key_width = key.as_ref().map_or(0, |k| draw.text_width_styled(k) as i32);
    let pictures = i32::from(input.icon.is_some()) + i32::from(item.is_some());
    let (w, h) = (key_width + 24 * pictures, if pictures > 0 { 24 } else { 0 });
    let box_ = speech(w, h, false, input.pointing);
    p.posed(
        &[PoseOp::Translate(at.x as f32 + dx, at.y as f32 + dy)],
        |p| {
            p.speech(&box_, |p| {
                if let Some(key) = &key {
                    let y = ((h as f32 - LINE) / 2.0 + 2.0).trunc();
                    p.text(key, [2.0, y], faded(0xFFFF_FFFF, fade), false);
                }
                let mut x = key_width as f32;
                if let Some(icon) = input.icon {
                    let at = [x, 0.0];
                    match icon {
                        Icon::LeftClick => p.icon([0, 4], at, 1.5),
                        Icon::Scroll => p.icon([1, 4], at, 1.5),
                        Icon::RightClick => p.icon([2, 4], at, 1.5),
                        Icon::Close => p.create_icon([1, 9], at, 1.5),
                    }
                    x += 24.0;
                }
                if let Some(item) = &item {
                    p.item(item, [x, 0.0], 1.5);
                }
            });
        },
    );
}

/// The texts and input windows over scene `i` (`renderSceneOverlay`).
fn overlay(
    p: &mut Paint,
    host: &dyn ClientHost,
    draw: &dyn DrawContext,
    v: &View,
    i: usize,
    pt: f32,
) {
    let scene = &v.session.scenes[i];
    let slide = v.session.slide(i, pt);
    let at = v.session.scene_partial(pt);
    for (text, fade) in scene.texts(at) {
        text_window(p, draw, scene, slide, at, text, fade);
    }
    for (input, fade) in scene.inputs(at) {
        input_window(p, host, draw, scene, slide, at, input, fade);
    }
}

pub(super) fn stack_of(host: &dyn ClientHost, item: &str) -> Option<ItemStack> {
    ItemStack::new(host.item_key(&Identifier::parse(item).ok()?)?, 1)
}

/// `renderNextUp`.
fn next_up(p: &mut Paint, draw: &dyn DrawContext, v: &View, layout: &Layout, pt: f32) {
    let s = &v.session;
    let Some(next) = s.scenes.get(s.index + 1).filter(|n| n.next_up) else {
        return;
    };
    if !s.active().finished() || s.next_up.now() <= 1.0 / 16.0 {
        return;
    }
    let right = layout.button(Button::Right);
    let (head, name) = (ui("next_up"), title(next));
    let w = draw
        .text_width_styled(&head)
        .max(draw.text_width_styled(&name)) as i32
        + 5;
    let at = PoseOp::Translate(
        (right.x + 10) as f32,
        (right.y - 6) as f32 + s.next_up.value(pt) * 5.0,
    );
    let lit = v.hovered == Some(Button::Right);
    p.posed(&[at], |p| {
        p.speech(&speech(w, 20, lit, Pointing::Down), |_| ());
        centred(p, draw, &head, 0.0, -29.0, TEXT_DARKER);
        centred(p, draw, &name, 0.0, -19.0, TEXT);
    });
}

/// `NavigatableSimiScreen.renderWindow`: the arrows that run out from behind the back button.
fn back_arrows(p: &mut Paint, v: &View, layout: &Layout, pt: f32) {
    let y = layout.height - 51;
    let x = (-9.0 + 30.0 * v.arrow.value(pt)) as i32;
    let mut one = |x: i32, w: i32| p.shapes(arrow([x, y], w, 20, 5, 0x80AA_9999, 0x30AA_9999));
    let back = layout.button(Button::Back);
    if x + 30 < back.x {
        one(x + 30, back.x + back.w - (x + 30));
    }
    one(x, 30);
    one(x - 30, 30);
}

fn button(
    p: &mut Paint,
    host: &dyn ClientHost,
    draw: &dyn DrawContext,
    v: &View,
    layout: &Layout,
    b: Button,
    pt: f32,
) {
    let fade = button_fade(v, b, pt);
    if fade < 0.1 {
        return;
    }
    let r = layout.button(b);
    let (x, y) = (r.x as f32, r.y as f32 + 5.0 * (1.0 - fade));
    let border = flashing(
        v.glow(b).color(pt),
        v.flash(b).map_or(0.0, |f| f.value(pt)),
        v.ticks as f32 + pt,
    );
    let background = if b == Button::Back { FLAT } else { TRANSPARENT };
    p.shapes(boxed([x, y, 20.0, 20.0], background, border, fade));
    let cell = match b {
        Button::Left => [0, 2],
        Button::Close => [1, 2],
        Button::Right => [2, 2],
        Button::Identify => [3, 2],
        Button::Replay => [4, 2],
        Button::SlowMode => [6, 2],
        Button::Back => [8, 3],
    };
    match &v.back {
        Some(previous) if b == Button::Back => p.item(previous, [x - 2.0, y - 2.0], 1.5),
        _ => p.icon(cell, [x + 2.0, y + 2.0], 1.0),
    }
    if let Some(key) = shortcut(b).and_then(|k| keys::label(host, k)) {
        let key = Text::literal(host.text_string(&key).to_lowercase());
        let color = faded(TEXT_DARKER, fade);
        centred(p, draw, &key, x + 18.0, y + 14.0, color);
    }
}

/// `renderHoverTooltips`: the name under the button the pointer is on.
fn button_name(p: &mut Paint, draw: &dyn DrawContext, v: &View, layout: &Layout) {
    let Some(b) = v.hovered else {
        return;
    };
    let s = &v.session;
    let name = match b {
        Button::Identify => "identify",
        Button::Left if s.index != 0 => "previous",
        Button::Close => "close",
        Button::Right if s.index + 1 != s.scenes.len() => "next",
        Button::Replay => "replay",
        Button::SlowMode => "slow_text",
        Button::Back if v.back.is_some() => "think_back",
        Button::Back => "exit",
        _ => return,
    };
    let (text, y) = (ui(name), (layout.height - 16) as f32);
    if b == Button::Back {
        let w = draw.text_width_styled(&text) as i32;
        p.text(&text, [(41 - w / 2) as f32, y], TEXT_DARKER, false);
        return;
    }
    let aside = if b == Button::SlowMode { 5 } else { 10 };
    let x = (layout.button(b).x + aside) as f32;
    centred(p, draw, &text, x, y, TEXT_DARKER);
}

fn progress(p: &mut Paint, draw: &dyn DrawContext, v: &View, layout: &Layout, pt: f32) {
    let scene = v.session.active();
    let bar = layout.progress;
    let [mx, my] = v.mouse;
    let hovered = layout.over_progress(mx, my).then(|| {
        keyframe_at(
            scene.keyframes(),
            scene.total_time(),
            mx - bar.x as f32,
            bar.w,
        )
    });
    let (shapes, mark) = progress_bar(
        bar,
        v.progress.value(pt),
        scene.keyframes(),
        scene.time(),
        scene.total_time(),
        hovered,
    );
    p.shapes(shapes);
    if let Some(m) = mark {
        let mut arrow = Text::literal(if m.ahead { ">" } else { "<" });
        arrow.style.bold = Some(true);
        let x = if m.ahead {
            m.x - 2.0 - draw.text_width_styled(&arrow)
        } else {
            m.x + 4.0
        };
        p.text(&arrow, [x, m.y], m.color, false);
    }
}

/// `renderWidgets`, in Java's order.
pub(super) fn window(host: &dyn ClientHost, draw: &dyn DrawContext, v: &View, pt: f32) -> Paint {
    let mut paint = Paint::default();
    let p = &mut paint;
    let [w, h] = draw.size().map(|v| v as i32);
    let layout = Layout::new(w, h);
    let own = v.session.partial(pt);
    back_arrows(p, v, &layout, pt);
    information(p, draw, v, own);
    if !v.session.identifying() {
        overlay(p, host, draw, v, v.session.index, pt);
        if let Some(i) = v.session.neighbour(own) {
            overlay(p, host, draw, v, i, pt);
        }
    }
    next_up(p, draw, v, &layout, own);
    let c = |alpha: u32| alpha << 24 | 0xAA_9999;
    for (x, w, i, to) in [
        (w / 2 - 20, 20, 5, 0x20),
        (w / 2 + 20, -20, -5, 0x20),
        (w / 2 - 90, 70, 5, 0x10),
        (w / 2 + 90, -70, -5, 0x10),
    ] {
        p.shapes(arrow([x, h - 51], w, 20, i, c(0x40), c(to)));
    }
    button_name(p, draw, v, &layout);
    progress(p, draw, v, &layout, pt);
    for b in Button::ALL {
        button(p, host, draw, v, &layout, b, pt);
    }
    paint
}

/// What the pointer says while identifying: how to leave, or the block's own tooltip.
pub(super) fn identified(host: &dyn ClientHost, draw: &dyn DrawContext, v: &View) -> Vec<Text> {
    if let Some(item) = &v.identified {
        return crate::glue::items::tooltip_lines(host, item, false);
    }
    let key = keys::label(host, "key.drop").unwrap_or_else(|| Text::literal("Q"));
    let text = Text::translate("ponder.ui.identify_mode", vec![colored(key, "white")]);
    wrapped(draw, &colored(text, "gray"), draw.size()[0] / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_foreign_text_has_its_own_key_and_falls_back_to_english() {
        let hi = Words::Scene(1, "Hi".to_owned());
        for (namespace, key) in [
            ("test", "test.ponder.one.text_1"),
            ("create", "create.ponder.one.text_1"),
        ] {
            let text = Text::translate_with_fallback(key, "Hi", Vec::new());
            assert_eq!(words(namespace, "one", &hi), text);
        }
    }
}

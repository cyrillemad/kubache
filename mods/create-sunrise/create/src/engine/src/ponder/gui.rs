//! What `PonderUI`, `PonderButton`, `PonderProgressBar` and Catnip's `UIRenderHelper` and
//! `BoxElement` draw, as coloured triangles in GUI pixels. Text, items and icons are the glue's.

use super::layout::Rect;
use super::scene::Pointing;

/// A corner: where it is and its straight-alpha ARGB colour.
pub type Corner = ([f32; 2], u32);
pub type Triangle = [Corner; 3];
/// A border's top and bottom colours (`Couple<Color>`).
pub type Border = [u32; 2];

/// `UIRenderHelper.COLOR_TEXT` and `COLOR_TEXT_DARKER`, first of each.
pub const TEXT: u32 = 0xFFEE_EEEE;
pub const TEXT_DARKER: u32 = 0xFFA3_A3A3;
/// `UIRenderHelper.COLOR_STREAK`.
const STREAK: u32 = 0xFF10_1010;
/// `PonderUI.BACKGROUND_FLAT`, `BoxElement.COLOR_BACKGROUND_TRANSPARENT`.
pub const FLAT: u32 = 0xFF00_0000;
pub const TRANSPARENT: u32 = 0xDD00_0000;
/// `PonderUI.COLOR_IDLE` and `COLOR_HOVER`.
pub const IDLE: Border = [0x40FF_EEDD, 0x20FF_EEDD];
const HOVER: Border = [0x70FF_FFFF, 0x30FF_FFFF];
/// `PonderButton.COLOR_IDLE`, `COLOR_HOVER` and `COLOR_CLICK`.
pub const BUTTON_IDLE: Border = [0x60C0_C0FF, 0x30C0_C0FF];
pub const BUTTON_HOVER: Border = [0xF0C0_C0FF, 0xA0C0_C0FF];
pub const BUTTON_CLICK: Border = [0xFFFF_FFFF, 0xDDFF_FFFF];
/// `TextWindowElement.COLOR_WINDOW_BORDER`.
pub const WINDOW: Border = [0x607A_6000, 0x207A_6000];

fn channels(c: u32) -> [i32; 4] {
    c.to_be_bytes().map(i32::from)
}

/// `Color.mixWith`: each channel truncated toward `a`.
pub fn mix(a: u32, b: u32, weight: f32) -> u32 {
    let (a, b) = (channels(a), channels(b));
    u32::from_be_bytes(
        [0, 1, 2, 3].map(|i| (a[i] as f32 + (b[i] - a[i]) as f32 * weight).clamp(0.0, 255.0) as u8),
    )
}

fn mix_border(a: Border, b: Border, weight: f32) -> Border {
    [mix(a[0], b[0], weight), mix(a[1], b[1], weight)]
}

/// `Color.scaleAlpha`.
pub fn faded(c: u32, by: f32) -> u32 {
    let alpha = ((c >> 24) as f32 * by.clamp(0.0, 1.0)) as u32;
    (c & 0xFF_FFFF) | alpha << 24
}

/// `Color.scaleAlphaForText`: never below 5, under which the game draws text opaque.
pub fn faded_text(c: u32, by: f32) -> u32 {
    let c = faded(c, by);
    (c & 0xFF_FFFF) | (c >> 24).max(5) << 24
}

/// A rectangle from `[left, top]` to `[right, bottom]`, `top` colour to `bottom` colour.
fn rect(out: &mut Vec<Triangle>, [x0, y0, x1, y1]: [f32; 4], top: u32, bottom: u32) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (a, b) = (([x0, y0], top), ([x0, y1], bottom));
    let (c, d) = (([x1, y1], bottom), ([x1, y0], top));
    out.extend([[a, b, c], [a, c, d]]);
}

/// `UIRenderHelper.streak` at angle 0: a band `length` long to the right of `at`, `breadth`
/// high about it, fading out along the way.
pub fn streak(at: [f32; 2], breadth: i32, length: i32) -> Vec<Triangle> {
    let half = (breadth / 2) as f32;
    let shade = |f: f32| faded(STREAK, f);
    let stops = [
        (0, shade(0.625)),
        ((0.5 * f64::from(length)) as i32, shade(0.5)),
        ((0.75 * f64::from(length)) as i32, shade(0.0625)),
        (length, shade(0.0)),
    ];
    let mut out = Vec::new();
    for w in stops.windows(2) {
        let ((from, a), (to, b)) = (w[0], w[1]);
        if to <= from {
            continue;
        }
        let (x0, x1) = (at[0] + from as f32, at[0] + to as f32);
        let (y0, y1) = (at[1] - half, at[1] + half);
        let corners = [([x0, y0], a), ([x0, y1], a), ([x1, y1], b), ([x1, y0], b)];
        out.extend([
            [corners[0], corners[1], corners[2]],
            [corners[0], corners[2], corners[3]],
        ]);
    }
    out
}

/// `UIRenderHelper.breadcrumbArrow`: a chevron, pointing left for a positive `width` and
/// `indent`, right for negative ones, `from` colour at its tip.
pub fn arrow(
    at: [i32; 2],
    width: i32,
    height: i32,
    indent: i32,
    from: u32,
    to: u32,
) -> Vec<Triangle> {
    let [x, y] = [(at[0] - indent) as f32, at[1] as f32];
    let (w, i) = (width.abs() as f32, indent.abs() as f32);
    let whole = w + 2.0 * i;
    let c = [0.0, i / whole, (i + w) / whole, 1.0].map(|t| mix(from, to, t));
    let xs = [0, indent, width, indent + width].map(|v| x + v as f32);
    let ys = [y, y + height as f32 / 2.0, y + height as f32];
    let p = |i: usize, j: usize| ([xs[i], ys[j]], c[i]);
    vec![
        [p(0, 1), p(1, 0), p(1, 1)],
        [p(0, 1), p(1, 1), p(1, 2)],
        [p(1, 2), p(1, 0), p(2, 0)],
        [p(1, 2), p(2, 0), p(2, 2)],
        [p(2, 1), p(2, 0), p(3, 0)],
        [p(2, 2), p(2, 1), p(3, 2)],
    ]
}

/// `BoxElement.renderBox` with its border 2 pixels out: the background a pixel wider than the
/// border on each side, its corners left out, and the border over it.
pub fn boxed([x, y, w, h]: [f32; 4], background: u32, border: Border, alpha: f32) -> Vec<Triangle> {
    const F: f32 = 2.0;
    let back = faded(background, alpha);
    let [top, bottom] = border.map(|c| faded(c, alpha));
    let [l, t, r, b] = [x - F - 1.0, y - F - 1.0, x + F + 1.0 + w, y + F + 1.0 + h];
    let mut out = Vec::new();
    rect(&mut out, [l, t - 1.0, r, t], back, back);
    rect(&mut out, [l - 1.0, t, l, b], back, back);
    rect(&mut out, [l, b, r, b + 1.0], back, back);
    rect(&mut out, [r, t, r + 1.0, b], back, back);
    rect(&mut out, [l, t, r, b], back, back);
    rect(&mut out, [l, t, r, t + 1.0], top, top);
    rect(&mut out, [l, t + 1.0, l + 1.0, b - 1.0], top, bottom);
    rect(&mut out, [l, b - 1.0, r, b], bottom, bottom);
    rect(&mut out, [r - 1.0, t + 1.0, r, b - 1.0], top, bottom);
    out
}

/// `PonderUI.renderSpeechBox`: a box beside a point, and the divot that joins them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speech {
    /// The box's inner corner and size.
    pub inner: [f32; 4],
    pub border: Border,
    /// The middle of the 8x8 divot, its turn in degrees clockwise on the screen, its colour.
    pub divot: [f32; 2],
    pub turn: f32,
    pub color: u32,
}

/// The speech box `w` by `h` that points at the origin from the side `pointing` says.
pub fn speech(w: i32, h: i32, highlighted: bool, pointing: Pointing) -> Speech {
    let border = if highlighted { BUTTON_HOVER } else { IDLE };
    let middle = mix(border[0], border[1], 0.5);
    let (at, divot, turn, color) = match pointing {
        Pointing::Down => ([-(w / 2), -(h + 10)], [0.0, -5.0], 0.0, border[1]),
        Pointing::Left => ([10, -(h / 2)], [5.0, 0.0], 90.0, middle),
        Pointing::Right => ([-(w + 10), -(h / 2)], [-5.0, 0.0], 270.0, middle),
        Pointing::Up => ([-(w / 2), 10], [0.0, 5.0], 180.0, border[0]),
    };
    Speech {
        inner: [at[0] as f32, at[1] as f32, w as f32, h as f32],
        border,
        divot,
        turn,
        color,
    }
}

/// `PonderButton`'s flash: its border mixed toward white by `flash`, waving with the ticks.
pub fn flashing(border: Border, flash: f32, ticks: f32) -> Border {
    if flash <= 0.1 {
        return border;
    }
    let wave = (0.5 + 0.5 * (ticks / 10.0).sin()) * flash;
    let to = |c: u32, rgb: u32| ((c >> 24) + 150).min(255) << 24 | rgb;
    mix_border(
        border,
        [to(border[0], 0xFF_FFFF), to(border[1], 0x9B_9B9B)],
        wave,
    )
}

/// `BoxWidget`'s border as the pointer comes, goes and clicks: it eases from the colours it had
/// to those of its state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    from: Border,
    to: Border,
    /// `colorAnimation`, the tick before and now, and how fast it closes.
    left: [f32; 2],
    speed: f32,
    hovered: bool,
}

impl Default for Glow {
    fn default() -> Glow {
        Glow {
            from: BUTTON_IDLE,
            to: BUTTON_IDLE,
            left: [0.0; 2],
            speed: 0.6,
            hovered: false,
        }
    }
}

impl Glow {
    pub fn color(&self, pt: f32) -> Border {
        let left = self.left[0] + (self.left[1] - self.left[0]) * pt;
        mix_border(self.from, self.to, 1.0 - left.abs())
    }
    fn start(&mut self, from: Border, speed: f32) {
        self.from = from;
        self.to = if self.hovered {
            BUTTON_HOVER
        } else {
            BUTTON_IDLE
        };
        self.speed = speed;
        // `startWithValue(1)`, then one `tickChaser`.
        self.left = [1.0, 1.0 - speed];
    }
    pub fn hover(&mut self, on: bool, pt: f32) {
        if on != self.hovered {
            self.hovered = on;
            self.start(self.color(pt), 0.6);
        }
    }
    pub fn click(&mut self) {
        self.start(BUTTON_CLICK, 0.15);
    }
    pub fn tick(&mut self) {
        let now = self.left[1] * (1.0 - self.speed);
        self.left = [self.left[1], if now < 1.0 / 512.0 { 0.0 } else { now }];
    }
}

/// `drawKeyframe`'s bold arrow beside the hovered keyframe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    /// Where the keyframe stands, in pixels from the screen's corner.
    pub x: f32,
    pub y: f32,
    /// Whether it lies ahead: a `>` before it, else a `<` after it.
    pub ahead: bool,
    pub color: u32,
}

/// `PonderProgressBar.doRender`: its box, how far the scene is, and its keyframes; `hovered` is
/// the keyframe the pointer picks (0 before the first is `Some(None)`).
pub fn progress_bar(
    bar: Rect,
    progress: f32,
    keyframes: &[u32],
    time: u32,
    total: u32,
    hovered: Option<Option<usize>>,
) -> (Vec<Triangle>, Option<Mark>) {
    let [x, y, w, h] = [bar.x, bar.y, bar.w, bar.h].map(|v| v as f32);
    let mut out = boxed([x, y, w, h], FLAT, IDLE, 1.0);
    let [x, y] = [x - 2.0, y - 2.0];
    let end = x + (w + 4.0) * progress;
    rect(
        &mut out,
        [x, y + 1.0, end, y + 3.0],
        0x80AA_AADD,
        0x80AA_AADD,
    );
    rect(
        &mut out,
        [x, y + 3.0, end, y + 4.0],
        0x50AA_AADD,
        0x50AA_AADD,
    );

    let with = |alpha: u32| HOVER.map(|c| (c & 0xFF_FFFF) | alpha << 24);
    let mut mark = None;
    let mut keyframe = |at: i32, key_time: u32, selected: bool| {
        let [from, to] = with(if selected { 0xE0 } else { 0x70 });
        let height = if selected { 8.0 } else { 4.0 };
        let x = x + at as f32;
        if selected {
            rect(&mut out, [x, y + 9.0, x + 2.0, y + 9.0 + height], to, from);
            mark = Some(Mark {
                x,
                y: y + 10.0,
                ahead: time < key_time,
                color: to,
            });
        }
        rect(&mut out, [x, y, x + 2.0, y + 1.0 + height], from, to);
    };
    match hovered {
        Some(None) => keyframe(0, 0, true),
        Some(Some(i)) if i == keyframes.len() => keyframe(bar.w + 4, total, true),
        _ => (),
    }
    for (i, &k) in keyframes.iter().enumerate() {
        let at = (k as f32 / total.max(1) as f32 * (bar.w + 2) as f32) as i32;
        keyframe(at, k, hovered == Some(Some(i)));
    }
    (out, mark)
}

/// Where `TextWindowElement` puts its text: `at` is the scene point on the screen, or where a
/// text about nothing stands.
pub fn text_x(size: [f32; 2], at: [f32; 2], near: bool, settled: bool) -> f32 {
    let dy = (size[1] / 2.0 - at[1] - 10.0) / 100.0;
    let far = 6.0 / 8.0;
    let mut x = size[0] * (far + dy * dy * (5.0 / 8.0 - far));
    if near {
        x = x.min(at[0] + 50.0);
    }
    if settled { x.trunc() } else { x }
}

/// The line from the scene point at `from` to the text at `to`, grown by `fade`, and its shadow.
pub fn pointer(from: f32, to: f32, y: f32, color: u32, fade: f32) -> Vec<Triangle> {
    let end = from + (to - from) * fade;
    let (l, r) = (from.min(end), from.max(end));
    let mut out = Vec::new();
    rect(&mut out, [l, y, r, y + 1.0], color, color);
    rect(&mut out, [l, y + 1.0, r, y + 2.0], 0xFF49_4949, 0xFF39_3939);
    out
}

/// `PonderTooltipHandler`'s hold: how far the ponder key has been held over an item.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hold {
    was: f32,
    now: f32,
}

impl Hold {
    /// A tick with the key `down` or not: true when the scene opens.
    pub fn tick(&mut self, down: bool) -> bool {
        self.was = self.now;
        if down {
            if self.now >= 1.0 {
                *self = Hold::default();
                return true;
            }
            self.now = (self.now + self.now.max(0.25) * 0.25).min(1.0);
        } else {
            self.now = (self.now - 0.05).max(0.0);
        }
        false
    }
    /// How full the bar is.
    pub fn progress(&self, pt: f32) -> f32 {
        ((self.was + (self.now - self.was) * pt) * 8.0 / 7.0).min(1.0)
    }
    /// `handleTooltipColor`: the tooltip's border while the key is held.
    pub fn border(&self, pt: f32) -> Option<u32> {
        const A: u32 = 0xFF50_00FF;
        const B: u32 = 0xFF55_55FF;
        let p = self.progress(pt);
        (self.now != 0.0).then(|| {
            if p < 0.5 {
                mix(A, B, p * 2.0)
            } else {
                mix(B, 0xFFFF_FFFF, (p - 0.5) * 2.0)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(t: &[Triangle]) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for ([x, y], _) in t.iter().flatten() {
            b = [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)];
        }
        b
    }

    #[test]
    fn colours_mix_as_javas_ints() {
        assert_eq!(mix(0xFF00_0000, 0xFFFF_FFFF, 0.5), 0xFF7F_7F7F);
        assert_eq!(faded(0x8012_3456, 0.5), 0x4012_3456);
        assert_eq!(faded_text(0xFF12_3456, 0.0), 0x0512_3456);
    }

    #[test]
    fn a_streak_runs_right_and_fades() {
        let s = streak([10.0, 20.0], 34, 100);
        assert_eq!(bounds(&s), [10.0, 3.0, 110.0, 37.0]);
        assert_eq!(s[0][0].1 >> 24, 159);
        assert_eq!(s.last().unwrap()[2].1 >> 24, 0);
        assert!(streak([0.0, 0.0], 34, 0).is_empty());
    }

    #[test]
    fn arrows_point_away_from_the_middle() {
        let left = arrow([100, 0], 20, 20, 5, 0x40AA_9999, 0x20AA_9999);
        assert_eq!(bounds(&left), [95.0, 0.0, 120.0, 20.0]);
        assert_eq!(left[0][0], ([95.0, 10.0], 0x40AA_9999));
        let right = arrow([100, 0], -20, 20, -5, 0x40AA_9999, 0x20AA_9999);
        assert_eq!(bounds(&right), [80.0, 0.0, 105.0, 20.0]);
        assert_eq!(right[0][0].0, [105.0, 10.0]);
    }

    #[test]
    fn a_box_reaches_four_pixels_out() {
        let b = boxed([10.0, 10.0, 30.0, 20.0], FLAT, IDLE, 1.0);
        assert_eq!(bounds(&b), [6.0, 6.0, 44.0, 34.0]);
        // The outermost corners stay open.
        assert!(!b.iter().flatten().any(|(p, _)| *p == [6.0, 6.0]));
        // Its border starts in the top colour and ends in the bottom one.
        assert!(b.iter().flatten().any(|c| *c == ([7.0, 7.0], IDLE[0])));
        assert!(b.iter().flatten().any(|c| *c == ([7.0, 33.0], IDLE[1])));
    }

    #[test]
    fn a_speech_box_stands_off_its_point() {
        let s = speech(24, 24, false, Pointing::Down);
        assert_eq!(s.inner, [-12.0, -34.0, 24.0, 24.0]);
        assert_eq!((s.divot, s.turn, s.color), ([0.0, -5.0], 0.0, IDLE[1]));
        assert_eq!(speech(24, 24, false, Pointing::Up).inner[1], 10.0);
        assert_eq!(speech(30, 24, true, Pointing::Right).inner[0], -40.0);
        assert_eq!(speech(30, 24, true, Pointing::Left).inner[0], 10.0);
    }

    #[test]
    fn a_button_glows_and_settles() {
        let mut g = Glow::default();
        g.hover(true, 0.0);
        assert_eq!(g.color(0.0), BUTTON_IDLE);
        for _ in 0..20 {
            g.tick();
        }
        assert_eq!(g.color(0.5), BUTTON_HOVER);
        g.click();
        assert_eq!(g.color(0.0), BUTTON_CLICK);
        assert_eq!(flashing(BUTTON_IDLE, 0.05, 3.0), BUTTON_IDLE);
        assert_ne!(flashing(BUTTON_IDLE, 1.0, 3.0), BUTTON_IDLE);
    }

    #[test]
    fn the_bar_marks_the_hovered_keyframe() {
        let bar = Rect {
            x: 100,
            y: 50,
            w: 220,
            h: 1,
        };
        let (_, none) = progress_bar(bar, 0.5, &[50], 60, 100, None);
        assert_eq!(none, None);
        let (_, m) = progress_bar(bar, 0.5, &[50], 60, 100, Some(Some(0)));
        let m = m.unwrap();
        assert_eq!((m.x, m.y, m.ahead), (209.0, 58.0, false));
        let (_, end) = progress_bar(bar, 0.5, &[50], 60, 100, Some(Some(1)));
        assert_eq!(end.map(|m| (m.x, m.ahead)), Some((322.0, true)));
        let (_, start) = progress_bar(bar, 0.5, &[50], 60, 100, Some(None));
        assert_eq!(start.map(|m| (m.x, m.ahead)), Some((98.0, false)));
    }

    #[test]
    fn text_keeps_to_the_right_unless_near() {
        assert_eq!(text_x([800.0, 480.0], [300.0, 230.0], false, true), 600.0);
        assert_eq!(text_x([800.0, 480.0], [300.0, 130.0], false, true), 500.0);
        assert_eq!(text_x([800.0, 480.0], [300.0, 230.0], true, true), 350.0);
    }

    #[test]
    fn the_hold_bar_fills_in_java_ticks() {
        let mut h = Hold::default();
        let mut ticks = 0;
        while !h.tick(true) {
            ticks += 1;
            assert!(ticks < 100);
        }
        // 1/16 a tick up to a quarter, then a quarter more of itself each tick, and one to open.
        assert_eq!(ticks, 11);
        assert_eq!(h, Hold::default());
        h.tick(true);
        assert!(h.border(1.0).is_some());
        h.tick(false);
        assert!(h.progress(1.0) < 0.02);
        h.tick(false);
        assert_eq!(h.border(1.0), None);
    }

    #[test]
    fn a_click_glows_longer_than_a_hover() {
        // What is left of the way back to idle after two ticks: .85 and .4, squared.
        let left = |g: Glow| (g.color(1.0)[0] >> 24) as i32;
        let (mut clicked, mut hovered) = (Glow::default(), Glow::default());
        clicked.click();
        clicked.tick();
        assert!((left(clicked) - (0x60 + (0x9F as f32 * 0.7225) as i32)).abs() <= 1);
        hovered.hover(true, 1.0);
        hovered.tick();
        assert!((left(hovered) - (0xF0 - (0x90 as f32 * 0.16) as i32)).abs() <= 1);
    }
}

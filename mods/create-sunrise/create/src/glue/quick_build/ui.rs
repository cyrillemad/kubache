//! Inventory filters are references, never menu slots. The hold menu uses
//! the same palette and copies an item type without touching the cursor stack.
use super::client::{BLUE, CLIENT, State};
use super::*;
pub(super) const SHAPE: [&str; 4] = ["line", "plane", "volume", "diagonal"];
pub(super) const PATTERN: [&str; 3] = ["order", "random", "check"];
const OPTIONS: [&[&str]; 2] = [&SHAPE, &PATTERN];
// Blend the build accent at 60% over the stock inventory greys.
const fn tinted(gray: u32, blue: u32) -> u32 {
    const fn channel(gray: u32, blue: u32, shift: u32) -> u32 {
        ((2 * gray + 3 * ((blue >> shift) & 255) + 2) / 5) << shift
    }
    0xff000000 | channel(gray, blue, 16) | channel(gray, blue, 8) | channel(gray, blue, 0)
}
const BLACK: u32 = 0xff25282b;
const DARK: u32 = tinted(0x37, 0x264459);
const LIGHT: u32 = tinted(0xff, 0xd5f3ff);
const STEEL: u32 = tinted(0x8b, 0x48687c);
const GRAY: u32 = 0xff8b8b8b;
const PLATE: u32 = tinted(0xc6, 0xbcc7cb);
const SLOT: u32 = tinted(0x8b, BLUE);
const HOVER: u32 = tinted(0xce, 0xc8ecff);
#[derive(Copy, Clone, PartialEq, Eq)]
enum Hit {
    Power,
    Auto,
    Mode(usize),
    Option(usize, usize),
    Filter(usize),
    Bag(u32),
}
struct Layout {
    x: f32,
    y: f32,
    row: f32,
    has_row: bool,
    quick: bool,
}
impl Layout {
    fn new(s: &State, v: &ScreenView<'_>) -> Option<Self> {
        if s.quick && v.id == "mod" && v.mod_screen == Some("create") {
            return Some(Self {
                x: s.corner[0],
                y: s.corner[1],
                row: 82.,
                has_row: true,
                quick: true,
            });
        }
        if v.id != "inventory"
            || v.slots != 46
            || v.menu.is_some_and(|m| m != "minecraft:inventory")
            || v.rect[2] != 176.
        {
            return None;
        }
        Some(Self {
            x: v.rect[0],
            y: v.rect[1],
            row: 141.,
            has_row: v.rect[3] >= 186.,
            quick: false,
        })
    }
    fn at(&self, t: Hit) -> [f32; 4] {
        let (x, y) = (self.x, self.y);
        match t {
            Hit::Power => [x - 22., y + 6., 22., 34.],
            Hit::Auto => [x + 176., y + 56., 22., 22.],
            Hit::Mode(k) => [x + 176., y + 6. + 25. * k as f32, 22., 24.],
            Hit::Option(k, i) => [x + 64., y + 6. + 25. * k as f32 + i as f32 * 19., 111., 19.],
            Hit::Filter(i) => [x + 7. + 18. * i as f32, y + self.row, 18., 18.],
            Hit::Bag(i) => [
                x + 7. + 18. * (i % 9) as f32,
                y + if i < 9 {
                    104.
                } else {
                    21. + 18. * ((i / 9) - 1) as f32
                },
                18.,
                18.,
            ],
        }
    }
    fn pick(&self, s: &State, mouse: [f32; 2]) -> Option<Hit> {
        let inside = |t| {
            let [x, y, w, h] = self.at(t);
            mouse[0] >= x && mouse[0] < x + w && mouse[1] >= y && mouse[1] < y + h
        };
        if !self.quick && inside(Hit::Power) {
            return Some(Hit::Power);
        }
        if !s.on {
            return None;
        }
        if let Some(k) = s.dropdown {
            for i in 0..OPTIONS[k].len() {
                if inside(Hit::Option(k, i)) {
                    return Some(Hit::Option(k, i));
                }
            }
        }
        for k in 0..2 {
            if inside(Hit::Mode(k)) {
                return Some(Hit::Mode(k));
            }
        }
        if inside(Hit::Auto) {
            return Some(Hit::Auto);
        }
        if self.has_row {
            for i in 0..SLOTS {
                if inside(Hit::Filter(i)) {
                    return Some(Hit::Filter(i));
                }
            }
        }
        if self.quick {
            for i in 0..36 {
                if inside(Hit::Bag(i)) {
                    return Some(Hit::Bag(i));
                }
            }
        }
        None
    }
}
fn panel(d: &mut dyn DrawContext, r: [f32; 4], fill: u32, top: u32, bottom: u32) {
    let [x, y, w, h] = r;
    d.fill(r, BLACK);
    d.fill([x + 1., y + 1., w - 2., h - 2.], top);
    d.fill([x + 2., y + 2., w - 3., h - 3.], bottom);
    d.fill([x + 2., y + 2., w - 4., h - 4.], fill);
}
fn slot(d: &mut dyn DrawContext, r: [f32; 4], fill: u32) {
    let [x, y, w, h] = r;
    d.fill(r, 0xffffffff);
    d.fill([x, y, w - 1., h - 1.], 0xff373737);
    d.fill([x + 1., y + 1., w - 2., h - 2.], fill);
}
fn icon(d: &mut dyn DrawContext, x: f32, y: f32, k: usize, i: usize) {
    let grid = if k == 0 {
        ["000111000", "111111111", "022211212", "001010100"][i]
    } else {
        ["123123123", "213322131", "121212121"][i]
    };
    for (j, c) in grid.bytes().enumerate() {
        let col = match c {
            b'1' => 0xfff7fbff,
            b'2' => 0xff1e5278,
            b'3' => 0xffe7b466,
            _ => continue,
        };
        d.fill(
            [x + 4. * (j % 3) as f32, y + 4. * (j / 3) as f32, 3., 3.],
            col,
        )
    }
}
fn item(h: &dyn ClientHost, i: u32) -> Option<ItemStack> {
    h.local_player()?
        .with_inventory(h, |v| v.get(i)?.project())?
}
fn held(h: &dyn ClientHost) -> Option<ItemStack> {
    h.local_player()?.container_menu(h)?.carried(h)?
}
fn tip(d: &mut dyn DrawContext, m: [f32; 2], lines: &[String]) {
    let w = lines.iter().map(|t| d.text_width(t)).fold(0f32, f32::max) + 10.;
    let height = lines.len() as f32 * 11. + 7.;
    let x = (m[0] + 10.).min(d.size()[0] - w - 2.).max(2.);
    let y = (m[1] - height - 4.).max(2.);
    panel(d, [x, y, w, height], 0xff192030, STEEL, BLACK);
    for (i, t) in lines.iter().enumerate() {
        d.text(
            t,
            [x + 5., y + 5. + i as f32 * 11.],
            if i == 0 { BLUE } else { 0xffeeeeee },
            false,
        )
    }
}
pub(super) fn draw(h: &dyn ClientHost, e: &mut ScreenRenderPostEvent<'_>) {
    CLIENT.with_borrow_mut(|s| {
        let d = &mut *e.draw;
        if s.quick {
            s.corner = [
                (d.size()[0] * 0.5).floor() - 88.,
                (d.size()[1] * 0.5).floor() - 65.,
            ]
        }
        let Some(l) = Layout::new(s, e.screen) else {
            return;
        };
        let mouse = e.screen.mouse;
        let hover = l.pick(s, mouse);
        if l.quick {
            crate::glue::items::gadget_gui::dim(h, d);
            panel(d, [l.x, l.y, 176., 130.], PLATE, 0xffffffff, GRAY);
            d.text(&tr(h, "toggle"), [l.x + 8., l.y + 7.], BLACK, false);
            for i in 0..36 {
                let r = l.at(Hit::Bag(i));
                let sample = item(h, i);
                let sel = sample
                    .as_ref()
                    .is_some_and(|st| s.picked.as_deref() == st.item().id(h));
                slot(
                    d,
                    r,
                    if hover == Some(Hit::Bag(i)) {
                        HOVER
                    } else if sel {
                        SLOT
                    } else {
                        GRAY
                    },
                );
                if let Some(st) = sample {
                    d.item_stack(&st, [r[0] + 1., r[1] + 1.], 16.);
                }
            }
        } else {
            let r = l.at(Hit::Power);
            let [x, y, _, _] = r;
            panel(
                d,
                r,
                if hover == Some(Hit::Power) {
                    HOVER
                } else if s.on {
                    PLATE
                } else {
                    0xffc6c6c6
                },
                0xffffffff,
                GRAY,
            );
            // A hammer above the switch. Use whole GUI pixels at every scale.
            for pass in 0..2 {
                for step in 0..9 {
                    let u = x + 3. + step as f32;
                    let v = y + 17. - step as f32;
                    if pass == 0 {
                        d.fill([u, v, 3., 3.], BLACK);
                    } else {
                        d.fill([u + 1., v + 1., 2., 1.], 0xffb77a45);
                    }
                }
            }
            for pass in 0..3 {
                for step in 0..8 {
                    let u = x + 6. + step as f32;
                    let v = y + 7. + step as f32;
                    match pass {
                        0 => d.fill([u, v - 3., 5., 5.], BLACK),
                        1 => d.fill([u + 1., v - 2., 3., 3.], if s.on { STEEL } else { GRAY }),
                        _ => d.fill([u + 2., v - 2., 2., 1.], LIGHT),
                    }
                }
            }
            d.fill([x + 4., y + 22., 14., 8.], BLACK);
            d.fill(
                [x + 5., y + 23., 12., 6.],
                if s.on { SLOT } else { 0xff636569 },
            );
            d.fill(
                [x + if s.on { 11. } else { 5. }, y + 23., 6., 6.],
                if s.on { LIGHT } else { GRAY },
            );
        }
        if s.on {
            for k in 0..2 {
                let t = Hit::Mode(k);
                let r = l.at(t);
                panel(
                    d,
                    r,
                    if hover == Some(t) || s.dropdown == Some(k) {
                        HOVER
                    } else {
                        PLATE
                    },
                    0xffffffff,
                    GRAY,
                );
                icon(d, r[0] + 5., r[1] + 4., k, s.modes[k] as usize);
                d.fill([r[0] + 5., r[1] + 18., 11., 2.], SLOT);
            }
            let r = l.at(Hit::Auto);
            panel(
                d,
                r,
                if hover == Some(Hit::Auto) {
                    HOVER
                } else {
                    PLATE
                },
                0xffffffff,
                GRAY,
            );
            let [x, y, _, _] = r;
            slot(
                d,
                [x + 5., y + 5., 12., 12.],
                if s.auto { SLOT } else { GRAY },
            );
            if s.auto {
                // Pixel check mark inset in the standard sunken square.
                for (dx, dy) in [(0, 3), (1, 4), (2, 5), (3, 4), (4, 3), (5, 2), (6, 1)] {
                    d.fill([x + 7. + dx as f32, y + 7. + dy as f32, 2., 2.], BLACK);
                }
            }
            if l.has_row {
                for (i, id) in s.filters.iter().enumerate() {
                    let t = Hit::Filter(i);
                    let r = l.at(t);
                    // The inventory supplies the slot texture. Only the standalone
                    // menu needs a base slot. Tint the interior, never the bevel.
                    if l.quick {
                        slot(d, r, GRAY);
                    }
                    let inner = [r[0] + 1., r[1] + 1., 16., 16.];
                    d.fill(inner, (BLUE & 0x00ff_ffff) | 0x9900_0000);
                    if hover == Some(t) {
                        d.fill(inner, 0x66ffffff);
                    }
                    if let Some(key) = stacks::key(h, id) {
                        d.item(key, [r[0] + 2., r[1] + 2.], 14.);
                    } else {
                        d.fill([r[0] + 7., r[1] + 9., 5., 1.], STEEL);
                        d.fill([r[0] + 9., r[1] + 7., 1., 5.], STEEL)
                    }
                }
            }
        }
        if let Some(k) = s.dropdown {
            for (i, key) in OPTIONS[k].iter().enumerate() {
                let t = Hit::Option(k, i);
                let r = l.at(t);
                let sel = s.modes[k] as usize == i;
                panel(
                    d,
                    r,
                    if hover == Some(t) {
                        HOVER
                    } else if sel {
                        SLOT
                    } else {
                        PLATE
                    },
                    0xffffffff,
                    GRAY,
                );
                icon(d, r[0] + 4., r[1] + 4., k, i);
                d.text(&tr(h, key), [r[0] + 19., r[1] + 6.], BLACK, false);
                if sel {
                    d.fill([r[0] + 104., r[1] + 6., 3., 7.], DARK)
                }
            }
        } else if let Some(hit) = hover {
            let info = match hit {
                Hit::Mode(k) => vec![
                    tr(h, ["shape", "pattern"][k]),
                    tr(h, OPTIONS[k][s.modes[k] as usize]),
                ],
                Hit::Auto => vec![tr(h, "auto"), tr(h, "auto_hint")],
                Hit::Power => {
                    let bound = client::toggle_key(h);
                    let label = h.translate(&bound).unwrap_or_else(|| {
                        bound.trim_start_matches("key.keyboard.").to_uppercase()
                    });
                    vec![tr(h, "toggle"), format!("{label} · {}", tr(h, "quick"))]
                }
                Hit::Filter(i) => {
                    if held(h).is_some() {
                        return;
                    }
                    let name = stacks::stack(h, &s.filters[i], 1)
                        .map(|st| crate::glue::item_name(h, &st))
                        .unwrap_or_else(|| tr(h, "filter"));
                    vec![name, tr(h, "assign"), tr(h, "clear")]
                }
                Hit::Bag(i) => {
                    if let Some(st) = item(h, i) {
                        vec![crate::glue::item_name(h, &st)]
                    } else {
                        return;
                    }
                }
                _ => return,
            };
            tip(d, mouse, &info);
        }
        if l.quick
            && let Some(id) = &s.picked
            && let Some(key) = stacks::key(h, id)
        {
            d.item(key, [mouse[0] - 7., mouse[1] - 7.], 14.);
        }
    })
}
pub(super) fn press(h: &dyn ClientHost, v: &ScreenView<'_>, button: i32) -> Flow {
    CLIENT.with_borrow_mut(|s| {
        let Some(l) = Layout::new(s, v) else {
            return Flow::Continue;
        };
        let hit = l.pick(s, v.mouse);
        let old = s.dropdown.take();
        match hit {
            Some(Hit::Power) => s.toggle(h),
            Some(Hit::Auto) if button == 0 => {
                s.auto = !s.auto;
                s.save(h)
            }
            Some(Hit::Mode(k)) => {
                if old != Some(k) {
                    s.dropdown = Some(k)
                }
            }
            Some(Hit::Option(k, i)) => {
                s.modes[k] = i as u8;
                s.save(h)
            }
            Some(Hit::Bag(i)) => {
                s.picked = item(h, i)
                    .map(|st| st.item().name(h))
                    .filter(|id| plain(h, id).is_some());
            }
            Some(Hit::Filter(i)) => {
                if button == 1 {
                    s.filters[i].clear();
                    s.save(h)
                } else if button == 0 {
                    let id = if l.quick {
                        s.picked.clone()
                    } else {
                        held(h).map(|st| st.item().name(h))
                    };
                    if let Some(id) = id.filter(|id| plain(h, id).is_some()) {
                        s.filters[i] = id;
                        s.save(h)
                    }
                }
            }
            None if old.is_none() && !l.quick => return Flow::Continue,
            _ => {}
        }
        Flow::Cancel
    })
}
pub(super) fn scroll(h: &dyn ClientHost, v: &ScreenView<'_>, delta: f64) -> Flow {
    CLIENT.with_borrow_mut(|s| {
        let Some(l) = Layout::new(s, v) else {
            return Flow::Continue;
        };
        if let Some(Hit::Mode(k) | Hit::Option(k, _)) = l.pick(s, v.mouse) {
            s.modes[k] = (s.modes[k] as i32 - delta.signum() as i32)
                .rem_euclid(OPTIONS[k].len() as i32) as u8;
            s.save(h);
            return Flow::Cancel;
        }
        Flow::Continue
    })
}

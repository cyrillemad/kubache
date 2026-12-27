use super::book::{Slot, machine};
use super::*;
const TEXT: u32 = 0xfff8f2df;
const GOLD: u32 = 0xffffd477;
const MUTED: u32 = 0xffc4c6c7;
const BG: u32 = 0xff22252c;
const EDGE: u32 = 0xff0d0e13;
const HOVER: u32 = 0xff66523b;

fn tr(h: &dyn ClientHost, k: &str) -> String {
    let key = match k {
        "farmersdelight:cooking" => "fd_cooking",
        "farmersdelight:cutting" => "fd_cutting",
        "farmersdelight:serving" => "fd_serving",
        "farmersdelight:frying" => "fd_frying",
        _ => k.rsplit(':').next().unwrap_or(k),
    };
    h.translate(&format!("kubache.browser.{key}"))
        .unwrap_or_else(|| key.to_owned())
}
#[cfg(test)]
fn overlaps([x, y, w, h]: Rect, [u, v, a, b]: Rect) -> bool {
    x < u + a && u < x + w && y < v + b && v < y + h
}
/// Largest free rectangle at the right edge, reserving the lock's 20px tab
/// even on the first frame before the server has sent its attachment.
fn panel([w, h]: [f32; 2], [x, _, a, _]: Rect, container: bool, avoid: &[Rect]) -> Option<Rect> {
    let left = x + a + if container { 24. } else { 5. };
    let mut best = None;
    let mut score = 0.;
    let right = w - 3.;
    for i in 0..=10 {
        let l = (right - 4. - 18. * (10 - i) as f32).max(left);
        if right - l < 42. {
            continue;
        }
        let mut y = 4.;
        for r in avoid.iter().copied().chain([[l, h - 4., right - l, 1.]]) {
            if r[0] >= right || r[0] + r[2] <= l || r[1] + r[3] <= y {
                continue;
            }
            let bottom = r[1].min(h - 4.) - 2.;
            let s = ((right - l - 4.) / 18.).floor() * ((bottom - y - 40.) / 18.).floor();
            if bottom - y >= 58. && s > score {
                score = s;
                best = Some([l, y, right - l, bottom - y]);
            }
            y = y.max(r[1] + r[3] + 2.);
        }
    }
    best
}
fn transfers(c: &Card, size: usize) -> bool {
    c.kind == "minecraft:crafting"
        && if c.shapeless {
            c.inputs.len() <= size * size
        } else {
            c.width <= size && c.inputs.len().div_ceil(c.width) <= size
        }
}
struct Paint<'a> {
    h: &'a dyn ClientHost,
    d: &'a mut dyn DrawContext,
    mouse: [f32; 2],
    hits: &'a mut Vec<(Rect, Hit)>,
    tip: Vec<Text>,
    second: usize,
}
impl Paint<'_> {
    fn label(&mut self, s: &str, [x, y, w, a]: Rect, color: u32) {
        let size = self.d.text_width(s);
        let scale = (w / size.max(1.)).min(1.);
        let at = [
            (x + (w - size * scale) * 0.5).floor(),
            (y + (a - 8. * scale) * 0.5).floor(),
        ];
        if scale >= 1. {
            self.d.text(s, at, color, true)
        } else {
            self.d.text_scaled(s, at, scale, color, true)
        }
    }
    fn button(&mut self, r: Rect, s: &str, hit: Hit, help: &str) {
        self.hits.push((r, hit));
        let [x, y, w, a] = r;
        self.d.fill(r, EDGE);
        let hot = inside(r, self.mouse);
        self.d.fill(
            [x + 1., y + 1., w - 2., a - 2.],
            if hot { HOVER } else { 0xff444852 },
        );
        self.d.fill(
            [x + 1., y + 1., w - 2., 1.],
            if hot { GOLD } else { 0xff757984 },
        );
        self.label(s, r, if hot { GOLD } else { TEXT });
        if hot {
            self.tip = vec![Text::literal(tr(self.h, help))]
        }
    }
    fn item(&mut self, item: &ItemStack, r: Rect) {
        let [x, y, w, a] = r;
        self.hits.push((r, Hit::Recipe(Subject::Item(item.item()))));
        let hot = inside(r, self.mouse);
        if hot {
            self.d.fill(r, 0x68ffe6b0);
            self.tip = super::super::items::tooltip_lines(self.h, item, false);
            if self.tip.is_empty() {
                self.tip
                    .push(Text::literal(super::super::item_name(self.h, item)))
            }
            self.tip.push(Text::literal(tr(self.h, "help")));
        }
        let size = (w.min(a) - 2.).min(16.);
        self.d.item_stack(
            item,
            [
                x + ((w - size) * 0.5).floor(),
                y + ((a - size) * 0.5).floor(),
            ],
            size,
        );
        if item.count() > 1 {
            let s = item.count().to_string();
            let tw = self.d.text_width(&s);
            self.d.text(&s, [x + w - tw, y + a - 8.], TEXT, true);
        }
    }
    fn fluid_icon(&mut self, id: &'static str, r: Rect) {
        let [x, y, w, a] = r;
        self.hits.push((r, Hit::Recipe(Subject::Fluid(id))));
        if inside(r, self.mouse) {
            self.d.fill(r, 0x68ffe6b0);
            self.tip = vec![
                Text::literal(self.h.fluid_name(id)),
                Text::literal(tr(self.h, "help")),
            ];
        }
        self.d.fluid(id, [x + 2., y + 2.], w.min(a) - 4.);
    }
    fn slot(&mut self, s: &Slot, r: Rect) {
        let [x, y, w, a] = r;
        self.d.fill(r, 0xff585c64);
        self.d.fill([x, y, w - 1., a - 1.], EDGE);
        self.d.fill([x + 1., y + 1., w - 2., a - 2.], 0xff363a43);
        if let Some((id, amount)) = &s.fluid {
            self.d.fluid(id, [x + 2., y + 2.], w.min(a) - 4.);
            self.d.fill([x, y + a - 6., w, 6.], 0xe0161a20);
            self.label(&format!("{amount}"), [x, y + a - 6., w, 6.], 0xff9cdeff);
            let subject = s.subjects().next();
            if let Some(subject) = subject {
                self.hits.push((r, Hit::Recipe(subject)))
            }
            if inside(r, self.mouse) {
                let name = self.h.fluid_name(id);
                let unit = tr(self.h, "millibuckets");
                self.tip = vec![Text::literal(format!("{name}  {amount} {unit}"))];
                if subject.is_some() {
                    self.tip.push(Text::literal(tr(self.h, "help")));
                }
            }
        } else if !s.items.is_empty() {
            let i = &s.items[self.second % s.items.len()];
            self.item(i, r);
            if inside(r, self.mouse) && s.items.len() > 1 {
                self.tip.push(Text::literal(format!(
                    "{}/{}",
                    self.second % s.items.len() + 1,
                    s.items.len()
                )));
            }
        }
        if let Some(chance) = s.chance {
            let pct = if chance.fract() == 0. {
                format!("{chance:.0}%")
            } else {
                format!("{chance:.1}%")
            };
            self.label(&pct, [x - 4., y + a + 1., w + 8., 9.], GOLD);
            if inside(r, self.mouse) {
                self.tip.push(Text::literal(pct))
            }
        }
    }
    fn icon(&mut self, id: &str, x: f32, y: f32) {
        if let Some(i) = stacks::stack(self.h, id, 1) {
            self.item(&i, [x, y, 18., 18.])
        }
    }
    fn arrow(&mut self, x: f32, y: f32) {
        self.d.fill([x, y - 1., 15., 3.], GOLD);
        for i in 0..5 {
            let f = i as f32;
            self.d
                .fill([x + 13. + f, y - 5. + f, 1., 11. - 2. * f], GOLD);
        }
    }
    fn show_tip(&mut self) {
        if self.tip.is_empty() {
            return;
        }
        let _ = self.d.gui_tooltip(&self.tip, self.mouse);
    }
    fn details(&mut self, c: &Card, x: f32, y: f32, grid: Option<usize>) {
        let h = self.h;
        let mut notes = Vec::new();
        if c.shapeless {
            notes.push(tr(h, "shapeless"))
        }
        match c.id.as_str() {
            "kubache_printing:deploying/printing_plate" => notes.push(tr(h, "master_kept")),
            "kubache_printing:deploying/book_impression" => notes.push(tr(h, "book_plate")),
            "kubache_printing:deploying/sheet_impression" => notes.push(tr(h, "sheet_plate")),
            "kubache_printing:filling/book" => notes.push(tr(h, "ink_per_page")),
            _ if c.keep => notes.push(tr(h, "keep")),
            _ => {}
        }
        if matches!(c.heat.as_str(), "heated" | "superheated") {
            self.icon("create:blaze_burner", x + 4., y + 109.);
            notes.push(tr(h, &c.heat));
        }
        if let Some(v) = &c.vein {
            notes.push(format!("{} {v}", tr(h, "vein")))
        }
        if c.time > 0 {
            notes.push(format!("{} {}", c.time, tr(h, "ticks")))
        }
        if c.steps.is_empty() {
            let table = c.kind == "minecraft:crafting";
            let cols = if table { 3 } else { c.width };
            let rows = if table {
                3
            } else {
                c.inputs.len().div_ceil(cols)
            };
            // Leave room between adjacent millibucket counts in mixing recipes.
            let max_pitch = if !table && c.inputs.iter().any(|s| s.fluid.is_some()) {
                24.
            } else {
                18.
            };
            let pitch = (92. / rows as f32)
                .min(96. / cols as f32)
                .min(max_pitch)
                .floor();
            let l = x + 60. - (pitch * cols as f32 * 0.5).ceil();
            let top = y + 54. - (pitch * rows as f32 * 0.5).ceil();
            let blank = Slot::default();
            for row in 0..rows {
                for col in 0..cols {
                    let slot = if col < c.width {
                        c.inputs.get(row * c.width + col)
                    } else {
                        None
                    };
                    if table || slot.is_some() {
                        self.slot(
                            slot.unwrap_or(&blank),
                            [
                                l + col as f32 * pitch,
                                top + row as f32 * pitch,
                                pitch,
                                pitch,
                            ],
                        );
                    }
                }
            }
            let (main, aux) = machine(c.kind);
            self.icon(main, x + 119., y + 23.);
            if !aux.is_empty() {
                self.icon(aux, x + 119., y + 65.)
            }
            self.arrow(x + 119., y + 53.);
            self.outputs(c, x + 193., y + 54., 3);
            if grid.is_some_and(|size| transfers(c, size)) {
                self.button(
                    [x + 228., y + 99., 18., 18.],
                    "+",
                    Hit::Transfer,
                    "transfer",
                );
            }
        } else {
            self.slot(&c.inputs[0], [x + 8., y + 24., 20., 20.]);
            self.arrow(x + 34., y + 34.);
            let pitch = (186. / c.steps.len() as f32).min(60.).floor();
            for (i, step) in c.steps.iter().enumerate() {
                let sx = x + 58. + i as f32 * pitch;
                let active = self.second % c.steps.len() == i;
                self.d.fill(
                    [sx, y + 2., pitch - 3., 62.],
                    if active { HOVER } else { 0xff333741 },
                );
                self.label(&(i + 1).to_string(), [sx, y + 4., pitch - 3., 10.], GOLD);
                let ix = sx + ((pitch - 21.) * 0.5).floor();
                self.icon(machine(&step.kind).0, ix, y + 17.);
                if let Some(extra) = &step.extra {
                    self.slot(extra, [ix, y + 39., 18., 18.])
                }
                if inside([sx, y + 2., pitch - 3., 62.], self.mouse) {
                    self.tip.push(Text::literal(format!(
                        "{} {} · {}",
                        tr(h, "step"),
                        i + 1,
                        tr(h, &step.kind)
                    )));
                    if step.keep {
                        self.tip.push(Text::literal(tr(h, "keep")))
                    }
                }
            }
            self.label(
                &format!("{} ×{}", tr(h, "loops"), c.loops),
                [x + 4., y + 69., 244., 12.],
                GOLD,
            );
            self.outputs(c, x + 126., y + 99., 9);
        }
        self.label(&notes.join("  ·  "), [x + 23., y + 110., 202., 13.], GOLD);
    }
    fn outputs(&mut self, c: &Card, cx: f32, cy: f32, cols: usize) {
        let n = c.outputs.len();
        let rows = n.div_ceil(cols);
        let pitch = if n > 7 { 27. } else { 31. };
        for (i, s) in c.outputs.iter().enumerate() {
            let count = (n - i / cols * cols).min(cols);
            let x = (cx + ((i % cols) as f32 - (count - 1) as f32 * 0.5) * pitch - 10.).floor();
            let y = (cy + ((i / cols) as f32 - (rows - 1) as f32 * 0.5) * 31. - 10.).floor();
            self.slot(s, [x, y, 20., 20.]);
        }
    }
    fn modal(&mut self, f: &Focus, book: &Book, grid: Option<usize>) {
        let [w, h] = self.d.size();
        let x = ((w - 252.) * 0.5).floor();
        let y = ((h - 210.) * 0.5).floor();
        self.d.fill([0., 0., w, h], 0xd00c0e14);
        self.hits.push(([x, y, 252., 210.], Hit::Panel));
        self.d.fill([x, y, 252., 210.], EDGE);
        self.d.fill([x + 1., y + 1., 250., 208.], 0xff79797c);
        self.d.fill([x + 2., y + 2., 248., 206.], BG);
        self.button([x + 5., y + 5., 18., 16.], "<", Hit::Back, "back");
        self.button([x + 229., y + 5., 18., 16.], "x", Hit::Exit, "close");
        let name = match f.subject {
            Subject::Item(item) => super::super::item_name(self.h, &ItemStack::of(item)),
            Subject::Fluid(id) => self.h.fluid_name(id),
        };
        let title = tr(self.h, if f.uses { "uses" } else { "makes" });
        self.label(
            &if f.all {
                tr(self.h, f.groups[0].0)
            } else {
                format!("{title} · {name}")
            },
            [x + 25., y + 5., 202., 16.],
            TEXT,
        );
        let Some(c) = f.current(book) else {
            let r = [x + 117., y + 77., 18., 18.];
            match f.subject {
                Subject::Item(item) => self.item(&ItemStack::of(item), r),
                Subject::Fluid(id) => self.fluid_icon(id, r),
            }
            self.label(&tr(self.h, "empty"), [x, y + 108., 252., 15.], MUTED);
            return;
        };
        let many = f.groups.len() > 11;
        let size = if many { 9 } else { 11 };
        let start = (f.group / size) * size;
        if many {
            let prev = if start == 0 {
                f.groups.len() - 1
            } else {
                start - 1
            };
            let next = if start + size >= f.groups.len() {
                0
            } else {
                start + size
            };
            self.button([x + 6., y + 26., 18., 18.], "<", Hit::Group(prev), "prev");
            self.button([x + 228., y + 26., 18., 18.], ">", Hit::Group(next), "next");
        }
        for (i, (k, _)) in f.groups.iter().enumerate().skip(start).take(size) {
            let sx = x + (if many { 28. } else { 6. }) + (i - start) as f32 * 22.;
            let r = [sx, y + 25., 20., 20.];
            let hot = inside(r, self.mouse);
            self.hits.push((r, Hit::Group(i)));
            self.d.fill(
                r,
                if i == f.group || hot {
                    HOVER
                } else {
                    0xff3a3e48
                },
            );
            if i == f.group {
                self.d.fill([sx, y + 45., 20., 2.], GOLD)
            }
            if let Some(item) = stacks::stack(self.h, machine(k).0, 1) {
                self.d.item_stack(&item, [sx + 2., y + 27.], 16.);
            }
            if hot {
                self.tip = vec![Text::literal(tr(self.h, k))]
            }
        }
        let heading = [x + 8., y + 49., 236., 15.];
        if !f.all {
            self.hits.push((heading, Hit::Category));
            if inside(heading, self.mouse) {
                self.d.fill(heading, HOVER);
            }
        }
        self.label(&tr(self.h, c.kind), heading, GOLD);
        self.d.fill([x + 6., y + 65., 240., 1.], 0xff494c55);
        self.details(c, x, y + 66., grid);
        let count = f.groups[f.group].1.len();
        self.label(
            &format!("{} / {}", f.page + 1, count),
            [x + 28., y + 191., 196., 14.],
            MUTED,
        );
        if count > 1 {
            self.button([x + 6., y + 190., 18., 15.], "<", Hit::Turn(-1), "prev");
            self.button([x + 228., y + 190., 18., 15.], ">", Hit::Turn(1), "next");
        }
    }
}
pub(super) fn render(
    h: &dyn ClientHost,
    v: &ScreenView<'_>,
    d: &mut dyn DrawContext,
    s: &mut State,
) {
    if s.hidden {
        return;
    }
    let size = d.size();
    let frame = &mut s.frame;
    frame.hits.clear();
    frame.rect = v.rect;
    frame.menu = v.menu.map(str::to_owned);
    let elapsed = s.start.get_or_insert_with(Instant::now).elapsed();
    let mut p = Paint {
        h,
        d,
        mouse: v.mouse,
        hits: &mut frame.hits,
        tip: Vec::new(),
        second: elapsed.as_secs() as usize,
    };
    if let (Some(f), Some(b)) = (s.history.last(), s.book.as_ref()) {
        let grid = match (v.id, v.menu) {
            ("inventory", None | Some("minecraft:inventory")) => Some(2),
            ("inventory", Some("minecraft:crafting")) => Some(3),
            _ => None,
        };
        p.modal(f, b, grid);
        p.show_tip();
        return;
    }
    if s.entries.is_empty() {
        s.requested = true;
        return;
    }
    let mut avoid = h.screen_exclusion();
    avoid.extend(v.regions.iter().map(|r| r.rect));
    avoid.extend(h.visible_toasts());
    avoid.sort_by(|a, b| a[1].total_cmp(&b[1]));
    // Quick build adds a filter row and a 22px column of mode buttons.
    let container = v.menu.is_some_and(|m| m != "minecraft:inventory")
        || (v.id == "inventory" && v.rect[3] >= 186.);
    let Some(r) = panel(size, v.rect, container, &avoid) else {
        s.typing = false;
        return;
    };
    let [x, y, w, a] = r;
    let cols = ((w - 4.) / 18.).floor() as usize;
    let rows = ((a - 40.) / 18.).floor() as usize;
    let n = cols * rows;
    frame.pages = s.results.len().div_ceil(n).max(1);
    s.page = s.page.min(frame.pages - 1);
    p.hits.push((r, Hit::Panel));
    p.d.fill(r, 0xb013151c);
    p.button([x + 1., y + 1., 14., 15.], "<", Hit::Page(-1), "prev");
    p.button([x + w - 15., y + 1., 14., 15.], ">", Hit::Page(1), "next");
    p.label(
        &format!("{}/{}", s.page + 1, frame.pages),
        [x + 16., y + 1., w - 32., 15.],
        TEXT,
    );
    let left = x + ((w - 18. * cols as f32) * 0.5).floor();
    for (j, &i) in s.results.iter().skip(s.page * n).take(n).enumerate() {
        let r = [
            left + (j % cols) as f32 * 18.,
            y + 18. + (j / cols) as f32 * 18.,
            18.,
            18.,
        ];
        match &s.entries[i].icon {
            Icon::Stack(item) => p.item(item, r),
            Icon::Fluid(id) => p.fluid_icon(id, r),
        }
    }
    if s.results.is_empty() {
        p.label(&tr(h, "none"), [x, y + 24., w, 12.], MUTED)
    }
    let search = [x + 1., y + a - 19., w - 2., 18.];
    p.hits.push((search, Hit::Search));
    p.d.fill(search, if s.typing { GOLD } else { 0xff808289 });
    p.d.fill(
        [x + 2., y + a - 18., w - 4., 16.],
        if s.select_all && s.typing {
            0xff374e76
        } else {
            EDGE
        },
    );
    let empty = s.query.is_empty() && !s.typing;
    let mut value = if empty {
        tr(h, "search")
    } else {
        s.query.clone()
    };
    if s.typing && elapsed.as_millis() % 1000 < 500 {
        value.push('_')
    }
    let mut tail = value.as_str();
    while !tail.is_empty() && p.d.text_width(tail) > w - 10. {
        tail = &tail[tail.chars().next().unwrap().len_utf8()..]
    }
    p.d.text(
        tail,
        [x + 5., y + a - 14.],
        if empty { MUTED } else { TEXT },
        false,
    );
    if inside(search, v.mouse) && !s.typing {
        p.tip = vec![Text::literal(tr(h, "search_help"))]
    }
    p.show_tip();
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfer_uses_grid_dimensions_and_recipe_kind() {
        let mut c = Card {
            kind: "minecraft:crafting",
            width: 3,
            inputs: vec![Slot::default(); 3],
            ..Card::default()
        };
        assert!(!transfers(&c, 2));
        assert!(transfers(&c, 3));
        c.shapeless = true;
        assert!(transfers(&c, 2));
        c.kind = "create:mixing";
        assert!(!transfers(&c, 3));
    }
    #[test]
    fn no_collision_with_lock_tab_or_status_effects() {
        for w in [320., 360., 427., 512., 640., 960.] {
            let x = (w - 176.) / 2.;
            let tab = [x + 176., 42., 20., 20.];
            let effect = [x + 177., 35., 120., 68.];
            let r = panel([w, 240.], [x, 37., 176., 166.], true, &[effect])
                .expect("room beside or below effects");
            assert!(!overlaps(r, tab) && !overlaps(r, effect));
            assert!(r[0] + r[2] <= w);
            let mode = [x + 176., 33., 22., 72.];
            let quick = panel([w, 240.], [x, 27., 176., 186.], true, &[]).unwrap();
            assert!(!overlaps(quick, mode));
        }
    }
}

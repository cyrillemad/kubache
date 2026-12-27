use super::*;
use crate::platform::client::hud_layout::{Blend, PoseOp};
use std::time::{Duration, Instant};
thread_local! {static SCREEN:RefCell<Option<Form>>=const{RefCell::new(None)};}
type Rect = [f32; 4];
const WHITE: u32 = 0xffffffff;
const DARK: u32 = 0xff373737;
const YELLOW: u32 = 0xffffdd40;

struct Form {
    kind: Kind,
    mode: u8,
    nonce: [u8; 8],
    duration: u8,
    blocked: u8,
    code: Vec<u8>,
    repeat: Option<Vec<u8>>,
    dial: Dial,
    drag: Option<(f32, f32)>,
    slot: u8,
    corner: [f32; 2],
    pending: Option<Vec<u8>>,
    sending: bool,
    error: Option<Instant>,
    inventory_full: bool,
    blocked_until: Option<Instant>,
    passed_until: Option<Instant>,
    tab_until: Instant,
    attached: bool,
    confirm: u8,
}
fn tr(h: &dyn ClientHost, name: &str) -> String {
    h.translate(&format!("locks.{name}"))
        .unwrap_or_else(|| name.to_owned())
}
fn inside([x, y, w, h]: Rect, [u, v]: [f32; 2]) -> bool {
    u >= x && u < x + w && v >= y && v < y + h
}
fn tab(v: &ScreenView<'_>) -> Rect {
    let [x, y, w, _] = v.rect;
    [x + w, y + 5., 20., 20.]
}
fn inventory(i: u8, offset: f32) -> Rect {
    [
        7. + 18. * f32::from(i % 9),
        offset
            + if i < 9 {
                183.
            } else {
                125. + 18. * f32::from(i / 9 - 1)
            },
        18.,
        18.,
    ]
}
fn button_frame(d: &mut dyn DrawContext, r: Rect, mouse: Option<[f32; 2]>) {
    let [x, y, w, h] = r;
    let hovered = mouse.is_some_and(|m| inside(r, m));
    d.fill(r, if hovered { WHITE } else { 0xff111111 });
    let (light, shadow, face) = if mouse.is_some() {
        (0xffbcbcbc, 0xff484848, 0xff767676)
    } else {
        (0xff787878, 0xff363636, 0xff505050)
    };
    d.fill([x + 1., y + 1., w - 2., h - 2.], light);
    d.fill([x + 2., y + 2., w - 3., h - 3.], shadow);
    d.fill([x + 2., y + 2., w - 4., h - 4.], face);
}
fn button(d: &mut dyn DrawContext, r: Rect, t: &str, m: [f32; 2]) {
    let [x, y, w, h] = r;
    button_frame(d, r, Some(m));
    let left = x + ((w - d.text_width(t)) * 0.5).floor();
    d.text(t, [left, y + (h - 8.) * 0.5], WHITE, true)
}
fn lamp(d: &mut dyn DrawContext, x: f32, y: f32, c: u32) {
    d.fill([x, y, 7., 7.], WHITE);
    d.fill([x, y, 6., 6.], DARK);
    d.fill([x + 1., y + 1., 5., 5.], c)
}
fn item(h: &dyn ClientHost, i: u8) -> Option<ItemStack> {
    if i >= 36 {
        return None;
    }
    h.local_player()?
        .with_inventory(h, |v| v.get(u32::from(i))?.project())?
}
fn slot(
    d: &mut dyn DrawContext,
    h: &dyn ClientHost,
    r: Rect,
    m: [f32; 2],
    i: u8,
) -> Option<ItemStack> {
    let [x, y, _, _] = r;
    d.fill(r, WHITE);
    d.fill([x, y, 17., 17.], DARK);
    d.fill(
        [x + 1., y + 1., 16., 16.],
        if inside(r, m) { 0xffbdbdbd } else { 0xff8b8b8b },
    );
    let stack = item(h, i)?;
    d.item_stack(&stack, [x + 1., y + 1.], 16.);
    inside(r, m).then_some(stack)
}
const ENTER: u8 = 10;
const CLEAR_PIN: u8 = 11;
const STATUS: u8 = 12;
const BLANK_KEY: u8 = 13;
fn key_rect(reader: bool, n: u8) -> Rect {
    let (x, y): (u8, u8) = match n {
        0 => (1, 3),
        1..=3 => (n - 1, 2),
        4..=6 => (n - 4, 1),
        7..=9 => (n - 7, 0),
        ENTER => (3, 1),
        CLEAR_PIN => (2, 3),
        STATUS => (3, 0),
        BLANK_KEY => (0, 3),
        _ => unreachable!(),
    };
    [
        if reader { 8. } else { 21. } + 34. * f32::from(x),
        38. + 24. * f32::from(y),
        if n == CLEAR_PIN { 66. } else { 32. },
        if n == ENTER { 46. } else { 22. },
    ]
}
const RESET: Rect = [8., 86., 78., 22.];
const ACCEPT: Rect = [90., 86., 78., 22.];
const KEY_BUTTON: Rect = [21., 86., 134., 22.];
const KEY_SLOT: Rect = [42., 40., 18., 18.];
const CARD_SLOT: Rect = [150., 64., 18., 18.];
const BIND_SLOT: Rect = [8., 42., 18., 18.];
const COPY_SLOT: Rect = [8., 53., 18., 18.];
const ADMIN: [(u8, Rect); 7] = [
    (TIMER, [8., 18., 160., 20.]),
    (ISSUE, [31., 41., 137., 20.]),
    (CHANGE, [8., 64., 160., 20.]),
    (REVOKE, [8., 87., 80., 20.]),
    (REMOVE, [90., 87., 78., 20.]),
    (TOGGLE_HOPPERS, [8., 110., 80., 20.]),
    (TOGGLE_CREATE, [90., 110., 78., 20.]),
];
impl Form {
    fn active(&self, v: &ScreenView<'_>) -> bool {
        if self.mode == TAB {
            v.id == "inventory"
                && v.menu.is_some_and(|id| id != "minecraft:inventory")
                && self.tab_until > Instant::now()
        } else {
            v.id == "mod" && v.mod_screen == Some("create")
        }
    }
    fn extra_row(&self) -> f32 {
        if self.mode == MANAGE
            || self.kind.electronic() && matches!(self.mode, AUTH | SETUP | CHANGE)
        {
            24.
        } else {
            0.
        }
    }
    fn show_bag(&self) -> bool {
        self.kind != Kind::Pin && self.mode != CHANGE
    }
    fn selected(&self) -> Option<Rect> {
        match (self.kind, self.mode) {
            (Kind::Reader, MANAGE) => Some(BIND_SLOT),
            (Kind::Key, MANAGE) => Some(COPY_SLOT),
            (_, CHANGE) => None,
            (Kind::Reader, _) => Some(CARD_SLOT),
            (Kind::Key, _) => Some(KEY_SLOT),
            _ => None,
        }
    }
    fn controls(&self) -> [(u8, Rect); 7] {
        let mut rows = ADMIN;
        if self.kind != Kind::Reader {
            rows[4].1 = [8., 86., 160., 20.];
            if self.kind == Kind::Key {
                rows[1].1[1] = 52.;
            } else {
                rows[2].1[1] = 52.;
            }
        }
        rows
    }
    fn valid_op(&self, op: u8) -> bool {
        match op {
            ISSUE => matches!(self.kind, Kind::Key | Kind::Reader),
            CHANGE => self.kind != Kind::Key,
            REVOKE => self.kind == Kind::Reader,
            _ => true,
        }
    }
    fn mouse(&self, v: &ScreenView<'_>) -> [f32; 2] {
        [v.mouse[0] - self.corner[0], v.mouse[1] - self.corner[1]]
    }
    fn queue(&mut self, action: u8) {
        if self.sending {
            return;
        }
        let mut b = self.nonce.to_vec();
        b.extend([action, self.slot]);
        b.extend(&self.code);
        self.pending = Some(b);
        self.sending = true
    }
    fn clear(&mut self) {
        self.dial = Dial::default();
        self.drag = None;
        self.code.clear()
    }
    fn wrong(&mut self) {
        self.inventory_full = false;
        self.clear();
        self.error = Some(Instant::now() + Duration::from_secs(1));
    }
    fn submit(&mut self) {
        if self.sending {
            return;
        }
        if self.kind == Kind::Safe {
            let Some(values) = self.dial.combination() else {
                self.wrong();
                return;
            };
            self.code = values.to_vec();
        }
        if self.mode == SETUP || self.mode == CHANGE {
            if !self.kind.accepts(&self.code) || self.selected().is_some() && self.slot == EMPTY {
                self.wrong();
                return;
            }
            if self.kind != Kind::Key {
                if let Some(first) = self.repeat.take() {
                    if first != self.code {
                        self.wrong();
                        return;
                    }
                } else {
                    self.repeat = Some(self.code.clone());
                    self.clear();
                    return;
                }
            }
        }
        self.queue(self.mode)
    }
    fn number(&mut self, v: u8) {
        if self.code.len() < locks::MAX_PIN_DIGITS {
            self.code.push(v)
        }
    }
    fn turn(&mut self, m: [f32; 2]) {
        if let Some((angle, residue)) = self.drag {
            let next = (m[1] - 51.).atan2(m[0] - 51.);
            let change = next - angle;
            let ticks = change.sin().atan2(change.cos()) * 50. / std::f32::consts::PI + residue;
            self.dial.turn(ticks.trunc() as i32);
            self.drag = Some((next, ticks.fract()))
        }
    }
    fn press(&mut self, v: &ScreenView<'_>, b: i32) -> Flow {
        if !self.active(v) {
            return Flow::Continue;
        }
        if self.mode == TAB {
            if b != 0 || !inside(tab(v), v.mouse) {
                return Flow::Continue;
            }
            self.queue(MANAGE);
            return Flow::Cancel;
        }
        if self.sending {
            return Flow::Cancel;
        }
        let m = self.mouse(v);
        if self.mode != MANAGE
            && self.extra_row() > 0.
            && [BLANK_KEY, STATUS]
                .into_iter()
                .any(|n| inside(key_rect(self.kind == Kind::Reader, n), m))
        {
            return Flow::Cancel;
        }
        if b == 1 {
            self.code.pop();
            return Flow::Cancel;
        }
        if b != 0 {
            return Flow::Cancel;
        }
        if let Some(r) = self.selected() {
            if inside(r, m) {
                self.slot = EMPTY;
                return Flow::Cancel;
            }
            if let Some(i) = (0..36).find(|&i| inside(inventory(i, self.extra_row()), m)) {
                self.slot = if self.slot == i { EMPTY } else { i };
                return Flow::Cancel;
            }
        }
        match (self.mode, self.kind) {
            (MANAGE, _) => {
                for (op, r) in self.controls() {
                    if self.valid_op(op) && inside(r, m) {
                        if op == CHANGE {
                            self.mode = CHANGE;
                            self.slot = EMPTY;
                            self.clear()
                        } else if matches!(op, REMOVE | REVOKE) && self.confirm != op {
                            self.confirm = op
                        } else {
                            self.queue(op)
                        }
                        break;
                    }
                }
            }
            (_, Kind::Safe) => {
                if inside(RESET, m) {
                    self.clear()
                } else if inside(ACCEPT, m) {
                    self.submit()
                } else if (m[0] - 51.).hypot(m[1] - 51.) <= 32. {
                    self.drag = Some(((m[1] - 51.).atan2(m[0] - 51.), 0.))
                }
            }
            (_, Kind::Key) => {
                if inside(KEY_BUTTON, m) {
                    self.submit()
                }
            }
            _ => {
                for i in 0..=CLEAR_PIN {
                    if inside(key_rect(self.kind == Kind::Reader, i), m) {
                        if i == CLEAR_PIN {
                            self.code.clear();
                        } else if i == ENTER {
                            self.submit()
                        } else {
                            self.number(i)
                        }
                        break;
                    }
                }
            }
        }
        Flow::Cancel
    }
}
pub(super) fn reset() {
    SCREEN.with_borrow_mut(|s| *s = None)
}
pub(super) fn closed() {
    reset()
}
pub(super) fn receive(h: &mut dyn ClientHost, b: &[u8]) {
    if let [mode, kind, options, duration, nonce @ ..] = b
        && nonce.len() == 8
        && *mode <= TAB
        && let Some(kind) = Kind::from_byte(*kind)
        && (*duration as usize) < locks::DURATIONS.len()
    {
        let from_tab =
            SCREEN.with_borrow(|s| s.as_ref().is_some_and(|v| v.mode == TAB && v.sending));
        if *mode != TAB {
            let opened = if from_tab && *mode == MANAGE {
                h.mod_screen_open_over_menu("create")
            } else {
                h.mod_screen_open("create")
            };
            if !opened {
                return;
            }
        }
        SCREEN.with_borrow_mut(|s| {
            *s = Some(Form {
                kind,
                mode: *mode,
                duration: *duration,
                blocked: *options & locks::AUTOMATION,
                nonce: nonce.try_into().unwrap(),
                code: vec![],
                repeat: None,
                dial: Dial::default(),
                slot: EMPTY,
                corner: [0.; 2],
                pending: None,
                sending: false,
                error: None,
                inventory_full: false,
                blocked_until: None,
                passed_until: None,
                drag: None,
                // A click that opens no menu must not leave a tab on the next chest.
                tab_until: Instant::now() + Duration::from_secs(1),
                attached: false,
                confirm: EMPTY,
            })
        });
    } else if let [op @ (TRANSPORT | TIMER), value] = b {
        SCREEN.with_borrow_mut(|s| {
            if let Some(f) = s.as_mut().filter(|f| f.mode == MANAGE && f.sending) {
                if *op == TRANSPORT {
                    f.blocked = *value & locks::AUTOMATION;
                } else if (*value as usize) < locks::DURATIONS.len() {
                    f.duration = *value;
                }
                f.error = None;
                f.sending = false;
                f.confirm = EMPTY;
            }
        });
    } else if let [WAIT, seconds] = b {
        SCREEN.with_borrow_mut(|s| {
            if let Some(f) = s.as_mut().filter(|f| f.kind.electronic() && f.mode == AUTH) {
                f.clear();
                f.error = None;
                f.sending = true;
                f.blocked_until = Some(Instant::now() + Duration::from_secs(u64::from(*seconds)));
            }
        });
    } else if let [status] = b {
        let close = SCREEN.with_borrow_mut(|s| {
            let Some(f) = s.as_mut().filter(|f| f.sending) else {
                return false;
            };
            if f.kind.electronic() && *status == DONE {
                f.error = None;
                f.passed_until = Some(Instant::now() + Duration::from_millis(800));
                false
            } else if matches!(*status, RETRY | FULL) {
                f.wrong();
                if *status == FULL {
                    f.inventory_full = true;
                    f.error = Some(Instant::now() + Duration::from_secs(3));
                }
                f.sending = false;
                false
            } else {
                let visible = f.mode != TAB;
                *s = None;
                visible
            }
        });
        if close {
            h.mod_screen_close("create")
        }
    }
}
pub(super) fn tick(h: &mut dyn ClientHost) {
    let close = SCREEN.with_borrow_mut(|s| {
        let Some(f) = s.as_mut() else { return false };
        let now = Instant::now();
        if f.blocked_until.is_some_and(|t| t <= now) {
            f.blocked_until = None;
            f.sending = false;
        }
        if f.passed_until.is_some_and(|t| t <= now) {
            *s = None;
            return true;
        }
        false
    });
    if close {
        h.mod_screen_close("create");
        return;
    }
    let send = SCREEN.with_borrow_mut(|s| s.as_mut().and_then(|f| f.pending.take()));
    if let Some(b) = send
        && !net::send_to_server(h, CHANNEL, &b)
    {
        receive(h, &[RETRY])
    }
}
pub(super) fn click(v: &ScreenView<'_>, b: i32) -> Flow {
    SCREEN.with_borrow_mut(|s| s.as_mut().map_or(Flow::Continue, |f| f.press(v, b)))
}
pub(super) fn release() -> Flow {
    SCREEN.with_borrow_mut(|s| {
        if s.as_mut().and_then(|f| f.drag.take()).is_some() {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    })
}
pub(super) fn wheel(v: &ScreenView<'_>, delta: f64) -> Flow {
    SCREEN.with_borrow_mut(|s| {
        if let Some(f) = s.as_mut()
            && f.kind == Kind::Safe
            && !matches!(f.mode, MANAGE | TAB)
            && f.active(v)
            && delta != 0.
        {
            let steps = (delta.abs().round() as i32).clamp(1, 100);
            f.dial.turn(-delta.signum() as i32 * steps);
            return Flow::Cancel;
        }
        Flow::Continue
    })
}
pub(super) fn key(k: &str, repeat: bool) -> Flow {
    SCREEN.with_borrow_mut(|s| {
        let Some(f) = s.as_mut().filter(|f| !matches!(f.mode, MANAGE | TAB)) else {
            return Flow::Continue;
        };
        let k = k.strip_prefix("key.keyboard.").unwrap_or(k);
        if f.sending && k != "escape" {
            return Flow::Cancel;
        }
        match k {
            "escape" => return Flow::Continue,
            "enter" | "keypad.enter" if !repeat => f.submit(),
            "backspace" => {
                f.code.pop();
            }
            "left" | "right" if f.kind == Kind::Safe => {
                f.dial.turn(if k == "right" { 1 } else { -1 })
            }
            _ if f.kind.electronic() => {
                if let Ok(n @ 0..=9) = k.strip_prefix("keypad.").unwrap_or(k).parse::<u8>() {
                    f.number(n)
                }
            }
            _ => {}
        }
        Flow::Cancel
    })
}
fn status_color(mode: u8, blocked: Option<Duration>, passed: bool, error: bool) -> u32 {
    const RED: u32 = 0xffff3838;
    if let Some(left) = blocked {
        if left.as_millis() % 800 < 400 {
            RED
        } else {
            0xff531e1e
        }
    } else if passed {
        0xff40df64
    } else if error {
        RED
    } else if matches!(mode, SETUP | CHANGE) {
        0xffff981c
    } else {
        0xff505050
    }
}
fn paint_safe(d: &mut dyn DrawContext, x: f32, y: f32, dial: &Dial) {
    let (cx, cy) = (x + 51., y + 51.);
    d.sprite_whole(
        "kubache_locks:safe_dial_base",
        [cx - 32., cy - 32., 64., 64.],
        None,
    );
    let angle = -std::f32::consts::TAU * f32::from(dial.numbers[dial.stage]) / 100.;
    let _ = d.draw_gui(&mut |c| {
        c.scope(
            &[PoseOp::Translate(cx, cy), PoseOp::Rotate(angle)],
            None,
            &mut |local| {
                local.blit_sprite(
                    "kubache_locks:safe_dial_wheel",
                    [-25.6, -25.6, 51.2, 51.2],
                    None,
                    WHITE,
                    Blend::Textured,
                )
            },
        )
    });
    d.sprite_whole(
        "kubache_locks:safe_dial_knob",
        [cx - 6.5, cy - 6.5, 13., 13.],
        None,
    );
    d.sprite_whole(
        "kubache_locks:safe_dial_pointer",
        [cx - 4., cy - 34., 8., 4.],
        None,
    );
    for i in 0..3 {
        let top = y + 19. + 22. * i as f32;
        // Direction of the next stroke, even when the numbers on the wheel are tiny.
        d.text(
            if i == 1 { "←" } else { "→" },
            [x + 87., top + 6.],
            DARK,
            false,
        );
        d.text(&format!("{}.", i + 1), [x + 98., top + 6.], DARK, false);
        d.fill([x + 112., top, 44., 20.], 0xff414141);
        let n = if i <= dial.stage {
            format!("{:02}", dial.numbers[i])
        } else {
            "--".to_string()
        };
        let left = x + 134. - d.text_width(&n);
        let text = Text::literal(n);
        let _ = d.draw_gui(&mut |c| {
            c.scope(
                &[PoseOp::Translate(left, top + 2.), PoseOp::Scale(2., 2.)],
                None,
                &mut |local| {
                    local.text(
                        &text,
                        [0., 0.],
                        if i == dial.stage { YELLOW } else { WHITE },
                        false,
                    )
                },
            )
        });
    }
}
pub(super) fn draw(h: &dyn ClientHost, e: &mut ScreenRenderPostEvent<'_>) {
    SCREEN.with_borrow_mut(|s| {
        let Some(f) = s.as_mut().filter(|f| f.active(e.screen)) else {
            return;
        };
        let d = &mut *e.draw;
        let m = e.screen.mouse;
        if f.mode == TAB {
            if !f.attached {
                f.attached = true;
                f.tab_until += Duration::from_secs(118);
            }
            let r = tab(e.screen);
            button(d, r, "", m);
            d.sprite_whole(
                "kubache_locks:lock_settings",
                [r[0] + 2., r[1] + 2., 16., 16.],
                None,
            );
            return;
        }
        let height = f.extra_row() + if f.show_bag() { 208. } else { 116. };
        let x = ((d.size()[0] - 176.) / 2.).floor();
        let y = ((d.size()[1] - height) / 2.).floor();
        f.corner = [x, y];
        f.turn(f.mouse(e.screen));
        let at = |[u, v, w, h]: Rect| [x + u, y + v, w, h];
        d.fill([0., 0., d.size()[0], d.size()[1]], 0x98000000);
        d.fill([x, y, 176., height], 0xff101010);
        d.fill([x + 1., y + 1., 174., height - 2.], WHITE);
        d.fill([x + 3., y + 3., 172., height - 4.], 0xff555555);
        d.fill([x + 3., y + 3., 170., height - 6.], 0xffc6c6c6);
        let error = f.error.is_some_and(|end| end > Instant::now());
        let title = if let Some(t) = f.blocked_until {
            format!(
                "{} · {} {}",
                tr(h, "locked"),
                t.saturating_duration_since(Instant::now()).as_secs() + 1,
                tr(h, "seconds")
            )
        } else if f.passed_until.is_some() {
            tr(h, "passed")
        } else if error {
            tr(h, if f.inventory_full { "full" } else { "bad" })
        } else if f.repeat.is_some() {
            tr(h, "confirm")
        } else if f.mode == MANAGE {
            tr(h, "manage")
        } else {
            let name = h
                .translate(&format!("item.{}", f.kind.item().replace(':', ".")))
                .unwrap_or_default();
            if f.mode == SETUP {
                format!("{} · {}", tr(h, "setup"), name)
            } else if f.mode == CHANGE {
                tr(h, "change")
            } else {
                name
            }
        };
        d.text(
            &title,
            [x + 8., y + 7.],
            if error { 0xff9f1515 } else { DARK },
            false,
        );
        let mut hovered = None;
        if f.show_bag() {
            d.text(
                &tr(h, "inventory"),
                [x + 8., y + 114. + f.extra_row()],
                DARK,
                false,
            );
            for i in 0..36 {
                hovered = slot(
                    d,
                    h,
                    at(inventory(i, f.extra_row())),
                    m,
                    if f.slot == i { EMPTY } else { i },
                )
                .or(hovered);
            }
        }
        if let Some(r) = f.selected() {
            hovered = slot(d, h, at(r), m, f.slot).or(hovered);
        }
        if f.mode == MANAGE {
            for (op, r) in f.controls() {
                if !f.valid_op(op) {
                    continue;
                }
                let text = match op {
                    TIMER => {
                        let time = locks::DURATIONS[f.duration as usize];
                        let (value, unit) = match time {
                            3600 => (1, "hours"),
                            0..60 => (time, "seconds"),
                            _ => (time / 60, "minutes"),
                        };
                        format!("{} · {value} {}", tr(h, "duration"), tr(h, unit))
                    }
                    ISSUE => tr(
                        h,
                        if f.kind == Kind::Reader {
                            "bind"
                        } else {
                            "copy"
                        },
                    ),
                    CHANGE => tr(h, "change"),
                    REVOKE | REMOVE if f.confirm == op => "✓".to_string(),
                    REVOKE => tr(h, "revoke"),
                    TOGGLE_HOPPERS => tr(
                        h,
                        if f.blocked & locks::HOPPERS == 0 {
                            "hoppers_on"
                        } else {
                            "hoppers_off"
                        },
                    ),
                    TOGGLE_CREATE => tr(
                        h,
                        if f.blocked & locks::CREATE == 0 {
                            "create_on"
                        } else {
                            "create_off"
                        },
                    ),
                    _ => tr(h, "remove"),
                };
                button(d, at(r), &text, m)
            }
        } else if f.kind == Kind::Safe {
            paint_safe(d, x, y, &f.dial);
            button(d, at(RESET), &tr(h, "reset"), m);
            button(
                d,
                at(ACCEPT),
                &tr(h, if f.mode == AUTH { "open" } else { "ready" }),
                m,
            )
        } else if f.kind == Kind::Key {
            d.text("→", [x + 83., y + 45.], DARK, false);
            if f.mode == SETUP {
                let _ = slot(d, h, at([114., 40., 18., 18.]), m, EMPTY);
            } else {
                d.fill([x + 111., y + 37., 24., 24.], 0xff909090);
                d.fill([x + 119., y + 41., 8., 8.], DARK);
                d.fill([x + 121., y + 48., 4., 7.], DARK);
            }
            button(
                d,
                at(KEY_BUTTON),
                &tr(h, if f.mode == SETUP { "cut" } else { "turn" }),
                m,
            )
        } else {
            let reader = f.kind == Kind::Reader;
            let dots = locks::MAX_PIN_DIGITS as u8;
            let start = x + if reader { 75. } else { 88. } - f32::from(dots) * 5.5 + 2.;
            for i in 0..dots {
                lamp(
                    d,
                    start + 11. * f32::from(i),
                    y + 23.,
                    if error {
                        0xffff4444
                    } else if (i as usize) < f.code.len() {
                        YELLOW
                    } else {
                        0xff464646
                    },
                )
            }
            button_frame(d, at(key_rect(reader, BLANK_KEY)), None);
            for n in 0..=CLEAR_PIN {
                let r = at(key_rect(reader, n));
                match n {
                    CLEAR_PIN => button(d, r, &tr(h, "clear"), m),
                    ENTER => button(d, r, "→", m),
                    _ => button(d, r, &n.to_string(), m),
                }
            }
            let status = at(key_rect(reader, STATUS));
            let [sx, sy, sw, sh] = status;
            let color = status_color(
                f.mode,
                f.blocked_until
                    .map(|t| t.saturating_duration_since(Instant::now())),
                f.passed_until.is_some(),
                error,
            );
            d.fill(status, WHITE);
            d.fill([sx, sy, sw - 1., sh - 1.], DARK);
            d.fill([sx + 1., sy + 1., sw - 2., sh - 2.], color);
            if f.selected().is_some() {
                lamp(
                    d,
                    x + 156.,
                    y + 49.,
                    if f.slot == EMPTY { DARK } else { YELLOW },
                )
            }
        }
        // Draw last so the keypad or selected item cannot cover the tooltip.
        if let Some(stack) = hovered {
            let lines = items::tooltip_lines(h, &stack, false);
            if !lines.is_empty() {
                let _ = d.gui_tooltip(&lines, m);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_keypads_have_four_rows_and_an_inert_status_panel() {
        for reader in [false, true] {
            let key = |i| key_rect(reader, i);
            for row in [[7, 8, 9], [4, 5, 6], [1, 2, 3]] {
                let [a, b, c] = row.map(key);
                assert!(a[0] < b[0] && b[0] < c[0]);
                assert_eq!((a[1], b[1]), (c[1], c[1]));
            }
            assert_eq!(key(BLANK_KEY)[0], key(1)[0]);
            assert_eq!(key(BLANK_KEY)[1], key(0)[1]);
            assert_eq!(key(0)[0], key(2)[0]);
            assert_eq!(key(CLEAR_PIN)[0], key(3)[0]);
            assert_eq!(
                key(CLEAR_PIN)[0] + key(CLEAR_PIN)[2],
                key(ENTER)[0] + key(ENTER)[2]
            );
            assert_eq!(key(0)[1], key(CLEAR_PIN)[1]);
            assert!(key(0)[1] > key(1)[1]);
            assert_eq!(key(STATUS)[1..], key(9)[1..]);
            assert_eq!(key(STATUS)[0], key(ENTER)[0]);
            for i in 0..=BLANK_KEY {
                for j in i + 1..=BLANK_KEY {
                    let [x, y, w, h] = key(i);
                    let [u, v, a, b] = key(j);
                    assert!(x + w <= u || u + a <= x || y + h <= v || v + b <= y);
                }
            }
        }
    }
    #[test]
    fn status_separates_setup_success_failure_and_cooldown() {
        assert_eq!(status_color(SETUP, None, false, false), 0xffff981c);
        assert_eq!(status_color(AUTH, None, true, false), 0xff40df64);
        assert_eq!(status_color(AUTH, None, false, true), 0xffff3838);
        let blink = |ms| status_color(AUTH, Some(Duration::from_millis(ms)), false, false);
        assert_ne!(blink(200), blink(600));
        assert_eq!(blink(1000), blink(200));
    }
}

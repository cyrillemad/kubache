use super::*;

pub(super) const BLUE: u32 = 0xff84d9ff;
const BAD: u32 = 0xffff5656;
const GOOD: u32 = 0xff76ff98;
const SHORT: u32 = 0xffffad46;
struct Gesture {
    selection: Selection,
    auto: bool,
    palette: Vec<String>,
    extra: [u8; SLOTS],
}
struct Preview {
    selection: Selection,
    mask: u16,
    ghosts: Vec<(Pos, usize)>,
    lines: Vec<WorldLine>,
    label: String,
    color: u32,
}
#[derive(Default)]
pub(super) struct State {
    pub on: bool,
    pub quick: bool,
    pub auto: bool,
    cancel_held: bool,
    pub dropdown: Option<usize>,
    pub corner: [f32; 2],
    pub modes: [u8; 2],
    pub filters: [String; SLOTS],
    pub picked: Option<String>,
    loaded: bool,
    pressed: Option<Instant>,
    closing: bool,
    lock: Option<Instant>,
    undo: Option<Instant>,
    notice: Option<(&'static str, Instant)>,
    gesture: Option<Gesture>,
    preview: Option<Preview>,
}
thread_local! {pub(super) static CLIENT:RefCell<State>=RefCell::new(State::default());}
pub(super) fn reset() {
    CLIENT.with_borrow_mut(|s| *s = State::default())
}
pub(super) fn closed() {
    CLIENT.with_borrow_mut(|s| {
        s.quick = false;
        s.dropdown = None;
        s.picked = None;
        s.pressed = None;
        s.cancel()
    });
}
impl State {
    pub fn cancel(&mut self) {
        self.gesture = None;
        self.preview = None
    }
    pub fn message(&mut self, key: &'static str) {
        self.notice = Some((key, Instant::now()))
    }
    pub fn toggle(&mut self, h: &dyn ClientHost) {
        self.cancel();
        self.dropdown = None;
        self.on = !self.on && !self.blocked();
        h.set_inventory_filter_row(self.on);
        if self.blocked() {
            self.message("combat")
        }
    }
    fn blocked(&self) -> bool {
        self.lock.is_some_and(|t| t > Instant::now())
    }
    fn load(&mut self, h: &dyn ClientHost) {
        self.loaded = true;
        self.modes = [PLANE, 0];
        self.auto = true;
        let Ok(data) = std::fs::read_to_string(h.config_dir().join("kubache-build.txt")) else {
            return;
        };
        self.read_settings(&data);
    }
    fn read_settings(&mut self, data: &str) {
        // Old settings have just the two digits and nine material lines.
        self.auto = data.lines().nth(SLOTS + 1) != Some("auto=0");
        let mut parts = data.lines();
        if let Some([shape, pattern]) = parts
            .next()
            .and_then(|l| <[u8; 2]>::try_from(l.as_bytes()).ok())
        {
            if (b'0'..b'0' + SHAPES as u8).contains(&shape)
                && (b'0'..b'0' + PATTERNS as u8).contains(&pattern)
            {
                self.modes = [shape - b'0', pattern - b'0']
            }
        }
        for (slot, id) in self.filters.iter_mut().zip(parts) {
            if material(id) && id.len() <= 90 {
                *slot = id.to_owned()
            }
        }
    }
    fn settings(&self) -> String {
        let mut data = format!("{}{}", self.modes[0], self.modes[1]);
        for id in &self.filters {
            data.push(char::from(10));
            data.push_str(id)
        }
        data.push_str(if self.auto { "\nauto=1" } else { "\nauto=0" });
        data
    }
    pub fn save(&mut self, h: &dyn ClientHost) {
        self.cancel();
        let data = self.settings();
        if std::fs::create_dir_all(h.config_dir())
            .and_then(|_| std::fs::write(h.config_dir().join("kubache-build.txt"), data))
            .is_err()
        {
            self.message("save_error")
        }
    }
}
pub(super) fn toggle_key(h: &dyn ClientHost) -> String {
    keys::mod_binding(h, "create", KEY).unwrap_or_else(|| "key.keyboard.b".to_owned())
}
pub(super) fn key(h: &mut dyn ClientHost, e: &InputKeyEvent<'_>) {
    if !h.playing() || e.action == KeyAction::Repeat {
        return;
    }
    let bound = toggle_key(h);
    CLIENT.with_borrow_mut(|s| {
        if e.key == bound && !h.modifiers().control() {
            if e.action == KeyAction::Press {
                s.pressed = Some(Instant::now())
            } else if s.pressed.take().is_some() {
                s.toggle(h)
            }
            return;
        }
        if e.action != KeyAction::Press {
            return;
        }
        if e.key == "key.keyboard.z"
            && h.modifiers().control()
            && s.undo.is_some_and(|t| t.elapsed().as_secs() < UNDO)
        {
            s.cancel();
            net::send_to_server(h, CHANNEL, &[REVERT]);
            return;
        }
        if !s.on {
            return;
        }
        match e.key {
            "key.keyboard.left.alt" | "key.keyboard.right.alt" => {
                if let Some(g) = s.gesture.as_mut() {
                    g.auto = false;
                    g.selection.axis = (g.selection.axis + 1) % 3;
                    g.selection.u = 0;
                    g.selection.v = 0;
                    g.selection.depth = 0;
                    s.preview = None
                }
            }
            "key.keyboard.escape" => s.cancel(),
            _ => {}
        }
    });
}
pub(super) fn release(h: &dyn ClientHost, key: &str) -> Flow {
    if key == toggle_key(h) && CLIENT.with_borrow(|s| s.quick) {
        CLIENT.with_borrow_mut(|s| s.closing = true);
        return Flow::Cancel;
    }
    Flow::Continue
}
pub(super) fn wheel(scroll: f64) -> Flow {
    CLIENT.with_borrow_mut(|s| {
        if let Some(g) = s.gesture.as_mut()
            && matches!(g.selection.shape, VOLUME | DIAGONAL)
            && scroll != 0.
        {
            g.auto = false;
            g.selection.depth = (g.selection.depth + scroll.signum() as i32).clamp(-3, 3);
            s.preview = None;
            return Flow::Cancel;
        }
        Flow::Continue
    })
}
pub(super) fn receive(d: &[u8]) {
    CLIENT.with_borrow_mut(|s| match d {
        [BEGIN, a, b, c, e, counts @ ..] => {
            if let Some(g) = s.gesture.as_mut()
                && g.selection.seed == u32::from_le_bytes([*a, *b, *c, *e])
                && counts.len() == g.palette.len()
            {
                g.extra[..counts.len()].copy_from_slice(counts)
            }
        }
        [PLACE, _] => {
            s.undo = Some(Instant::now());
            s.notice = None
        }
        [REVERT, _] => {
            s.undo = None;
            s.message("undone")
        }
        [COMBAT_LOCK, n] => {
            s.lock = Some(Instant::now() + Duration::from_secs(*n as u64));
            if s.on || s.quick {
                s.message("combat")
            }
            s.on = false;
            s.closing = s.quick;
            s.undo = None;
            s.cancel()
        }
        [code] => {
            s.cancel();
            s.message(match *code {
                MISSING => "missing",
                SLOW => "wait",
                STALE => "stale",
                _ => "blocked",
            })
        }
        _ => {}
    })
}
pub(super) fn tick(h: &mut dyn ClientHost) {
    let (open, close, selected) = CLIENT.with_borrow_mut(|s| {
        if !s.loaded {
            s.load(h)
        }
        let open = s
            .pressed
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(250))
            && h.playing()
            && !s.blocked();
        if open {
            s.pressed = None;
            s.cancel()
        }
        if s.cancel_held && !keys::down(h, "key.attack") {
            s.cancel_held = false;
        }
        if !h.playing() {
            s.cancel();
            s.pressed = None
        }
        if s.undo.is_some_and(|t| t.elapsed().as_secs() >= UNDO) {
            s.undo = None
        }
        (open, std::mem::take(&mut s.closing), s.gesture.is_some())
    });
    if selected
        && keys::mod_binding(h, "create", toolbelt::KEY).is_some_and(|k| k.ends_with(".alt"))
    {
        keys::mod_consume_click(h, "create", toolbelt::KEY);
    }
    if close && h.mod_screen() == Some("create") {
        h.mod_screen_close("create")
    }
    if open && h.mod_screen_open("create") {
        CLIENT.with_borrow_mut(|s| {
            s.quick = true;
            s.on = true
        })
    }
    CLIENT.with_borrow_mut(|s| {
        h.set_inventory_filter_row(s.on);
        if s.on && h.playing() {
            s.preview = s.gesture.as_mut().and_then(|g| preview(h, g))
        }
    });
}
fn start(h: &dyn ClientHost, s: &State) -> Option<Gesture> {
    let CrosshairTarget::Block { pos, hit, .. } = h.crosshair_target()? else {
        return None;
    };
    let axis = hit.face.iter().position(|v| *v != 0)?;
    let mut palette: Vec<_> = s
        .filters
        .iter()
        .filter(|id| !id.is_empty())
        .cloned()
        .collect();
    if palette.is_empty() {
        let p = h.local_player()?;
        let i = p.selected_slot(h)?;
        palette.push(p.with_inventory(h, |v| v.get(i as u32).map(|st| st.item().name(h)))??);
    }
    for id in &palette {
        plain(h, id)?;
    }
    let selection = Selection {
        anchor: offset([pos.x, pos.y, pos.z], hit.face),
        axis,
        shape: s.modes[0],
        pattern: s.modes[1],
        u: 0,
        v: 0,
        depth: 0,
        seed: h.millis() as u32,
    };
    Some(Gesture {
        selection,
        auto: s.auto,
        palette,
        extra: [0; SLOTS],
    })
}
pub(super) fn click(h: &mut dyn ClientHost, e: &mut InteractionKeyMappingTriggeredEvent) -> Flow {
    CLIENT.with_borrow_mut(|s| {
        if !s.on || !matches!(e.key, InteractionKey::Use | InteractionKey::Attack) {
            return Flow::Continue;
        }
        if e.key == InteractionKey::Attack {
            // Cancelling must consume this press and its repeats, but never
            // eat the next vanilla attack or a subsequent mining hold.
            if e.attempt == InteractionAttempt::Press {
                s.cancel_held = s.gesture.is_some();
            }
            if !s.cancel_held && s.gesture.is_none() {
                return Flow::Continue;
            }
            e.swing_hand = false;
            if e.attempt == InteractionAttempt::Press {
                s.cancel();
            }
            return Flow::Cancel;
        }
        e.swing_hand = false;
        if e.attempt == InteractionAttempt::Held || e.hand != Hand::Main {
            return Flow::Cancel;
        }
        if s.gesture.is_none() {
            let Some(mut g) = start(h, s) else {
                s.message("pick");
                return Flow::Cancel;
            };
            let mut b = vec![BEGIN];
            b.extend(g.selection.seed.to_le_bytes());
            for x in g.selection.anchor {
                b.extend(x.to_le_bytes())
            }
            b.extend(g.palette.join("|").as_bytes());
            if net::send_to_server(h, CHANNEL, &b) {
                s.preview = preview(h, &mut g);
                s.gesture = Some(g);
                s.notice = None
            }
        } else if let Some(v) = &s.preview {
            let a = v.selection;
            if v.color == BAD {
                s.message("blocked");
                return Flow::Cancel;
            }
            let mut b = vec![PLACE];
            b.extend(a.seed.to_le_bytes());
            b.extend([
                a.axis as u8,
                a.shape,
                a.pattern,
                a.u as u8,
                a.v as u8,
                a.depth as u8,
            ]);
            b.extend(v.mask.to_le_bytes());
            if net::send_to_server(h, CHANNEL, &b) {
                s.cancel()
            }
        }
        Flow::Cancel
    })
}
fn preview(h: &dyn ClientHost, g: &mut Gesture) -> Option<Preview> {
    let p = h.local_player()?;
    let entity = p.entity();
    let eye = entity.eye_position(h)?;
    let level = h.level(h.dimension())?;
    let mut s = g.selection;
    let [yaw, pitch] = entity.rotation(h)?;
    let ray = create_engine::place::look_angle(yaw, pitch);
    let target = if g.auto {
        let surface = match h.crosshair_target() {
            Some(CrosshairTarget::Block { pos, hit, .. }) => hit
                .face
                .iter()
                .position(|v| *v != 0)
                .map(|axis| (offset([pos.x, pos.y, pos.z], hit.face), axis)),
            _ => None,
        };
        auto_aim(s.anchor, s.axis, eye, ray, surface)
    } else {
        aim(s.anchor, s.axis, eye, ray).map(|uv| (s.axis, uv))
    };
    if let Some((axis, [u, v])) = target {
        s.axis = axis;
        s.u = u;
        s.v = v;
        g.selection = s
    }
    let plan = s.plan(g.palette.len())?;
    let mut mask = 0u16;
    let mut ghosts = Vec::with_capacity(LIMIT);
    let mut valid = target.is_some();
    let mut in_range = false;
    let bounds = entity.bounding_box(h);
    for (i, (at, k)) in plan.cells.into_iter().enumerate() {
        let Some(state) = level.block_state(h, at) else {
            valid = false;
            continue;
        };
        if !air(h, state) {
            continue;
        }
        if crate::client_placement_banned(&g.palette[k])
            || bounds.is_some_and(|bb| overlaps(at, bb, 0.))
        {
            valid = false
        }
        in_range |= near(eye, at);
        mask |= 1 << i;
        ghosts.push((at, k))
    }
    let mut color = if valid && in_range { GOOD } else { BAD };
    let [w, b, d] = plan.size;
    let mut label = if d == 1 {
        format!("{w} × {b}")
    } else {
        format!("{w} × {b} × {d}")
    };
    label.push_str(&format!("  ·  {}/16", ghosts.len()));
    if color != BAD && p.is_creative(h) != Some(true) {
        for (i, id) in g.palette.iter().enumerate() {
            if g.palette[..i].contains(id) {
                continue;
            }
            let need = ghosts.iter().filter(|(_, k)| g.palette[*k] == *id).count() as u32;
            let item = stacks::key(h, id)?;
            let have = p.with_inventory(h, |v| {
                v.iter()
                    .filter(|(j, s)| *j < 36 && s.item() == item)
                    .map(|(_, s)| s.count())
                    .sum::<u32>()
            })? + g.extra[i] as u32;
            if have < need {
                color = SHORT;
                label.push_str(&format!(
                    "  −{} {}",
                    need - have,
                    crate::glue::item_name(h, &ItemStack::new(item, 1)?)
                ));
                break;
            }
        }
    }
    let fallback = [(s.anchor, 0)];
    let visible = if ghosts.is_empty() {
        &fallback[..]
    } else {
        &ghosts
    };
    let lines = preview_edges(visible)
        .map(|(from, axis, outer)| {
            let p = from.map(f64::from);
            let mut end = p;
            end[axis] += 1.;
            let at_anchor =
                (0..3).all(|i| from[i] == s.anchor[i] || (i != axis && from[i] == s.anchor[i] + 1));
            let tint = if color == GOOD && at_anchor {
                BLUE
            } else {
                color
            };
            WorldLine::new(
                p,
                end,
                if outer { tint } else { tint & 0x88ffffff },
                if outer { 4.5 } else { 1.1 },
                WorldDepth::Tested,
            )
        })
        .collect();
    Some(Preview {
        selection: s,
        mask,
        ghosts,
        lines,
        label,
        color,
    })
}
pub(super) fn lines(e: &mut PrepareRenderBuffersEvent<'_>) {
    CLIENT.with_borrow(|s| {
        if let Some(v) = &s.preview {
            crate::glue::subsystem::prepare_lines(e, &v.lines)
        }
    })
}
pub(super) fn draw(h: &dyn ClientHost, e: &mut SubmitCustomGeometryEvent<'_>) {
    CLIENT.with_borrow(|s| {
        if let (Some(g), Some(v)) = (&s.gesture, &s.preview) {
            for &(pos, k) in &v.ghosts {
                crate::glue::interaction::ghost::build_cell(h, e, &g.palette[k], pos)
            }
        }
    })
}
fn text(d: &mut dyn DrawContext, t: &str, y: f32, c: u32) {
    let x = ((d.size()[0] - d.text_width(t)) / 2.).floor().max(2.);
    label_at(d, t, x, y, c);
}
fn label_at(d: &mut dyn DrawContext, t: &str, x: f32, y: f32, c: u32) {
    d.fill([x - 3., y - 2., d.text_width(t) + 6., 12.], 0xbd101826);
    d.text(t, [x, y], c, true)
}
pub(super) fn hud(h: &dyn ClientHost, d: &mut dyn DrawContext) {
    if !h.playing() {
        return;
    }
    CLIENT.with_borrow(|s| {
        let y = d.size()[1];
        if s.on {
            let shape = tr(h, ui::SHAPE[s.modes[0] as usize]);
            let pattern = tr(h, ui::PATTERN[s.modes[1] as usize]);
            let mut title = format!("{shape}  ·  {pattern}");
            if let Some(g) = &s.gesture {
                if g.auto {
                    title.push_str(&format!("  ·  {}", tr(h, "auto_short")));
                }
                title.push_str("  ·  Alt");
                if matches!(g.selection.shape, VOLUME | DIAGONAL) {
                    title.push_str(&format!("  ·  {}", tr(h, "depth")))
                }
            }
            label_at(d, &title, 9., 10., BLUE);
            if let Some(v) = &s.preview {
                text(d, &v.label, (y * 0.5).floor() + 14., v.color)
            }
        }
        if let Some((msg, t)) = s.notice
            && t.elapsed() < Duration::from_secs(2)
        {
            let mut info = tr(h, msg);
            if msg == "combat"
                && let Some(time) = s.lock
            {
                info.push_str(&format!(
                    "  {}",
                    time.saturating_duration_since(Instant::now()).as_secs() + 1
                ))
            }
            text(
                d,
                &info,
                y - 87.,
                if msg == "undone" { BLUE } else { SHORT },
            )
        } else if let Some(t) = s.undo
            && t.elapsed().as_secs() < UNDO
        {
            let remaining = UNDO as f32 - t.elapsed().as_secs_f32();
            text(
                d,
                &format!("Ctrl+Z  {}  {}", tr(h, "undo"), remaining.ceil()),
                y - 87.,
                BLUE,
            );
            d.fill(
                [
                    d.size()[0] * 0.5 - 45.,
                    y - 77.,
                    90. * remaining / UNDO as f32,
                    1.,
                ],
                BLUE,
            );
        } else if s.on && y >= 230. {
            let hint = if s.gesture.is_some() { "end" } else { "use" };
            label_at(d, &tr(h, hint), 9., 24., 0xffe6f7ff);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_filters_enable_auto_and_keep_all_nine_slots() {
        let mut s = State::default();
        s.read_settings("12\nminecraft:oak_planks\n\n\n\n\n\n\n\nminecraft:dirt");
        assert!(s.auto);
        assert_eq!(s.modes, [PLANE, 2]);
        assert_eq!(s.filters[8], "minecraft:dirt");
        for auto in [false, true] {
            s.auto = auto;
            let mut after = State::default();
            after.read_settings(&s.settings());
            assert_eq!(after.auto, auto);
            assert_eq!(after.filters, s.filters);
            assert_eq!(after.modes, s.modes);
        }
    }
}

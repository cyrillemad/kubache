//! One open Ponder screen (`PonderUI`'s own fields): its scenes' session, and how its buttons,
//! bar and opening stand.

use crate::platform::ItemStack;
use create_engine::ponder::anim::{Chaser, Lerped};
use create_engine::ponder::geom::{Pos, v3};
use create_engine::ponder::gui::Glow;
use create_engine::ponder::layout::Button;
use create_engine::ponder::scene::Spawn;
use create_engine::ponder::session::Session;
use std::cell::Cell;

thread_local! {
    static CLOCKS: Cell<u32> = const { Cell::new(0x504F_0000) };
}

/// A name no scene's particles have had yet.
fn clock() -> u32 {
    CLOCKS.replace(CLOCKS.get().wrapping_add(1))
}

pub(super) struct View {
    pub stack: ItemStack,
    pub item: String,
    pub session: Session,
    /// The item of the Ponder screen the back button returns to; None for another screen.
    pub back: Option<ItemStack>,
    pub hovered: Option<Button>,
    pub mouse: [f32; 2],
    pub size: [f32; 2],
    pub pt: f32,
    /// The screen's own ticks, for what waves.
    pub ticks: u64,
    pub progress: Lerped,
    /// `arrowAnimation` and `transition`.
    pub arrow: Lerped,
    pub transition: Lerped,
    /// The block the pointer is on while identifying, and its item.
    pub selected: Option<Pos>,
    pub identified: Option<ItemStack>,
    glows: [Glow; Button::ALL.len()],
    /// The flashes of identify, slow mode and right.
    flashes: [Lerped; 3],
    /// Each scene's live particles' name, and those it threw since it was last drawn.
    pub clocks: Vec<u32>,
    pub spawns: Vec<Vec<Spawn>>,
    drawn: bool,
}

fn place(b: Button) -> usize {
    Button::ALL.iter().position(|x| *x == b).unwrap_or(0)
}

impl View {
    pub(super) fn new(stack: ItemStack, item: String, session: Session) -> View {
        let still = |to: f32, speed: f32, how: Chaser| {
            let mut v = Lerped::new(to);
            v.chase(to, speed, how);
            v
        };
        let n = session.scenes.len();
        let mut view = View {
            stack,
            item,
            session,
            back: None,
            hovered: None,
            mouse: [0.0; 2],
            size: [0.0; 2],
            pt: 0.0,
            ticks: 0,
            progress: still(0.0, 0.5, Chaser::Exp),
            arrow: still(0.0, 0.075, Chaser::Linear),
            transition: Lerped::new(0.0),
            selected: None,
            identified: None,
            glows: Default::default(),
            flashes: std::array::from_fn(|_| still(0.0, 0.1, Chaser::Exp)),
            clocks: (0..n).map(|_| clock()).collect(),
            spawns: (0..n).map(|_| Vec::new()).collect(),
            drawn: false,
        };
        view.arrive(true);
        view
    }

    /// `ScreenOpener.transitionTo` (`forward`) and `openPreviousScreen`: the screen grows into
    /// place, or shrinks back into it.
    pub(super) fn arrive(&mut self, forward: bool) {
        let to = if forward { 1.0 } else { -1.0 };
        self.transition = Lerped::new(to * 0.001);
        self.transition.chase(to, 0.3, Chaser::Exp);
    }
    /// How large everything on the screen is drawn while it arrives.
    pub(super) fn zoom(&self, pt: f32) -> f32 {
        let t = self.transition.value(pt);
        if self.transition.settled() {
            1.0
        } else if t > 0.0 {
            1.0 - 0.5 * (1.0 - t.abs())
        } else {
            1.0 + 0.5 * (1.0 - t.abs())
        }
    }

    pub(super) fn glow(&self, b: Button) -> &Glow {
        &self.glows[place(b)]
    }
    pub(super) fn click(&mut self, b: Button) {
        self.glows[place(b)].click();
    }
    pub(super) fn flash(&self, b: Button) -> Option<&Lerped> {
        match b {
            Button::Identify => Some(&self.flashes[0]),
            Button::SlowMode => Some(&self.flashes[1]),
            Button::Right => Some(&self.flashes[2]),
            _ => None,
        }
    }

    /// The pointer is over `b`.
    pub(super) fn hover(&mut self, b: Option<Button>, pt: f32) {
        self.hovered = b;
        for (i, g) in self.glows.iter_mut().enumerate() {
            g.hover(b == Some(Button::ALL[i]), pt);
        }
        if b == Some(Button::Back) && self.arrow.now() == 0.0 {
            self.arrow.set(1.0);
            self.arrow.set(1.0);
        }
    }

    pub(super) fn tick(&mut self) {
        self.ticks += 1;
        // `FaceCursorPose` looks at `screenToScene(mouseX, mouseY, 300, 0)`.
        let [x, y] = self.mouse.map(f64::from);
        for scene in &mut self.session.scenes {
            let back = scene.transform(self.size, 0.0, 0.0).inverse();
            scene.cursor = back.point(v3(x, y, 300.0));
        }
        self.session.tick();
        self.progress.retarget(self.session.active().progress());
        self.progress.tick();
        self.arrow.tick();
        self.transition.tick();
        let on = [
            self.session.identifying(),
            self.session.comfy,
            self.session.active().finished(),
        ];
        for (f, on) in self.flashes.iter_mut().zip(on) {
            f.retarget(if on { 1.0 } else { 0.0 });
            f.tick();
        }
        for g in &mut self.glows {
            g.tick();
        }
        for (kept, scene) in self.spawns.iter_mut().zip(&mut self.session.scenes) {
            if self.drawn {
                kept.clear();
            }
            kept.extend(scene.take_spawns());
        }
        self.drawn = false;
    }
    /// A frame showed what the last tick left.
    pub(super) fn shown(&mut self) {
        self.drawn = true;
    }

    /// The scene shown starts anew or jumps: what flew in it is gone.
    fn restart(&mut self) {
        let i = self.session.index;
        self.clocks[i] = clock();
        self.spawns[i].clear();
        self.session.scenes[i].take_spawns();
    }
    pub(super) fn scroll(&mut self, forward: bool) -> bool {
        let moved = self.session.scroll(forward);
        if moved {
            self.restart();
        }
        moved
    }
    pub(super) fn replay(&mut self) {
        self.session.replay();
        self.restart();
    }
    pub(super) fn seek(&mut self, time: u32) {
        self.session.seek(time);
        self.restart();
    }
}

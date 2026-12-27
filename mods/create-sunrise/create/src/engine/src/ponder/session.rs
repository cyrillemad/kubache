//! `PonderUI`'s own clock: which scene is shown, how the next slides in, the flash at the end,
//! the pause of identifying and the slower comfy reading.

use super::anim::{Chaser, Lerped};
use super::scene::Scene;

/// `PonderUI`, without its drawing.
pub struct Session {
    pub scenes: Vec<Scene>,
    pub index: usize,
    /// The scene the screen stands at while it slides (`lazyIndex`).
    pub lazy_index: Lerped,
    pub fade_in: Lerped,
    pub finishing_flash: Lerped,
    pub next_up: Lerped,
    /// `isComfyReadingEnabled`.
    pub comfy: bool,
    /// `ponderTicks`: the ticks its scenes moved.
    pub ticks: u64,
    /// The partial tick identifying stopped at, while it does (`identifyMode`).
    identify: Option<f32>,
    flash_warmup: u32,
    next_up_warmup: u32,
    skip_cooling: u32,
    extended_length: u32,
    extended_timer: u32,
}

impl Session {
    /// None for an item with no scenes.
    pub fn new(scenes: Vec<Scene>) -> Option<Session> {
        if scenes.is_empty() {
            return None;
        }
        let mut fade_in = Lerped::new(0.0);
        fade_in.chase(1.0, 0.1, Chaser::Exp);
        let mut finishing_flash = Lerped::new(0.0);
        finishing_flash.chase(0.0, 0.1, Chaser::Exp);
        let mut next_up = Lerped::new(0.0);
        next_up.chase(0.0, 0.4, Chaser::Exp);
        Some(Session {
            scenes,
            index: 0,
            lazy_index: Lerped::new(0.0),
            fade_in,
            finishing_flash,
            next_up,
            comfy: false,
            ticks: 0,
            identify: None,
            flash_warmup: 0,
            next_up_warmup: 0,
            skip_cooling: 0,
            extended_length: 0,
            extended_timer: 0,
        })
    }

    pub fn active(&self) -> &Scene {
        &self.scenes[self.index]
    }
    fn active_mut(&mut self) -> &mut Scene {
        &mut self.scenes[self.index]
    }
    /// The scene still sliding away, if one is.
    pub fn neighbour(&self, pt: f32) -> Option<usize> {
        let (lazy, index) = (self.lazy_index.value(pt), self.index as f32);
        let other = if lazy < index {
            self.index.checked_sub(1)?
        } else {
            self.index + 1
        };
        ((lazy - index).abs() > 1.0 / 512.0 && other < self.scenes.len()).then_some(other)
    }
    /// How far scene `i` stands aside, for `Scene::transform`.
    pub fn slide(&self, i: usize, pt: f32) -> f64 {
        let diff = i as f64 - f64::from(self.lazy_index.value(pt));
        (200.0 + (600.0 - 200.0) * diff * diff) * diff
    }

    /// `tick`.
    pub fn tick(&mut self) {
        self.skip_cooling = self.skip_cooling.saturating_sub(1);
        self.lazy_index.tick();
        self.fade_in.tick();
        self.finishing_flash.tick();
        self.next_up.tick();

        let reading = self.comfy && self.active().texts(1.0).next().is_some();
        self.extended_length = if reading { 2 } else { 0 };
        if self.extended_timer == 0 {
            if self.identify.is_none() {
                self.ticks += 1;
                if self.skip_cooling == 0 {
                    self.active_mut().tick();
                }
                if let Some(i) = self.neighbour(1.0) {
                    self.scenes[i].tick();
                }
            }
            self.extended_timer = self.extended_length;
        } else {
            self.extended_timer -= 1;
        }

        if self.active().time() + 1 == self.active().total_time() {
            (self.flash_warmup, self.next_up_warmup) = (30, 50);
        }
        if self.flash_warmup > 0 {
            self.flash_warmup -= 1;
            if self.flash_warmup == 0 {
                self.finishing_flash.set(1.0);
                self.finishing_flash.set(1.0);
            }
        }
        if self.next_up_warmup > 0 {
            self.next_up_warmup -= 1;
            if self.next_up_warmup == 0 {
                self.next_up.retarget(1.0);
            }
        }
        // `renderWidgets`: it goes as soon as the scene shown is not at its end.
        if !self.active().finished() {
            self.next_up.retarget(0.0);
        }
    }

    /// `scroll`: whether there was a scene that way.
    pub fn scroll(&mut self, forward: bool) -> bool {
        let to = if forward {
            Some(self.index + 1).filter(|&i| i < self.scenes.len())
        } else {
            self.index.checked_sub(1)
        };
        let Some(to) = to else {
            return false;
        };
        self.active_mut().fade_out();
        self.index = to;
        self.active_mut().begin();
        self.lazy_index.chase(to as f32, 0.25, Chaser::Exp);
        self.identify = None;
        true
    }
    pub fn replay(&mut self) {
        self.identify = None;
        self.active_mut().begin();
    }
    /// `seekToTime`, from the progress bar.
    pub fn seek(&mut self, time: u32) {
        if self.active().time() > time {
            self.replay();
        }
        self.active_mut().seek_to(time);
        if time != 0 {
            self.skip_cooling = 15;
        }
    }
    /// The identify button, pressed at the partial tick `pt`.
    pub fn toggle_identify(&mut self, pt: f32) {
        self.identify = if self.identify.is_none() {
            Some(pt)
        } else {
            None
        };
    }
    pub fn identifying(&self) -> bool {
        self.identify.is_some()
    }

    /// `getPartialTicks`, from the frame's own.
    pub fn partial(&self, pt: f32) -> f32 {
        if let Some(at) = self.identify {
            return at;
        }
        let passed = self.extended_length.saturating_sub(self.extended_timer) as f32;
        (pt + passed) / (self.extended_length + 1) as f32
    }
    /// The partial tick scenes are drawn at: held after a jump in time.
    pub fn scene_partial(&self, pt: f32) -> f32 {
        if self.skip_cooling > 0 {
            0.0
        } else {
            self.partial(pt)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::builder::{SceneBuilder, Util, compile};
    use super::super::world::World;
    use super::*;

    fn session(boards: &[super::super::builder::Storyboard]) -> Session {
        let world = || {
            World::new(&super::super::world::tests::structure(&[(
                [0; 3], "a:b", None,
            )]))
        };
        Session::new(boards.iter().map(|b| compile(world(), *b)).collect()).unwrap()
    }
    fn short(scene: &mut SceneBuilder<'_>, _: Util) {
        scene.idle(20);
    }
    fn wordy(scene: &mut SceneBuilder<'_>, _: Util) {
        scene.overlay().show_text(200).text("a");
        scene.idle(200);
    }
    fn ticks(s: &mut Session, n: u32) {
        (0..n).for_each(|_| s.tick());
    }

    #[test]
    fn no_scenes_make_no_session() {
        assert!(Session::new(Vec::new()).is_none());
    }

    #[test]
    fn scrolling_clamps_at_both_ends() {
        let mut s = session(&[short, short]);
        assert!(!s.scroll(false));
        assert!(s.scroll(true) && !s.scroll(true));
        assert_eq!(s.index, 1);
        assert_eq!(s.neighbour(1.0), Some(0), "the first still slides away");
        assert_eq!(s.slide(1, 1.0), 600.0);
        ticks(&mut s, 60);
        assert_eq!(s.neighbour(1.0), None);
        assert!(s.slide(1, 1.0).abs() < 0.1);
    }

    #[test]
    fn the_flash_comes_30_ticks_after_the_end_and_next_up_50() {
        let mut s = session(&[short, short]);
        // The clock reads total - 1 after 19 ticks, and that tick counts one off already.
        ticks(&mut s, 19 + 28);
        assert_eq!(s.finishing_flash.now(), 0.0);
        ticks(&mut s, 1);
        assert_eq!(s.finishing_flash.now(), 1.0);
        ticks(&mut s, 20);
        assert_eq!(s.next_up.now(), 0.0);
        ticks(&mut s, 1);
        assert!(s.next_up.now() > 0.0);
        s.replay();
        ticks(&mut s, 5);
        assert!(s.next_up.now() < 0.4, "a replay takes it away");
    }

    #[test]
    fn identify_freezes_the_clock() {
        let mut s = session(&[short]);
        ticks(&mut s, 5);
        s.toggle_identify(0.25);
        ticks(&mut s, 5);
        assert_eq!((s.active().time(), s.partial(0.9)), (5, 0.25));
        assert_eq!(s.ticks, 5, "what turns by the clock stands too");
        s.toggle_identify(0.0);
        ticks(&mut s, 1);
        assert_eq!(s.active().time(), 6);
    }

    #[test]
    fn comfy_reading_runs_one_tick_in_three() {
        let mut s = session(&[wordy]);
        s.comfy = true;
        ticks(&mut s, 1);
        let before = s.active().time();
        ticks(&mut s, 30);
        assert_eq!(s.active().time() - before, 10);
        assert!(
            (0..9)
                .map(|_| {
                    s.tick();
                    s.partial(0.5)
                })
                .all(|p| (0.0..=1.0).contains(&p))
        );
    }

    #[test]
    fn a_jump_holds_the_scene_for_fifteen_ticks() {
        let mut s = session(&[wordy]);
        s.seek(100);
        assert_eq!((s.active().time(), s.scene_partial(0.5)), (100, 0.0));
        ticks(&mut s, 14);
        assert_eq!(s.active().time(), 100);
        ticks(&mut s, 1);
        assert_eq!(s.active().time(), 101);
        s.seek(40);
        assert_eq!(s.active().time(), 40);
    }
}

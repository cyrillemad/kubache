//! Where `PonderUI.init` puts its widgets, in GUI pixels.

/// `x, y, width, height`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn grown(self, by: i32) -> Rect {
        Rect {
            x: self.x - by,
            y: self.y - by,
            w: self.w + 2 * by,
            h: self.h + 2 * by,
        }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let inside = |v: f32, from: i32, len: i32| v >= from as f32 && v < (from + len) as f32;
        inside(x, self.x, self.w) && inside(y, self.y, self.h)
    }
}

/// The buttons of the bottom row, in Java's order; `Back` is `NavigatableSimiScreen`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Identify,
    Left,
    Close,
    Right,
    Replay,
    SlowMode,
    Back,
}

impl Button {
    pub const ALL: [Button; 7] = [
        Button::Identify,
        Button::Left,
        Button::Close,
        Button::Right,
        Button::Replay,
        Button::SlowMode,
        Button::Back,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: i32,
    pub height: i32,
    pub progress: Rect,
}

impl Layout {
    pub fn new(width: i32, height: i32) -> Layout {
        let x = width / 2 - 110;
        let progress = Rect {
            x,
            y: height - 51 + 24,
            w: (width - 2 * x).max(0),
            h: 1,
        };
        Layout {
            width,
            height,
            progress,
        }
    }
    pub fn button(&self, b: Button) -> Rect {
        let first = (self.width - 20) / 2 - 86;
        let x = match b {
            Button::Identify => first,
            Button::Left => first + 58,
            Button::Close => first + 86,
            Button::Right => first + 114,
            Button::Replay => first + 172,
            Button::SlowMode => self.width - 51,
            Button::Back => 31,
        };
        Rect {
            x,
            y: self.height - 51,
            w: 20,
            h: 20,
        }
    }
    pub fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        // Where a narrow window makes two meet, the first in `Button::ALL` takes the pointer.
        Button::ALL
            .into_iter()
            .find(|&b| self.button(b).grown(4).contains(x, y))
    }
    /// `PonderProgressBar.isMouseOver`: the bar and a few pixels round it.
    pub fn over_progress(&self, x: f32, y: f32) -> bool {
        let r = self.progress;
        let around = Rect {
            x: r.x,
            y: r.y - 3,
            w: r.w + 4,
            h: r.h + 23,
        };
        around.contains(x, y)
    }
}

/// `getHoveredKeyframeIndex` for a click `at` pixels along the bar: the time to jump to. Before
/// the first keyframe that is the start, and near the end the end.
pub fn keyframe_at(keyframes: &[u32], total: u32, at: f32, width: i32) -> Option<usize> {
    let last = i64::from(*keyframes.last()?);
    let clicked = (f64::from(at) / f64::from(width + 4) * f64::from(total)) as i64;
    let to_end = i64::from(total) - clicked;
    if to_end > 0 && to_end < (clicked - last) / 2 {
        return Some(keyframes.len());
    }
    keyframes.iter().rposition(|&k| i64::from(k) <= clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_match_java_at_854x480() {
        let l = Layout::new(854, 480);
        let x = Button::ALL.map(|b| l.button(b).x);
        assert_eq!(x, [331, 389, 417, 445, 503, 803, 31]);
        assert_eq!(l.button(Button::Close).y, 429);
        assert_eq!(
            l.progress,
            Rect {
                x: 317,
                y: 453,
                w: 220,
                h: 1
            }
        );
        assert_eq!(l.button_at(420.0, 440.0), Some(Button::Close));
        assert_eq!(l.button_at(370.0, 440.0), None, "between two buttons");
    }

    #[test]
    fn a_tiny_window_has_no_negative_sizes() {
        for (w, h) in [(0, 0), (1, 1), (100, 40), (320, 240)] {
            let l = Layout::new(w, h);
            assert!(l.progress.w >= 0 && l.progress.h >= 0, "{w}x{h}");
        }
    }

    #[test]
    fn a_click_on_the_bar_finds_the_keyframe_before_it() {
        let at = |x| keyframe_at(&[50, 100], 224, x, 220);
        assert_eq!(at(10.0), None);
        assert_eq!(at(60.0), Some(0));
        assert_eq!(at(120.0), Some(1));
        assert_eq!(at(210.0), Some(2), "nearer the end than half way back");
        assert_eq!(keyframe_at(&[], 224, 10.0, 220), None);
    }

    #[test]
    fn a_button_takes_the_pointer_four_pixels_out() {
        // `BoxWidget.isMouseOver`: 2 and the button's padding of 2 on each side.
        let l = Layout::new(854, 480);
        assert_eq!(l.button_at(413.0, 425.0), Some(Button::Close));
        assert_eq!(l.button_at(440.9, 452.9), Some(Button::Close));
        assert_eq!(l.button_at(441.0, 440.0), Some(Button::Right));
        assert_eq!(l.button_at(420.0, 424.9), None);
    }

    #[test]
    fn the_bar_takes_clicks_past_its_end() {
        let l = Layout::new(854, 480);
        assert!(l.over_progress(540.9, 450.0));
        assert!(!l.over_progress(541.0, 450.0));
    }
}

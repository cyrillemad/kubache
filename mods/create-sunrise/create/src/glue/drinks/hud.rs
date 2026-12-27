//! Hydration in the one free row between the contextual bar and the selected slot.
use super::rules::{self, Band, FULL};
use crate::platform::{ClientHost, HudMode, RenderGuiPostEvent};

const WIDTH: u32 = 180;
const EDGE: u32 = 0xFF10_1C32;

fn filled(water: u32) -> u32 {
    // The last pixel disappears only when the player actually runs dry.
    (water.min(FULL) * WIDTH).div_ceil(FULL)
}

pub(super) fn draw(host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>, water: u32) {
    if host.hud_mode() != HudMode::AllVisible {
        return;
    }
    let Ok(Some([_, top, _, height])) = host.hud_layer_bounds("minecraft:hotbar") else {
        return;
    };
    let draw = &mut *event.draw;
    // The offhand widens the hotbar on one side. Align to the viewport centre
    // and hotbar bottom instead. XP and a mount's jump meter both end here.
    let left = (draw.size()[0] * 0.5).floor() - 91.0;
    let y = (top + height).round() - 24.0;
    let (color, drop) = match rules::band(water) {
        Band::Blue => (0xFF32_80FF, 0xFF32_80FF),
        Band::LightBlue => (0xFF54_DFFF, 0xFF54_DFFF),
        Band::Orange => (0xFFFF_992D, 0xFFFF_992D),
        Band::Red => {
            // One pulse per second, frozen while the GUI is paused.
            let phase = (host.gui_ticks().rem_euclid(20) - 10).unsigned_abs();
            (0xFFFF_4545, 0xFF87_1818 + phase * 0x000C_0505)
        }
    };

    draw.fill([left, y, 182.0, 1.0], EDGE);
    if water > 0 {
        draw.fill([left + 1.0, y, filled(water) as f32, 1.0], color);
    }

    // A seven-pixel drop beside the contextual bar, clear of the offhand slot.
    let x = left - 5.0;
    draw.fill([x, y - 6.0, 1.0, 1.0], EDGE);
    draw.fill([x - 1.0, y - 5.0, 3.0, 1.0], EDGE);
    draw.fill([x - 2.0, y - 4.0, 5.0, 5.0], EDGE);
    draw.fill([x - 3.0, y - 3.0, 7.0, 3.0], EDGE);
    draw.fill([x, y - 5.0, 1.0, 1.0], drop);
    draw.fill([x - 1.0, y - 4.0, 3.0, 4.0], drop);
    draw.fill([x - 2.0, y - 3.0, 5.0, 2.0], drop);
    draw.fill([x - 1.0, y - 3.0, 1.0, 1.0], 0xFFFF_FFFF);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_stays_inside_its_end_caps() {
        assert_eq!(filled(0), 0);
        assert_eq!(filled(1), 1);
        assert_eq!(filled(FULL / 10), 18);
        assert_eq!(filled(FULL / 2), 90);
        assert_eq!(filled(FULL), WIDTH);
        assert_eq!(filled(u32::MAX), WIDTH);
    }
}

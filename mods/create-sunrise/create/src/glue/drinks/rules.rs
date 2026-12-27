//! Fixed-point water reserve. One walking tick costs four units so resting needs
//! no fractional accumulator. A full reserve lasts 40 minutes walking at 20 TPS.
pub(super) const FULL: u32 = 40 * 60 * 20 * 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Idle,
    Walk,
    Mine,
    Sprint,
}

pub(super) fn tick(water: u32, action: Action) -> u32 {
    water.min(FULL).saturating_sub(match action {
        Action::Idle => 1,
        Action::Walk => 4,
        Action::Mine => 6,
        Action::Sprint => 8,
    })
}

pub(super) fn drink(water: u32, percent: u32) -> u32 {
    water
        .saturating_add(percent.min(100) * (FULL / 100))
        .min(FULL)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Band {
    Blue,
    LightBlue,
    Orange,
    Red,
}

pub(super) fn dehydrated(water: u32) -> bool {
    water <= FULL / 10
}

pub(super) fn band(water: u32) -> Band {
    if dehydrated(water) {
        Band::Red
    } else if water < FULL / 4 {
        Band::Orange
    } else if water < FULL / 2 {
        Band::LightBlue
    } else {
        Band::Blue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depletion_stops_at_zero() {
        for (action, ticks) in [
            (Action::Idle, 192000),
            (Action::Walk, 48000),
            (Action::Mine, 32000),
            (Action::Sprint, 24000),
        ] {
            let before = (1..ticks).fold(FULL, |water, _| tick(water, action));
            assert!(before > 0);
            assert_eq!(tick(before, action), 0);
            assert_eq!(tick(0, action), 0);
        }
    }

    #[test]
    fn five_sips_restore_thirty_percent() {
        assert_eq!((0..5).fold(0, |water, _| drink(water, 6)), FULL * 3 / 10);
        assert_eq!(drink(0, 25), FULL / 4);
        assert_eq!(drink(FULL - 1, 6), FULL);
    }

    #[test]
    fn thresholds_are_exact() {
        assert_eq!(band(FULL / 2), Band::Blue);
        assert_eq!(band(FULL / 2 - 1), Band::LightBlue);
        assert_eq!(band(FULL / 4), Band::LightBlue);
        assert_eq!(band(FULL / 4 - 1), Band::Orange);
        assert_eq!(band(FULL / 10 + 1), Band::Orange);
        assert_eq!(band(FULL / 10), Band::Red);
        assert_eq!(band(0), Band::Red);
    }
}

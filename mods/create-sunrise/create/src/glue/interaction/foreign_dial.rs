//! Value boxes on blocks of other mods (`ForeignDial`): the same box, board and messages as those
//! of Create's own blocks, with one row of values from `min` to `max`.

use crate::glue::foreign::{self, ForeignDial};
use crate::glue::names::Named as _;
use crate::platform::{ClientHost, Compound, Host, LevelRef, ServerHost};
use create_engine::board::{self, Board};
use create_engine::kinetics::Dir;

/// Boards with up to this many columns mark each of them.
const FEW: i32 = 16;

impl ForeignDial {
    fn columns(&self) -> i32 {
        (self.max - self.min) / self.step
    }

    /// The value of a column, which may come from a client.
    pub(super) fn value(&self, column: i32) -> i32 {
        self.min + column.clamp(0, self.columns()) * self.step
    }

    /// The column nearest to a value.
    pub(super) fn column(&self, value: i32) -> i32 {
        let above = value.clamp(self.min, self.max) - self.min;
        ((above + self.step / 2) / self.step).min(self.columns())
    }

    pub(super) fn board(&self) -> Board {
        let max = self.columns();
        Board {
            milestone: if max < FEW { 1 } else { 10 },
            ..board::scroll_value(self.label, max)
        }
    }

    /// The box on a block in this state, if it is used from `side`.
    fn slot_on(&self, state: &str, side: Dir) -> Option<[f64; 3]> {
        let (centre, on) = (self.slot)(state)?;
        (super::values::direction(side) == on).then_some(centre)
    }

    fn is_hit(&self, state: &str, side: Dir, local: [f64; 3]) -> bool {
        let slot = self.slot_on(state, side);
        slot.is_some_and(|slot| board::hits_box(slot, local))
    }
}

/// A block with such a dial, and its state.
pub(super) struct At {
    pub dial: ForeignDial,
    state: String,
}

impl At {
    fn find(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<At> {
        let state = level.block_state(host, pos)?;
        let dial = foreign::dial(&state.block().name(host))?;
        let state = host.block_state_string(state)?;
        Some(At { dial, state })
    }

    pub(super) fn on_client(host: &dyn ClientHost, pos: [i32; 3]) -> Option<At> {
        At::find(host, host.level(host.dimension())?, pos)
    }

    pub(super) fn slot_on(&self, side: Dir) -> Option<[f64; 3]> {
        self.dial.slot_on(&self.state, side)
    }

    pub(super) fn is_hit(&self, side: Dir, local: [f64; 3]) -> bool {
        self.dial.is_hit(&self.state, side, local)
    }
}

/// What the block entity keeps.
pub(super) fn data(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> Option<Compound> {
    host.block_entity(level, pos)?.data(host)
}

/// Whether the block has a dial, and the click landed on it.
pub(super) fn is_clicked(
    host: &dyn Host,
    level: LevelRef,
    pos: [i32; 3],
    side: Dir,
    local: [f64; 3],
) -> Option<bool> {
    Some(At::find(host, level, pos)?.is_hit(side, local))
}

/// Sets the dial to the picked column, if any. Its value then.
pub(super) fn set(
    host: &mut dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    column: Option<i32>,
) -> Option<i32> {
    let dial = At::find(host, level, pos)?.dial;
    if let Some(column) = column {
        (dial.write)(host, level, pos, dial.value(column));
    }
    Some((dial.read)(&data(host, level, pos)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Direction;

    fn dial(min: i32, max: i32, step: i32) -> ForeignDial {
        ForeignDial {
            block: "a:heater",
            slot: |state| {
                let side = match state {
                    "a:heater[facing=north]" => Direction::West,
                    "a:heater[facing=east]" => Direction::North,
                    _ => return None,
                };
                Some(([0.0, 0.5, 0.6], side))
            },
            label: "a.power",
            min,
            max,
            step,
            read: |_| 0,
            write: |_, _, _, _| (),
            goggles: |_, _| Vec::new(),
        }
    }

    #[test]
    fn a_value_is_one_of_the_board_whatever_a_client_sends() {
        let power = dial(10, 100, 10);
        let values = [i32::MIN, -1, 0, 1, 9, 10, i32::MAX].map(|column| power.value(column));
        assert_eq!(values, [10, 10, 10, 20, 100, 100, 100]);
        let temperature = dial(-30, 50, 1);
        assert_eq!(
            [0, 30, 80, 81].map(|c| temperature.value(c)),
            [-30, 0, 50, 50]
        );
        // The last step does not fit.
        assert_eq!([2, 3].map(|c| dial(0, 10, 4).value(c)), [8, 8]);
    }

    #[test]
    fn a_board_opens_on_the_value_that_is_set() {
        let power = dial(10, 100, 10);
        for column in 0..=9 {
            assert_eq!(power.column(power.value(column)), column);
        }
        assert_eq!(
            [i32::MIN, 0, 34, 35, 101, i32::MAX].map(|v| power.column(v)),
            [0, 0, 2, 3, 9, 9]
        );
        assert_eq!(dial(0, 10, 4).column(10), 2);
        assert_eq!(dial(-30, 50, 1).column(-1), 29);
    }

    #[test]
    fn short_boards_mark_every_value() {
        let (short, long) = (dial(10, 100, 10).board(), dial(-30, 50, 1).board());
        assert_eq!((short.max, short.milestone), (9, 1));
        assert_eq!((long.max, long.milestone), (80, 10));
        assert_eq!((short.title, short.icons), ("a.power", false));
    }

    #[test]
    fn a_box_is_used_from_its_side_only() {
        let dial = dial(0, 1, 1);
        let state = "a:heater[facing=north]";
        assert!(dial.is_hit(state, Dir::West, [0.0, 0.4, 0.7]));
        assert!(!dial.is_hit(state, Dir::North, [0.0, 0.4, 0.7]));
        assert!(!dial.is_hit(state, Dir::West, [0.0, 0.9, 0.7]));
        assert!(!dial.is_hit("a:heater", Dir::West, [0.0, 0.4, 0.7]));
    }

    #[test]
    fn blocks_that_nobody_told_of_have_no_dial() {
        assert!(foreign::dial("a:heater").is_none());
        foreign::add_dials([dial(0, 7, 1), dial(0, 9, 1)]);
        assert_eq!(foreign::dial("a:heater").map(|dial| dial.max), Some(7));
        assert!(foreign::dial("a:stone").is_none());
    }
}

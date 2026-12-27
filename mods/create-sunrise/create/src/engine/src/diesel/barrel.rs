//! The oil barrel (`OilBarrelBlock`, `OilBarrelBlockEntity`, Copyright (c) 2023 George VI, MIT):
//! Create's fluid tank (`ConnectivityHandler`, `IMultiBlockEntityContainer.Fluid`) lying along
//! its block's axis, up to 3 wide and 4 × its width long, 8 buckets a block, with no windows
//! and no boiler. Barrels along different axes never join (`tryToFormNewMultiOfWidth` stops at
//! a controller of another axis): each axis has its own [`Tanks`].
//!
//! A barrel takes no turn: forming, splitting and its fluid happen when something changes, and
//! a block waiting to form again (`updateConnectivity`) is ticked once ([`Barrels::tick`]).
//! It is not a train's fuel tank (owner, 17.12): trains burn from Create's copper tanks only.

use crate::kinetics::Axis;
use crate::tank::{Fluid, Multi, Part, SavedTank, Tanks};
use std::collections::{BTreeSet, HashMap};

/// `CDGConfig.MAX_OIL_BARREL_LENGTH_PER_WIDTH`.
pub const LENGTH_PER_WIDTH: i32 = 4;
/// `CDGConfig.MAX_OIL_BARREL_WIDTH` (Create's tanks' [`crate::tank::MAX_WIDTH`] is also 3).
pub const MAX_WIDTH: i32 = 3;

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn index(axis: Axis) -> usize {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

/// Every oil barrel of a dimension.
#[derive(Clone, Debug, PartialEq)]
pub struct Barrels {
    /// The barrels along X, Y and Z.
    pub tanks: [Tanks; 3],
    /// A barrel's saved state read before its block was registered (`read`), with its axis.
    pub staged: HashMap<[i32; 3], SavedTank>,
    /// Blocks to form again on their next tick (`updateConnectivity`).
    pending: BTreeSet<[i32; 3]>,
    /// Blocks whose barrel changed (formed, split, its fluid): their texture group and what
    /// clients see of them follow.
    pub regrouped: Vec<[i32; 3]>,
}

impl Default for Barrels {
    fn default() -> Self {
        Barrels {
            tanks: AXES.map(|axis| Tanks {
                max_height: LENGTH_PER_WIDTH,
                length_per_width: true,
                windowless: true,
                axis,
                ..Tanks::default()
            }),
            staged: HashMap::new(),
            pending: BTreeSet::new(),
            regrouped: Vec::new(),
        }
    }
}

impl Barrels {
    /// The axis of the barrel block at `pos`, if one stands there.
    pub fn axis_of(&self, pos: [i32; 3]) -> Option<Axis> {
        AXES.into_iter()
            .find(|&a| self.tanks[index(a)].parts.contains_key(&pos))
    }

    /// The tanks of the barrel block at `pos`.
    pub fn of(&self, pos: [i32; 3]) -> Option<&Tanks> {
        self.axis_of(pos).map(|a| &self.tanks[index(a)])
    }

    fn of_mut(&mut self, pos: [i32; 3]) -> Option<&mut Tanks> {
        self.axis_of(pos).map(|a| &mut self.tanks[index(a)])
    }

    /// Whether a barrel block stands at `pos`.
    pub fn contains(&self, pos: [i32; 3]) -> bool {
        self.axis_of(pos).is_some()
    }

    /// `onPlace`: a barrel placed along `axis` forms (`updateConnectivity`).
    pub fn placed(&mut self, pos: [i32; 3], axis: Axis) {
        if self.axis_of(pos).is_some_and(|a| a != axis) {
            self.removed(pos);
        }
        self.tanks[index(axis)].place(pos);
        self.sweep();
    }

    /// A barrel block found in a loaded column along `axis`: what it saved, else a barrel of its
    /// own; nothing forms (`read` without `Uninitialized`). Turned to another axis by the wrench
    /// (`onWrenched`: its block entity goes, `splitMulti`, and a new one stands alone).
    pub fn loaded(&mut self, pos: [i32; 3], axis: Axis) {
        match self.axis_of(pos) {
            Some(a) if a == axis => return,
            Some(_) => {
                self.removed(pos);
                self.staged.remove(&pos);
            }
            None => {}
        }
        let tanks = &mut self.tanks[index(axis)];
        match self.staged.remove(&pos) {
            Some(saved) => tanks.restore(pos, saved),
            None => tanks.load(pos, None),
        }
        if tanks.parts.get(&pos).is_some_and(|p| p.update_connectivity) {
            self.pending.insert(pos);
        }
        self.regrouped.push(pos);
        self.sweep();
    }

    /// `onRemove`: its barrel splits (`splitMulti`), the fluid shared among the blocks left.
    pub fn removed(&mut self, pos: [i32; 3]) {
        if let Some(t) = self.of_mut(pos) {
            t.remove(pos);
        }
        self.pending.remove(&pos);
        self.sweep();
    }

    /// Column `(cx, cz)` unloaded.
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        let here = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
        for t in &mut self.tanks {
            t.unload_column(cx, cz);
        }
        self.staged.retain(|p, _| !here(p));
        self.pending.retain(|p| !here(p));
    }

    /// `read` of the barrel block at `pos`: before its block is registered it waits for it
    /// ([`Barrels::loaded`]); a block already standing takes what it saved.
    pub fn read(&mut self, pos: [i32; 3], saved: SavedTank) {
        let Some(t) = self.of_mut(pos) else {
            self.staged.insert(pos, saved);
            return;
        };
        t.take(pos);
        t.restore(pos, saved);
        if saved.part.update_connectivity {
            self.pending.insert(pos);
        }
        self.regrouped.push(pos);
        self.sweep();
    }

    /// What the barrel block at `pos` saves (`write`).
    pub fn saved(&self, pos: [i32; 3]) -> Option<SavedTank> {
        self.of(pos)?.saved(pos)
    }

    /// The controller of the barrel the block at `pos` is in.
    pub fn controller(&self, pos: [i32; 3]) -> Option<[i32; 3]> {
        self.of(pos)?.controller(pos)
    }

    /// The fluid and capacity of the barrel the block at `pos` is in (`fluidCapability`: the
    /// controller's tank).
    pub fn tank(&self, pos: [i32; 3]) -> Option<(Option<(Fluid, u32)>, u32)> {
        let (_, m) = self.of(pos)?.get(pos)?;
        Some((m.tank.fluid.map(|f| (f, m.tank.amount)), m.capacity()))
    }

    /// Writes the fluid of the barrel at `pos` (`onFluidStackChanged`): its clients see it.
    pub fn set_tank(&mut self, pos: [i32; 3], fluid: Option<(Fluid, u32)>) {
        let Some(t) = self.of_mut(pos) else {
            return;
        };
        let Some((c, m)) = t.get_mut(pos) else {
            return;
        };
        m.tank.fluid = fluid.map(|f| f.0);
        m.tank.amount = fluid.map_or(0, |f| f.1);
        self.regrouped.push(c);
    }

    /// The blocks waiting to form again tick (`OilBarrelBlockEntity.tick`: `updateConnectivity`).
    /// False when none was waiting.
    pub fn tick(&mut self) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        for p in std::mem::take(&mut self.pending) {
            if let Some(t) = self.of_mut(p) {
                t.tick(p);
            }
        }
        self.sweep();
        true
    }

    /// The barrels along `axis`.
    pub fn table(&mut self, axis: Axis) -> &mut Tanks {
        &mut self.tanks[index(axis)]
    }

    /// A moving contraption takes the barrel block at `pos` ([`Tanks::take`]): its axis, its
    /// own state and, a controller's, its barrel. Nothing splits.
    pub fn take(&mut self, pos: [i32; 3]) -> Option<(Axis, Part, Option<Multi>)> {
        let axis = self.axis_of(pos)?;
        let (part, multi) = self.tanks[index(axis)].take(pos)?;
        self.pending.remove(&pos);
        self.staged.remove(&pos);
        Some((axis, part, multi))
    }

    /// What changed in the tanks: blocks to show again, blocks to form again.
    pub fn sweep(&mut self) {
        for t in &mut self.tanks {
            t.cleared.clear();
            for p in std::mem::take(&mut t.touched) {
                if t.parts.get(&p).is_some_and(|part| part.update_connectivity) {
                    self.pending.insert(p);
                }
                self.regrouped.push(p);
            }
        }
    }

    /// The blocks whose barrel changed since the last call, each once.
    pub fn take_regrouped(&mut self) -> Vec<[i32; 3]> {
        let mut v = std::mem::take(&mut self.regrouped);
        v.sort();
        v.dedup();
        v
    }

    /// Whether any barrel waits to form or to be shown again.
    pub fn busy(&self) -> bool {
        !self.pending.is_empty() || !self.regrouped.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tank::{CAPACITY, Tank};
    use crate::vault::offset;

    /// Places blocks `width` wide and `len` long along `axis` from `origin`, in the order a
    /// player would (along, then across).
    fn place(b: &mut Barrels, origin: [i32; 3], axis: Axis, width: i32, len: i32) {
        for y in 0..len {
            for x in 0..width {
                for z in 0..width {
                    b.placed(offset(origin, axis, y, x, z), axis);
                    b.tick();
                }
            }
        }
    }

    fn size(b: &Barrels, p: [i32; 3]) -> ([i32; 3], u8, u8) {
        let t = b.of(p).unwrap();
        let (c, m) = t.get(p).unwrap();
        (c, m.width, m.height)
    }

    #[test]
    fn barrels_form_along_their_axis_up_to_three_wide_and_four_per_width_long() {
        for axis in AXES {
            let mut b = Barrels::default();
            let o = [0, 64, 0];
            place(&mut b, o, axis, 2, 4);
            assert_eq!(size(&b, offset(o, axis, 3, 1, 1)), (o, 2, 4), "{axis:?}");
            assert_eq!(b.tank(o).unwrap().1, 16 * CAPACITY);
            // 2 wide: 8 long at most, the 9th layer apart.
            let mut b = Barrels::default();
            place(&mut b, o, axis, 2, 9);
            assert_eq!(size(&b, offset(o, axis, 7, 1, 1)), (o, 2, 8), "{axis:?}");
            let ninth = offset(o, axis, 8, 0, 0);
            assert_eq!(size(&b, ninth), (ninth, 2, 1), "{axis:?}");
            // 1 wide: 4 long at most.
            let mut b = Barrels::default();
            place(&mut b, o, axis, 1, 5);
            assert_eq!(size(&b, offset(o, axis, 3, 0, 0)), (o, 1, 4), "{axis:?}");
            // 3 wide, 12 long.
            let mut b = Barrels::default();
            place(&mut b, o, axis, 3, 12);
            assert_eq!(size(&b, offset(o, axis, 11, 2, 2)), (o, 3, 12), "{axis:?}");
        }
    }

    /// A contraption carries a full 2×2×4 barrel along `from` and puts it back through `place`
    /// along `to` (`OilBarrelMountedStorage`: taken whole, staged, its controller takes the
    /// fluid): one barrel again, none of its fluid lost, nothing formed twice.
    fn carry(from: Axis, to: Axis, place: impl Fn([i32; 3]) -> [i32; 3]) {
        let o = [0, 64, 0];
        let mut b = Barrels::default();
        super::tests::place(&mut b, o, from, 2, 4);
        b.set_tank(o, Some((Fluid::Water, 20_000)));
        let cells: Vec<[i32; 3]> = crate::tank::blocks_along(o, from, 2, 4).collect();
        let mut multi = None;
        for &p in &cells {
            let (axis, _, m) = b.take(p).unwrap();
            assert_eq!(axis, from);
            multi = multi.or(m);
            // Its block leaves: nothing splits.
            b.removed(p);
        }
        assert!(
            b.tanks
                .iter()
                .all(|t| t.parts.is_empty() && t.multis.is_empty())
        );
        let landed: Vec<[i32; 3]> = cells.iter().map(|&p| place(p)).collect();
        let parts = crate::tank::restore_mounted(multi.unwrap(), place(o), landed.clone(), to);
        b.table(to).expect(parts, 0);
        for &p in &landed {
            b.placed(p, to);
            b.tick();
        }
        let corner = landed
            .iter()
            .fold(landed[0], |c, p| std::array::from_fn(|i| c[i].min(p[i])));
        for &p in &landed {
            assert_eq!(b.axis_of(p), Some(to));
            assert_eq!(size(&b, p), (corner, 2, 4), "{from:?} -> {to:?}");
        }
        assert_eq!(
            b.tank(corner),
            Some((Some((Fluid::Water, 20_000)), 16 * CAPACITY))
        );
        assert!(b.tanks.iter().all(|t| t.arriving.is_empty()));
    }

    #[test]
    fn a_carried_barrel_comes_back_whole_with_its_fluid_standing_or_lying() {
        // Pushed east, standing and lying.
        carry(Axis::Y, Axis::Y, |p| [p[0] + 5, p[1], p[2]]);
        carry(Axis::X, Axis::X, |p| [p[0], p[1] + 1, p[2]]);
        // Turned a quarter about Y on a bearing: lying along X, it lands along Z.
        carry(Axis::X, Axis::Z, |p| [10 - p[2], p[1], p[0]]);
    }

    #[test]
    fn barrels_along_other_axes_stay_apart() {
        let mut b = Barrels::default();
        b.placed([0, 64, 0], Axis::Y);
        b.placed([0, 65, 0], Axis::X);
        b.placed([0, 66, 0], Axis::Y);
        b.tick();
        assert_eq!(size(&b, [0, 64, 0]), ([0, 64, 0], 1, 1));
        assert_eq!(size(&b, [0, 66, 0]), ([0, 66, 0], 1, 1));
        assert_eq!(b.axis_of([0, 65, 0]), Some(Axis::X));
    }

    #[test]
    fn a_broken_block_splits_the_barrel_and_the_rest_form_again_with_the_fluid() {
        let mut b = Barrels::default();
        let o = [0, 64, 0];
        place(&mut b, o, Axis::X, 2, 4);
        let full = 16 * CAPACITY;
        b.set_tank(o, Some((Fluid::Water, full)));
        b.removed(offset(o, Axis::X, 3, 1, 1));
        while b.tick() {}
        let total: u32 = b.tanks[0].multis.values().map(|m| m.tank.amount).sum();
        // `splitMultiAndInvalidate`: a block's share each to the 15 left, none to the broken one.
        assert_eq!(total, 15 * CAPACITY);
        assert!(b.tanks[0].multis.values().all(|m| m.width <= 2));
        // What is left forms again: 2 wide and 3 long, the last layer's lone block apart.
        assert_eq!(size(&b, offset(o, Axis::X, 2, 1, 1)), (o, 2, 3));
    }

    #[test]
    fn saved_barrels_come_back_as_they_were() {
        let mut b = Barrels::default();
        let o = [0, 64, 0];
        place(&mut b, o, Axis::Z, 2, 4);
        b.set_tank(o, Some((Fluid::Lava, 9000)));
        let mut saved: Vec<_> = b.tanks[2]
            .parts
            .keys()
            .map(|&p| (p, b.saved(p).unwrap()))
            .collect();
        saved.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
        let mut e = Barrels::default();
        for (p, s) in &saved {
            e.read(*p, *s);
        }
        for (p, _) in &saved {
            e.loaded(*p, Axis::Z);
        }
        assert!(!e.tick());
        assert_eq!(size(&e, offset(o, Axis::Z, 3, 1, 1)), (o, 2, 4));
        let (c, m) = e.tanks[2].get(o).unwrap();
        assert_eq!(
            (c, m.tank),
            (
                o,
                Tank {
                    fluid: Some(Fluid::Lava),
                    amount: 9000
                }
            )
        );
    }

    #[test]
    fn the_wrench_turning_a_barrel_leaves_it_alone() {
        let mut b = Barrels::default();
        let o = [0, 64, 0];
        place(&mut b, o, Axis::Y, 1, 3);
        // `onWrenched` on a side: its block entity goes (`splitMulti`), it turns, stands alone.
        b.loaded([0, 66, 0], Axis::X);
        while b.tick() {}
        assert_eq!(b.axis_of([0, 66, 0]), Some(Axis::X));
        assert_eq!(size(&b, [0, 66, 0]), ([0, 66, 0], 1, 1));
        assert_eq!(size(&b, [0, 65, 0]), (o, 1, 2));
    }

    #[test]
    fn idle_barrels_do_nothing() {
        let mut b = Barrels::default();
        place(&mut b, [0, 64, 0], Axis::Y, 2, 2);
        b.take_regrouped();
        assert!(!b.tick());
        assert!(!b.busy());
    }
}

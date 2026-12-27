//! Create: Diesel Generators (`createdieselgenerators:`, MIT) in the engine. Each machine keeps
//! its own state here, by position, in [`Dimension::diesel`](crate::world::Dimension::diesel);
//! the world hands this module its moments (placed, removed, its column unloaded, its turn in
//! the level's walk) and owns nothing of the mod beyond that.
//!
//! DIESEL-D0b laid the wiring: every machine's state is empty and its turn sleeps (an empty
//! turn, `sim-pipeline.md` §1.1: nothing to do). The fronts fill the modules: D1 `engine`,
//! D2 `oil` and `pumpjack`, D3 `distillation`, `burner` and `canister`, D6 `tools`. The fuels
//! (`fuel`) are data the glue reads with each data load.
//!
//! The world hands a machine its moments only once it keeps state for its block
//! (`world::keeps_state`): until then the game gives it no block entity, and D0b changes none.
//! D1's engines join by their kinetic part ([`engine::part`]); D2 and D3 add the pumpjack,
//! tower, burner and stores to `world::has_state` with their block entities.

pub mod barrel;
pub mod burner;
pub mod canister;
pub mod distillation;
pub mod engine;
pub mod fluid_items;
pub mod fuel;
pub mod oil;
pub mod pumpjack;
pub mod tools;

use crate::Block;
use crate::tank::Fluid;
use std::collections::HashMap;

/// A machine of the mod with a block entity of its own, as the world tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Machine {
    /// `DieselEngineBlockEntity`, `ModularDieselEngineBlockEntity`,
    /// `HugeDieselEngineBlockEntity`.
    Engine,
    /// `PumpjackHoleBlockEntity`, `PumpjackBearingBlockEntity`, `PumpjackCrankBlockEntity`.
    Pumpjack,
    /// `DistillationTankBlockEntity`.
    Distillation,
    /// `BurnerBlockEntity`.
    Burner,
    /// `CanisterBlockEntity`: the canister.
    Canister,
    /// `OilBarrelBlockEntity`: the oil barrel, a lying tank (D3, owner 17.12).
    Barrel,
}

impl Machine {
    /// The machine of `block`; None for the mod's blocks without one of their own (the engine
    /// shaft is the huge engine's part, the asphalt is a plain block) and for any other block.
    pub fn of(block: Block) -> Option<Machine> {
        Some(match block {
            Block::CreatedieselgeneratorsDieselEngine
            | Block::CreatedieselgeneratorsLargeDieselEngine
            | Block::CreatedieselgeneratorsHugeDieselEngine => Machine::Engine,
            Block::CreatedieselgeneratorsPumpjackHole
            | Block::CreatedieselgeneratorsPumpjackBearing
            | Block::CreatedieselgeneratorsPumpjackCrank => Machine::Pumpjack,
            Block::CreatedieselgeneratorsDistillationTank => Machine::Distillation,
            Block::CreatedieselgeneratorsBurner => Machine::Burner,
            Block::CreatedieselgeneratorsCanister => Machine::Canister,
            Block::CreatedieselgeneratorsOilBarrel => Machine::Barrel,
            _ => return None,
        })
    }
}

/// One dimension's state of the mod's machines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diesel {
    pub engines: HashMap<[i32; 3], engine::Engine>,
    pub pumpjacks: HashMap<[i32; 3], pumpjack::Pumpjack>,
    /// The distillation towers' levels and stills.
    pub distillation: distillation::Distillation,
    pub burners: HashMap<[i32; 3], burner::Burner>,
    pub canisters: HashMap<[i32; 3], canister::Canister>,
    /// The oil barrels (D3).
    pub barrels: barrel::Barrels,
    /// Spouts whose cycle fills a canister two below (`customProcess`, not saved).
    pub spouting: std::collections::HashSet<[i32; 3]>,
}

impl Diesel {
    /// `block` was placed at `pos` (or loaded there): its machine's state, kept if it has one.
    pub fn placed(&mut self, pos: [i32; 3], block: Block) {
        match Machine::of(block) {
            Some(Machine::Engine) => {
                let kind = engine::Kind::of(block).unwrap_or_default();
                self.engines
                    .entry(pos)
                    .or_insert_with(|| engine::Engine::new(kind));
            }
            Some(Machine::Pumpjack) => {
                self.pumpjacks
                    .entry(pos)
                    .or_insert_with(|| pumpjack::Pumpjack::of(block));
            }
            // Loaded, or placed after its level formed (`onPlace`, [`distillation::Distillation::placed`]).
            Some(Machine::Distillation) => self.distillation.loaded(pos),
            Some(Machine::Burner) => {
                self.burners.entry(pos).or_default();
            }
            Some(Machine::Canister) => {
                self.canisters.entry(pos).or_default();
            }
            // Its axis is its state's: the world gives it ([`barrel::Barrels::loaded`]).
            Some(Machine::Barrel) => {}
            None if block == Block::CreatedieselgeneratorsPoweredEngineShaft => {
                self.engines
                    .entry(pos)
                    .or_insert_with(|| engine::Engine::new(engine::Kind::Shaft));
                engine::shaft_placed(&mut self.engines, pos);
            }
            None => {}
        }
    }

    /// The block at `pos` is gone: its machine's state with it.
    pub fn removed(&mut self, pos: [i32; 3]) {
        if let Some(gone) = self.engines.remove(&pos) {
            engine::removed(&mut self.engines, pos, &gone);
        }
        self.pumpjacks.remove(&pos);
        if self.distillation.levels.parts.contains_key(&pos) {
            self.distillation.removed(pos);
        }
        self.burners.remove(&pos);
        self.canisters.remove(&pos);
        if self.barrels.contains(pos) {
            self.barrels.removed(pos);
        }
        self.spouting.remove(&pos);
    }

    /// Column `(cx, cz)` unloaded: the state of its machines goes (a save holds it).
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        let outside = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) != (cx, cz);
        self.engines.retain(|p, _| outside(p));
        self.pumpjacks.retain(|p, _| outside(p));
        self.distillation.column_unloaded(cx, cz);
        self.burners.retain(|p, _| outside(p));
        self.canisters.retain(|p, _| outside(p));
        self.barrels.column_unloaded(cx, cz);
        self.spouting.retain(|p| outside(p));
    }

    /// Whether a machine keeps state at `pos`.
    pub fn keeps(&self, pos: [i32; 3]) -> bool {
        self.engines.contains_key(&pos)
            || self.pumpjacks.contains_key(&pos)
            || self.distillation.levels.parts.contains_key(&pos)
            || self.burners.contains_key(&pos)
            || self.canisters.contains_key(&pos)
            || self.barrels.contains(pos)
    }

    /// The tank the `FLUIDS` handler of the machine at `pos` reaches
    /// ([`crate::fluid_handler::Reached::Diesel`]): its fluid and capacity. None until a front
    /// gives its machine a tank (D1 the engine's, D3 the burner's, tower's and canister's): no
    /// handler, as before.
    pub fn tank(&self, pos: [i32; 3]) -> Option<(Machine, Option<(Fluid, u32)>, u32)> {
        if let Some(p) = self.pumpjacks.get(&pos).filter(|p| p.well) {
            return Some((Machine::Pumpjack, p.tank, pumpjack::WELL_CAPACITY));
        }
        if let Some(b) = self.burners.get(&pos) {
            return Some((Machine::Burner, b.tank, burner::CAPACITY));
        }
        if let Some(c) = self.canisters.get(&pos) {
            return Some((Machine::Canister, c.tank, c.capacity()));
        }
        if let Some((fluid, capacity)) = self.distillation.tank(pos) {
            return Some((Machine::Distillation, fluid, capacity));
        }
        if let Some((fluid, capacity)) = self.barrels.tank(pos) {
            return Some((Machine::Barrel, fluid, capacity));
        }
        let at = engine::tank_at(&self.engines, pos);
        let e = self.engines.get(&at)?;
        (e.kind != engine::Kind::Shaft).then(|| (Machine::Engine, e.tank, e.kind.capacity()))
    }

    /// Writes the fluid of the tank [`Diesel::tank`] found at `pos`, telling no one.
    pub fn set_tank(&mut self, pos: [i32; 3], fluid: Option<(Fluid, u32)>) {
        if let Some(p) = self.pumpjacks.get_mut(&pos).filter(|p| p.well) {
            p.tank = fluid;
            return;
        }
        if let Some(b) = self.burners.get_mut(&pos) {
            b.set_tank(fluid);
            return;
        }
        if let Some(c) = self.canisters.get_mut(&pos) {
            c.tank = fluid;
            return;
        }
        if self.distillation.levels.parts.contains_key(&pos) {
            self.distillation.set_tank(pos, fluid);
            return;
        }
        if self.barrels.contains(pos) {
            self.barrels.set_tank(pos, fluid);
            return;
        }
        let at = engine::tank_at(&self.engines, pos);
        if let Some(e) = self.engines.get_mut(&at) {
            // Another fluid, or none, is what the engine's output reads: it wakes.
            if e.tank.map(|t| t.0) != fluid.map(|t| t.0) {
                e.wake();
            }
            e.tank = fluid;
        }
    }

    /// `SpoutBlockEntity.tick`'s `BlockSpoutingBehaviour` for the canister (`SpoutCanisterFilling`,
    /// `CANISTER_SPOUT_FILLING`): a spout at `pos` holding `fluid` and idle (`processing` -1)
    /// starts a cycle when the canister two below would take some; at tick 5 of the cycle the
    /// canister takes what it can and the spout gives it. Called before the spout's tick with
    /// `start`, after it with `start` false; returns what the spout gave.
    pub fn spout(
        &mut self,
        pos: [i32; 3],
        fluid: Option<(Fluid, u32)>,
        processing: &mut i32,
        start: bool,
    ) -> u32 {
        let below = [pos[0], pos[1] - 2, pos[2]];
        let Some((f, n)) = fluid else {
            if !start {
                self.spouting.remove(&pos);
            }
            return 0;
        };
        if start {
            if *processing == -1
                && let Some(c) = self.canisters.get(&below)
                && canister::spout_fill(c.tank, c.capacity(), f, n) > 0
            {
                *processing = crate::spout::FILLING_TIME;
                self.spouting.insert(pos);
            }
            return 0;
        }
        if *processing != 5 || !self.spouting.remove(&pos) {
            return 0;
        }
        let Some(c) = self.canisters.get_mut(&below) else {
            return 0;
        };
        let given = canister::spout_fill(c.tank, c.capacity(), f, n);
        if given > 0 {
            let held = c.tank.map_or(0, |t| t.1);
            c.tank = Some((f, held + given));
        }
        given
    }

    /// The turn in the level's walk of the machine `block` at `pos`: Some when the glue has
    /// something to do this tick, None when it sleeps (an empty turn, or an engine's turn by
    /// formula) or keeps no state there. `sleep` is the walk's (`KUBACHE_SLEEP`); `kinetics`
    /// tells an engine its network's overload; a column whose engine drained its tank goes to
    /// `unsaved`.
    pub fn turn(
        &mut self,
        pos: [i32; 3],
        block: Block,
        sleep: bool,
        kinetics: &crate::kinetics::Kinetics,
        unsaved: &mut Vec<(i32, i32)>,
    ) -> Option<Machine> {
        let machine = Machine::of(block)?;
        let busy = match machine {
            Machine::Engine => {
                let e = self.engines.get_mut(&pos)?;
                let over = engine::overstressed(kinetics, engine::load_at(e, pos));
                let (busy, drained) = e.busy(sleep, over);
                if drained {
                    unsaved.push((pos[0] >> 4, pos[2] >> 4));
                }
                if !busy {
                    crate::probe::SLEEP_DIESEL.add(1);
                }
                busy
            }
            Machine::Pumpjack => self.pumpjacks.get_mut(&pos)?.busy(),
            Machine::Distillation => {
                // Its whole tick in the engine; the glue drains its queues once a tick.
                self.distillation.tick(pos, sleep, unsaved);
                false
            }
            Machine::Burner => {
                // Its whole tick by formula (D3): the glue only for what it does in the world.
                let speed = kinetics.speed(pos).unwrap_or(0.0);
                let (busy, drained) = self.burners.get_mut(&pos)?.busy(speed, sleep);
                if drained {
                    unsaved.push((pos[0] >> 4, pos[2] >> 4));
                }
                if !busy {
                    crate::probe::SLEEP_DIESEL.add(1);
                }
                busy
            }
            Machine::Canister => self.canisters.get_mut(&pos)?.busy(),
            // Never a turn of its own ([`barrel::Barrels::tick`] runs once a tick).
            Machine::Barrel => false,
        };
        busy.then_some(machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Block; 16] = [
        Block::CreatedieselgeneratorsAsphaltBlock,
        Block::CreatedieselgeneratorsAsphaltSlab,
        Block::CreatedieselgeneratorsAsphaltStairs,
        Block::CreatedieselgeneratorsBurner,
        Block::CreatedieselgeneratorsCanister,
        Block::CreatedieselgeneratorsDieselEngine,
        Block::CreatedieselgeneratorsDistillationTank,
        Block::CreatedieselgeneratorsHugeDieselEngine,
        Block::CreatedieselgeneratorsLargeDieselEngine,
        Block::CreatedieselgeneratorsOilBarrel,
        Block::CreatedieselgeneratorsPoweredEngineShaft,
        Block::CreatedieselgeneratorsPumpjackBearing,
        Block::CreatedieselgeneratorsPumpjackBearingB,
        Block::CreatedieselgeneratorsPumpjackCrank,
        Block::CreatedieselgeneratorsPumpjackHead,
        Block::CreatedieselgeneratorsPumpjackHole,
    ];

    #[test]
    fn every_machine_has_a_block_entity_and_the_rest_have_none_but_the_shaft() {
        for block in ALL {
            if Machine::of(block).is_some() {
                assert!(block.has_block_entity(), "{block:?}");
            } else {
                // The huge engine's shaft has its entity (it turns), but no machine of its own.
                assert_eq!(
                    block.has_block_entity(),
                    block == Block::CreatedieselgeneratorsPoweredEngineShaft,
                    "{block:?}"
                );
            }
        }
        assert_eq!(Machine::of(Block::Millstone), None);
    }

    #[test]
    fn a_machine_keeps_state_from_placed_to_removed_or_unloaded() {
        let mut d = Diesel::default();
        let at = |i: i32| [i * 20, 64, 0];
        for (i, block) in ALL.into_iter().enumerate() {
            d.placed(at(i as i32), block);
            // The barrel's axis comes from its state (the world's call).
            if block == Block::CreatedieselgeneratorsOilBarrel {
                d.barrels.loaded(at(i as i32), crate::kinetics::Axis::Y);
            }
        }
        for (i, block) in ALL.into_iter().enumerate() {
            // The huge engine's shaft keeps its engines' state (D1).
            assert_eq!(
                d.keeps(at(i as i32)),
                Machine::of(block).is_some()
                    || block == Block::CreatedieselgeneratorsPoweredEngineShaft,
                "{block:?}"
            );
        }
        let engine = at(5);
        d.removed(engine);
        assert!(!d.keeps(engine));
        // The burner at x 60 is in column 3.
        assert!(d.keeps(at(3)));
        d.column_unloaded(3, 0);
        assert!(!d.keeps(at(3)));
        assert!(d.keeps(at(4)));
    }

    /// A spout over a canister: a cycle starts, the canister takes the spout's bucket at tick
    /// 5 of it (15 ticks in), and a full canister starts none.
    #[test]
    fn a_spout_fills_the_canister_two_below_once_a_cycle() {
        let mut d = Diesel::default();
        let spout = [0, 64, 0];
        d.placed([0, 62, 0], Block::CreatedieselgeneratorsCanister);
        let mut fluid = Some((Fluid::Water, 1000));
        let mut processing = -1;
        let mut gave_at = None;
        for t in 1..=40 {
            d.spout(spout, fluid, &mut processing, true);
            if processing >= 0 {
                processing -= 1;
            }
            let given = d.spout(spout, fluid, &mut processing, false);
            if given > 0 {
                fluid = fluid.and_then(|(f, n)| (n > given).then_some((f, n - given)));
                gave_at.get_or_insert((t, given));
            }
        }
        assert_eq!(gave_at, Some((15, 1000)));
        assert_eq!(fluid, None);
        assert_eq!(d.canisters[&[0, 62, 0]].tank, Some((Fluid::Water, 1000)));
        // Full of water: lava starts no cycle; nothing under the spout neither.
        d.canisters.get_mut(&[0, 62, 0]).unwrap().tank = Some((Fluid::Water, 4000));
        let mut processing = -1;
        d.spout(spout, Some((Fluid::Water, 1000)), &mut processing, true);
        assert_eq!(processing, -1);
        d.spout(
            [5, 64, 5],
            Some((Fluid::Water, 1000)),
            &mut processing,
            true,
        );
        assert_eq!(processing, -1);
    }

    #[test]
    fn every_machine_sleeps_until_its_front_gives_it_work() {
        let mut d = Diesel::default();
        let k = crate::kinetics::Kinetics::default();
        let mut unsaved = Vec::new();
        for (i, block) in ALL.into_iter().enumerate() {
            let pos = [i as i32, 64, 0];
            d.placed(pos, block);
            // An engine (D1) and a burner (D3, its block state) look at the world at their first
            // turn.
            let expected =
                Machine::of(block).filter(|m| matches!(m, Machine::Engine | Machine::Burner));
            assert_eq!(
                d.turn(pos, block, true, &k, &mut unsaved),
                expected,
                "{block:?}"
            );
        }
        // No state, no turn.
        assert_eq!(
            d.turn(
                [0, 0, 99],
                Block::CreatedieselgeneratorsDieselEngine,
                true,
                &k,
                &mut unsaved
            ),
            None
        );
    }
}

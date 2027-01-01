//! The distillation tower (`DistillationTankBlockEntity`, `DistillationTankBlock`,
//! `DistillationRecipe`, Copyright (c) 2023 George VI, MIT): crude oil into diesel and gasoline
//! by the `createdieselgenerators:distillation` recipes.
//!
//! - **Levels.** Each level of a tower is a tank one block high and up to 3 wide, formed as
//!   Create's tanks form (`ConnectivityHandler` with `getMaxLength(Y) = 1`): the dimension's
//!   [`Distillation::levels`], a [`Tanks`] with `levels`. Levels stacked with their controllers
//!   one above another and the same width are one tower (`isSameMultiBlock`).
//! - **The still.** The bottom level's controller runs the tower ([`Still`], `tick`): it finds
//!   the recipe its fluid and heat allow (the hottest first), counts its time down while every
//!   output level above takes a portion, and at 0 distils one portion for each heater of the
//!   highest heat under it, each result into the level `i + 1` above. Without fluid or heat it
//!   stops; with an output level full it waits. Kubache: a portion is distilled only when all
//!   its results fit, so nothing is spilled (the original spills what the heaters past the
//!   first do not fit).
//! - **Heat** is read by the glue (`BasinBlockEntity.getHeatLevelOf` under each block of the
//!   bottom level) when the tower forms or loads and when something under it changes
//!   ([`Distillation::heat_checks`]).
//! - **Sleep.** An idle still (no recipe) does nothing until its fluid, its heat or its shape
//!   changes or the recipes are read again; a working one counts down in the engine each tick
//!   (a few lookups) and needs the glue only for its sounds and its clients.

use crate::basin::HeatReq;
use crate::fan::Heat;
use crate::tank::{CAPACITY, Fluid, Ingredient, Multi, SavedTank, Tanks};
use std::collections::HashMap;
use std::sync::RwLock;

/// A `createdieselgenerators:distillation` recipe: one fluid ingredient and its amount, the heat
/// it needs, its time and its fluid results (into the levels above, in order).
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub input: Ingredient,
    pub amount: u32,
    pub heat: HeatReq,
    pub time: i32,
    pub results: Vec<(Fluid, u32)>,
}

/// The recipes, the hottest first (`getMatchingRecipes`' sort, stable as Java's list sort).
static RECIPES: RwLock<Vec<Recipe>> = RwLock::new(Vec::new());

/// `HeatCondition.ordinal()`.
fn rank(h: HeatReq) -> u8 {
    match h {
        HeatReq::None => 0,
        HeatReq::Heated => 1,
        HeatReq::Superheated => 2,
    }
}

/// The recipes of the last data load.
pub fn set_recipes(mut recipes: Vec<Recipe>) {
    recipes.sort_by_key(|r| std::cmp::Reverse(rank(r.heat)));
    if let Ok(mut r) = RECIPES.write() {
        *r = recipes;
    }
}

fn with_recipes<R>(f: impl FnOnce(&[Recipe]) -> R) -> R {
    match RECIPES.read() {
        Ok(r) => f(&r),
        Err(_) => f(&[]),
    }
}

/// The process of a bottom level's controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Still {
    /// `processingTime`: -1 idle.
    pub processing: i32,
    /// `currentRecipe`, by its place in the recipes.
    pub recipe: Option<usize>,
    /// The time of the recipe it started (`getProcessingDuration`), for its gauges.
    pub duration: i32,
    /// `highestHeatLevel` and `numberOfHighestHeat` under the tower.
    pub heat: Heat,
    pub count: u32,
    /// `tanksFull`: an output level had no room for a portion.
    pub full: bool,
}

impl Default for Still {
    fn default() -> Self {
        Still {
            processing: -1,
            recipe: None,
            duration: 0,
            heat: Heat::None,
            count: 0,
            full: false,
        }
    }
}

/// Every distillation tower of a dimension.
#[derive(Clone, Debug, PartialEq)]
pub struct Distillation {
    /// Each level's tank.
    pub levels: Tanks,
    /// Each bottom level's process, by its controller.
    pub stills: HashMap<[i32; 3], Still>,
    /// A tank block's saved state read before its block was registered (`read`).
    pub staged: HashMap<[i32; 3], SavedTank>,
    /// Bottom controllers whose heat the glue reads again (`updateTemperature`).
    pub heat_checks: Vec<[i32; 3]>,
    /// Tower blocks whose `top`, `bottom`, `shape` and texture group the glue sets again
    /// (`updateVerticalMulti`, `setWindows`), with their clients told which level they are of.
    pub states: Vec<[i32; 3]>,
    /// Controllers whose clients must see their level again: its fluid, its process.
    pub views: Vec<[i32; 3]>,
    /// Stills that finished a cycle this tick (the brewing and extinguishing sounds), with their
    /// level's width.
    pub done: Vec<([i32; 3], u8)>,
}

impl Default for Distillation {
    fn default() -> Self {
        Distillation {
            levels: Tanks {
                max_height: 1,
                windowless: true,
                ..Tanks::default()
            },
            stills: HashMap::new(),
            staged: HashMap::new(),
            heat_checks: Vec::new(),
            states: Vec::new(),
            views: Vec::new(),
            done: Vec::new(),
        }
    }
}

/// `isSameMultiBlock` of the levels controlled from `a` (`ma`) and `b` (`mb`): the same one, or
/// one right above the other, as wide.
pub fn same_tower(a: [i32; 3], ma: &Multi, b: [i32; 3], mb: &Multi) -> bool {
    a == b || (a[0] == b[0] && a[2] == b[2] && ma.width == mb.width)
}

impl Distillation {
    /// A tank block found in a loaded column: what it saved, else a level of its own; nothing
    /// forms (`read` without `Uninitialized`). Its tower reads its heat (`initialize`).
    pub fn loaded(&mut self, pos: [i32; 3]) {
        if !self.levels.parts.contains_key(&pos) {
            match self.staged.remove(&pos) {
                Some(saved) => self.levels.restore(pos, saved),
                None => self.levels.load(pos, None),
            }
        }
        self.shape_changed(pos);
    }

    /// `onPlace`: a placed tank block forms a level (`updateConnectivity`); its tower looks at
    /// itself again (`updateVerticalMulti`).
    pub fn placed(&mut self, pos: [i32; 3]) {
        self.levels.place(pos);
        self.shape_changed(pos);
    }

    /// `onRemove`: its level splits (`splitMulti`).
    pub fn removed(&mut self, pos: [i32; 3]) {
        let below = self.levels.controller(pos);
        self.levels.remove(pos);
        self.stills.remove(&pos);
        if let Some(c) = below {
            self.shape_changed(c);
        }
        self.shape_changed([pos[0], pos[1] + 1, pos[2]]);
        self.shape_changed([pos[0], pos[1] - 1, pos[2]]);
    }

    /// Column `(cx, cz)` unloaded.
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        let here = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
        self.levels.unload_column(cx, cz);
        self.stills.retain(|p, _| !here(p));
        self.staged.retain(|p, _| !here(p));
    }

    /// The level at `pos` changed shape or a level near it did (`neighborChanged`,
    /// `updateShape` from below): the bottom of its tower reads its heat again and looks for a
    /// recipe; every block of the tower takes its states again.
    pub fn shape_changed(&mut self, pos: [i32; 3]) {
        let Some(bottom) = self.bottom_of(pos) else {
            return;
        };
        self.heat_checks.push(bottom);
        let mut c = bottom;
        while let Some(m) = self.levels.multis.get(&c).copied() {
            self.states.extend(crate::tank::blocks(c, m.width, 1));
            self.views.push(c);
            let above = [c[0], c[1] + 1, c[2]];
            match self.levels.get(above) {
                Some((a, ma)) if a == above && same_tower(c, &m, a, ma) => c = a,
                _ => break,
            }
        }
    }

    /// The blocks whose states follow their tower, each once: what formed, split or toggled
    /// its windows since the last call, and the towers around it.
    pub fn take_states(&mut self) -> Vec<[i32; 3]> {
        self.levels.cleared.clear();
        for p in std::mem::take(&mut self.levels.touched) {
            self.states.push(p);
            self.views.push(p);
            if self.levels.parts.contains_key(&p) {
                self.shape_changed(p);
            }
        }
        let mut v = std::mem::take(&mut self.states);
        v.sort();
        v.dedup();
        v
    }

    /// The `top`, `bottom` and `shape` of the tower block at `pos` (`getTopConnectivity`,
    /// `getBottomConnectivity`, `setWindows`), and the bottom controller of its tower, which
    /// groups its connected textures (`DistillationTankCTBehavior.connectsTo`).
    pub fn block_state(&self, pos: [i32; 3]) -> Option<(crate::tank::BlockShape, [i32; 3])> {
        let (c, m) = self.levels.get(pos)?;
        let joins = |dy: i32| {
            matches!(self.levels.get([pos[0], pos[1] + dy, pos[2]]),
                Some((o, mo)) if same_tower(c, m, o, mo))
        };
        let shape = crate::tank::BlockShape {
            bottom: !joins(-1),
            top: !joins(1),
            shape: crate::tank::Shape::of(m.window, m.width, pos[0] - c[0], pos[2] - c[2]),
        };
        Some((shape, self.bottom_of(pos)?))
    }

    /// `read` of the tank block at `pos`: before its block is registered it waits for it
    /// ([`Distillation::loaded`]); a block already standing takes what it saved.
    pub fn read(&mut self, pos: [i32; 3], saved: SavedTank) {
        if !self.levels.parts.contains_key(&pos) {
            self.staged.insert(pos, saved);
            return;
        }
        self.levels.take(pos);
        self.levels.restore(pos, saved);
        self.shape_changed(pos);
    }

    /// The controller of the bottom level of the tower the block at `pos` is in.
    pub fn bottom_of(&self, pos: [i32; 3]) -> Option<[i32; 3]> {
        let (mut c, mut m) = self.levels.get(pos).map(|(c, m)| (c, *m))?;
        loop {
            let below = [c[0], c[1] - 1, c[2]];
            match self.levels.get(below) {
                Some((b, mb)) if same_tower(c, &m, b, mb) && b != c => {
                    (c, m) = (b, *mb);
                }
                _ => return Some(c),
            }
        }
    }

    /// `isBottom` of the level controlled from `c`.
    pub fn is_bottom(&self, c: [i32; 3]) -> bool {
        let Some(m) = self.levels.multis.get(&c) else {
            return false;
        };
        !matches!(self.levels.get([c[0], c[1] - 1, c[2]]), Some((b, mb)) if same_tower(c, m, b, mb))
    }

    /// The controller of the output level `i + 1` above the bottom controller `c` when it is of
    /// the same tower (`level.getBlockEntity(getBlockPos().above(i + 1))`).
    fn output(&self, c: [i32; 3], m: &Multi, i: usize) -> Option<[i32; 3]> {
        let at = [c[0], c[1] + i as i32 + 1, c[2]];
        let (o, mo) = self.levels.get(at)?;
        (o == at && same_tower(c, m, o, mo)).then_some(o)
    }

    /// Whether the level controlled from `c` has room for `amount` more.
    fn has_room(&self, c: [i32; 3], amount: u32) -> bool {
        self.levels
            .multis
            .get(&c)
            .is_some_and(|m| m.capacity().saturating_sub(m.tank.amount) >= amount)
    }

    /// The tank the `FLUIDS` handler at `pos` reaches: its level's fluid and capacity.
    pub fn tank(&self, pos: [i32; 3]) -> Option<(Option<(Fluid, u32)>, u32)> {
        let (_, m) = self.levels.get(pos)?;
        Some((m.tank.fluid.map(|f| (f, m.tank.amount)), m.capacity()))
    }

    /// Writes the fluid of the level at `pos` (`onFluidStackChanged`): its clients see it, and a
    /// bottom level holding fluid looks for a recipe.
    pub fn set_tank(&mut self, pos: [i32; 3], fluid: Option<(Fluid, u32)>) {
        let Some((c, m)) = self.levels.get_mut(pos) else {
            return;
        };
        m.tank.fluid = fluid.map(|f| f.0);
        m.tank.amount = fluid.map_or(0, |f| f.1);
        self.fluid_changed(c);
    }

    fn fluid_changed(&mut self, c: [i32; 3]) {
        self.views.push(c);
        let held = self
            .levels
            .multis
            .get(&c)
            .is_some_and(|m| m.tank.amount > 0);
        if held && self.is_bottom(c) {
            self.check_for_recipes(c);
        }
    }

    /// `updateTemperature` with what the glue read under the bottom level controlled from `c`:
    /// the highest heat and how many heaters have it exactly. Its clients are told; it looks
    /// for a recipe when it holds fluid.
    pub fn heat_read(&mut self, c: [i32; 3], heat: Heat, count: u32) {
        if !self.is_bottom(c) {
            return;
        }
        let s = self.stills.entry(c).or_default();
        s.heat = heat;
        s.count = count;
        self.fluid_changed(c);
    }

    /// The recipes were read again: every still finds its recipe anew (`currentRecipe` null),
    /// an idle one with the next heat reading.
    pub fn recipes_changed(&mut self) {
        for (c, s) in self.stills.iter_mut() {
            s.recipe = None;
            self.heat_checks.push(*c);
        }
    }

    /// `getMatchingRecipes().get(0)` for the still at `c`: the first recipe, the hottest first,
    /// its heat met and its ingredient in the tank (`SizedFluidIngredient.test`: enough of it).
    fn matching(&self, c: [i32; 3]) -> Option<usize> {
        let heat = self.stills.get(&c).map_or(Heat::None, |s| s.heat);
        let tank = self.levels.multis.get(&c)?.tank;
        let fluid = tank.fluid?;
        with_recipes(|r| {
            r.iter()
                .position(|r| r.heat.met(heat) && r.input.test(fluid) && tank.amount >= r.amount)
        })
    }

    /// `checkForRecipes`: an idle still starts the recipe it can run.
    fn check_for_recipes(&mut self, c: [i32; 3]) {
        let found = self.matching(c);
        let s = self.stills.entry(c).or_default();
        if s.processing > -1 {
            return;
        }
        s.recipe = found;
        if let Some(i) = found {
            // `startProcessing`.
            s.processing = with_recipes(|r| r.get(i).map_or(0, |r| r.time));
            s.duration = s.processing;
            self.views.push(c);
        }
    }

    /// The tick of the tower block at `pos` (`DistillationTankBlockEntity.tick`): its level forms
    /// when asked to (`updateConnectivity`), and a bottom controller runs its still. Columns
    /// whose levels it changed go to `unsaved`.
    ///
    /// An idle still (no recipe running: `processing < 0`, as Java's `tick` then does nothing
    /// but look again) sleeps with `sleep` (`KUBACHE_SLEEP`): what starts it comes as an event
    /// (`heat_read`, `fluid_changed`, `recipes_changed`, a reload). It still gets the tick that
    /// clears its "full" flag. Returns whether the still took its tick.
    pub fn tick(&mut self, pos: [i32; 3], sleep: bool, unsaved: &mut Vec<(i32, i32)>) -> bool {
        if self
            .levels
            .parts
            .get(&pos)
            .is_some_and(|p| p.update_connectivity)
        {
            self.levels.tick(pos);
            self.shape_changed(pos);
        }
        if !self.levels.multis.contains_key(&pos) {
            return false;
        }
        if !self.is_bottom(pos) {
            if self.stills.remove(&pos).is_some() {
                self.views.push(pos);
            }
            return false;
        }
        let Some(s) = self.stills.get(&pos) else {
            return false;
        };
        if sleep && s.processing < 0 && s.recipe.is_none() && !s.full {
            crate::probe::SLEEP_DIESEL.add(1);
            return false;
        }
        self.step(pos, unsaved);
        true
    }

    /// One tick of the still at `c`, as Java's.
    fn step(&mut self, c: [i32; 3], unsaved: &mut Vec<(i32, i32)>) {
        let Some(m) = self.levels.multis.get(&c).copied() else {
            return;
        };
        let Some(mut s) = self.stills.get(&c).cloned() else {
            return;
        };
        let was_full = s.full;
        s.full = false;
        if s.processing >= 0 && s.recipe.is_none() {
            s.recipe = self.matching(c);
        }
        let recipe = s.recipe.and_then(|i| with_recipes(|r| r.get(i).cloned()));
        if s.processing > -1
            && let Some(r) = &recipe
        {
            let mut can_fill = true;
            for (i, (_, amount)) in r.results.iter().enumerate() {
                let Some(o) = self.output(c, &m, i) else {
                    can_fill = false;
                    break;
                };
                if !self.has_room(o, *amount) {
                    can_fill = false;
                    s.full = true;
                    break;
                }
            }
            if can_fill {
                s.processing -= 1;
            }
            if !(m.tank.amount >= r.amount && r.heat.met(s.heat)) {
                s.recipe = None;
                s.processing = -1;
            }
        }
        let recipe = s.recipe.and_then(|i| with_recipes(|r| r.get(i).cloned()));
        if s.processing == 0
            && let Some(r) = recipe
        {
            self.done.push((c, m.width));
            if r.heat.met(s.heat) {
                for _ in 0..s.count {
                    // Kubache: each heater's portion needs its own room. The original looks for
                    // one portion's room and spills what the other heaters' do not fit.
                    let fits = r.results.iter().enumerate().all(|(i, (_, amount))| {
                        self.output(c, &m, i)
                            .is_some_and(|o| self.has_room(o, *amount))
                    });
                    if !fits {
                        s.full = true;
                        break;
                    }
                    let Some(own) = self.levels.multis.get_mut(&c) else {
                        break;
                    };
                    if own.tank.amount < r.amount {
                        s.full = true;
                        continue;
                    }
                    own.tank.drain_amount(r.amount);
                    unsaved.push((c[0] >> 4, c[2] >> 4));
                    for (i, (fluid, amount)) in r.results.iter().enumerate() {
                        let Some(o) = self.output(c, &m, i) else {
                            break;
                        };
                        if let Some(mo) = self.levels.multis.get_mut(&o) {
                            let capacity = mo.capacity();
                            mo.tank.fill_amount(*fluid, *amount, capacity);
                            self.views.push(o);
                        }
                    }
                }
            }
            s.recipe = None;
            s.processing = -1;
            self.views.push(c);
            self.stills.insert(c, s);
            if self
                .levels
                .multis
                .get(&c)
                .is_some_and(|m| m.tank.amount > 0)
            {
                self.check_for_recipes(c);
            }
            if let Some(s) = self.stills.get(&c)
                && s.full != was_full
            {
                self.views.push(c);
            }
            return;
        }
        if s.full != was_full || (s.processing < 0 && s.recipe.is_none()) {
            self.views.push(c);
        }
        self.stills.insert(c, s);
    }

    /// `toggleWindows` of the level at `pos`: its controller's windows flip.
    pub fn toggle_windows(&mut self, pos: [i32; 3]) -> bool {
        let Some((c, m)) = self.levels.get_mut(pos) else {
            return false;
        };
        m.window = !m.window;
        let (w, h) = (m.width, m.height);
        self.levels.touched.extend(crate::tank::blocks(c, w, h));
        self.views.push(c);
        true
    }

    /// The capacity of a level `width` wide (`getTotalTankSize × getCapacityMultiplier`).
    pub fn capacity(width: u8) -> u32 {
        u32::from(width) * u32::from(width) * CAPACITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tank::FluidTag;

    fn crude() -> Fluid {
        Fluid::Lava
    }

    fn recipes() {
        let tag = Ingredient::Fluid(crude());
        let _ = FluidTag::of;
        set_recipes(vec![
            Recipe {
                id: "a:heated".into(),
                input: tag,
                amount: 100,
                heat: HeatReq::Heated,
                time: 60,
                results: vec![(Fluid::Water, 30), (Fluid::Milk, 70)],
            },
            Recipe {
                id: "a:superheated".into(),
                input: tag,
                amount: 100,
                heat: HeatReq::Superheated,
                time: 40,
                results: vec![(Fluid::Water, 50), (Fluid::Milk, 100)],
            },
        ]);
    }

    /// A tower `width` wide and `height` levels high at the origin, its bottom level holding
    /// `oil` of crude oil, heated `heat` by `count` heaters.
    fn tower(width: i32, height: i32, oil: u32, heat: Heat, count: u32) -> Distillation {
        let mut d = Distillation::default();
        for y in 0..height {
            for x in 0..width {
                for z in 0..width {
                    d.placed([x, y, z]);
                }
            }
        }
        d.set_tank([0, 0, 0], Some((crude(), oil)));
        d.heat_read([0, 0, 0], heat, count);
        d
    }

    fn run(d: &mut Distillation, ticks: u32) {
        run_with(d, ticks, true);
    }

    /// `ticks` ticks of every tower block, `sleep` as the walk's; how many still ticks ran.
    fn run_with(d: &mut Distillation, ticks: u32, sleep: bool) -> u32 {
        let mut unsaved = Vec::new();
        let mut ran = 0;
        for _ in 0..ticks {
            let mut blocks: Vec<_> = d.levels.parts.keys().copied().collect();
            blocks.sort_unstable();
            for p in blocks {
                ran += u32::from(d.tick(p, sleep, &mut unsaved));
            }
        }
        ran
    }

    fn held(d: &Distillation, y: i32) -> u32 {
        d.levels.multis[&[0, y, 0]].tank.amount
    }

    #[test]
    fn the_tests_recipes_and_towers() {
        // One test: the recipes are global.
        recipes();
        // A 1×1×3 tower over a kindled heater: 100 oil, 60 ticks, 30 + 70.
        let mut d = tower(1, 3, 100, Heat::Kindled, 1);
        assert_eq!(d.stills[&[0, 0, 0]].processing, 60);
        run(&mut d, 59);
        assert_eq!((held(&d, 0), held(&d, 1), held(&d, 2)), (100, 0, 0));
        run(&mut d, 1);
        assert_eq!((held(&d, 0), held(&d, 1), held(&d, 2)), (0, 30, 70));
        assert_eq!(d.done.len(), 1);
        // Superheated: 40 ticks, 50 + 100, the hotter recipe first.
        let mut d = tower(1, 3, 100, Heat::Seething, 1);
        run(&mut d, 40);
        assert_eq!((held(&d, 0), held(&d, 1), held(&d, 2)), (0, 50, 100));
        // No heat: nothing starts.
        let mut d = tower(1, 3, 100, Heat::Smouldering, 1);
        assert!(d.stills[&[0, 0, 0]].recipe.is_none());
        run(&mut d, 100);
        assert_eq!(held(&d, 0), 100);
        // 3×3 with nine heaters: nine portions a cycle.
        let mut d = tower(3, 3, 72_000, Heat::Kindled, 9);
        assert_eq!(d.levels.multis[&[0, 0, 0]].width, 3);
        run(&mut d, 60);
        assert_eq!((held(&d, 0), held(&d, 1), held(&d, 2)), (71_100, 270, 630));
        // A full output level: it waits, and goes on once drained.
        let mut d = tower(1, 3, 1000, Heat::Kindled, 1);
        d.set_tank([0, 2, 0], Some((Fluid::Milk, 8000)));
        run(&mut d, 100);
        assert_eq!(held(&d, 0), 1000);
        assert!(d.stills[&[0, 0, 0]].full);
        d.set_tank([0, 2, 0], None);
        run(&mut d, 60);
        assert_eq!((held(&d, 0), held(&d, 1), held(&d, 2)), (900, 30, 70));
        // Nine heaters with room for two portions of the second result: two portions distilled,
        // the rest of the oil stays; nothing is lost (the original spills what does not fit).
        let mut d = tower(3, 3, 72_000, Heat::Kindled, 9);
        d.set_tank([0, 2, 0], Some((Fluid::Milk, 72_000 - 150)));
        run(&mut d, 60);
        assert_eq!(
            (held(&d, 0), held(&d, 1), held(&d, 2)),
            (71_800, 60, 72_000 - 10)
        );
        run(&mut d, 1);
        assert!(d.stills[&[0, 0, 0]].full);
        // Two levels only: the second result has no level, the still waits.
        let mut d = tower(1, 2, 100, Heat::Kindled, 1);
        run(&mut d, 200);
        assert_eq!(held(&d, 0), 100);
        // A level of another width above is another tower.
        let mut d = Distillation::default();
        for p in [[0, 0, 0], [0, 1, 0], [1, 1, 0], [0, 1, 1], [1, 1, 1]] {
            d.placed(p);
        }
        assert_eq!(d.levels.multis[&[0, 1, 0]].width, 2);
        assert!(d.is_bottom([0, 1, 0]));
        assert_eq!(d.bottom_of([1, 1, 1]), Some([0, 1, 0]));

        // Sleep and its wakes: an idle still (no heat) is not stepped; heat, fluid and a
        // reload wake it; a broken tower reads its heat again.
        let mut d = tower(1, 3, 100, Heat::None, 1);
        d.heat_checks.clear();
        let before = d.clone();
        run(&mut d, 200);
        assert_eq!(d.stills, before.stills);
        d.heat_read([0, 0, 0], Heat::Kindled, 1);
        assert_eq!(d.stills[&[0, 0, 0]].processing, 60);
        let mut d = tower(1, 3, 0, Heat::Kindled, 1);
        assert_eq!(d.stills[&[0, 0, 0]].processing, -1);
        d.set_tank([0, 1, 0], Some((crude(), 100)));
        assert_eq!(d.stills[&[0, 0, 0]].processing, -1, "not the bottom level");
        d.set_tank([0, 0, 0], Some((crude(), 100)));
        assert_eq!(d.stills[&[0, 0, 0]].processing, 60);
        d.heat_checks.clear();
        d.recipes_changed();
        assert_eq!(d.heat_checks, vec![[0, 0, 0]]);
        d.heat_checks.clear();
        d.removed([0, 2, 0]);
        assert!(d.heat_checks.contains(&[0, 0, 0]));
        assert!(d.take_states().contains(&[0, 1, 0]));

        // Blocks placed in the controller item's order (y, z, then x inner): one level of each
        // layer, every block in it.
        let mut d = Distillation::default();
        for y in 0..3 {
            for z in 0..3 {
                for x in 0..3 {
                    d.placed([x, y, z]);
                }
            }
        }
        for y in 0..3 {
            assert_eq!(
                d.levels.multis.get(&[0, y, 0]).map(|m| m.width),
                Some(3),
                "{y}"
            );
            for x in 0..3 {
                for z in 0..3 {
                    assert_eq!(
                        d.levels.controller([x, y, z]),
                        Some([0, y, 0]),
                        "{x} {y} {z}"
                    );
                }
            }
        }
        assert_eq!(d.levels.multis.len(), 3, "{:?}", d.levels.multis.keys());

        // Saved and loaded again (blocks in any order, data read before the blocks load): the
        // levels stay apart, a block high, with their fluids; never one Create tank.
        let mut d = tower(3, 3, 5000, Heat::Kindled, 9);
        d.set_tank([0, 2, 0], Some((Fluid::Milk, 700)));
        let mut saved: Vec<_> = d
            .levels
            .parts
            .keys()
            .map(|&p| (p, d.levels.saved(p).unwrap()))
            .collect();
        saved.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
        let mut e = Distillation::default();
        for (p, s) in &saved {
            e.read(*p, s.clone());
        }
        for (p, _) in &saved {
            e.loaded(*p);
        }
        run(&mut e, 1);
        assert_eq!(e.levels.multis.len(), 3);
        for y in 0..3 {
            let m = e.levels.multis[&[0, y, 0]];
            assert_eq!((m.width, m.height), (3, 1), "{y}");
        }
        assert_eq!(e.levels.multis[&[0, 0, 0]].tank.fluid, Some(crude()));
        assert_eq!(e.levels.multis[&[0, 2, 0]].tank.amount, 700);

        // Asleep or not, the same tower tick by tick through every event, and mostly asleep
        // when idle (sim-pipeline §3.1, §3.2).
        let mut on = tower(1, 3, 1000, Heat::Kindled, 1);
        let mut off = on.clone();
        let (mut ran, mut slept) = (0, 0);
        for t in 0..700 {
            for d in [&mut on, &mut off] {
                match t {
                    30 => d.heat_read([0, 0, 0], Heat::None, 0),
                    90 => d.heat_read([0, 0, 0], Heat::Seething, 1),
                    150 => d.set_tank([0, 2, 0], Some((Fluid::Milk, 8000))),
                    300 => d.set_tank([0, 2, 0], None),
                    400 => d.heat_read([0, 0, 0], Heat::None, 0),
                    500 => d.set_tank([0, 0, 0], Some((crude(), 300))),
                    600 => d.heat_read([0, 0, 0], Heat::Kindled, 1),
                    _ => {}
                }
            }
            let r = run_with(&mut on, 1, true);
            run_with(&mut off, 1, false);
            if (400..600).contains(&t) {
                ran += r;
                slept += 1 - r;
            }
            assert_eq!(on.levels.multis, off.levels.multis, "tick {t}");
            assert_eq!(on.stills, off.stills, "tick {t}");
        }
        assert!(slept > ran * 3, "{slept} asleep, {ran} awake");
        assert!(held(&on, 1) > 0 && held(&on, 0) < 300);
    }
}

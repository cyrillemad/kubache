//! Create Ore Excavation's drilling machine (`createoreexcavation:drilling_machine`,
//! `DrillBlockEntity` on `ExcavatingBlockEntity`): turned at medium speed or more, with a drill
//! head in it, over a chunk with an ore vein, it runs the vein's drilling recipe, whose stress it
//! puts on its network, and queues the recipe's rolled outputs for hoppers and funnels to take.
//!
//! The upper centre owns the shaft, queue and head. The other 17 cells point back to it.

use crate::gauge::MEDIUM_SPEED;
use crate::processing::{Output, Rng};
use crate::tank;

/// Cells are numbered x + 3*z + 9*y from the lower north-west corner.
pub const CONTROLLER: u8 = 13;

pub fn cell_at([x, y, z]: [i32; 3], cell: u8) -> [i32; 3] {
    let n = i32::from(cell);
    [x + n % 3 - 1, y + n / 9 - 1, z + n / 3 % 3 - 1]
}

pub fn controller_at(p: [i32; 3], cell: u8) -> [i32; 3] {
    let delta = cell_at([0; 3], cell);
    std::array::from_fn(|i| p[i] - delta[i])
}

pub fn supports(pos: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    (0..9).map(move |cell| {
        let [x, y, z] = cell_at(pos, cell);
        [x, y - 1, z]
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstruction {
    Occupied,
    NoGround,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub pos: [i32; 3],
    pub obstruction: Option<Obstruction>,
}

/// `base` is the lower middle cell chosen by the block item.
pub fn placement(
    [x, y, z]: [i32; 3],
    free: impl Fn([i32; 3]) -> bool,
    solid: impl Fn([i32; 3]) -> bool,
) -> Placement {
    let pos = [x, y + 1, z];
    let obstruction = if !(0..18).all(|i| free(cell_at(pos, i))) {
        Some(Obstruction::Occupied)
    } else if !supports(pos).all(solid) {
        Some(Obstruction::NoGround)
    } else {
        None
    };
    Placement { pos, obstruction }
}

/// `QueueInventory.hasSpace`: at most 16 stacks wait in the queue.
pub const QUEUE: usize = 16;
/// The drill's slots: the queue's 16, then the head's.
pub const SLOTS: usize = QUEUE + 1;
/// The head's slot.
pub const HEAD: usize = QUEUE;
/// `KineticInputBlockEntity.reqStress` before a recipe sets one.
pub const IDLE_STRESS: f32 = 1.0;
/// `ExcavatingBlockEntityImpl.fluidTank`: `new FluidTank(16000)`, any fluid.
pub const TANK: u32 = 16000;

/// A `createoreexcavation:drilling` recipe (`ExcavatingRecipe`, `DrillingRecipe`).
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    /// `veinId`: the vein (its `createoreexcavation:vein` recipe id) it drills.
    pub vein: String,
    /// `drill`: the heads it takes, as items (a tag read into its members); empty takes any head.
    pub drill: Vec<String>,
    pub priority: i32,
    /// `ticks`: the progress a cycle needs, one a tick at medium speed.
    pub ticks: i32,
    /// `stress`: stress impact per RPM while the recipe runs.
    pub stress: f32,
    /// `fluid`: what a cycle drains from the machine's tank.
    pub fluid: Option<(tank::Ingredient, u32)>,
    /// `output`: rolled at the end of each cycle (`ProcessingOutput.rollOutput`).
    pub output: Vec<Output>,
}

impl Recipe {
    /// `getDrill().test(drillStack)`.
    pub fn takes(&self, head: Option<&str>) -> bool {
        head.is_some_and(|h| self.drill.is_empty() || self.drill.iter().any(|d| d == h))
    }
}

/// The drill's own state (`ExcavatingBlockEntity`): the head is in its slots, the queue too.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drill {
    /// `progress`.
    pub progress: f32,
    /// `current`: the recipe it runs, by id.
    pub recipe: Option<String>,
    /// Whether the last check found a vein and a recipe (`state == NO_ERROR`).
    pub ok: bool,
    /// `fluidTank` (the addon's `FLUID_IN` port; the port's one block takes it through its
    /// front: `fluid_handler::answers`).
    pub tank: Option<(tank::Fluid, u32)>,
    /// What it does on its own until something wakes it (S1 sleep, not saved): [`Coast`].
    pub coast: Option<Coast>,
}

/// The turns a drill takes without the glue (SIM-S1 sleep). The glue sets it after a turn of its
/// own ([`coast_after`]) for at most `turns` turns (its vein look comes no later than without
/// it); a change of the drill's slots, a write to its tank it cannot do without, a block change two
/// under it or its shaft turning at another speed wakes it ([`Drill::coast_turn`],
/// [`Drill::set_tank`]). Each coasted turn is the turn `tick` would take: the same `progress`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coast {
    /// Drilling: each turn adds `step`, up to the turn that would end the cycle (`progress` at
    /// `finish`), while its shaft turns at `speed` and its tank keeps at least `need` of its fluid.
    Running {
        step: f32,
        finish: f32,
        speed: f32,
        need: u32,
        turns: u32,
    },
    /// Its recipe runs but drilling waits (a full queue, too slow, short of fluid, no ground, no
    /// vein): its turns change nothing while its shaft turns at `speed`.
    Blocked { speed: f32, turns: u32 },
    /// No vein or recipe: it counts to its next look (`progress > 10`), whatever its speed.
    Waiting { turns: u32 },
}

impl Drill {
    /// One turn without the glue, its shaft turning at `speed`: true when the coast took it, false
    /// (and the coast gone) when the glue must.
    pub fn coast_turn(&mut self, speed: f32) -> bool {
        let progress = self.progress;
        let next = match &mut self.coast {
            Some(Coast::Running {
                step,
                finish,
                speed: s,
                turns,
                ..
            }) if *turns > 0 && *s == speed && progress + *step < *finish => {
                *turns -= 1;
                progress + *step
            }
            Some(Coast::Blocked { speed: s, turns }) if *turns > 0 && *s == speed => {
                *turns -= 1;
                progress
            }
            Some(Coast::Waiting { turns }) if *turns > 0 && progress <= 10.0 => {
                *turns -= 1;
                progress + 1.0
            }
            _ => {
                self.coast = None;
                return false;
            }
        };
        self.progress = next;
        true
    }

    /// A write to its tank from outside (a pipe filling or draining it): a drill drilling keeps
    /// coasting while its tank still holds what its recipe needs; a waiting one looks again.
    pub fn set_tank(&mut self, tank: Option<(tank::Fluid, u32)>) {
        let keeps = match self.coast {
            Some(Coast::Running { need, .. }) => {
                need == 0
                    || tank
                        .is_some_and(|(f, n)| self.tank.is_some_and(|(g, _)| g == f) && n >= need)
            }
            Some(Coast::Blocked { .. }) => tank == self.tank,
            Some(Coast::Waiting { .. }) | None => true,
        };
        if !keeps {
            self.coast = None;
        }
        self.tank = tank;
    }
}

/// The coast after a turn the glue took with `cx`, in which no cycle ended, its shaft carrying
/// `stress` from now on, for at most `turns` turns: what its next turns are while `cx` holds. None
/// while the next turn sets another stress (a vein just found: `tick` waits a turn for it).
pub fn coast_after(
    drill: &Drill,
    recipes: &[Recipe],
    cx: &Context<'_>,
    stress_now: f32,
    turns: u32,
) -> Option<Coast> {
    if turns == 0 {
        return None;
    }
    let current = drill
        .recipe
        .as_deref()
        .and_then(|id| recipes.iter().find(|r| r.id == id));
    if stress(current.filter(|_| drill.ok)) != stress_now {
        return None;
    }
    match current {
        Some(r) if drill.ok => {
            // A head its recipe does not take: it looks for another recipe every turn.
            if !r.takes(cx.head) {
                return None;
            }
            // `tick`'s conditions (its stress is the recipe's: checked above).
            let runs = cx.vein.is_some()
                && cx.queue_space
                && (cx.fluid)(r)
                && cx.speed.abs() >= MEDIUM_SPEED
                && cx.ground;
            Some(if runs {
                Coast::Running {
                    step: cx.speed.abs() / MEDIUM_SPEED,
                    finish: r.ticks as f32,
                    speed: cx.speed,
                    need: r.fluid.map_or(0, |(_, n)| n),
                    turns,
                }
            } else {
                Coast::Blocked {
                    speed: cx.speed,
                    turns,
                }
            })
        }
        _ => Some(Coast::Waiting { turns }),
    }
}

/// What the drill's surroundings are this tick, read by the glue.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    /// The speed its shaft turns at; 0 when overstressed (`KineticInputBlockEntity.getRotationSpeed`).
    pub speed: f32,
    /// The vein of the drill's chunk, by its recipe id.
    pub vein: Option<&'a str>,
    /// The head in its slot.
    pub head: Option<&'a str>,
    /// Whether the queue has a free slot (`QueueInventory.hasSpace`).
    pub queue_space: bool,
    /// Whether the block under the machine is a full block (`isCollisionShapeFullBlock`).
    pub ground: bool,
    /// Whether the tank holds the recipe's fluid (`fluidTank.getFluidAmount() >= getRequiredAmount()`).
    pub fluid: &'a dyn Fn(&Recipe) -> bool,
}

/// What a tick asks the glue to do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// The stress impact per RPM the shaft should have, when it changes (`kinetic.setStress`).
    pub stress: Option<f32>,
    /// A cycle finished: its outputs, to queue, and the fluid to drain; the vein loses one.
    pub finished: Option<Finished>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub outputs: Vec<(String, u8)>,
    pub drain: Option<(tank::Ingredient, u32)>,
}

/// `updateRecipe`: of the vein's recipes sorted by priority, the last that takes the head, else
/// the first (whose stress the machine shows while it waits for the right head).
pub fn find<'a>(recipes: &'a [Recipe], vein: &str, head: Option<&str>) -> Option<&'a Recipe> {
    let mut of_vein: Vec<&Recipe> = recipes.iter().filter(|r| r.vein == vein).collect();
    of_vein.sort_by_key(|r| r.priority);
    of_vein
        .iter()
        .rev()
        .find(|r| r.takes(head))
        .or(of_vein.first())
        .copied()
}

/// The stress the shaft carries for `recipe`.
pub fn stress(recipe: Option<&Recipe>) -> f32 {
    recipe.map_or(IDLE_STRESS, |r| r.stress)
}

/// `ExcavatingBlockEntity.tick` on the server. `current` is the recipe `drill.recipe` names
/// (looked up by the glue), `stress_now` the impact its shaft has.
pub fn tick(
    drill: &mut Drill,
    recipes: &[Recipe],
    cx: &Context<'_>,
    stress_now: f32,
    rng: &mut Rng,
) -> Step {
    let mut step = Step::default();
    let current = drill
        .recipe
        .as_deref()
        .and_then(|id| recipes.iter().find(|r| r.id == id));
    let want = stress(current.filter(|_| drill.ok));
    if want != stress_now {
        step.stress = Some(want);
    }
    match current {
        Some(r) if drill.ok => {
            let takes = r.takes(cx.head);
            // `data.canExtract()`: a vein under it, not run dry (the glue gives none then).
            if cx.vein.is_some()
                && cx.queue_space
                && (cx.fluid)(r)
                && cx.speed.abs() >= MEDIUM_SPEED
                && takes
                && cx.ground
                // `KineticInputBlockEntity.getRotationSpeed`: 0 until the network carries the
                // stress just set.
                && stress_now == r.stress
            {
                drill.progress += cx.speed.abs() / MEDIUM_SPEED;
                if drill.progress >= r.ticks as f32 {
                    update_state(drill, recipes, cx);
                    if drill.ok && drill.recipe.as_deref() == Some(r.id.as_str()) {
                        step.finished = Some(Finished {
                            outputs: roll(&r.output, rng),
                            drain: r.fluid,
                        });
                    }
                    drill.progress = 0.0;
                }
            } else if !takes {
                let old = drill.recipe.clone();
                update_recipe(drill, recipes, cx);
                if old != drill.recipe {
                    drill.progress = 0.0;
                }
            }
        }
        _ if drill.progress > 10.0 => {
            drill.progress = 0.0;
            update_state(drill, recipes, cx);
        }
        _ => drill.progress += 1.0,
    }
    step
}

/// `updateRecipe`: the recipe for the chunk's vein and the head.
fn update_recipe(drill: &mut Drill, recipes: &[Recipe], cx: &Context<'_>) {
    drill.recipe = cx
        .vein
        .and_then(|v| find(recipes, v, cx.head))
        .map(|r| r.id.clone());
}

/// `updateState`: a vein and a recipe for it, or an error (`NO_ERROR` or not).
fn update_state(drill: &mut Drill, recipes: &[Recipe], cx: &Context<'_>) {
    update_recipe(drill, recipes, cx);
    drill.ok = drill.recipe.is_some();
}

/// `ProcessingOutput.rollOutput` of each output: its count, kept whole when the roll is within
/// its chance, else nothing.
fn roll(outputs: &[Output], rng: &mut Rng) -> Vec<(String, u8)> {
    outputs
        .iter()
        .filter(|o| o.chance >= 1.0 || rng.next_float() < o.chance)
        .filter(|o| o.count > 0)
        .map(|o| (o.item.clone(), o.count))
        .collect()
}

/// `QueueInventory.add`: the outputs into the queue's slots, each into a slot of its own kind
/// with room (as the queue's stacks merge when taken) or a free one. What does not fit is lost,
/// as the addon's queue grows past 16 only by the one cycle that filled it.
pub fn enqueue(
    queue: &mut [Option<(String, u8)>],
    outputs: &[(String, u8)],
    limit: impl Fn(&str) -> u8,
) {
    for (item, n) in outputs {
        let mut left = *n;
        let max = limit(item);
        for slot in queue.iter_mut() {
            if left == 0 {
                break;
            }
            match slot {
                Some((i, c)) if i == item && *c < max => {
                    let put = left.min(max - *c);
                    *c += put;
                    left -= put;
                }
                None => {
                    let put = left.min(max);
                    *slot = Some((item.clone(), put));
                    left -= put;
                }
                _ => {}
            }
        }
    }
}

/// `QueueInventory.hasSpace`: a free slot in the queue.
pub fn has_space(queue: &[Option<(String, u8)>]) -> bool {
    queue.iter().any(Option::is_none)
}

/// `ExcavatingBlockEntityImpl.canExtract`'s fluid half: the recipe needs none, or the machine's
/// tank holds its fluid (`getDrillingFluid().test`), at least its amount (`getRequiredAmount`).
pub fn has_fluid(held: Option<(tank::Fluid, u32)>, recipe: &Recipe) -> bool {
    let Some((need, amount)) = recipe.fluid else {
        return true;
    };
    held.is_some_and(|(f, n)| need.test(f) && n >= amount)
}

/// `ExcavatingBlockEntityImpl.onFinished`: `fluidTank.drain(getRequiredAmount())` for a cycle
/// that needed `drain` (a plain `FluidTank.drain` by amount, of whatever it holds).
pub fn drain_cycle(held: &mut Option<(tank::Fluid, u32)>, drain: Option<(tank::Ingredient, u32)>) {
    let Some((_, amount)) = drain else {
        return;
    };
    if let Some((f, n)) = *held {
        *held = (n > amount).then_some((f, n - amount));
    }
}

// ---- what the goggles show ----

/// `ExcavatingBlockEntity.ExcavatorState`, in its order (the client packet's `state` byte).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    NoError,
    NoVein,
    VeinEmpty,
    /// `OreData.canExtract` over `Config.maxExtractorsPerVein`: the port has no such cap.
    TooManyExcavators,
    NoRecipe,
}

impl State {
    const ALL: [State; 5] = [
        State::NoError,
        State::NoVein,
        State::VeinEmpty,
        State::TooManyExcavators,
        State::NoRecipe,
    ];

    /// Its ordinal.
    pub fn byte(self) -> i8 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as i8
    }

    /// The state of ordinal `b`; `NoError` for one it does not know.
    pub fn of_byte(b: i8) -> State {
        usize::try_from(b)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
            .unwrap_or_default()
    }

    /// `"info.coe.drill.err_" + name().toLowerCase()` and its en_us text; none without an error.
    pub fn error(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            State::NoError => return None,
            State::NoVein => ("info.coe.drill.err_no_vein", "No vein to excavate"),
            State::VeinEmpty => ("info.coe.drill.err_vein_empty", "The vein is depleted"),
            State::TooManyExcavators => (
                "info.coe.drill.err_too_many_excavators",
                "Too many vein extractors",
            ),
            State::NoRecipe => (
                "info.coe.drill.err_no_recipe",
                "Couldn't find a valid recipe for this vein",
            ),
        })
    }
}

/// `updateState` for the goggles: no vein under the drill, a vein run dry (`getResourcesRemaining`
/// is -1), no recipe for the vein, else none.
pub fn state(left: Option<crate::ore_veins::Left>, has_recipe: bool) -> State {
    use crate::ore_veins::Left;
    match left {
        None => State::NoVein,
        Some(Left::Depleted) => State::VeinEmpty,
        Some(_) if !has_recipe => State::NoRecipe,
        Some(_) => State::NoError,
    }
}

/// `getResourcesRemaining` as the client packet's `resRem` carries it: 0 for a vein that never
/// runs out, -1 for one run dry, else the cycles left.
pub fn remaining(left: crate::ore_veins::Left) -> i64 {
    use crate::ore_veins::Left;
    match left {
        Left::Infinite => 0,
        Left::Depleted => -1,
        Left::Some(n) => i64::try_from(n).unwrap_or(i64::MAX),
    }
}

/// Ticks between two updates of what the goggles show (`SmartBlockEntity.lazyTickRate`).
pub const SHOW_TURNS: i64 = 20;

/// The drill at `pos` updates what its goggles show at game time `now` (`lazyTick`'s
/// `notifyUpdate`, spread over the drills).
pub fn show_turn(now: i64, pos: [i32; 3]) -> bool {
    (now + i64::from(pos[0] ^ pos[2])).rem_euclid(SHOW_TURNS) == 0
}

/// What the drill shows its clients (`ExcavatingBlockEntity`'s client packet: `veinId`, `resRem`,
/// `progress`, `currentRecipeId`, `drill`, `state`, `hasRot`; the Impl's tank).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub state: State,
    /// The vein of its chunk, by its name's translation key (`VeinRecipe.getName`).
    pub vein: Option<String>,
    /// `resRem`, as [`remaining`] gives it.
    pub left: i64,
    /// The recipe it runs: its progress, and the ticks a cycle takes (`getTicks`).
    pub progress: Option<(f32, i32)>,
    /// The head in its slot, by item id.
    pub head: Option<String>,
    /// The recipe does not take the head (`getDrill().test(drillStack)`).
    pub bad_drill: bool,
    /// The recipe needs a fluid the tank lacks, or lacks enough of.
    pub no_fluid: bool,
    /// `hasRot`: it turns at medium speed or more.
    pub turning: bool,
    /// The block under the machine is a full block.
    pub ground: bool,
    /// `fluidTank`.
    pub tank: Option<(tank::Fluid, u32)>,
}

/// `NumberFormatter.formatNumber`: at most four characters, the rest in K, M, G, T, P or E with
/// one decimal rounded down (`18000` is `18K`, `1234567` is `1.2M`).
pub fn format_number(n: u64) -> String {
    const POSTFIXES: [char; 6] = ['K', 'M', 'G', 'T', 'P', 'E'];
    let text = n.to_string();
    if text.len() <= 4 {
        return text;
    }
    let (mut n, mut before, mut len, mut postfix) = (n, n, text.len(), None);
    let mut i = 0;
    while len > 4 {
        before = n;
        n /= 1000;
        postfix = POSTFIXES.get(i).copied();
        i += 1;
        len = n.to_string().len() + 1;
    }
    let postfix = postfix.map(String::from).unwrap_or_default();
    // `DecimalFormat(".#")`, `RoundingMode.DOWN`, of `before / 1000`.
    let tenths = before / 100;
    let decimal = match tenths % 10 {
        0 => format!("{}{postfix}", tenths / 10),
        d => format!("{}.{d}{postfix}", tenths / 10),
    };
    if decimal.len() <= 4 {
        decimal
    } else {
        format!("{n}{postfix}")
    }
}

/// ChatFormatting GOLD.
const GOLD: u32 = 0xFFAA00;
/// Unstyled text in a tooltip.
const PLAIN: u32 = 0xFFFFFF;

/// `ClientUtil.makeProgressBar`: 30 bars (60 pixels of `|`, two pixels each), the done part grey,
/// the rest dark grey.
pub fn progress_bar(done: f32) -> crate::gauge::Line {
    const BARS: i32 = 30;
    let filled = ((done * BARS as f32) as i32).clamp(0, BARS);
    let mut bar = vec![("|".repeat(filled as usize), 0xAAAAAA)];
    if done < 1.0 {
        bar.push(("|".repeat((BARS - filled) as usize), 0x555555));
    }
    bar
}

/// Fills `%s` and `%1$s` in a translated text.
fn fill(text: &str, arg: &str) -> String {
    text.replacen("%1$s", arg, 1).replacen("%s", arg, 1)
}

/// `ExcavatingBlockEntityImpl.addToGoggleTooltip` after the kinetic lines: the vein, the speed
/// it lacks, the head, the ground, the recipe's progress, what is left of the vein, the head or
/// fluid the recipe wants, the error, then the tank, in the client's language. `hint` cuts Create's `not_fast_enough` hint into lines.
pub fn goggle_lines(
    s: &Shown,
    lang: &dyn crate::goggles::Lang,
    hint: &dyn Fn(&str) -> Vec<crate::gauge::Line>,
) -> Vec<crate::gauge::Line> {
    use crate::gauge::goggles;
    let tr = |key: &str, english: &str| lang.tr(key, english);
    let plain = |key: &str, english: &str| goggles(0, vec![(tr(key, english), PLAIN)]);
    let with = |key: &str, english: &str, arg: &str| {
        goggles(0, vec![(fill(&tr(key, english), arg), PLAIN)])
    };
    let mut lines = Vec::new();
    let vein = match &s.vein {
        Some(key) => tr(key, key),
        None => tr("chat.coe.veinFinder.nothing", "Nothing"),
    };
    lines.push(with(
        "chat.coe.veinFinder.found",
        "Found in Chunk: %s",
        &vein,
    ));
    if !s.turning {
        lines.push(goggles(
            0,
            vec![(
                tr("create.tooltip.speedRequirement", "Speed Requirement:"),
                GOLD,
            )],
        ));
        let name = tr(
            "block.createoreexcavation.drilling_machine",
            "Drilling Machine",
        );
        lines.extend(hint(&crate::goggles::not_fast_enough(&name, lang)));
    }
    match &s.head {
        None => lines.push(plain(
            "info.coe.drill.noDrill",
            "The machine needs drill item",
        )),
        Some(item) => {
            let (ns, path) = item.split_once(':').unwrap_or(("minecraft", item));
            let name = tr(&format!("item.{ns}.{path}"), path);
            lines.push(with(
                "info.coe.drill.installed",
                "Installed drill: %s",
                &name,
            ));
        }
    }
    if !s.ground {
        lines.push(plain(
            "info.coe.drill.noGround",
            "The machine must be on solid ground",
        ));
    }
    if let Some((progress, ticks)) = s.progress {
        let mut line = goggles(
            0,
            vec![(
                format!("{}: [", tr("info.coe.drill.progress", "Progress")),
                PLAIN,
            )],
        );
        line.extend(progress_bar(progress.floor() / ticks.max(1) as f32));
        line.push(("]".into(), PLAIN));
        lines.push(line);
        // The addon shows any `resRem` but 0 (so -1 for a vein run dry); the port leaves that to
        // the error line below.
        if s.left > 0 {
            lines.push(with(
                "info.coe.drill.resourceRemaining",
                "Resource remaining: %s",
                &format_number(s.left as u64),
            ));
        }
        if s.bad_drill {
            lines.push(plain("info.coe.drill.badDrill", "Drill not compatible"));
        }
        if s.no_fluid {
            lines.push(plain(
                "info.coe.drill.noFluid",
                "The machine needs drilling fluid",
            ));
        }
    }
    if let Some((key, english)) = s.state.error() {
        lines.push(plain(key, english));
    }
    lines.push(plain("info.coe.drill.fluidInfo", "Drilling Fluid:"));
    let (fluid, amount) = s.tank.map_or((None, 0), |(f, n)| (Some(f), n));
    lines.extend(tank::tooltip(tank::Tank { fluid, amount }, TANK, lang));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iron() -> Recipe {
        Recipe {
            id: "createoreexcavation:drilling/iron".into(),
            vein: "createoreexcavation:ore_vein_type/iron".into(),
            drill: vec![
                "createoreexcavation:drill".into(),
                "createoreexcavation:diamond_drill".into(),
                "createoreexcavation:netherite_drill".into(),
            ],
            priority: 0,
            ticks: 600,
            stress: 256.0,
            fluid: None,
            output: vec![Output {
                item: "minecraft:raw_iron".into(),
                count: 1,
                chance: 1.0,
            }],
        }
    }

    fn cx<'a>(speed: f32, head: Option<&'a str>, ok: &'a dyn Fn(&Recipe) -> bool) -> Context<'a> {
        Context {
            speed,
            vein: Some("createoreexcavation:ore_vein_type/iron"),
            head,
            queue_space: true,
            ground: true,
            fluid: ok,
        }
    }

    /// Runs the drill until it finishes a cycle or `max` ticks pass, carrying the stress it sets;
    /// the ticks it took.
    fn run(
        d: &mut Drill,
        recipes: &[Recipe],
        c: &Context<'_>,
        max: u32,
    ) -> Option<(u32, Finished)> {
        let mut stress = IDLE_STRESS;
        let mut rng = Rng::new(7);
        for t in 1..=max {
            let s = tick(d, recipes, c, stress, &mut rng);
            if let Some(n) = s.stress {
                stress = n;
            }
            if let Some(f) = s.finished {
                return Some((t, f));
            }
        }
        None
    }

    #[test]
    fn finds_its_vein_and_drills_a_cycle_at_medium_speed() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let mut d = Drill::default();
        let (ticks, f) = run(
            &mut d,
            &recipes,
            &cx(32.0, Some("createoreexcavation:drill"), &yes),
            2000,
        )
        .unwrap();
        assert_eq!(f.outputs, vec![("minecraft:raw_iron".to_owned(), 1)]);
        // 11 ticks to find the vein, one to carry the stress, then 600 / (32 / 30) ≈ 563.
        assert!((560..=580).contains(&ticks), "{ticks}");
        assert!(d.ok);
    }

    #[test]
    fn below_medium_speed_or_without_a_head_nothing_comes() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let mut d = Drill::default();
        assert!(
            run(
                &mut d,
                &recipes,
                &cx(16.0, Some("createoreexcavation:drill"), &yes),
                3000
            )
            .is_none()
        );
        let mut d = Drill::default();
        assert!(run(&mut d, &recipes, &cx(64.0, None, &yes), 3000).is_none());
        // Without a head it still shows the vein's stress, waiting.
        assert_eq!(
            d.recipe.as_deref(),
            Some("createoreexcavation:drilling/iron")
        );
    }

    #[test]
    fn stress_follows_the_recipe() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let mut d = Drill::default();
        let c = cx(32.0, Some("createoreexcavation:drill"), &yes);
        let mut rng = Rng::new(1);
        let mut set = None;
        for _ in 0..20 {
            if let Some(s) = tick(&mut d, &recipes, &c, IDLE_STRESS, &mut rng).stress {
                set = Some(s);
            }
        }
        assert_eq!(set, Some(256.0));
        // The vein gone or run dry mid-cycle (`canExtract` false): it waits, stress and progress
        // kept, until a cycle's end looks again.
        let none = Context { vein: None, ..c };
        let p = d.progress;
        let s = tick(&mut d, &recipes, &none, 256.0, &mut rng);
        assert!(s.stress.is_none() && s.finished.is_none());
        assert_eq!(d.progress, p);
        assert!(d.ok);
    }

    #[test]
    fn a_recipe_needing_fluid_waits_for_it() {
        let mut r = iron();
        r.fluid = Some((tank::Ingredient::Fluid(tank::Fluid::Lava), 1000));
        let recipes = [r];
        let no = |r: &Recipe| r.fluid.is_none();
        let mut d = Drill::default();
        assert!(
            run(
                &mut d,
                &recipes,
                &cx(256.0, Some("createoreexcavation:drill"), &no),
                3000
            )
            .is_none()
        );
    }

    #[test]
    fn prefers_the_recipe_taking_the_head() {
        let mut netherite = iron();
        netherite.id = "b".into();
        netherite.drill = vec!["createoreexcavation:netherite_drill".into()];
        netherite.priority = -1;
        let mut plain = iron();
        plain.id = "a".into();
        plain.drill = vec!["createoreexcavation:drill".into()];
        let recipes = [netherite, plain];
        let vein = "createoreexcavation:ore_vein_type/iron";
        assert_eq!(
            find(&recipes, vein, Some("createoreexcavation:netherite_drill"))
                .unwrap()
                .id,
            "b"
        );
        assert_eq!(
            find(&recipes, vein, Some("createoreexcavation:drill"))
                .unwrap()
                .id,
            "a"
        );
        // No head: the lowest priority's.
        assert_eq!(find(&recipes, vein, None).unwrap().id, "b");
        assert!(find(&recipes, "x", None).is_none());
    }

    #[test]
    fn the_queue_stacks_and_fills() {
        let mut q: Vec<Option<(String, u8)>> = vec![None; QUEUE];
        for _ in 0..70 {
            enqueue(&mut q, &[("minecraft:raw_iron".into(), 1)], |_| 64);
        }
        assert_eq!(q[0], Some(("minecraft:raw_iron".into(), 64)));
        assert_eq!(q[1], Some(("minecraft:raw_iron".into(), 6)));
        assert!(has_space(&q));
        for _ in 0..(64 * 15) {
            enqueue(&mut q, &[("minecraft:raw_iron".into(), 1)], |_| 64);
        }
        assert!(!has_space(&q));
    }

    #[test]
    fn the_tank_must_hold_the_recipe_s_fluid_and_amount_and_a_cycle_drains_it() {
        let lava = tank::Fluid::Lava;
        let mut r = iron();
        assert!(has_fluid(None, &r));
        r.fluid = Some((tank::Ingredient::Fluid(lava), 1000));
        assert!(!has_fluid(None, &r));
        assert!(!has_fluid(Some((lava, 999)), &r));
        assert!(!has_fluid(Some((tank::Fluid::Water, 5000)), &r));
        assert!(has_fluid(Some((lava, 1000)), &r));
        let mut held = Some((lava, 2500));
        drain_cycle(&mut held, r.fluid);
        assert_eq!(held, Some((lava, 1500)));
        drain_cycle(&mut held, None);
        assert_eq!(held, Some((lava, 1500)));
        drain_cycle(&mut held, Some((tank::Ingredient::Fluid(lava), 1500)));
        assert_eq!(held, None);
    }

    #[test]
    fn fluid_in_the_tank_runs_the_cycle() {
        let mut r = iron();
        r.fluid = Some((tank::Ingredient::Fluid(tank::Fluid::Lava), 1000));
        let recipes = [r];
        let yes = |r: &Recipe| r.fluid.is_some();
        let mut d = Drill::default();
        let (ticks, f) = run(
            &mut d,
            &recipes,
            &cx(256.0, Some("createoreexcavation:drill"), &yes),
            3000,
        )
        .unwrap();
        assert_eq!(f.outputs, vec![("minecraft:raw_iron".to_owned(), 1)]);
        // The cycle drained what it asked for.
        assert_eq!(
            f.drain,
            Some((tank::Ingredient::Fluid(tank::Fluid::Lava), 1000))
        );
        assert!(d.ok);
        // 12 ticks to find the vein and carry the stress, then 600 / (256 / 30) ≈ 71.
        assert!((70..=95).contains(&ticks), "{ticks}");
    }

    #[test]
    fn a_drop_below_medium_speed_keeps_progress_and_resumes() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let head = Some("createoreexcavation:drill");
        let fast = cx(32.0, head, &yes);
        let mut d = Drill::default();
        // Progress builds at medium speed.
        assert!(run(&mut d, &recipes, &fast, 100).is_none());
        let p = d.progress;
        assert!(p > 0.0);
        // The shaft slows below medium: the cycle pauses, its progress waits.
        let mut rng = Rng::new(3);
        for _ in 0..50 {
            let s = tick(&mut d, &recipes, &cx(16.0, head, &yes), 256.0, &mut rng);
            assert!(s.stress.is_none() && s.finished.is_none());
        }
        assert_eq!(d.progress, p);
        // Medium speed again: it picks up where it left off and finishes.
        let (ticks, f) = run(&mut d, &recipes, &fast, 2000).unwrap();
        assert_eq!(f.outputs, vec![("minecraft:raw_iron".to_owned(), 1)]);
        // Fewer ticks than a fresh drill needs from zero.
        let mut fresh = Drill::default();
        let (fresh_ticks, _) = run(&mut fresh, &recipes, &fast, 2000).unwrap();
        assert!(ticks < fresh_ticks, "{ticks} vs {fresh_ticks}");
    }

    #[test]
    fn a_full_queue_stops_progress() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let head = Some("createoreexcavation:drill");
        let full = Context {
            queue_space: false,
            ..cx(32.0, head, &yes)
        };
        // Drilled into a full queue: nothing ever comes.
        let mut d = Drill::default();
        assert!(run(&mut d, &recipes, &full, 3000).is_none());
        assert_eq!(d.progress, 0.0);
        // Mid-cycle: the progress it had waits there.
        let mut d = Drill::default();
        assert!(run(&mut d, &recipes, &cx(32.0, head, &yes), 100).is_none());
        let p = d.progress;
        assert!(p > 0.0);
        let mut rng = Rng::new(5);
        for _ in 0..50 {
            let s = tick(&mut d, &recipes, &full, 256.0, &mut rng);
            assert!(s.stress.is_none() && s.finished.is_none());
        }
        assert_eq!(d.progress, p);
    }

    /// The glue's turn and then the coast while it lasts, as the walk with sleep runs a drill:
    /// what each tick left (progress, a cycle's end) and how many ticks the glue took.
    fn coasted(
        d: &mut Drill,
        recipes: &[Recipe],
        c: &Context<'_>,
        ticks: u32,
        budget: u32,
    ) -> (Vec<(f32, bool)>, u32) {
        let mut stress = IDLE_STRESS;
        let mut rng = Rng::new(7);
        let (mut seen, mut glue) = (Vec::new(), 0);
        for _ in 0..ticks {
            if d.coast_turn(c.speed) {
                seen.push((d.progress, false));
                continue;
            }
            glue += 1;
            let s = tick(d, recipes, c, stress, &mut rng);
            if let Some(n) = s.stress {
                stress = n;
            }
            if s.stress.is_none() && s.finished.is_none() {
                d.coast = coast_after(d, recipes, c, stress, budget);
            }
            seen.push((d.progress, s.finished.is_some()));
        }
        (seen, glue)
    }

    fn plain(d: &mut Drill, recipes: &[Recipe], c: &Context<'_>, ticks: u32) -> Vec<(f32, bool)> {
        let mut stress = IDLE_STRESS;
        let mut rng = Rng::new(7);
        (0..ticks)
            .map(|_| {
                let s = tick(d, recipes, c, stress, &mut rng);
                if let Some(n) = s.stress {
                    stress = n;
                }
                (d.progress, s.finished.is_some())
            })
            .collect()
    }

    /// S1: a drill coasting between the glue's turns leaves every tick as `tick` would, drilling,
    /// blocked or waiting for a vein, and the glue takes few of its turns.
    #[test]
    fn a_coasting_drill_ticks_as_the_plain_one() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let head = Some("createoreexcavation:drill");
        for c in [
            cx(32.0, head, &yes),
            cx(256.0, head, &yes),
            cx(-48.0, head, &yes),
            cx(16.0, head, &yes),
            Context {
                queue_space: false,
                ..cx(32.0, head, &yes)
            },
            Context {
                vein: None,
                ..cx(32.0, head, &yes)
            },
            cx(32.0, None, &yes),
        ] {
            let (mut a, mut b) = (Drill::default(), Drill::default());
            let (seen, glue) = coasted(&mut a, &recipes, &c, 3000, 100);
            assert_eq!(seen, plain(&mut b, &recipes, &c, 3000), "speed {}", c.speed);
            assert_eq!((a.progress, a.ok, &a.recipe), (b.progress, b.ok, &b.recipe));
            // A head the recipe does not take looks every turn, a drill without a vein every 11
            // (`progress > 10`); otherwise the glue's turns are a cycle's ends, a look every 100
            // turns and the few around them.
            if c.head.is_some() && c.vein.is_some() {
                assert!(glue < 120, "speed {} glue {glue}", c.speed);
            }
        }
    }

    /// S1: what wakes a coasting drill.
    #[test]
    fn a_coasting_drill_wakes_on_speed_tank_and_budget() {
        let mut r = iron();
        r.fluid = Some((tank::Ingredient::Fluid(tank::Fluid::Lava), 1000));
        let recipes = [r];
        let yes = |_: &Recipe| true;
        let c = cx(32.0, Some("createoreexcavation:drill"), &yes);
        let lava = tank::Fluid::Lava;
        let mut d = Drill {
            tank: Some((lava, 3000)),
            ..Drill::default()
        };
        coasted(&mut d, &recipes, &c, 20, 100);
        assert!(
            matches!(d.coast, Some(Coast::Running { .. })),
            "{:?}",
            d.coast
        );
        // A pipe adding lava, or taking some while 1000 mB stay: it keeps drilling alone.
        d.set_tank(Some((lava, 4000)));
        d.set_tank(Some((lava, 1000)));
        assert!(d.coast.is_some());
        // Below what a cycle needs: the glue looks.
        d.set_tank(Some((lava, 999)));
        assert!(d.coast.is_none());
        // Another speed: the glue looks.
        d.coast = coast_after(&d, &recipes, &c, 256.0, 100);
        assert!(d.coast.is_some());
        assert!(!d.coast_turn(48.0));
        assert!(d.coast.is_none());
        // The budget runs out: the glue looks.
        d.coast = coast_after(&d, &recipes, &c, 256.0, 2);
        assert!(d.coast_turn(32.0) && d.coast_turn(32.0));
        assert!(!d.coast_turn(32.0));
        // Blocked: any write to the tank wakes it (it may now hold enough).
        d.coast = Some(Coast::Blocked {
            speed: 32.0,
            turns: 100,
        });
        d.set_tank(Some((lava, 999)));
        assert!(d.coast.is_some());
        d.set_tank(Some((lava, 1500)));
        assert!(d.coast.is_none());
    }

    #[test]
    fn roll_keeps_chance_one_whole_and_drops_chance_zero() {
        let outputs = vec![
            Output {
                item: "minecraft:raw_iron".into(),
                count: 3,
                chance: 1.0,
            },
            Output {
                item: "minecraft:raw_gold".into(),
                count: 5,
                chance: 0.0,
            },
            Output {
                item: "minecraft:stone".into(),
                count: 0,
                chance: 1.0,
            },
        ];
        let mut rng = Rng::new(7);
        // Chance 1.0 comes every time, kept whole; chance 0.0 never does; a count of 0 is nothing.
        assert_eq!(
            roll(&outputs, &mut rng),
            vec![("minecraft:raw_iron".to_owned(), 3)]
        );
        assert_eq!(
            roll(&outputs, &mut rng),
            vec![("minecraft:raw_iron".to_owned(), 3)]
        );
    }

    #[test]
    fn a_vein_with_no_recipe_clears_it_and_idles_the_stress() {
        let recipes = [iron()];
        let yes = |_: &Recipe| true;
        let mut d = Drill::default();
        let c = cx(32.0, Some("createoreexcavation:drill"), &yes);
        // Find the vein and carry the recipe's stress.
        assert!(run(&mut d, &recipes, &c, 12).is_none());
        assert_eq!(
            d.recipe.as_deref(),
            Some("createoreexcavation:drilling/iron")
        );
        assert!(d.ok);
        // The chunk's vein changes to one with no recipe; the cycle in flight still finishes.
        let bare = Context {
            vein: Some("createoreexcavation:ore_vein_type/stone"),
            ..c
        };
        d.progress = 599.5;
        let mut rng = Rng::new(7);
        let s = tick(&mut d, &recipes, &bare, 256.0, &mut rng);
        // The state check finds no vein: the recipe clears and nothing is queued.
        assert!(s.finished.is_none());
        assert!(s.stress.is_none());
        assert_eq!(d.recipe.as_deref(), None);
        assert!(!d.ok);
        assert_eq!(d.progress, 0.0);
        // The next tick drops the stress to idle.
        assert_eq!(
            tick(&mut d, &recipes, &bare, 256.0, &mut rng).stress,
            Some(IDLE_STRESS)
        );
    }

    #[test]
    fn numbers_fit_in_four_characters_as_the_addon_writes_them() {
        for (n, text) in [
            (0, "0"),
            (9999, "9999"),
            (10000, "10K"),
            (18000, "18K"),
            (18500, "18K"),
            (54000, "54K"),
            (123456, "123K"),
            (1234567, "1.2M"),
            (1999999, "1.9M"),
        ] {
            assert_eq!(format_number(n), text, "{n}");
        }
    }

    #[test]
    fn the_progress_bar_has_thirty_bars() {
        let text = |l: crate::gauge::Line| l.iter().map(|(t, _)| t.len()).collect::<Vec<_>>();
        assert_eq!(text(progress_bar(0.0)), [0, 30]);
        assert_eq!(text(progress_bar(0.5)), [15, 15]);
        assert_eq!(text(progress_bar(1.0)), [30]);
    }

    #[test]
    fn states_keep_the_addons_order() {
        use crate::ore_veins::Left;
        for s in State::ALL {
            assert_eq!(State::of_byte(s.byte()), s);
        }
        assert_eq!(State::VeinEmpty.byte(), 2);
        assert_eq!(state(None, false), State::NoVein);
        assert_eq!(state(Some(Left::Depleted), true), State::VeinEmpty);
        assert_eq!(state(Some(Left::Some(5)), false), State::NoRecipe);
        assert_eq!(state(Some(Left::Infinite), true), State::NoError);
        assert_eq!(remaining(Left::Infinite), 0);
        assert_eq!(remaining(Left::Depleted), -1);
        assert_eq!(remaining(Left::Some(18000)), 18000);
    }

    fn words(lines: &[crate::gauge::Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                l.iter()
                    .map(|(t, _)| t.as_str())
                    .collect::<String>()
                    .trim()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn a_running_drill_shows_its_vein_head_progress_and_what_is_left() {
        let s = Shown {
            vein: Some("item.minecraft.raw_iron".into()),
            left: 17999,
            progress: Some((150.0, 600)),
            head: Some("createoreexcavation:drill".into()),
            turning: true,
            ground: true,
            tank: Some((tank::Fluid::Lava, 3000)),
            ..Shown::default()
        };
        struct Names;
        impl crate::goggles::Lang for Names {
            fn tr(&self, key: &str, english: &str) -> String {
                match key {
                    "item.minecraft.raw_iron" => "Raw Iron".into(),
                    "item.createoreexcavation.drill" => "Drill".into(),
                    _ => english.to_owned(),
                }
            }
            fn item(&self, id: &str) -> String {
                id.to_owned()
            }
        }
        let lines = goggle_lines(&s, &Names, &|_| unreachable!("it turns"));
        let bar = format!("Progress: [{}]", "|".repeat(30));
        assert_eq!(
            words(&lines),
            [
                "Found in Chunk: Raw Iron",
                "Installed drill: Drill",
                bar.as_str(),
                "Resource remaining: 17K",
                "Drilling Fluid:",
                "Fluid Container Info:",
                "Lava",
                "3,000mB / 16,000mB",
            ]
        );
        // A quarter done: 7 grey bars, 23 dark.
        assert_eq!(lines[2][2], ("|".repeat(7), 0xAAAAAA));
        assert_eq!(lines[2][3], ("|".repeat(23), 0x555555));
    }

    #[test]
    fn a_stopped_drill_says_why() {
        let s = Shown {
            state: State::VeinEmpty,
            vein: Some("item.minecraft.raw_iron".into()),
            left: -1,
            ..Shown::default()
        };
        let lines = goggle_lines(&s, &crate::goggles::En, &|t| {
            vec![vec![(t.replace('_', ""), 0xAAAAAA)]]
        });
        assert_eq!(
            words(&lines),
            [
                "Found in Chunk: item.minecraft.raw_iron",
                "Speed Requirement:",
                "It appears that this Drilling Machine is not rotating with enough speed.",
                "The machine needs drill item",
                "The machine must be on solid ground",
                "The vein is depleted",
                "Drilling Fluid:",
                "Fluid Container Info:",
                "Capacity: 16,000mB",
            ]
        );
        let bar = format!("Progress: [{}]", "|".repeat(30));
        let nothing = goggle_lines(
            &Shown {
                state: State::NoVein,
                progress: Some((0.0, 600)),
                head: Some("createoreexcavation:drill".into()),
                bad_drill: true,
                no_fluid: true,
                turning: true,
                ground: true,
                ..Shown::default()
            },
            &crate::goggles::En,
            &|_| Vec::new(),
        );
        assert_eq!(
            words(&nothing)[..6],
            [
                "Found in Chunk: Nothing",
                "Installed drill: drill",
                bar.as_str(),
                "Drill not compatible",
                "The machine needs drilling fluid",
                "No vein to excavate",
            ]
        );
    }
}

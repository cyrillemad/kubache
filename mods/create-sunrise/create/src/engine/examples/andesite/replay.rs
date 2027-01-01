use super::{layout::Plant, *};
use create_engine::{
    basin::{HeatReq, MixStep, Mixer},
    diesel::burner::{self, Burner},
    fluids::{
        Cell, Gate,
        runtime::{Face, Host, Pos, Transport},
        transport::Source,
    },
    kinetics::{Axis, Dir},
    press::{Press, Tick},
    processing::{self, Book, Millstone, Output as RecipeOutput, Recipe},
};
use create_engine::{fluids::valve_pipe_axis, funnel};
use std::collections::BTreeMap;
struct Level<'a> {
    graph: &'a Plant,
    // Captured only during a fixed-point probe. A tank rejected by role
    // without inspecting its contents isn't a dependency of this step.
    reads: Option<Vec<Pos>>,
    probe: Option<flow::Probe>,
    aliases: BTreeMap<Pos, Pos>,
    cells: BTreeMap<Pos, Cell>,
    rpm: BTreeMap<Pos, f32>,
    stock: BTreeMap<Pos, (Fluid, u32, u32)>,
    now: i64,
    on: bool,
    crank: bool,
}
impl Level<'_> {
    fn observe(&mut self, p: Pos) {
        if let Some(reads) = self.reads.as_mut()
            && !reads.contains(&p)
        {
            reads.push(p);
        }
    }
}
impl Host for Level<'_> {
    fn keep_alive(&mut self, _: Face) {}
    fn cell(&mut self, p: Pos, _: Dir) -> Cell {
        self.cells.get(&p).copied().unwrap_or(Cell::Solid)
    }
    fn speed(&self, p: Pos) -> f32 {
        if self.on {
            *self.rpm.get(&p).unwrap_or(&0.)
        } else if p == self.graph.pump && self.crank {
            32.
        } else {
            0.
        }
    }
    fn time(&self) -> i64 {
        self.now
    }
    fn identity(&self, f: Face) -> Pos {
        self.aliases
            .get(&f.connected())
            .copied()
            .unwrap_or_else(|| f.connected())
    }
    fn tank_fluids(&mut self, f: Face) -> Vec<Fluid> {
        let p = self.identity(f);
        self.observe(p);
        if let Some(probe) = &mut self.probe {
            probe.record(self.graph, p, self.stock[&p].1, 1, false);
        }
        self.stock
            .get(&p)
            .filter(|t| t.1 > 0)
            .map(|t| vec![t.0])
            .unwrap_or_default()
    }
    fn offer(
        &mut self,
        f: Face,
        _: &mut Source,
        n: u32,
        want: Option<Fluid>,
    ) -> Option<(Fluid, u32)> {
        let p = self.identity(f);
        if ![up(self.graph.pump), self.graph.mix, self.graph.vat].contains(&p) {
            return None;
        }
        self.observe(p);
        let &(fluid, k, _) = self.stock.get(&p)?;
        if let Some(probe) = &mut self.probe {
            probe.record(self.graph, p, k, n.max(1), false);
        }
        (k > 0 && want.is_none_or(|x| x == fluid)).then_some((fluid, k.min(n)))
    }
    fn drain(&mut self, f: Face, _: &mut Source, fluid: Fluid, n: u32) -> u32 {
        let p = self.identity(f);
        self.observe(p);
        let t = self.stock.get_mut(&p).unwrap();
        assert_eq!(t.0, fluid);
        if let Some(probe) = &mut self.probe {
            probe.record(self.graph, p, t.1, n, false);
        }
        let q = n.min(t.1);
        t.1 -= q;
        q
    }
    fn fill(&mut self, f: Face, _: &mut Source, fluid: Fluid, n: u32, execute: bool) -> u32 {
        let p = self.identity(f);
        if ![
            self.graph.motor,
            self.graph.fire,
            self.graph.vat,
            self.graph.press,
        ]
        .contains(&p)
        {
            return 0;
        }
        self.observe(p);
        let Some(t) = self.stock.get_mut(&p) else {
            return 0;
        };
        if t.0 != fluid {
            return 0;
        }
        if let Some(probe) = &mut self.probe {
            probe.record(self.graph, p, t.2 - t.1, n, true);
        }
        let q = (t.2 - t.1).min(n);
        if execute {
            t.1 += q;
        }
        q
    }
}
// A tank is an endpoint, never a shortcut between adjacent pipe runs.
// Transport remains authoritative for pressure, timing and actual amounts.
pub(super) fn connected(
    cells: &BTreeMap<Pos, Cell>,
    rpm: &BTreeMap<Pos, f32>,
    aliases: &BTreeMap<Pos, Pos>,
    from: Pos,
    to: Pos,
) -> bool {
    use create_engine::fluids::runtime::sides;
    let root = |p: Pos| aliases.get(&p).copied().unwrap_or(p);
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![from];
    pending.extend(aliases.keys().filter(|&&p| root(p) == from).copied());
    while let Some(p) = pending.pop() {
        if !seen.insert(p) {
            continue;
        }
        for d in Dir::ALL {
            let q = step(p, d);
            let Some(&next) = cells.get(&q) else { continue };
            let open = |pos: Pos, c: Cell, side: Dir, out: bool| match c {
                Cell::Tank => true,
                Cell::Axis(_, Gate::Closed) => false,
                Cell::Pump(face) => {
                    rpm.get(&pos).is_some_and(|&n| n != 0.)
                        && side == if out { face } else { face.opposite() }
                }
                _ => sides(c) & side.bit() != 0,
            };
            if !open(p, cells[&p], d, true) || !open(q, next, d.opposite(), false) {
                continue;
            }
            if matches!(next, Cell::Tank) {
                if root(q) == to {
                    return true;
                }
            } else {
                pending.push(q);
            }
        }
    }
    false
}
fn plumbing<'a>(site: &Site, g: &'a Plant) -> (Level<'a>, Transport, Vec<Pos>) {
    let gas = Fluid::of_key(GAS).unwrap();
    let mut l = Level {
        graph: g,
        reads: None,
        probe: None,
        aliases: BTreeMap::new(),
        cells: BTreeMap::new(),
        rpm: BTreeMap::new(),
        stock: BTreeMap::new(),
        now: 0,
        on: false,
        crank: true,
    };
    let mut t = Transport::default();
    let dir = |name: &str| {
        Dir::ALL
            .into_iter()
            .find(|d| format!("{d:?}").to_lowercase() == name)
            .unwrap()
    };
    for (&p, b) in &site.0 {
        let props = &b.props;
        let name = b.name;
        if matches!(name, super::MOTOR | "create:fluid_tank") {
            l.aliases.insert(p, b.root());
            l.cells.insert(p, Cell::Tank);
        }
        let cell = match name {
            "create:mechanical_pump" => Cell::Pump(dir(props["facing"])),
            "create:fluid_pipe" => Cell::Pipe(
                props
                    .iter()
                    .filter(|(k, v)| **v == "true" && **k != "waterlogged")
                    .fold(0, |bits, (k, _)| bits | dir(k).bit()),
            ),
            "create:glass_fluid_pipe" => Cell::Axis(
                match props["axis"] {
                    "x" => Axis::X,
                    "y" => Axis::Y,
                    _ => Axis::Z,
                },
                Gate::Open,
            ),
            "create:fluid_valve" => Cell::Axis(
                valve_pipe_axis(b.facing(), props["axis_along_first"] == "true"),
                if props["enabled"] == "true" {
                    Gate::Open
                } else {
                    Gate::Closed
                },
            ),
            _ => continue,
        };
        l.cells.insert(p, cell);
        l.rpm.insert(p, b.rpm);
        t.register(p, cell, 0.);
    }
    for (p, fluid, cap) in [
        (up(g.pump), gas, 1000),
        (g.motor, gas, 1000),
        (g.fire, gas, 100),
        (g.mix, Fluid::Lava, 1000),
        (g.vat, Fluid::Lava, 16000),
        (g.press, Fluid::Lava, 1000),
    ] {
        l.cells.insert(p, Cell::Tank);
        l.stock.insert(p, (fluid, 0, cap));
    }
    let mut order: Vec<_> = t.pipes.keys().copied().collect();
    order.sort();
    (l, t, order)
}
mod compare;
mod cycles;
mod domains;
const LIMIT: i64 = 500_000;
mod events;
mod flow;
#[cfg(test)]
mod tests;
use create_engine::{crusher, drill};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
struct Case {
    buckets: u32,
    delay: i64,
    space: u32,
    pause: i64,
    initial: u32,
}

#[derive(Debug, PartialEq)]
struct Output {
    tick: i64,
    drive: i64,
    hot: i64,
    first: i64,
    last: i64,
    poured: u32,
    motors: u32,
    fired: u32,
    mined: u32,
    crushed: u32,
    ground: u32,
    rock: u32,
    made: u32,
    fed: u32,
    millfed: u32,
    stock: BTreeMap<Pos, (Fluid, u32, u32)>,
    hopper: u32,
    vault: u32,
    cobble: u32,
    input: u32,
    flint: u32,
    gravel: u32,
    queues: [VecDeque<i64>; 7],
    refill_at: i64,
    refill: i64,
    extract: i64,
    side: bool,
    branch: bool,
    drills: Vec<(Pos, drill::Breaker, i64)>,
    engine: engine::Engine,
    burner: Burner,
    mixer: Mixer,
    press: Press,
    mill: Millstone,
    crusher: crusher::Crusher,
    on: bool,
    crank: bool,
    transport: Transport,
    products: Vec<i64>,
}
struct Run {
    out: Output,
    steps: u32,
    walks: u32,
    hits: u32,
    batched: u32,
    cycles: cycles::Stats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Tick,
    Quiet,
    Active,
    Cycles,
}

fn simulate(site: &Site, g: &Plant, case: Case, mode: Mode) -> Run {
    let Case {
        buckets,
        delay,
        space,
        pause,
        initial,
    } = case;
    let mut products = vec![];
    let mut clock = events::PipeClock::default();
    let mut steps = 0;
    let gas = Fluid::of_key(GAS).unwrap();
    let (mut l, mut tr, order) = plumbing(site, g);
    let mut history = if mode == Mode::Cycles && pause == 0 {
        cycles::History::new(&l, &tr)
    } else {
        None
    };
    let mut calls = vec![0u32; g.drills.len()];
    let mut e = engine::Engine::new(engine::Kind::Modular);
    e.length = 2;
    let mut b = Burner::default();
    // The capture's burner was opened by redstone, 4 × its power, past today's hand scale.
    b.valve = 4. * site.0[&g.fire].props["_power"].parse::<f32>().unwrap();
    b.tick = site.0[&g.fire].props["_tick"].parse().unwrap();
    let mut m = Mixer::default();
    let mut pr = Press::default();
    let mut mill = Millstone::default();
    mill.timer = site.0[&g.mill].props["_timer"].parse().unwrap();
    let book = Book::new(vec![Recipe {
        id: "create:milling/gravel".into(),
        ingredients: vec![vec!["minecraft:gravel".into()]],
        results: vec![RecipeOutput {
            item: "minecraft:flint".into(),
            count: 1,
            chance: 1.,
        }],
        time: 250,
    }]);
    let (mut poured, mut drive, mut hot, mut rock, mut ground, mut made, mut last, mut first) =
        (0, 0, 0, 0, 0, 0, 0, 0);
    let mut fired = 0;
    let mut motors = 0;

    let mut input = site.0[&g.mill].stock(GRAVEL);
    let mut flint = site.0[&g.press].stock(FLINT);
    let mut gravel = site.0[&g.press].stock(GRAVEL);
    let mut ready = g.flint.due.clone();
    let mut drills = vec![];
    for &p in &g.drills {
        let mut d = drill::Breaker::default();
        d.read(
            site.0[&p].props["_progress"].parse().unwrap(),
            0,
            Some(down(p)),
        );
        drills.push((p, d, 0));
    }
    let (mut mined, mut crushed, mut cobble, mut fed, mut millfed) =
        (0, 0, site.0[&g.mix].stock(ROCK), 0, 0);
    let mut belt = g.feed.due.clone();
    let mut hopper = 0;
    let mut stone = g.stone.due.clone();
    let mut crush = g.crush.due.clone();
    let mut c = crusher::Crusher::default();
    let controller = &site.0[&g.crush.end];
    if controller.stock(ROCK) > 0 {
        assert_eq!(controller.stock(ROCK), 1);
        crusher::intake(&mut c, ROCK, 1, Some(250));
        c.remaining = controller.props["_remaining"].parse().unwrap();
    }
    let mut grit = g.gravel.due.clone();
    let mut to_mill = g.grinding.due.clone();
    let mut to_press = g.direct.due.clone();
    let (mut side, mut branch) = (g.rock_index == 1, g.gravel_index == 1);
    let mut vault = initial;
    let (mut refill, mut extract) = (0, 0);
    let start_rock =
        cobble + vault + u32::from(c.occupied()) + (belt.len() + stone.len() + crush.len()) as u32;
    let start_gravel = (grit.len() + to_mill.len() + to_press.len()) as u32;
    let start_flint = flint + ready.len() as u32;
    let start_input = input;
    let start_press = gravel;
    let due = |q: &std::collections::VecDeque<i64>, t: i64| q.front().is_some_and(|&a| a <= t);

    let mut refill_at = 1;
    let mut tick = 0;
    macro_rules! check_balances {
        () => {{
            assert_eq!(
                motors + fired + l.stock[&up(g.pump)].1 + l.stock[&g.fire].1 + l.stock[&g.motor].1,
                poured * 1000
            );
            assert_eq!(
                rock * 50,
                l.stock[&g.mix].1 + l.stock[&g.vat].1 + l.stock[&g.press].1 + made * 100
            );
            assert_eq!(flint + ready.len() as u32 + 2 * made, start_flint + ground);
            assert_eq!(input + ground, start_input + millfed);
            assert_eq!(gravel + made, start_press + fed);
            assert_eq!(
                start_rock + mined,
                vault
                    + cobble
                    + hopper
                    + crushed
                    + (belt.len() + stone.len() + crush.len()) as u32
                    + u32::from(c.occupied())
            );
            assert_eq!(
                start_gravel + crushed,
                millfed + fed + (grit.len() + to_mill.len() + to_press.len()) as u32
            );
            assert!(
                vault <= g.capacity
                    && cobble - rock <= 64
                    && input <= 64
                    && gravel <= 64
                    && flint <= 64
            );
        }};
    }
    while tick < LIMIT {
        tick += 1;
        steps += 1;
        l.now = tick;
        l.crank = tick <= 100 && buckets > 0;
        if tick >= refill_at && poured < buckets && l.stock[&up(g.pump)].1 == 0 {
            poured += 1;
            l.stock.get_mut(&up(g.pump)).unwrap().1 = 1000;
        }
        let before = l.stock[&up(g.pump)].1;
        clock.step(&mut l, &mut tr, &order, mode);
        if before > 0 && l.stock[&up(g.pump)].1 == 0 {
            refill_at = tick + 1 + pause;
        }
        let fuel = l.stock[&g.motor].1;
        l.on = fuel > 0;
        if l.on {
            drive += 1;
            e.tank = Some((gas, fuel));
            e.modular_output(site.0[&g.motor].facing());
            e.quiet_turn();
            let left = e.tank.map_or(0, |q| q.1);
            if fuel != left
                && let Some(h) = &mut history
            {
                h.debit(tick);
            }
            motors += fuel - left;
            l.stock.get_mut(&g.motor).unwrap().1 = left;
        }
        let fuel = l.stock[&g.fire].1;
        b.set_tank((fuel > 0).then_some((gas, fuel)));
        b.step();
        let left = b.tank.map_or(0, |q| q.1);
        fired += fuel - left;
        l.stock.get_mut(&g.fire).unwrap().1 = left;
        let heat = HeatReq::Superheated.met(burner::heat_level(b.heat));
        if heat {
            hot += 1;
        }
        if l.on {
            let t = drive;
            if ready.len() < g.flint.capacity() + 1
                && t >= extract
                && input > 0
                && processing::tick_millstone(
                    &mut mill,
                    site.0[&g.mill].rpm,
                    Some("minecraft:gravel"),
                    false,
                    &book,
                )
                .is_some()
            {
                input -= 1;
                ground += 1;
                ready.push_back(t + g.flint.ticks);
                extract = t + i64::from(funnel::EXTRACTION_COOLDOWN);
            }
            if due(&ready, t) && flint < 64 {
                ready.pop_front();
                flint += 1;
            }
            // Finite queues and travel times in powered ticks. Alternate when both paths accept.

            if delay > 0 {
                for (i, (p, d, wake)) in drills.iter_mut().enumerate() {
                    if t < *wake || hopper >= 64 {
                        continue;
                    }
                    calls[i] += 1;
                    let speed = site.0[p].rpm.abs();
                    if d.tick(speed, true, down(*p))
                        && matches!(d.look(speed, Some(2.)), drill::Step::Broken)
                    {
                        d.rest();
                        d.destroy_next_tick();
                        *wake = t + delay;
                        mined += 1;
                        hopper += 1;
                    }
                }
                if hopper > 0 && t % 8 == 0 && belt.len() < g.feed.capacity() {
                    hopper -= 1;
                    belt.push_back(t + g.feed.ticks);
                }
            }
            if due(&belt, t)
                && (stone.len() < g.stone.capacity() || crush.len() < g.crush.capacity())
            {
                if (side && crush.len() < g.crush.capacity()) || stone.len() >= g.stone.capacity() {
                    crush.push_back(t + g.crush.ticks);
                } else {
                    stone.push_back(t + g.stone.ticks);
                }
                side = !side;
                belt.pop_front();
            }
            if due(&stone, t) && vault < g.capacity {
                stone.pop_front();
                vault += 1;
            }
            if let Some(h) = &mut history {
                h.stock(vault);
            }
            if vault > 0 && t >= refill && cobble - rock < 64 {
                vault -= 1;
                if let Some(h) = &mut history {
                    h.stock(vault);
                }
                cobble += 1;
                refill = t + i64::from(funnel::EXTRACTION_COOLDOWN);
            }
            if due(&crush, t) && !c.occupied() {
                crush.pop_front();
                crusher::intake(&mut c, "minecraft:cobblestone", 1, Some(250));
            }
            if grit.len() < g.gravel.capacity()
                && matches!(
                    crusher::tick_inventory(&mut c, crusher::crushing_speed(site.0[&g.wheel].rpm)),
                    crusher::Step::Output
                )
            {
                crushed += 1;
                c.slots.clear();
                grit.push_back(t + g.gravel.ticks);
            }
            if due(&grit, t)
                && (to_mill.len() < g.grinding.capacity() || to_press.len() < g.direct.capacity())
            {
                if (branch && to_press.len() < g.direct.capacity())
                    || to_mill.len() >= g.grinding.capacity()
                {
                    to_press.push_back(t + g.direct.ticks);
                } else {
                    to_mill.push_back(t + g.grinding.ticks);
                }
                branch = !branch;
                grit.pop_front();
            }
            if input < 64 && due(&to_mill, t) {
                input += 1;
                millfed += 1;
                to_mill.pop_front();
            }
            if gravel < 64 && due(&to_press, t) {
                gravel += 1;
                fed += 1;
                to_press.pop_front();
            }
            let can_mix = heat && rock < cobble && l.stock[&g.mix].1 <= 950;
            if !m.running && can_mix {
                m.start(0);
            }
            if matches!(m.tick(site.0[&up(up(g.mix))].rpm, 0), MixStep::Apply) && can_mix {
                l.stock.get_mut(&g.mix).unwrap().1 += 50;
                rock += 1;
                m.continue_with_previous_recipe(true, rock < cobble && l.stock[&g.mix].1 <= 950);
            }
            let fits = made < space && flint >= 2 && gravel >= 1 && l.stock[&g.press].1 >= 100;
            if !pr.running && fits {
                pr.start_in_basin(0);
            }
            match pr.tick(site.0[&up(up(g.press))].rpm) {
                Tick::Down if fits => {
                    flint -= 2;
                    gravel -= 1;
                    l.stock.get_mut(&g.press).unwrap().1 -= 100;
                    made += 1;
                    products.push(tick);
                    last = tick;
                    if first == 0 {
                        first = tick;
                    }
                }
                Tick::Done => {
                    pr.on_completed(|| fits);
                }
                _ => {}
            }
        }
        check_balances!();
        if tick > 150 && !l.on && !heat && poured == buckets {
            break;
        }
        if let Some(h) = &mut history {
            let valid = heat
                && b.ignited
                && b.valve > 10.
                && b.tank.is_some()
                && e.tank.is_some()
                && l.on
                && !l.crank
                && poured < buckets;
            if !valid {
                h.reset();
            } else if tick % cycles::FRAME == 0 {
                let point = cycles::Point {
                    tick,
                    drive,
                    vault,
                    made,
                    poured,
                    counts: [motors, mined, crushed, ground, rock, fed, millfed],
                    calls: calls.clone(),
                    fuel: cycles::Fuel::read(&l, refill_at),
                    phase: cycles::Phase {
                        inventories: [
                            hopper,
                            cobble - rock,
                            gravel,
                            flint,
                            input,
                            l.stock[&g.mix].1,
                            l.stock[&g.vat].1,
                            l.stock[&g.press].1,
                        ],
                        cargo: [
                            belt.clone(),
                            stone.clone(),
                            crush.clone(),
                            grit.clone(),
                            to_mill.clone(),
                            to_press.clone(),
                            ready.clone(),
                        ],
                        arms: [side, branch, made == space],
                        timers: [refill, extract],
                        drills: drills.clone(),
                        mixer: m,
                        press: pr,
                        mill,
                        crusher: c.clone(),
                        pipes: tr.clone(),
                    },
                };
                if let Some(j) = h.sample(point, case, g.capacity, &e) {
                    let period = drive - j.since;
                    let added = products.len() - j.from;
                    for k in 1..=j.periods {
                        for i in j.from..j.from + added {
                            products.push(products[i] + i64::from(k) * period);
                        }
                    }
                    made = products.len() as u32;
                    last = products.last().copied().unwrap_or(0);
                    for q in [
                        &mut belt,
                        &mut stone,
                        &mut crush,
                        &mut grit,
                        &mut to_mill,
                        &mut to_press,
                        &mut ready,
                    ] {
                        for t in q {
                            *t += j.ticks;
                        }
                    }
                    cycles::shift(&mut refill, &j);
                    cycles::shift(&mut extract, &j);
                    for (i, (_, d, wake)) in drills.iter_mut().enumerate() {
                        cycles::shift(wake, &j);
                        calls[i] += j.calls[i];
                        for _ in 0..j.calls[i] {
                            d.lazy.tick();
                        }
                    }
                    let [dm, dn, dc, dg, dr, df, di] = j.counts;
                    motors += dm;
                    mined += dn;
                    crushed += dc;
                    ground += dg;
                    rock += dr;
                    cobble += dr;
                    fed += df;
                    millfed += di;
                    vault = j.vault;
                    tick += j.ticks;
                    drive += j.ticks;
                    hot += j.ticks;
                    fired += j.ticks as u32;
                    l.now = tick;
                    j.fuel.write(&mut l);
                    poured = j.poured;
                    refill_at = tick + j.fuel.refill_in;
                    b.tick = (b.tick + j.ticks as i32) & 0xffff;
                    b.set_tank(Some((gas, j.fuel.fire)));
                    e = j.motor;
                    e.tank = Some((gas, j.fuel.motor));
                    check_balances!();
                    continue;
                }
            }
        }
        // Commit only intervals in which no item can change hands. The tick
        // at the boundary still executes the reference ordering above.
        if mode == Mode::Tick {
            continue;
        }
        let pour = (poured < buckets && l.stock[&up(g.pump)].1 == 0).then_some(refill_at);
        let active = clock.flow.hot_limit(&l, &b, &m);
        let limit = if active > 0 {
            active.min(events::external_limit(&l, pour))
        } else {
            clock.horizon(&l, &b, pour)
        };
        if limit == 0 {
            continue;
        }
        if !l.on {
            // The first stopped turn after 150 is observable even in an empty plant.
            let n = if poured == buckets {
                limit.min((150 - tick).max(0))
            } else {
                limit
            };
            b.tick = (b.tick + n as i32) & 0xffff;
            tick += n;
            continue;
        }
        if (m.running && active == 0) || m.running_ticks >= 40 || l.stock[&g.motor].1 == 0 {
            continue;
        }
        let t = drive;
        let mut window = events::Window { t, n: limit };
        window.arrival(&ready, flint < 64);
        window.arrival(
            &belt,
            stone.len() < g.stone.capacity() || crush.len() < g.crush.capacity(),
        );
        window.arrival(&stone, vault < g.capacity);
        window.arrival(&crush, !c.occupied());
        window.arrival(
            &grit,
            to_mill.len() < g.grinding.capacity() || to_press.len() < g.direct.capacity(),
        );
        window.arrival(&to_mill, input < 64);
        window.arrival(&to_press, gravel < 64);
        if vault > 0 && cobble - rock < 64 {
            window.before(refill);
        }
        if delay > 0 {
            if hopper < 64 {
                window.drills(&drills);
            }
            if hopper > 0 && belt.len() < g.feed.capacity() {
                window.before((t / 8 + 1) * 8);
            }
        }
        let mill_rate = processing::processing_speed(site.0[&g.mill].rpm);
        let milling = ready.len() <= g.flint.capacity() && input > 0;
        if milling {
            window.mill(&mill, mill_rate, extract);
        }
        let press_rpm = site.0[&up(up(g.press))].rpm;
        window.press(
            &pr,
            press_rpm,
            made < space && flint >= 2 && gravel > 0 && l.stock[&g.press].1 >= 100,
        );
        if window.n == 0 {
            continue;
        }
        let crusher_clock = (grit.len() < g.gravel.capacity() && c.occupied())
            .then(|| events::crushing_window(&c, site.0[&g.wheel].rpm, &mut window));
        if window.n == 0 {
            continue;
        }
        let n = if active > 0 {
            let waiting = !pr.running && made < space && flint >= 2 && gravel > 0;
            clock.flow.advance(&mut l, &mut e, window.n, waiting)
        } else {
            events::drive(&mut e, window.n)
        };
        if n == 0 {
            continue;
        }
        let tank = &mut l.stock.get_mut(&g.motor).unwrap().1;
        let left = e.tank.map_or(0, |q| q.1);
        if *tank != left
            && let Some(h) = &mut history
        {
            h.debit(tick + n);
        }
        motors += *tank - left;
        *tank = left;
        if let Some(times) = crusher_clock {
            c.remaining = times[n as usize];
        }
        if milling && extract <= t + 1 {
            mill.timer -= mill_rate * n as i32;
        }
        events::advance_press(&mut pr, press_rpm, n);
        if delay > 0 && hopper < 64 {
            for (i, (_, d, wake)) in drills.iter_mut().enumerate() {
                if *wake <= t + 1 {
                    calls[i] += n as u32;
                    d.ticks_until -= n as i32;
                    for _ in 0..n {
                        d.lazy.tick();
                    }
                }
            }
        }
        b.tick = (b.tick + n as i32) & 0xffff;
        if active > 0 {
            // The identical dose in and out leaves the fire tank, heat,
            // ignition state and accumulated effects unchanged.
            fired += n as u32;
            hot += n;
            m.processing_ticks -= n as i32;
        }
        drive += n;
        tick += n;
    }
    clock.flow.flush(&mut tr);
    assert_eq!(poured, buckets);
    assert!(made <= space && l.now < LIMIT);
    assert_eq!(motors + fired, buckets * 1000);
    Run {
        steps,
        walks: clock.walks,
        hits: clock.flow.hits,
        batched: clock.flow.batched,
        cycles: history.map(|h| h.stats).unwrap_or_default(),
        out: Output {
            tick: l.now,
            drive,
            hot,
            first,
            last,
            poured,
            motors,
            fired,
            mined,
            crushed,
            ground,
            rock,
            made,
            fed,
            millfed,
            stock: l.stock,
            hopper,
            vault,
            cobble: cobble - rock,
            input,
            flint,
            gravel,
            queues: [belt, stone, crush, grit, to_mill, to_press, ready],
            refill_at,
            refill,
            extract,
            side,
            branch,
            drills,
            engine: e,
            burner: b,
            mixer: m,
            press: pr,
            mill,
            crusher: c,
            on: l.on,
            crank: l.crank,
            transport: tr,
            products,
        },
    }
}
pub fn run(site: &Site, g: &Plant) {
    let (l, tr, _) = plumbing(site, g);
    domains::report(&l, &tr);
    for (from, to, label) in [
        (up(g.pump), g.motor, "inlet to engine"),
        (up(g.pump), g.fire, "inlet to burner"),
        (g.mix, g.vat, "mixer to tank"),
        (g.vat, g.press, "tank to press"),
    ] {
        assert!(
            connected(&l.cells, &l.rpm, &l.aliases, from, to),
            "missing fluid route {label}"
        );
    }
    let space = 27 * 64 - site.0[&g.barrel].stock(PRODUCT);
    println!(
        "drills={} vault={}/{} barrel_space={space}",
        g.drills.len(),
        g.stock,
        g.capacity
    );
    for (name, l) in [
        ("feed", &g.feed),
        ("vault", &g.stone),
        ("crusher", &g.crush),
        ("gravel", &g.gravel),
        ("mill", &g.grinding),
        ("press", &g.direct),
        ("flint", &g.flint),
    ] {
        println!(
            "{name} segments={} travel={} initial={}",
            l.capacity(),
            l.ticks,
            l.due.len()
        );
    }
    if std::env::args().nth(2).as_deref() == Some("--check") {
        return;
    }
    if std::env::args().nth(2).as_deref() == Some("--cycles") {
        compare::long(site, g, space);
        return;
    }
    compare::run(site, g, space);
}

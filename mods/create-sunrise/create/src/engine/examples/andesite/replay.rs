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
    processing::{self, Book, Millstone, Output, Recipe},
};
use create_engine::{fluids::valve_pipe_axis, funnel};
use std::collections::BTreeMap;
struct Level<'a> {
    graph: &'a Plant,
    aliases: BTreeMap<Pos, Pos>,
    cells: BTreeMap<Pos, Cell>,
    rpm: BTreeMap<Pos, f32>,
    stock: BTreeMap<Pos, (Fluid, u32, u32)>,
    now: i64,
    on: bool,
    crank: bool,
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
        self.stock
            .get(&self.identity(f))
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
        let &(fluid, k, _) = self.stock.get(&p)?;
        (k > 0 && want.is_none_or(|x| x == fluid)).then_some((fluid, k.min(n)))
    }
    fn drain(&mut self, f: Face, _: &mut Source, fluid: Fluid, n: u32) -> u32 {
        let p = self.identity(f);
        let t = self.stock.get_mut(&p).unwrap();
        assert_eq!(t.0, fluid);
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
        let Some(t) = self.stock.get_mut(&p) else {
            return 0;
        };
        if t.0 != fluid {
            return 0;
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
fn simulate(
    site: &Site,
    g: &Plant,
    buckets: u32,
    delay: i64,
    space: u32,
    pause: i64,
    initial: u32,
) -> u32 {
    let gas = Fluid::of_key(GAS).unwrap();
    let (mut l, mut tr, order) = plumbing(site, g);
    let mut e = engine::Engine::new(engine::Kind::Modular);
    e.length = 2;
    let mut b = Burner::default();
    b.redstone = site.0[&g.fire].props["_power"].parse().unwrap();
    b.tick = site.0[&g.fire].props["_tick"].parse().unwrap();
    let mut m = Mixer::default();
    let mut pr = Press::default();
    let mut mill = Millstone::default();
    mill.timer = site.0[&g.mill].props["_timer"].parse().unwrap();
    let book = Book::new(vec![Recipe {
        id: "create:milling/gravel".into(),
        ingredients: vec![vec!["minecraft:gravel".into()]],
        results: vec![Output {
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
    use create_engine::{crusher, drill};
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
    for tick in 1..=45000 {
        l.now = tick;
        l.crank = tick <= 100 && buckets > 0;
        if tick >= refill_at && poured < buckets && l.stock[&up(g.pump)].1 == 0 {
            poured += 1;
            l.stock.get_mut(&up(g.pump)).unwrap().1 = 1000;
        }
        tr.begin_tick();
        tr.prepare(&mut l);
        let before = l.stock[&up(g.pump)].1;
        for &p in &order {
            tr.tick_pipe(&mut l, p);
        }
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
            motors += fuel - left;
            l.stock.get_mut(&g.motor).unwrap().1 = left;
        }
        let fuel = l.stock[&g.fire].1;
        b.set_tank((fuel > 0).then_some((gas, fuel)));
        b.step(0.);
        let left = b.tank.map_or(0, |q| q.1);
        fired += fuel - left;
        l.stock.get_mut(&g.fire).unwrap().1 = left;
        let heat = HeatReq::Superheated.met(burner::heat_level(b.heat));
        if heat {
            hot += 1;
        }
        if l.on {
            let t = drive as i64;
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
                for (p, d, wake) in &mut drills {
                    if t < *wake || hopper >= 64 {
                        continue;
                    }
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
            if vault > 0 && t >= refill && cobble - rock < 64 {
                vault -= 1;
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
        if tick > 150 && !l.on && !heat && poured == buckets {
            break;
        }
    }
    assert_eq!(poured, buckets);
    assert!(made <= space && l.now < 45000);
    assert_eq!(motors + fired, buckets * 1000);
    println!(
        "buckets={buckets} delay={delay} space={space} pause={pause} stock={initial} left={vault} mined={mined} crushed={crushed} motor={motors} burner={fired} heat={hot} rpmTicks={drive} mixed={rock} ground={ground} made={made} first={first} last={last}"
    );
    made
}

pub fn run(site: &Site, g: &Plant) {
    let (l, _, _) = plumbing(site, g);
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
    for n in 0..=4 {
        simulate(site, g, n, 30, space, 0, g.stock);
    }
    simulate(site, g, 4, 30, space, 0, 0);
    for delay in [0, 5, 60, 90, 120, 180] {
        simulate(site, g, 4, delay, space, 0, g.stock);
    }
    for cap in [0, 12] {
        simulate(site, g, 4, 30, cap.min(space), 0, g.stock);
    }
    for pause in [100, 600, 1200] {
        simulate(site, g, 4, 30, space, pause, g.stock);
    }
}

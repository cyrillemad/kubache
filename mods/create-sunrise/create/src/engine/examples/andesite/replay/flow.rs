//! Learn exact transitions of the local Transport during continuous pumping.
//! A state is a complete pipe snapshot. Each edge records the interval of
//! initial amounts on which all Host queries would return identical answers.
//! The graph lives for one replay only, with fixed roles, fluids and geometry.
use super::*;
use create_engine::fluids::transport::Source;

#[cfg(test)]
mod tests;

const TANKS: usize = 6;
fn ports(g: &Plant) -> [Pos; TANKS] {
    [up(g.pump), g.motor, g.fire, g.mix, g.vat, g.press]
}

#[derive(Clone, Copy, Debug)]
struct Range {
    start: u32,
    min: u32,
    max: u32,
}
impl Range {
    fn new(start: u32, cap: u32) -> Self {
        Self {
            start,
            min: 0,
            max: cap,
        }
    }
    // Previous transfers on this edge have known deltas. A saturated
    // min(request, available) gives a bound on the *initial* amount.
    // A partial response pins it to the observed value.
    fn restrict(&mut self, available: u32, request: u32, fill: bool) {
        if available < request {
            self.min = self.start;
            self.max = self.start;
        } else if fill {
            self.max = self.max.min(self.start + (available - request));
        } else {
            self.min = self.min.max(self.start.saturating_sub(available - request));
        }
    }
    fn contains(&self, n: u32) -> bool {
        (self.min..=self.max).contains(&n)
    }
}

pub(super) struct Probe {
    bounds: [Range; TANKS],
}
impl Probe {
    fn new(l: &Level) -> Self {
        Self {
            bounds: ports(l.graph).map(|p| {
                let (_, n, cap) = l.stock[&p];
                Range::new(n, cap)
            }),
        }
    }
    pub fn record(&mut self, g: &Plant, p: Pos, available: u32, request: u32, fill: bool) {
        let index = ports(g).iter().position(|&q| q == p).expect("unknown tank");
        self.bounds[index].restrict(available, request, fill);
    }
    fn finish(self, l: &Level, to: usize) -> Edge {
        let keys = ports(l.graph);
        let delta =
            std::array::from_fn(|i| l.stock[&keys[i]].1 as i32 - self.bounds[i].start as i32);
        assert_eq!(delta[..3].iter().sum::<i32>(), 0, "gasoline transfer");
        assert_eq!(delta[3..].iter().sum::<i32>(), 0, "lava transfer");
        Edge {
            bounds: self.bounds,
            delta,
            to,
        }
    }
}
struct Edge {
    bounds: [Range; TANKS],
    delta: [i32; TANKS],
    to: usize,
}
impl Edge {
    fn accepts(&self, amounts: &[u32; TANKS]) -> bool {
        amounts
            .iter()
            .zip(&self.bounds)
            .all(|(&n, r)| r.contains(n))
    }
    fn apply(&self, l: &mut Level) {
        for (p, d) in ports(l.graph).into_iter().zip(self.delta) {
            if d != 0 {
                let (_, n, cap) = l.stock.get_mut(&p).unwrap();
                *n = n.checked_add_signed(d).unwrap();
                assert!(*n <= *cap);
            }
        }
    }
}
struct State {
    pipes: Transport,
    edges: Vec<Edge>,
}

#[derive(Default)]
pub(super) struct Flow {
    states: Vec<State>,
    current: Option<usize>,
    pub hits: u32,
    pub batched: u32,
    dirty: bool,
}

impl Flow {
    // During a chain of hits the current node owns the authoritative
    // snapshot. Materialize it before any ordinary turn or final comparison.
    pub fn flush(&mut self, tr: &mut Transport) {
        if self.dirty {
            tr.clone_from(&self.states[self.current.unwrap()].pipes);
            self.dirty = false;
        }
    }
    pub fn invalidate(&mut self, tr: &mut Transport) {
        self.flush(tr);
        self.current = None;
    }
    pub fn eligible(l: &Level) -> bool {
        l.on && !l.crank && l.stock[&up(l.graph.pump)].1 > 0 && l.stock[&l.graph.fire].1 > 0
    }

    // HashMap equality includes pump pressure, phases, queued changes,
    // connections and the internal network frontiers. Cloned handles must
    // already be managed, since the mutable cache is shared across clones.
    fn intern(&mut self, tr: &Transport) -> Option<usize> {
        if tr.pipes.values().any(|pipe| {
            pipe.interfaces.iter().any(|(_, c)| match &c.source {
                Some(Source::Handler(h)) => !h.cached(),
                Some(Source::Open(_)) => true,
                _ => false,
            })
        }) {
            return None;
        }
        if let Some(i) = self.states.iter().rposition(|s| &s.pipes == tr) {
            return Some(i);
        }
        // Bound memory on nonperiodic traces. A miss always takes a real turn.
        if self.states.len() >= 96 {
            self.states.clear();
            return None;
        }
        let id = self.states.len();
        self.states.push(State {
            pipes: tr.clone(),
            edges: vec![],
        });
        Some(id)
    }

    pub fn start(&mut self, l: &mut Level, tr: &mut Transport) -> bool {
        let Some(id) = self.current.or_else(|| self.intern(tr)) else {
            return false;
        };
        self.current = Some(id);
        let amounts = ports(l.graph).map(|p| l.stock[&p].1);
        if let Some(edge) = self.states[id].edges.iter().find(|e| e.accepts(&amounts)) {
            edge.apply(l);
            self.dirty |= edge.to != id;
            self.current = Some(edge.to);
            self.hits += 1;
            return true;
        }
        self.flush(tr);
        if self.states[id].edges.len() < 16 {
            l.probe = Some(Probe::new(l));
        }
        false
    }
    pub fn finish(&mut self, l: &mut Level, tr: &Transport) {
        let Some(from) = self.current.take() else {
            return;
        };
        let Some(probe) = l.probe.take() else { return };
        let Some(to) = self.intern(tr) else { return };
        self.states[from].edges.push(probe.finish(l, to));
        self.current = Some(to);
    }

    // With opening > 10 the fractional remainder in Burner::step is
    // strictly below one, including when its 16-bit clock wraps. Once
    // ignited, the effects of another burn are already accumulated.
    pub fn hot_limit(&self, l: &Level, b: &Burner, m: &Mixer) -> i64 {
        if !Self::eligible(l)
            || !b.ignited
            || burner::opening(b.valve, b.redstone) <= 10.
            || !HeatReq::Superheated.met(burner::heat_level(b.heat))
            || b.tank.is_none()
            || !m.running
            || m.running_ticks != 20
            || m.processing_ticks <= 1
        {
            return 0;
        }
        if self.current.is_none() {
            return 0;
        }
        i64::from(l.stock[&up(l.graph.pump)].1 - 1).min(i64::from(m.processing_ticks - 1))
    }

    // Compose learned pipe edges in a local ledger. One aggregate write
    // commits the longest safe prefix, never the first unknown transition.
    // The press may wake on the same tick a pipe delivers its last mB.
    pub fn advance(
        &mut self,
        l: &mut Level,
        e: &mut engine::Engine,
        limit: i64,
        waiting_for_lava: bool,
    ) -> i64 {
        let keys = ports(l.graph);
        let mut amounts = keys.map(|p| l.stock[&p].1);
        let mut id = self.current.unwrap();
        let mut turns = 0;
        while turns < limit {
            let Some(edge) = self.states[id]
                .edges
                .iter()
                .find(|edge| edge.accepts(&amounts))
            else {
                break;
            };
            if edge.delta[..3] != [-1, 0, 1] {
                break;
            }
            let delivered = amounts[5].checked_add_signed(edge.delta[5]).unwrap();
            if waiting_for_lava && delivered >= 100 {
                break;
            }
            // Incoming fuel exactly cancels burning in the same turn.
            amounts[0] -= 1;
            for (v, d) in amounts[3..].iter_mut().zip(&edge.delta[3..]) {
                *v = v.checked_add_signed(*d).unwrap();
            }
            id = edge.to;
            turns += 1;
            // Keep the original f32 additions up to the first actual debit.
            if e.quiet_turn() {
                break;
            }
        }
        if turns != 0 {
            self.dirty |= self.current != Some(id);
            self.current = Some(id);
            for (p, n) in keys.into_iter().zip(amounts) {
                let (_, k, cap) = l.stock.get_mut(&p).unwrap();
                assert!(n <= *cap);
                *k = n;
            }
            self.batched += turns as u32;
        }
        turns
    }
}

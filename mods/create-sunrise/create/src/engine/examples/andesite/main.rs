//! Offline topology probe for one supported production pattern. No game I/O.
mod layout;
mod replay;
#[cfg(test)]
mod tests;

use create_engine::{
    diesel::{
        engine,
        fuel::{self, FuelType, Fuels, PerEngine},
    },
    fluids::runtime::Pos,
    kinetics::{Dir, Event},
    tank::Fluid,
    world::{CreateWorld, EntityTurn, StateTable},
};
use std::collections::BTreeMap;

const GAS: &str = "createdieselgenerators:gasoline";
const MOTOR: &str = "createdieselgenerators:large_diesel_engine";
const ROCK: &str = "minecraft:cobblestone";
const GRAVEL: &str = "minecraft:gravel";
const FLINT: &str = "minecraft:flint";
const PRODUCT: &str = "minecraft:andesite";

fn step(p: Pos, d: Dir) -> Pos {
    std::array::from_fn(|i| p[i] + d.offset()[i])
}
fn up(p: Pos) -> Pos {
    step(p, Dir::Up)
}
fn down(p: Pos) -> Pos {
    step(p, Dir::Down)
}
fn one<T>(mut values: impl Iterator<Item = T>, role: &str) -> T {
    let v = values.next().unwrap_or_else(|| panic!("missing {role}"));
    assert!(values.next().is_none(), "ambiguous {role}");
    v
}

#[derive(Debug)]
struct Block<'a> {
    name: &'a str,
    props: BTreeMap<&'a str, &'a str>,
    rpm: f32,
}
impl Block<'_> {
    fn prop(&self, key: &str) -> &str {
        self.props.get(key).copied().unwrap_or("")
    }
    fn facing(&self) -> Dir {
        one(
            Dir::ALL
                .into_iter()
                .filter(|d| format!("{d:?}").eq_ignore_ascii_case(self.prop("facing"))),
            "facing",
        )
    }
    fn root(&self) -> Pos {
        let coords: Vec<_> = self.props["_root"]
            .split(',')
            .map(|s| s.parse().unwrap())
            .collect();
        coords.try_into().unwrap()
    }
    fn stock(&self, item: &str) -> u32 {
        self.props
            .get(format!("_{item}").as_str())
            .map_or(0, |v| v.parse().unwrap())
    }
    fn only(&self, allowed: &[&str]) {
        for k in self.props.keys().filter(|k| k.contains(':')) {
            assert!(
                allowed.contains(&k.trim_start_matches('_')),
                "unsupported stock {k} in {}",
                self.name
            );
        }
    }
    fn speed(&self) -> f32 {
        assert!(
            self.rpm.is_finite() && self.rpm != 0.,
            "unpowered {}",
            self.name
        );
        self.rpm
    }
}
struct Site<'a>(BTreeMap<Pos, Block<'a>>);
impl<'a> Site<'a> {
    fn parse(data: &'a str) -> Self {
        let mut blocks = BTreeMap::new();
        for line in data.lines().filter(|l| !l.trim().is_empty()) {
            let mut fields = line.split_whitespace();
            let p = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
            let name = fields.next().unwrap();
            let mut props = BTreeMap::new();
            for pair in fields {
                let (k, v) = pair.split_once('=').unwrap();
                assert!(props.insert(k, v).is_none(), "duplicate {k} at {p:?}");
            }
            assert!(
                blocks
                    .insert(
                        p,
                        Block {
                            name,
                            props,
                            rpm: 0.
                        }
                    )
                    .is_none(),
                "duplicate block {p:?}"
            );
        }
        Self(blocks)
    }
    fn is(&self, p: Pos, name: &str) -> bool {
        self.0.get(&p).is_some_and(|b| b.name == name)
    }
    fn find<'b>(&'b self, name: &'b str) -> impl Iterator<Item = Pos> + 'b {
        self.0
            .iter()
            .filter(move |(_, b)| b.name == name)
            .map(|(&p, _)| p)
    }
    // Warm up an isolated kinetic network. This charge never enters the replay.
    fn solve(&mut self) -> Pos {
        let motor = one(
            self.find(MOTOR).filter(|p| self.0[p].root() == *p),
            "modular engine",
        );
        let mut w = CreateWorld::new(StateTable::new(
            10,
            self.0.values().map(|b| {
                (
                    b.name,
                    b.props
                        .iter()
                        .filter(|(k, _)| !k.starts_with('_'))
                        .map(|(&k, &v)| (k, v)),
                )
            }),
        ));
        for (i, &p) in self.0.keys().enumerate() {
            w.apply_block_change(0, p, 0, 10 + i as u32, false);
        }
        for t in 0..60 {
            if t == 5 {
                w.dims[0]
                    .diesel
                    .set_tank(motor, Some((Fluid::of_key(GAS).unwrap(), 1000)));
            }
            let mut phase = w.block_entity_ticks(0, t);
            while let Some(e) = phase.next(&mut w) {
                if let EntityTurn::Diesel(p, _) = e {
                    engine::tick(&mut w, 0, p);
                }
            }
            let mut events = vec![];
            w.tick(0, &mut events);
            assert!(
                !events.iter().any(|e| matches!(e, Event::Break { .. })),
                "kinetic break"
            );
        }
        let engines = &w.dims[0].diesel.engines;
        assert_eq!(engines[&motor].length, 2);
        assert!(!engines[&motor].over);
        for p in self.find(MOTOR) {
            assert_eq!(engine::tank_at(engines, p), motor);
        }
        let network = w.dims[0]
            .kinetics
            .network_membership(motor)
            .expect("engine network")
            .0;
        for (&p, b) in &mut self.0 {
            if w.dims[0]
                .kinetics
                .network_membership(p)
                .is_some_and(|(id, _)| id == network)
            {
                b.rpm = w.speed(0, p).unwrap_or_default();
            }
        }
        motor
    }
}

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .expect("pass a normalized site snapshot");
    let data = std::fs::read_to_string(path).unwrap();
    let mut site = Site::parse(&data);
    configure_fuel();
    let motor = site.solve();
    let graph = site.compile(motor);
    replay::run(&site, &graph);
}

fn configure_fuel() {
    let per = |speed, strength| PerEngine {
        speed,
        strength,
        burn_rate: 0.05,
    };
    fuel::set(Fuels::new(vec![(
        FuelType {
            id: GAS.into(),
            normal: per(96., 4096.),
            modular: per(96., 6144.),
            huge: per(224., 12288.),
            sound_pitch: 1.,
            burner_multiplier: 1.1,
        },
        vec![GAS.into()],
    )]));
}

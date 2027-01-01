use super::*;
use create_engine::{
    belt::{self, Segment},
    crusher, funnel,
    kinetics::Axis,
    tunnel, vault,
};
use std::collections::{BTreeSet, VecDeque};

pub struct Lane {
    pub(super) path: Vec<Pos>,
    pub ticks: i64,
    pub due: VecDeque<i64>,
    pub end: Pos,
}
impl Lane {
    pub fn capacity(&self) -> usize {
        self.path.len()
    }
}
pub struct Plant {
    pub motor: Pos,
    pub pump: Pos,
    pub fire: Pos,
    pub mix: Pos,
    pub vat: Pos,
    pub press: Pos,
    pub barrel: Pos,
    pub mill: Pos,
    pub wheel: Pos,
    pub drills: Vec<Pos>,
    pub stock: u32,
    pub capacity: u32,
    pub feed: Lane,
    pub stone: Lane,
    pub crush: Lane,
    pub gravel: Lane,
    pub grinding: Lane,
    pub direct: Lane,
    pub flint: Lane,
    pub rock_index: usize,
    pub gravel_index: usize,
}
fn axis(b: &Block) -> Axis {
    match b.props["axis"] {
        "x" => Axis::X,
        "y" => Axis::Y,
        "z" => Axis::Z,
        _ => panic!("invalid axis"),
    }
}
const TUNNEL: &str = "create:brass_tunnel";
const VAULT: &str = "create:item_vault";
const WHEEL: &str = "create:crushing_wheel";
const TANK: &str = "create:fluid_tank";
impl Site<'_> {
    fn segment(&self, p: Pos) -> Option<Segment> {
        let b = self.0.get(&p)?;
        if b.name != "create:belt" {
            return None;
        }
        Segment::read(b.props.iter().map(|(&k, &v)| (k, v)))
    }
    fn direction(&self, p: Pos) -> Dir {
        let seg = self.segment(p).expect("missing belt");
        assert!(seg.transports());
        belt::movement_facing(self.0[&p].speed(), seg.facing)
    }
    // Stop at a split, an inserting funnel or a direct machine input.
    // Saved offsets refer to the belt controller, even on reversed lines.
    pub(super) fn lane(&self, mut p: Pos, item: &str) -> Lane {
        let mut path = vec![];
        let mut seen = BTreeSet::new();
        let mut offsets = vec![];
        let mut elapsed = 0.;
        let end = loop {
            assert!(seen.insert(p), "belt cycle at {p:?}");
            let Some(seg) = self.segment(p) else { break p };
            let dir = self.direction(p);
            let rpm = self.0[&p].rpm;
            let unit = 1. / belt::movement_speed(rpm).abs();
            let forward = dir == seg.facing;
            let ctrl = belt::controller_of(p, |q| self.segment(q)).unwrap();
            let chain = belt::chain(ctrl, |q| self.segment(q));
            let i = chain.iter().position(|&q| q == p).unwrap();
            for entry in self.0[&ctrl]
                .prop("_cargo")
                .split(',')
                .filter(|s| !s.is_empty())
            {
                let (name, pos) = entry.split_once('@').unwrap();
                let x = pos.parse::<f32>().unwrap();
                assert!((0.0..chain.len() as f32).contains(&x));
                if x.floor() as usize == i {
                    assert_eq!(name, item);
                    offsets.push(elapsed + unit * if forward { x.fract() } else { 1. - x.fract() });
                }
            }
            elapsed += unit;
            path.push(p);
            if self.is(up(p), TUNNEL) && path.len() > 1 {
                break up(p);
            }
            if self.is(up(p), "create:andesite_belt_funnel") {
                let f = &self.0[&up(p)];
                assert_eq!(f.facing(), dir.opposite());
                assert_eq!(f.prop("powered"), "false");
                let shape = funnel::BeltShape::read(f.prop("shape")).unwrap();
                assert_eq!(
                    funnel::belt_mode(false, shape, Some(dir), f.facing()),
                    funnel::Mode::TakingFromBelt
                );
                break step(up(p), dir);
            }
            if let Some(q) = seg.next(p, forward) {
                let next = self.segment(q).expect("broken belt");
                assert_eq!(next.next(q, !forward), Some(p));
                assert_eq!(self.direction(q), dir);
                p = q;
            } else {
                p = step(p, dir);
                if self.segment(p).is_some() {
                    assert_ne!(self.direction(p), dir.opposite(), "opposing belts");
                }
            }
        };
        assert!(!path.is_empty(), "no transport into {end:?}");
        let mut due = offsets
            .into_iter()
            .map(|o| ((elapsed - o).ceil() as i64).max(1))
            .collect::<Vec<_>>();
        due.sort_unstable();
        assert!(due.len() <= path.len());
        Lane {
            path,
            end,
            due: due.into(),
            ticks: elapsed.ceil() as i64,
        }
    }
    pub(super) fn split(&self, input: &mut Lane, item: &str) -> ([Lane; 2], usize) {
        let t = input.end;
        assert!(self.is(t, TUNNEL));
        let b = &self.0[&t];
        let dir = self.direction(down(t));
        let left = match (b.prop("_left"), b.prop("_right")) {
            ("1", "0") => true,
            ("0", "1") => false,
            _ => panic!("expected paired tunnels"),
        };
        let pair = tunnel::adjacent_pos(t, dir.axis(), left);
        assert!(self.is(pair, TUNNEL));
        let other = &self.0[&pair];
        assert_eq!(
            (other.prop("_left"), other.prop("_right")),
            (b.prop("_right"), b.prop("_left"))
        );
        assert_eq!((b.prop("_mode"), other.prop("_mode")), ("0", "0"));
        assert_eq!(self.direction(down(pair)), dir);
        b.only(&[item]);
        other.only(&[]);
        assert!(other.prop("_held").is_empty());
        assert_eq!(b.stock(item), u32::from(!b.prop("_held").is_empty()));
        if !b.prop("_held").is_empty() {
            assert_eq!(b.prop("_held"), item);
            assert!(input.due.len() < input.capacity());
            input.due.push_front(1);
        }
        let targets = b.props["_targets"]
            .split(',')
            .map(|s| s.parse::<i32>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(targets.len(), 8);
        let mut ports = BTreeSet::new();
        let lanes = std::array::from_fn(|i| {
            let port = &targets[4 * i..4 * i + 4];
            let q = [port[0], port[1], port[2]];
            assert!(
                [t, pair].contains(&q) && ports.insert(q),
                "invalid tunnel target"
            );
            assert_eq!(Dir::ALL[port[3] as usize], dir);
            self.lane(if q == t { step(down(q), dir) } else { down(q) }, item)
        });
        (lanes, b.props["_index"].parse::<usize>().unwrap() % 2)
    }
    fn extract(&self, source: Pos, name: &str, item: &str) -> Pos {
        one(
            self.find(name).filter(|p| {
                let b = &self.0[p];
                let q = step(*p, b.facing().opposite());
                (q == source || self.is(q, VAULT) && self.0[&q].root() == source)
                    && b.prop("powered") == "false"
                    && b.prop("extracting") == "true"
                    && (b.prop("_filter").is_empty() || b.prop("_filter") == item)
            }),
            "extractor",
        )
    }
    pub(super) fn storage(&self, port: Pos) -> (Pos, u32, u32) {
        assert!(self.is(port, VAULT));
        let root = self.0[&port].root();
        assert!(self.is(root, VAULT) && self.0[&root].root() == root);
        let b = &self.0[&root];
        assert_eq!(b.props["_size"], "1");
        let cells = self
            .find(VAULT)
            .filter(|p| self.0[p].root() == root)
            .collect::<BTreeSet<_>>();
        assert_eq!(cells.len(), b.props["_length"].parse::<usize>().unwrap());
        assert!([Dir::East, Dir::South].into_iter().any(|d| {
            std::iter::successors(Some(root), |&p| Some(step(p, d)))
                .take(cells.len())
                .all(|p| cells.contains(&p))
        }));
        let stock = cells
            .iter()
            .map(|p| {
                let b = &self.0[p];
                b.only(&[ROCK]);
                b.stock(ROCK)
            })
            .sum();
        let capacity = (cells.len() * vault::SLOTS * 64) as u32;
        assert!(stock <= capacity);
        (root, stock, capacity)
    }
    pub(super) fn validate_output(&self, out: Pos) {
        assert!(
            self.is(out, "create:smart_chute")
                && self.0[&out].prop("powered") == "false"
                && self.0[&out].prop("_filter") == PRODUCT,
            "blocked or incompatible output chute"
        );
    }
    fn wheel(&self, controller: Pos) -> Pos {
        let d = one(
            [Dir::East, Dir::South].into_iter().filter(|&d| {
                self.is(step(controller, d), WHEEL)
                    && self.is(step(controller, d.opposite()), WHEEL)
            }),
            "wheel pair",
        );
        let p = step(controller, d.opposite());
        let a = &self.0[&p];
        let b = &self.0[&step(controller, d)];
        assert_eq!(
            crusher::controller(axis(a), d, a.speed(), Some((axis(b), b.speed()))),
            Some((true, Dir::Down))
        );
        p
    }
    pub fn compile(&self, motor: Pos) -> Plant {
        let drills = self.find("create:mechanical_drill").collect::<Vec<_>>();
        let mut feeds = drills
            .iter()
            .map(|&p| {
                assert_eq!(self.0[&p].facing(), Dir::Down);
                self.0[&p].speed();
                let port = down(down(p));
                assert!(self.is(port, "create:chute") || self.is(port, "minecraft:hopper"));
                self.0[&port].only(&[]);
                self.lane(down(port), ROCK)
            })
            .collect::<Vec<_>>();
        feeds.sort_by_key(Lane::capacity);
        let mut feed = feeds.pop().expect("drill feed");
        assert!(feeds.iter().all(|l| feed.path.ends_with(&l.path)));
        let ([mut stone, mut crush], mut rock_index) = self.split(&mut feed, ROCK);
        if self.is(crush.end, VAULT) {
            std::mem::swap(&mut stone, &mut crush);
            rock_index ^= 1;
        }
        let (root, stock, capacity) = self.storage(stone.end);
        let mix = down(self.extract(root, "create:andesite_funnel", ROCK));
        let fire = down(mix);
        assert!(
            self.is(mix, "create:basin")
                && self.is(up(up(mix)), "create:mechanical_mixer")
                && self.is(fire, "createdieselgenerators:burner")
        );
        self.0[&up(up(mix))].speed();
        assert!(self.is(crush.end, "create:crushing_wheel_controller"));
        let wheel = self.wheel(crush.end);
        let mut gravel = self.lane(down(crush.end), GRAVEL);
        let ([mut grinding, mut direct], mut gravel_index) = self.split(&mut gravel, GRAVEL);
        if self.is(direct.end, "create:millstone") {
            std::mem::swap(&mut grinding, &mut direct);
            gravel_index ^= 1;
        }
        let mill = grinding.end;
        assert!(self.is(mill, "create:millstone"));
        self.0[&mill].speed();
        let chute = down(self.extract(mill, "create:brass_funnel", FLINT));
        assert!(self.is(chute, "create:chute"));
        let mut flint = self.lane(down(chute), FLINT);
        for _ in 0..self.0[&chute].stock(FLINT) {
            flint.due.push_back(flint.ticks);
        }
        let press = direct.end;
        assert_eq!(flint.end, press);
        assert!(
            self.is(press, "create:basin") && self.is(up(up(press)), "create:mechanical_press")
        );
        self.0[&up(up(press))].speed();
        let out = down(press);
        self.validate_output(out);
        let barrel = down(out);
        assert!(self.is(barrel, "minecraft:barrel"));
        self.0[&barrel].only(&[PRODUCT]);
        assert!(self.0[&barrel].stock(PRODUCT) <= 27 * 64);
        self.0[&out].only(&[]);
        self.0[&chute].only(&[FLINT]);
        assert!(flint.due.len() <= flint.capacity() + 1);
        self.0[&mix].only(&[ROCK]);
        self.0[&press].only(&[GRAVEL, FLINT]);
        self.0[&mill].only(&[GRAVEL]);
        self.0[&crush.end].only(&[ROCK]);
        let vat = one(
            self.find(TANK).filter(|p| self.0[p].root() == *p),
            "lava tank",
        );
        assert!(
            self.is(up(vat), TANK)
                && self.0[&up(vat)].root() == vat
                && self.find(TANK).count() == 2
        );
        let pump = one(
            self.find("create:mechanical_pump").filter(|p| {
                self.0[p].facing() == Dir::Down
                    && !self.0.contains_key(&up(*p))
                    && Dir::ALL
                        .iter()
                        .any(|&d| self.is(step(up(*p), d), "create:hand_crank"))
            }),
            "crank inlet",
        );
        let mut used = BTreeSet::new();
        for l in [&feed, &stone, &crush, &gravel, &grinding, &direct, &flint] {
            assert!(
                l.path.iter().all(|&p| used.insert(p)),
                "shared belt segment"
            );
        }
        Plant {
            motor,
            pump,
            fire,
            mix,
            vat,
            press,
            barrel,
            mill,
            wheel,
            drills,
            stock,
            capacity,
            feed,
            stone,
            crush,
            gravel,
            grinding,
            direct,
            flint,
            rock_index,
            gravel_index,
        }
    }
}

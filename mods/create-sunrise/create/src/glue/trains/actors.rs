//! The actors trains carry (`CarriageContraptionEntity.tickActors`): drills, saws, harvesters,
//! ploughs, rollers, deployers and contacts on a carriage work where the carriage is each tick
//! (`contraptions::actors::tick_posed_actors`, posed by the carriage's frame as its blocks are
//! drawn), while the chunk under it is loaded (Create's carriage entity is there only then);
//! what they collect goes into the carriage's storage. A carriage an actor stalls holds its
//! train (`Carriage.stalled`, `Train.speedBeforeStall`). Each carriage's actors are made again
//! from its blocks when the world loads, as a carriage entity's contraption is.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::contraptions::{actors, colliders};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use create_engine::actors::Carried;
use create_engine::train_controls::Frame;
use std::cell::RefCell;
use std::collections::HashMap;

/// Player yaw is clockwise from +Z. Frame yaw is counterclockwise relative to the
/// assembly heading, which changes when the train is taken apart and assembled again.
pub(crate) fn on_carriage<R>(frame: &Frame, f: impl FnOnce() -> R) -> R {
    let [x, z] = frame.heading;
    let base = (-f64::from(x)).atan2(f64::from(z)).to_degrees();
    actors::on_vehicle(&[], (base - frame.yaw) as f32, f)
}

/// A carriage's pivot last tick, the entities its blocks met then, those near it on the ground
/// then, and those that stood on it lately with the ticks since (`collidingEntities`).
type Touching = ([f64; 3], Vec<u32>, Vec<u32>, Vec<(u32, u8)>);

/// Ticks an entity that stood on a carriage stays safe from its run-over
/// (`AbstractContraptionEntity.tick`: `collidingEntities` drops an entry past 3).
const STOOD_TICKS: u8 = 3;

/// Whether an entity with its feet at `feet` stands on a carriage moving `motion` a tick: the
/// block 0.2 under its feet is one of the carriage's (`EntityContraptionInteractionMixin`'s
/// `registerColliding`, which keeps it from being run over). `solid` reads a world point.
/// The block is looked for up to four of the carriage's moves ahead and one behind, as the
/// server has a player where its client last reported it, on the client's copy of the
/// carriage some ticks behind this one (TRAIN-RIDE: a player standing on a chest at 20 m/s was
/// run over by the carriage it stood on, and thrown off it).
fn stands_on(feet: [f64; 3], motion: [f64; 3], solid: impl Fn([f64; 3]) -> bool) -> bool {
    (-2..=8).any(|half| {
        let k = f64::from(half) * 0.5;
        solid([
            feet[0] + motion[0] * k,
            feet[1] - 0.2,
            feet[2] + motion[2] * k,
        ])
    })
}

thread_local! {
    /// Each carriage's actors (`MovementContext`s), by level, train and carriage.
    static CARRIED: RefCell<HashMap<(usize, u32, usize), Carried>> = RefCell::new(HashMap::new());
    /// Each carriage's pivot last tick, the entities touching it then (`collidingEntities`) and
    /// those near it that stood on the ground then, for its motion and its run-over damage.
    static LAST: RefCell<HashMap<(usize, u32, usize), Touching>> = RefCell::new(HashMap::new());
}

/// The world closed.
pub fn forget() {
    CARRIED.with_borrow_mut(HashMap::clear);
    LAST.with_borrow_mut(HashMap::clear);
}

/// The first sync can precede the first tick. Use the same actor set for both,
/// including filters restored from a saved carriage.
pub(super) fn shown_actors(
    lv: &ServerLevel<'_>,
    train: u32,
    car: usize,
    blocks: &[([i32; 3], u32)],
) -> crate::platform::Compound {
    CARRIED.with_borrow_mut(|m| {
        let c = m
            .entry((lv.dim, train, car))
            .or_insert_with(|| carriage_actors(&*lv.host, train, car, blocks));
        let key = super::cargo::key(train, car);
        let mut state = crate::glue::contraptions::actor_draw::actor_state(lv.dim, key, c);
        // The structure is cached across stops. Motion arrives separately each tick.
        state.remove(&"S".into());
        let hands = actors::visible_hands(lv.dim, key);
        if !hands.is_empty() {
            state.insert("Hands".into(), crate::platform::Tag::List(hands));
        }
        state
    })
}

/// The carriage's actors are live per dimension. Cargo owns the durable
/// disabled filters and is also what disassembly restores.
pub(super) fn switch_controls(
    lv: &mut ServerLevel<'_>,
    player: Option<crate::platform::PlayerRef>,
    train: u32,
    car: usize,
    local: [i32; 3],
    world: [i32; 3],
) -> bool {
    let key = (lv.dim, train, car);
    let Some(mut c) = CARRIED.with_borrow_mut(|m| m.remove(&key)) else {
        return false;
    };
    let filter = c
        .controls
        .iter()
        .find(|(p, _)| *p == local)
        .map(|(_, v)| v.filter.clone());
    if let Some(f) = &filter {
        actors::switch_actors(
            lv,
            super::cargo::key(train, car),
            &mut c,
            f,
            player,
            Some(world),
        );
        super::cargo::set_disabled(train, car, &c.disabled);
        // A carriage straddling a portal rebuilds the other side from cargo.
        CARRIED.with_borrow_mut(|m| m.retain(|(_, t, i), _| (*t, *i) != (train, car)));
    }
    CARRIED.with_borrow_mut(|m| m.insert(key, c));
    filter.is_some()
}

/// After the trains moved: each loaded carriage's actors tick where it is now; a train whose
/// carriage an actor stalls stands still on its next tick.
pub fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let poses: Vec<(u32, usize, Frame)> = with_world(|w| {
        let r = &w.railway;
        let g = &r.net.graph;
        let mut out = Vec::new();
        for t in r.present_in(dim) {
            for c in 0..t.train.carriages.len().min(t.cars.len()) {
                let Some((pivot, front)) = t.train.level_pose(g, c, dim, t.heading) else {
                    continue;
                };
                out.push((t.id, c, Frame::new(pivot, front, t.heading)));
            }
        }
        out
    })
    .unwrap_or_default();
    // Only the carriages over loaded chunks are placed, so only theirs have their blocks hashed.
    let loaded: Vec<&(u32, usize, Frame)> = poses
        .iter()
        .filter(|(_, _, frame)| lv.is_loaded(frame.pivot.map(|v| v.floor() as i32)))
        .collect();
    let hashes: Vec<u64> = with_world(|w| {
        let trains = &w.railway.trains;
        loaded
            .iter()
            .map(|(train, car, _)| {
                trains
                    .iter()
                    .find(|t| t.id == *train)
                    .and_then(|t| t.cars.get(*car))
                    .map_or(0, |blocks| colliders::blocks_hash(blocks))
            })
            .collect()
    })
    .unwrap_or_default();
    for ((train, car, frame), hash) in loaded.into_iter().zip(hashes) {
        let (centre, turns) = frame.actor_pose();
        let pose = create_engine::collider::Pose { centre, turns };
        let owner = colliders::Owner::Carriage(*train, *car);
        let carrier = colliders::Carrier::Own(colliders::CARRIAGE);
        let blocks = || {
            with_world(|w| {
                let t = w.railway.trains.iter().find(|t| t.id == *train)?;
                t.cars.get(*car).cloned()
            })
            .flatten()
            .unwrap_or_default()
        };
        colliders::place(lv, owner, carrier, pose, hash, blocks, super::car_state);
        super::structure_renderer::sync(lv, *train, *car, hash, blocks);
    }
    super::structure_renderer::prune(dim, |t, c| poses.iter().any(|p| (p.0, p.1) == (t, c)));
    super::structure_renderer::set_shown(dim);
    CARRIED.with_borrow_mut(|m| {
        m.retain(|k, _| k.0 != dim || poses.iter().any(|(t, c, _)| (*t, *c) == (k.1, k.2)));
    });
    LAST.with_borrow_mut(|m| {
        m.retain(|k, _| k.0 != dim || poses.iter().any(|(t, c, _)| (*t, *c) == (k.1, k.2)));
    });
    for (train, car, frame) in &poses {
        run_over(lv, *train, *car, frame);
    }
    if poses.is_empty() {
        return;
    }
    let mut stalled: HashMap<u32, bool> = HashMap::new();
    for (train, car, frame) in poses {
        let key = (dim, train, car);
        let mut carried = match CARRIED.with_borrow_mut(|m| m.remove(&key)) {
            Some(c) => c,
            None => {
                let blocks = with_world(|w| {
                    let t = w.railway.trains.iter().find(|t| t.id == train)?;
                    t.cars.get(car).cloned()
                })
                .flatten()
                .unwrap_or_default();
                carriage_actors(&*lv.host, train, car, &blocks)
            }
        };
        if carried.actors.is_empty() {
            CARRIED.with_borrow_mut(|m| m.insert(key, carried));
            continue;
        }
        let under = frame.pivot.map(|v| v.floor() as i32);
        if !lv.is_loaded(under) {
            CARRIED.with_borrow_mut(|m| m.insert(key, carried));
            continue;
        }
        let (at, turns) = frame.actor_pose();
        let storage = super::cargo::key(train, car);
        let s = on_carriage(&frame, || {
            actors::tick_posed_actors(lv, storage, &mut carried, at, &turns)
        });
        carried.stalled = s;
        *stalled.entry(train).or_default() |= s;
        CARRIED.with_borrow_mut(|m| m.insert(key, carried));
    }
    with_world(|w| {
        for t in &mut w.railway.trains {
            if let Some(&s) = stalled.get(&t.id) {
                t.train.stalled = s;
            }
        }
    });
}

/// Carriage `car` of train `train`'s actors found again from its `blocks`, with the contraption
/// controls it carries (`cargo`'s extras) turning their kinds off (`startMoving`). A carriage's
/// interfaces never stall it (`onCarriage`): `cargo` runs them.
fn carriage_actors(
    host: &dyn crate::platform::Host,
    train: u32,
    car: usize,
    blocks: &[([i32; 3], u32)],
) -> Carried {
    let found = actors::structure_actors(host, blocks, super::car_state);
    let mut carried = super::cargo::with_extras(super::cargo::key(train, car), found);
    carried
        .actors
        .retain(|a| !matches!(a.kind, create_engine::actors::Kind::Interface { .. }));
    carried
}

/// Train `train` comes apart: its actors stop, in every level it was ticked in
/// (`Contraption.stop`: their cracks go, deployers let go of what they broke).
pub fn disassembled(lv: &mut ServerLevel<'_>, train: u32) {
    let list: Vec<((usize, u32, usize), Carried)> = CARRIED.with_borrow_mut(|m| {
        let keys: Vec<_> = m.keys().filter(|k| k.1 == train).copied().collect();
        keys.into_iter()
            .filter_map(|k| m.remove(&k).map(|c| (k, c)))
            .collect()
    });
    for ((_, t, c), mut carried) in list {
        actors::cancel_actors(lv, super::cargo::key(t, c), &mut carried);
    }
}

/// `ContraptionCollider.handleDamageFromTrain` for carriage `car` of `train`, posed `frame`:
/// an entity on the ground the carriage's blocks newly meet while it moves faster than 0.35
/// blocks a tick (and faster than the entity, by as much) is hurt by 16 times that difference
/// (twice for a monster; not a creative or spectating player), with a critical hit's sound, and
/// thrown along the carriage's way and up; one it kills gives the driver `TRAIN_ROADKILL`.
/// Hurts with Create's `run_over` damage type. The entity is
/// not stopped by the carriage: that is the moving-collider gap (`ContraptionCollider`).
fn run_over(lv: &mut ServerLevel<'_>, train: u32, car: usize, frame: &Frame) {
    let dim = lv.dim;
    let key = (dim, train, car);
    let (last, touching, grounded, stood) = LAST.with_borrow(|m| m.get(&key).cloned()).unwrap_or((
        frame.pivot,
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ));
    // A tick older; those standing on it this tick start again at 0.
    let mut now_stood: Vec<(u32, u8)> = stood
        .iter()
        .filter(|(_, t)| *t < STOOD_TICKS)
        .map(|(e, t)| (*e, t + 1))
        .collect();
    let motion: [f64; 3] = std::array::from_fn(|i| frame.pivot[i] - last[i]);
    let speed = (motion[0] * motion[0] + motion[1] * motion[1] + motion[2] * motion[2]).sqrt();
    let mut now_touching = Vec::new();
    let mut now_grounded = Vec::new();
    if speed > 0.35 {
        let blocks = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            t.cars.get(car).cloned()
        })
        .flatten()
        .unwrap_or_default();
        let solid: std::collections::HashSet<[i32; 3]> = blocks.iter().map(|(o, _)| *o).collect();
        // The carriage's box in the world, from its blocks' corners.
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for o in &solid {
            for c in 0..8 {
                let corner = [
                    f64::from(o[0] + (c & 1)),
                    f64::from(o[1] + ((c >> 1) & 1)),
                    f64::from(o[2] + ((c >> 2) & 1)),
                ];
                let w = frame.to_world(corner);
                for i in 0..3 {
                    lo[i] = lo[i].min(w[i]);
                    hi[i] = hi[i].max(w[i]);
                }
            }
        }
        let found = if solid.is_empty() {
            Vec::new()
        } else {
            // `bounds.inflate(2)`: the game's collider carries an entity out of the
            // carriage's blocks, so it is flush against them, not inside their box.
            lv.level
                .entities_in(&*lv.host, lo.map(|v| v - 2.0), hi.map(|v| v + 2.0))
                .unwrap_or_default()
        };
        let drivers = super::controls::drivers(train);
        for e in found {
            let host: &dyn crate::platform::Host = &*lv.host;
            if lv.host.item_entity(e).is_some() || lv.host.living(e).is_none() {
                continue;
            }
            let Some([emin, emax]) = e.bounding_box(host) else {
                continue;
            };
            // Any corner or the middle of its box, or where it stood a carriage's move ago,
            // inside one of the carriage's blocks: the game's collider has already carried the
            // entity out of them, ahead of the carriage, as `ContraptionCollider`'s collision
            // response does before it calls `handleDamageFromTrain`.
            let meets = (0..9).any(|c| {
                let p = if c == 8 {
                    std::array::from_fn(|i| (emin[i] + emax[i]) / 2.0)
                } else {
                    [
                        if c & 1 == 0 { emin[0] } else { emax[0] },
                        if c & 2 == 0 { emin[1] + 0.05 } else { emax[1] },
                        if c & 4 == 0 { emin[2] } else { emax[2] },
                    ]
                };
                [0.0, 0.5, 1.0].iter().any(|k| {
                    let at = std::array::from_fn(|i| p[i] - motion[i] * k);
                    solid.contains(&frame.to_local(at).map(|v| v.floor() as i32))
                })
            });
            let on_ground = e.on_ground(host) == Some(true);
            if on_ground {
                now_grounded.push(e.id());
            }
            let feet = e.position(host).unwrap_or(frame.pivot);
            if stands_on(feet, motion, |at| {
                solid.contains(&frame.to_local(at).map(|v| v.floor() as i32))
            }) {
                now_stood.retain(|(id, _)| *id != e.id());
                now_stood.push((e.id(), 0));
            }
            if !meets {
                continue;
            }
            now_touching.push(e.id());
            // `entity.onGround()` is read before the collision pushes it: the game's collider has
            // already moved it this tick, so it is on the ground now or was last tick.
            if touching.contains(&e.id()) || !(on_ground || grounded.contains(&e.id())) {
                continue;
            }
            // One standing on the carriage, or lately, rides it (`collidingEntities`).
            if now_stood.iter().any(|(id, _)| *id == e.id()) {
                continue;
            }
            let v = e.delta_movement(host).unwrap_or_default();
            let diff: [f64; 3] = std::array::from_fn(|i| motion[i] - v[i]);
            let mut damage = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt();
            if damage <= 0.35 {
                continue;
            }
            let player = e
                .kind(host)
                .is_some_and(|k| k.name(host) == "minecraft:player");
            if player
                && let Some(p) = e.uuid(&mut *lv.host).and_then(|u| lv.host.player(u))
                && (crate::glue::items::creative(&*lv.host, p)
                    || e.spectator(&*lv.host) == Some(true))
            {
                continue;
            }
            if e.classification(&*lv.host) == Some(crate::platform::MobCategory::Monster) {
                damage *= 2.0;
            }
            let amount = (damage * 16.0).floor() as f32;
            let _ = e.hurt(&mut *lv.host, "create:run_over", amount, None, None);
            let at = e.position(&*lv.host).unwrap_or(frame.pivot);
            let _ = lv.level.play_sound(
                &mut *lv.host,
                "minecraft:entity.player.attack.crit",
                at,
                crate::platform::SoundSource::Neutral,
                1.0,
                0.75,
                None,
            );
            // `entity.setDeltaMovement(entityMotion)` and `hurtMarked`: the motion is set, no longer
            // than 3.
            let thrown = create_engine::trains::run_over_motion(v, motion, damage);
            let _ = e.set_delta_movement(&mut *lv.host, thrown);
            let _ = e.sync_velocity(&mut *lv.host);
            let dead = lv
                .host
                .living(e)
                .is_some_and(|l| l.alive(&*lv.host) != Some(true));
            if dead {
                for d in &drivers {
                    if let Some(p) = lv.host.player(*d) {
                        crate::glue::advancements::award(&mut *lv.host, p, "train_roadkill");
                    }
                }
            }
        }
    }
    LAST.with_borrow_mut(|m| m.insert(key, (frame.pivot, now_touching, now_grounded, now_stood)));
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{CONTROLS, ROLLER, TestServer, isolated_assembly};
    use super::*;
    use crate::glue::contraptions::num;
    use crate::glue::world::with_test_world;
    use create_engine::actors::{Controls, Kind};

    #[test]
    fn carriage_actors_are_turned_off_by_the_controls_it_carries() {
        isolated_assembly(
            "glue::trains::actors::tests::carriage_actors_are_turned_off_by_the_controls_it_carries",
            || {
                let (train, car, origin) = (7, 1, [10, 64, 20]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let roller = Some(Kind::Roller.item().to_owned());
                s.place([11, 64, 20], CONTROLS);
                world.dims[0].controls.insert(
                    [11, 64, 20],
                    Controls {
                        filter: roller,
                        disabled: true,
                        powered: false,
                    },
                );
                let blocks = [
                    ([0, 0, 0], num(s.state(ROLLER))),
                    ([1, 0, 0], num(s.state(CONTROLS))),
                ];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let disabled = |lv: &ServerLevel<'_>| {
                        let carried = carriage_actors(&*lv.host, train, car, &blocks);
                        assert_eq!(carried.actors.len(), 1);
                        carried.actors[0].disabled
                    };
                    assert!(!disabled(&lv));

                    super::super::cargo::carry(&mut lv, train, car, origin, &blocks);
                    assert!(disabled(&lv));
                    // A carriage click changes both the running actor and its saved filter.
                    let state = |lv: &ServerLevel<'_>| shown_actors(lv, train, car, &blocks);
                    let check_state = |lv: &ServerLevel<'_>| {
                        let view = state(lv);
                        assert_eq!(
                            view.get(&"Off".into()),
                            Some(&crate::platform::Tag::IntArray(if disabled(lv) {
                                vec![0, 0, 0]
                            } else {
                                vec![]
                            }))
                        );
                        disabled(lv)
                    };
                    assert!(check_state(&lv));
                    assert!(!switch_controls(&mut lv, None, train, car, [0; 3], origin));
                    assert!(switch_controls(
                        &mut lv,
                        None,
                        train,
                        car,
                        [1, 0, 0],
                        origin
                    ));
                    assert!(!check_state(&lv));
                    assert!(switch_controls(
                        &mut lv,
                        None,
                        train,
                        car,
                        [1, 0, 0],
                        origin
                    ));
                    assert!(check_state(&lv));
                    let saved = super::super::cargo::to_nbt(&lv, train, car + 1);
                    forget();
                    super::super::cargo::forget();
                    super::super::cargo::from_nbt(&lv, train, saved.as_ref());
                    assert!(check_state(&lv));
                    forget();
                    super::super::cargo::forget();
                    assert!(!disabled(&lv));
                });
            },
        );
    }

    #[test]
    fn train_deployer_draws_from_its_own_car_once_and_keeps_the_hand_on_reload() {
        isolated_assembly(
            "glue::trains::actors::tests::train_deployer_draws_from_its_own_car_once_and_keeps_the_hand_on_reload",
            || {
                use super::super::{cargo, test_server::DEPLOYER};
                use crate::platform::{Compound, ItemStack, Tag};
                use create_engine::deployer::Deployer;
                let (mut server, world) = TestServer::with_carts(&[], |_| {});
                let local = [0, 1, -3];
                let blocks = [(local, num(server.state(DEPLOYER)))];
                let train = 42;
                let key = cargo::key(train, 0);
                let other = cargo::key(train, 1);
                with_test_world(world, || {
                    let mut lv = server.level();
                    let held = Tag::List(vec![Tag::Compound(Compound::from([
                        ("pos".into(), Tag::IntArray(local.to_vec())),
                        ("size".into(), Tag::Int(0)),
                        ("items".into(), Tag::List(vec![])),
                        (
                            "held".into(),
                            Tag::Compound(Compound::from([(
                                "deployer".into(),
                                crate::glue::processing::deployers_to_nbt(&[(
                                    [0; 3],
                                    Deployer::default(),
                                )]),
                            )])),
                        ),
                    ]))]);
                    actors::storage_from_nbt(&lv, key, Some(&held));
                    let diamond =
                        crate::glue::processing::stacks::stack(&*lv.host, "minecraft:diamond", 3)
                            .unwrap();
                    actors::lend_storage(
                        0,
                        other,
                        vec![([0, 2, -3], vec![Some(diamond.clone())].into())],
                    );
                    let count = |k| {
                        actors::carried_storage(0, k).unwrap()[0].1[0]
                            .as_ref()
                            .map(ItemStack::count)
                    };
                    let mut c = carriage_actors(&*lv.host, train, 0, &blocks);
                    assert_eq!(c.actors.len(), 1);
                    let mut step = |lv: &mut ServerLevel<'_>, z: f64| {
                        let f = Frame::new([190.5, 64., z], [0., 0., -1.], [0, -1]);
                        let (at, turns) = f.actor_pose();
                        actors::tick_posed_actors(lv, key, &mut c, at, &turns);
                    };
                    step(&mut lv, -336.5);
                    step(&mut lv, -337.5);
                    assert!(actors::visible_hands(0, key).is_empty());
                    assert_eq!(count(other), Some(3));
                    actors::lend_storage(0, key, vec![([0, 2, -3], vec![Some(diamond)].into())]);
                    step(&mut lv, -338.5);
                    step(&mut lv, -339.5);
                    assert_eq!(count(key), Some(2));
                    assert_eq!(count(other), Some(3));
                    let hands = actors::visible_hands(0, key);
                    assert_eq!(hands.len(), 1);
                    let data = cargo::to_nbt(&lv, train, 2);
                    let _ = actors::take_lent(&lv, key);
                    let _ = actors::take_lent(&lv, other);
                    cargo::from_nbt(&lv, train, data.as_ref());
                    assert_eq!(count(key), Some(2));
                    assert_eq!(count(other), Some(3));
                    assert_eq!(actors::visible_hands(0, key), hands);
                });
            },
        );
    }

    /// A player standing on a carriage's chest (0.875 high) or planks is on it, also where
    /// the server has it a few of the carriage's moves behind; one on the ground in front of or
    /// beside it is not.
    #[test]
    fn who_stands_on_a_carriage_is_not_run_over_by_it() {
        // A deck block at x 0..1 and a chest at x 1..2, y 65..66, the carriage running +x at
        // a block a tick.
        let solid = |at: [f64; 3]| {
            let c = at.map(|v| v.floor() as i32);
            c[1] == 65 && (0..=1).contains(&c[0]) && c[2] == 0
        };
        let motion = [1.0, 0.0, 0.0];
        assert!(stands_on([1.5, 65.875, 0.5], motion, solid), "on the chest");
        assert!(stands_on([0.5, 66.0, 0.5], motion, solid), "on the deck");
        assert!(
            stands_on([-1.5, 65.875, 0.5], motion, solid),
            "on the chest, as a client two ticks behind had it"
        );
        assert!(
            !stands_on([4.5, 64.0, 0.5], motion, solid),
            "on the ground ahead"
        );
        assert!(!stands_on([0.5, 64.0, 2.5], motion, solid), "beside it");
        assert!(
            !stands_on([1.5, 68.0, 0.5], motion, solid),
            "jumped high above it"
        );
    }
}

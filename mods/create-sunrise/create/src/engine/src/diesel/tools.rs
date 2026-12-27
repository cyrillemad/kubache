//! The mod's hand tools: the chemical sprayer and the lighter (`ChemicalSprayerItem`,
//! `ChemicalSprayerProjectileEntity`, `LighterItem`, `FueledToolItem`), the hammer
//! (`HammerItem`, the `createdieselgenerators:hammering` recipes). D6.
//!
//! Only the rules live here, with no game types: how much a tool holds, what a use tick does with
//! its fluid, how a sprayed shot flies and what it does where it lands, how the lighter's lid
//! goes. The glue (`glue::diesel::tools`) reads the stacks and the world and applies the answers.

use super::fuel::Fuels;
use crate::tank::Fluid;

pub const SPRAYER: &str = "createdieselgenerators:chemical_sprayer";
pub const SPRAYER_LIGHTER: &str = "createdieselgenerators:chemical_sprayer_lighter";
pub const LIGHTER: &str = "createdieselgenerators:lighter";
pub const HAMMER: &str = "createdieselgenerators:hammer";

/// The items with a tank of their own (`FueledToolItem`).
pub const FUELED: [&str; 3] = [SPRAYER, SPRAYER_LIGHTER, LIGHTER];

/// `CDGConfig.TOOL_CAPACITY`: 200 mB.
pub const BASE_CAPACITY: u32 = 200;
/// `CDGConfig.TOOL_CAPACITY_ENCHANTMENT`: 100 mB a level of Create's Capacity.
pub const CAPACITY_PER_LEVEL: u32 = 100;
/// The enchantment that grows the tank (`AllEnchantments.CAPACITY`).
pub const CAPACITY_ENCHANTMENT: &str = "create:capacity";

/// `FueledToolItem.getCapacity`: the base and 100 mB a level of Capacity.
pub fn capacity(capacity_level: u32) -> u32 {
    BASE_CAPACITY.saturating_add(CAPACITY_PER_LEVEL.saturating_mul(capacity_level))
}

/// `getBarColor`: the tools' fill bar.
pub const BAR_COLOR: u32 = 0xEFEFEF;

/// `isBarVisible` and `getBarWidth`: shown while the tank holds anything, 13 pixels when full
/// (`Math.round` of a float).
pub fn bar(amount: u32, capacity: u32) -> Option<u8> {
    if amount == 0 || capacity == 0 {
        return None;
    }
    let width = (13.0f32 * (amount as f32 / capacity as f32) + 0.5).floor();
    Some(width.clamp(0.0, 255.0) as u8)
}

/// `FuelType.getTypeFor(fluid).normal().speed() != 0` (and `isFlammable`, the same test).
pub fn flammable(fluid: Fluid, fuels: &Fuels) -> bool {
    fuels.of(fluid.id()).flammable()
}

/// CORE-EXPLODE-01: keep all fuel blasts off until multiplayer verification.
/// Independent of block protection and of ordinary fuel use (engines, flames).
pub const FUEL_EXPLOSIONS: bool = false;

pub fn detonates(fluid: Fluid, fuels: &Fuels) -> bool {
    FUEL_EXPLOSIONS && flammable(fluid, fuels)
}

/// `fluid.isSame(Fluids.LAVA)`: lava, still or flowing.
fn is_lava(fluid: Fluid) -> bool {
    matches!(fluid.id(), "minecraft:lava" | "minecraft:flowing_lava")
}

// ---- the chemical sprayer ----

/// `ChemicalSprayerItem.getUseDuration`.
pub const SPRAY_USE_DURATION: i32 = 1000;

/// What one use tick of a sprayer does on the server (`onUseTick`, `count` the ticks of use
/// left): a shot every other tick, and the tank written back every 25th.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SprayTick {
    pub shoot: bool,
    /// The amount to write into the stack, if this tick writes (`writeFluid`).
    pub write: Option<u32>,
}

/// `onUseTick` on the server. The tank is read afresh each tick (`readFluid` copies it); a shot
/// takes 1 mB from that copy, and only the 25th ticks write the copy back. So a survival
/// player's tank loses 1 mB on the ticks that are both even and a 25th (every 50), as in Java;
/// a creative player's never.
pub fn spray_tick(amount: u32, count: i32, creative: bool) -> Option<SprayTick> {
    if amount == 0 {
        return None;
    }
    let shoot = count % 2 == 0;
    let after = if shoot { amount - 1 } else { amount };
    let write = (!creative && count % 25 == 0).then_some(after);
    Some(SprayTick { shoot, write })
}

/// The kind of a shot (`ChemicalSprayerProjectileEntity.spray`'s `fire` and `cooling`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shot {
    /// A fuel out of the sprayer with a lighter, or lava.
    pub fire: bool,
    /// Water.
    pub cooling: bool,
}

/// `onUseTick`: `(fire && lighter) || lava`, `water`.
pub fn shot(fluid: Fluid, lighter: bool, fuels: &Fuels) -> Shot {
    Shot {
        fire: (flammable(fluid, fuels) && lighter) || is_lava(fluid),
        cooling: fluid.is_water(),
    }
}

/// The shot's box (`sized(0.5f, 0.5f)`).
pub const SHOT_SIZE: f64 = 0.5;
/// Where the shot starts: the sprayer's holder's feet and 1.5 up.
pub const SHOT_HEIGHT: f64 = 1.5;
/// `shootFromRotation(.., 0.0f, 1.0f, 1.0f)`: its speed and inaccuracy.
pub const SHOT_SPEED: f64 = 1.0;
pub const SHOT_INACCURACY: f64 = 1.0;
/// `new Random().nextFloat(-5, 5)`: the spread added to each of the holder's angles.
pub const SPREAD: f32 = 5.0;
/// The pull down each tick (`getDeltaMovement().add(0, -0.015, 0)`).
pub const GRAVITY: f64 = 0.015;
/// `AbstractHurtingProjectile.getInertia`, and 0.8 in water.
pub const INERTIA: f64 = 0.95;
pub const WATER_INERTIA: f64 = 0.8;

/// `Projectile.shootFromRotation` and `shoot`: the heading of angles `x_rot` (pitch) and
/// `y_rot` (yaw) in degrees, normalised, turned by `triangle` (three draws of
/// `random.triangle(0, 0.0172275 * inaccuracy)`, already drawn), times the speed; the holder's
/// own movement is added (its vertical part only while airborne).
pub fn aim(
    x_rot: f32,
    y_rot: f32,
    triangle: [f64; 3],
    holder_motion: [f64; 3],
    on_ground: bool,
) -> [f64; 3] {
    use crate::place::{mth_cos as cos, mth_sin};
    let rad = std::f32::consts::PI / 180.0;
    let x = -mth_sin(y_rot * rad) * cos(x_rot * rad);
    let y = -mth_sin(x_rot * rad);
    let z = cos(y_rot * rad) * cos(x_rot * rad);
    let v = [f64::from(x), f64::from(y), f64::from(z)];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let n = if len < 1.0e-4 {
        [0.0; 3]
    } else {
        v.map(|c| c / len)
    };
    let m = std::array::from_fn::<f64, 3, _>(|i| (n[i] + triangle[i]) * SHOT_SPEED);
    [
        m[0] + holder_motion[0],
        m[1] + if on_ground { 0.0 } else { holder_motion[1] },
        m[2] + holder_motion[2],
    ]
}

/// `random.triangle(0, 0.0172275 * inaccuracy)`'s width.
pub const TRIANGLE: f64 = 0.0172275 * SHOT_INACCURACY;

/// `RandomSource.triangle(mode, deviation)` from two draws in `[0, 1)`.
pub fn triangle(a: f64, b: f64) -> f64 {
    TRIANGLE * (a - b)
}

/// The tick's movement before the shot is moved: the pull down added first, as
/// `ChemicalSprayerProjectileEntity.tick` does before it looks for a hit.
pub fn pulled(motion: [f64; 3]) -> [f64; 3] {
    [motion[0], motion[1] - GRAVITY, motion[2]]
}

/// The movement left for the next tick once the shot has moved by `motion`: slowed by the
/// inertia, more in water (`isInWater`, as the tick began).
pub fn slowed(motion: [f64; 3], in_water: bool) -> [f64; 3] {
    let f = if in_water { WATER_INERTIA } else { INERTIA };
    motion.map(|v| v * f)
}

/// `AABB.clip` of the box `[lo, hi]` by the segment `from`→`to`: where the segment enters it
/// through a face it is moving into, strictly between its ends. A segment starting inside
/// meets nothing (no face is entered), so a shot leaves its holder's box freely.
pub fn clip_box(lo: [f64; 3], hi: [f64; 3], from: [f64; 3], to: [f64; 3]) -> Option<f64> {
    const EPS: f64 = 1.0e-7;
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let mut best = 1.0f64;
    let mut found = false;
    for axis in 0..3 {
        let plane = if d[axis] > EPS {
            lo[axis]
        } else if d[axis] < -EPS {
            hi[axis]
        } else {
            continue;
        };
        let t = (plane - from[axis]) / d[axis];
        if t <= 0.0 || t >= best {
            continue;
        }
        let inside = (0..3).filter(|&o| o != axis).all(|o| {
            let c = from[o] + t * d[o];
            c > lo[o] - EPS && c < hi[o] + EPS
        });
        if inside {
            best = t;
            found = true;
        }
    }
    found.then_some(best)
}

/// `ProjectileUtil.getEntityHitResult` with its 0.3 margin: the nearest of `boxes` the segment
/// enters (`AABB.clip` of each grown box), with where.
pub const HIT_MARGIN: f64 = 0.3;

pub fn entity_hit<T>(
    from: [f64; 3],
    to: [f64; 3],
    boxes: impl IntoIterator<Item = (T, [[f64; 3]; 2])>,
) -> Option<(T, [f64; 3])> {
    let mut best: Option<(f64, T)> = None;
    for (id, [lo, hi]) in boxes {
        let lo = lo.map(|v| v - HIT_MARGIN);
        let hi = hi.map(|v| v + HIT_MARGIN);
        let Some(t) = clip_box(lo, hi, from, to) else {
            continue;
        };
        if best.as_ref().is_none_or(|(b, _)| t < *b) {
            best = Some((t, id));
        }
    }
    best.map(|(t, id)| (id, std::array::from_fn(|i| from[i] + t * (to[i] - from[i]))))
}

/// What a shot does to the entity it hits (`onHitEntity`), by its kind and fluid, in Java's
/// order of tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OnEntity {
    /// `setRemainingFireTicks(+100)`, `hurt(inFire, 2)`.
    Ignite { fire_ticks: i32, damage: f32 },
    /// `clearFire`; an enderman also takes `hurt(generic, 0.5)`.
    Cool { enderman_damage: f32 },
    /// The potion's effects on a living target that potions affect: instant ones at half
    /// strength (`applyInstantenousEffect(.., 0.5)`), the rest added whole.
    Potion { instant_scale: f64 },
    /// `removeEffectsCuredBy(EffectCures.MILK)` on a living target that potions affect.
    Milk,
    /// `hurt(generic, 0.5)`.
    Hurt { damage: f32 },
}

pub fn on_entity(shot: Shot, fluid: Fluid) -> OnEntity {
    if shot.fire {
        OnEntity::Ignite {
            fire_ticks: 100,
            damage: 2.0,
        }
    } else if shot.cooling {
        OnEntity::Cool {
            enderman_damage: 0.5,
        }
    } else if matches!(fluid, Fluid::Potion(_)) {
        OnEntity::Potion { instant_scale: 0.5 }
    } else if fluid.milk_tagged() {
        OnEntity::Milk
    } else {
        OnEntity::Hurt { damage: 0.5 }
    }
}

/// What a burning shot does in the fluid it is in, each tick: an explosive fluid makes it
/// explode (`level.explode(.., 3, BLOCK)`; the port's explosion leaves blocks whole, owner's
/// decision 14); water ahead puts it out, and a lava shot is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InFluid {
    Nothing,
    Explode,
    Doused { gone: bool },
}

/// The power of a burning shot's explosion.
pub const SHOT_EXPLOSION: f32 = 3.0;

pub fn in_fluid(
    shot: Shot,
    here: Option<Fluid>,
    ahead_is_water: bool,
    carried: Fluid,
    fuels: &Fuels,
) -> InFluid {
    if !shot.fire {
        return InFluid::Nothing;
    }
    if here.is_some_and(|f| detonates(f, fuels)) {
        return InFluid::Explode;
    }
    if ahead_is_water {
        return InFluid::Doused {
            gone: is_lava(carried),
        };
    }
    InFluid::Nothing
}

// ---- the lighter ----

/// `LighterState`, kept on the stack (`createdieselgenerators:lighter_state`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LighterState {
    #[default]
    Closed,
    Open,
    OpenIgnited,
}

impl LighterState {
    /// `getSerializedName`.
    pub fn name(self) -> &'static str {
        match self {
            LighterState::Closed => "closed",
            LighterState::Open => "open",
            LighterState::OpenIgnited => "open_ignited",
        }
    }

    pub fn of_name(name: &str) -> Option<LighterState> {
        Some(match name {
            "closed" => LighterState::Closed,
            "open" => LighterState::Open,
            "open_ignited" => LighterState::OpenIgnited,
            _ => return None,
        })
    }
}

/// `LighterItem.use`: a closed lighter (or one never opened) opens, lit if its fluid burns
/// (taking 1 mB), unlit when sneaking; an open one closes. The new state and the millibuckets
/// taken.
pub fn lighter_use(
    state: Option<LighterState>,
    sneaking: bool,
    flammable: bool,
) -> (LighterState, u32) {
    match state {
        None | Some(LighterState::Closed) => {
            if sneaking {
                (LighterState::Open, 0)
            } else if flammable {
                (LighterState::OpenIgnited, 1)
            } else {
                (LighterState::Open, 0)
            }
        }
        Some(_) => (LighterState::Closed, 0),
    }
}

/// `LighterItem.inventoryTick`: a lit lighter whose fluid no longer burns goes out.
pub fn lighter_inventory_tick(
    state: Option<LighterState>,
    flammable: bool,
) -> Option<LighterState> {
    (state == Some(LighterState::OpenIgnited) && !flammable).then_some(LighterState::Open)
}

/// `LighterItem.useOn` after a lit lighter has lit a block or set fire: with an empty tank the
/// lighter goes out and the use fails (the block was lit all the same), else a burning fluid
/// loses 1 mB. The new state, the millibuckets taken, and whether the use failed.
pub fn lighter_lit(amount: u32, flammable: bool) -> (LighterState, u32, bool) {
    if amount == 0 {
        return (LighterState::Open, 0, true);
    }
    (LighterState::OpenIgnited, u32::from(flammable), false)
}

/// The power of a lit lighter's explosion when it lies in a burning fluid
/// (`onEntityItemUpdate`: `explode(.., 1, true, BLOCK)`).
pub const LIGHTER_EXPLOSION: f32 = 1.0;

// ---- the hammer ----

/// `HammerItem.getUseDuration`.
pub const HAMMER_USE_DURATION: i32 = 90;
/// `onUseTick`: the anvil sound and 30 crumbs every 10 ticks.
pub const HAMMER_BEAT: i64 = 10;
pub const HAMMER_CRUMBS: u32 = 30;

/// `HammerItemRenderer`: the swing's phase `time` from the animation clock (ticks and the
/// frame's part of one), `-0.5` to `0.5` over 10 ticks.
pub fn hammer_phase(ticks: f32) -> f32 {
    (ticks % 10.0) / 10.0 - 0.5
}

/// The hammer head's angle in each view of `HammerItemRenderer`, from [`hammer_phase`]:
/// in a fixed view (`|t³|·300`), in third person (`|t³|·-180 + 80`), in first person
/// (`|t³|·400`).
pub fn hammer_swing(time: f32) -> [f32; 3] {
    let c = (time * time * time).abs();
    [c * 300.0, c * -180.0 + 80.0, c * 400.0]
}

/// `CDGConfig.COMBUSTIBLES_BLOW_UP`'s blast (`GameEvents.onServerTick`): power 1, setting
/// fire, breaking blocks (`ExplosionInteraction.BLOCK`), at the fluid's cell corner.
pub const CHAIN_EXPLOSION: f32 = 1.0;

/// `GameEvents.onExplosion`: the cell whose burning fluid an explosion at `center` sets off, the
/// first of the cells `(int)(center + d)` for `d` in -2..2 on each axis (x, then y, then z) less
/// than 2 from it, inside the world (`in_world`), that `burns`. Only one an explosion: that
/// cell's fluid is taken away and blows up in turn, so a pool goes off a cell at a time.
pub fn chain_cell(
    center: [f64; 3],
    in_world: impl Fn([i32; 3]) -> bool,
    burns: impl Fn([i32; 3]) -> bool,
) -> Option<[i32; 3]> {
    for x in -2i32..2 {
        for y in -2i32..2 {
            for z in -2i32..2 {
                // Java's `(int)` casts toward zero.
                let cell = [
                    (f64::from(x) + center[0]) as i32,
                    (f64::from(y) + center[1]) as i32,
                    (f64::from(z) + center[2]) as i32,
                ];
                if !in_world(cell) || f64::from(x * x + y * y + z * z).sqrt() >= 2.0 {
                    continue;
                }
                if burns(cell) {
                    return Some(cell);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diesel::fuel::{FuelType, Fuels, PerEngine};

    fn fuels() -> Fuels {
        let burns = PerEngine {
            speed: 96.0,
            strength: 1.0,
            burn_rate: 0.05,
        };
        Fuels::new(vec![(
            FuelType {
                id: "createdieselgenerators:diesel".into(),
                normal: burns,
                modular: burns,
                huge: burns,
                sound_pitch: 1.0,
                burner_multiplier: 1.0,
            },
            vec![
                "createdieselgenerators:diesel".into(),
                "createdieselgenerators:flowing_diesel".into(),
            ],
        )])
    }

    fn diesel() -> Fluid {
        Fluid::of_registry_id("createdieselgenerators:diesel").expect("diesel")
    }

    #[test]
    fn capacity_grows_by_a_hundred_a_level() {
        assert_eq!(capacity(0), 200);
        assert_eq!(capacity(1), 300);
        assert_eq!(capacity(3), 500);
    }

    #[test]
    fn the_bar_rounds_as_java_does() {
        assert_eq!(bar(0, 200), None);
        assert_eq!(bar(200, 200), Some(13));
        assert_eq!(bar(100, 200), Some(7)); // 6.5 rounds up
        assert_eq!(bar(1, 200), Some(0));
        assert_eq!(bar(8, 200), Some(1)); // 0.52
    }

    #[test]
    fn a_survival_sprayer_loses_a_millibucket_every_fifty_ticks() {
        // A whole use of 1000 ticks, counting down from 1000.
        let mut amount = 200u32;
        let mut shots = 0;
        for count in (1..=SPRAY_USE_DURATION).rev() {
            let Some(t) = spray_tick(amount, count, false) else {
                break;
            };
            shots += u32::from(t.shoot);
            if let Some(a) = t.write {
                amount = a;
            }
        }
        assert_eq!(shots, 500);
        assert_eq!(amount, 200 - 20);
    }

    #[test]
    fn a_creative_sprayer_never_writes() {
        for count in 1..=100 {
            assert_eq!(spray_tick(5, count, true).and_then(|t| t.write), None);
        }
        assert_eq!(spray_tick(0, 50, false), None);
    }

    #[test]
    fn what_burns_and_what_cools() {
        let f = fuels();
        let fire = Shot {
            fire: true,
            cooling: false,
        };
        assert_eq!(shot(diesel(), true, &f), fire);
        assert_eq!(shot(diesel(), false, &f), Shot::default());
        assert_eq!(shot(Fluid::Lava, false, &f), fire);
        assert_eq!(
            shot(Fluid::Water, true, &f),
            Shot {
                fire: false,
                cooling: true
            }
        );
    }

    #[test]
    fn hits_in_java_s_order() {
        let fire = Shot {
            fire: true,
            cooling: false,
        };
        assert!(matches!(
            on_entity(fire, Fluid::Milk),
            OnEntity::Ignite { .. }
        ));
        assert!(matches!(
            on_entity(Shot::default(), Fluid::Milk),
            OnEntity::Milk
        ));
        assert!(matches!(
            on_entity(Shot::default(), Fluid::Honey),
            OnEntity::Hurt { .. }
        ));
    }

    #[test]
    fn a_level_shot_flies_along_the_look() {
        // Yaw 0, pitch 0: south (+z).
        let v = aim(0.0, 0.0, [0.0; 3], [0.0; 3], true);
        assert!(v[0].abs() < 1e-3 && v[1].abs() < 1e-3);
        assert!((v[2] - 1.0).abs() < 1e-3);
        // Yaw 90: west (-x). Pitch -90: up, with the airborne holder's rise added.
        let w = aim(0.0, 90.0, [0.0; 3], [0.0; 3], true);
        assert!((w[0] + 1.0).abs() < 1e-3);
        let up = aim(-90.0, 0.0, [0.0; 3], [0.1, 0.2, 0.0], false);
        assert!((up[1] - 1.2).abs() < 1e-3 && (up[0] - 0.1).abs() < 1e-3);
    }

    #[test]
    fn a_shot_slows_and_falls() {
        let m = pulled([0.0, 0.0, 1.0]);
        assert_eq!(m, [0.0, -0.015, 1.0]);
        assert!((slowed(m, false)[2] - 0.95).abs() < 1e-12);
        assert!((slowed(m, true)[2] - 0.8).abs() < 1e-12);
    }

    #[test]
    fn a_segment_from_inside_a_box_meets_nothing() {
        let lo = [0.0, 0.0, 0.0];
        let hi = [1.0, 2.0, 1.0];
        assert_eq!(clip_box(lo, hi, [0.5, 1.5, 0.5], [0.5, 1.5, 1.5]), None);
        let t = clip_box(lo, hi, [0.5, 1.0, -1.0], [0.5, 1.0, 1.0]).expect("enters");
        assert!((t - 0.5).abs() < 1e-12);
        assert_eq!(clip_box(lo, hi, [0.5, 3.0, -1.0], [0.5, 3.0, 1.0]), None);
        let hit = entity_hit(
            [0.0, 0.5, -5.0],
            [0.0, 0.5, 5.0],
            [
                ("far", [[-0.5, 0.0, 2.0], [0.5, 1.0, 3.0]]),
                ("near", [[-0.5, 0.0, 0.0], [0.5, 1.0, 1.0]]),
            ],
        )
        .expect("hit");
        assert_eq!(hit.0, "near");
        assert!((hit.1[2] + 0.3).abs() < 1e-9);
    }

    #[test]
    fn a_burning_shot_leaves_fuel_intact_and_goes_out_in_water() {
        let f = fuels();
        let fire = Shot {
            fire: true,
            cooling: false,
        };
        let flowing = Fluid::of_registry_id("createdieselgenerators:flowing_diesel").unwrap();
        for fuel in [diesel(), flowing] {
            assert!(flammable(fuel, &f));
            assert!(shot(fuel, true, &f).fire);
            assert!(!detonates(fuel, &f));
            assert_eq!(
                in_fluid(fire, Some(fuel), false, diesel(), &f),
                InFluid::Nothing
            );
        }
        assert_eq!(
            in_fluid(fire, Some(Fluid::Water), true, Fluid::Lava, &f),
            InFluid::Doused { gone: true }
        );
        assert_eq!(
            in_fluid(fire, None, true, diesel(), &f),
            InFluid::Doused { gone: false }
        );
        assert_eq!(
            in_fluid(Shot::default(), Some(diesel()), false, diesel(), &f),
            InFluid::Nothing
        );
    }

    #[test]
    fn the_lighter_lid() {
        assert_eq!(
            lighter_use(None, false, true),
            (LighterState::OpenIgnited, 1)
        );
        assert_eq!(lighter_use(None, false, false), (LighterState::Open, 0));
        assert_eq!(
            lighter_use(Some(LighterState::Closed), true, true),
            (LighterState::Open, 0)
        );
        assert_eq!(
            lighter_use(Some(LighterState::OpenIgnited), false, true),
            (LighterState::Closed, 0)
        );
        assert_eq!(
            lighter_inventory_tick(Some(LighterState::OpenIgnited), false),
            Some(LighterState::Open)
        );
        assert_eq!(
            lighter_inventory_tick(Some(LighterState::Open), false),
            None
        );
        assert_eq!(lighter_lit(0, true), (LighterState::Open, 0, true));
        assert_eq!(lighter_lit(5, true), (LighterState::OpenIgnited, 1, false));
        for s in [
            LighterState::Closed,
            LighterState::Open,
            LighterState::OpenIgnited,
        ] {
            assert_eq!(LighterState::of_name(s.name()), Some(s));
        }
    }

    #[test]
    fn the_hammer_swings_over_ten_ticks() {
        assert_eq!(hammer_phase(0.0), -0.5);
        assert_eq!(hammer_phase(15.0), 0.0);
        let [fixed, third, first] = hammer_swing(-0.5);
        assert!((fixed - 37.5).abs() < 1e-4);
        assert!((third - 57.5).abs() < 1e-4);
        assert!((first - 50.0).abs() < 1e-4);
    }

    /// A burning pool goes off a cell at a time and the chain ends: every blast takes the cell
    /// it sets off away, so no pool outlasts its own cells.
    #[test]
    fn a_pool_blows_up_cell_by_cell_and_the_chain_ends() {
        use std::collections::HashSet;
        let mut pool: HashSet<[i32; 3]> = HashSet::new();
        for x in 0..4 {
            for y in 0..2 {
                for z in 0..4 {
                    pool.insert([x, y, z]);
                }
            }
        }
        let cells = pool.len();
        let mut blasts = vec![[1.5, 1.0, 1.5]];
        let mut steps = 0;
        while let Some(at) = blasts.pop() {
            if let Some(cell) = chain_cell(at, |c| c[1] >= -64, |c| pool.contains(&c)) {
                assert!(pool.remove(&cell), "a cell goes off once");
                blasts.push(cell.map(f64::from));
                steps += 1;
                assert!(steps <= cells, "the chain outlasts the pool");
            }
        }
        assert!(steps > 1, "one blast sets off the next");
        // What is left lies out of the last blast's reach; nothing blows up twice.
        assert_eq!(steps + pool.len(), cells);
    }

    /// The cells are Java's: offsets -2 to 1 cast toward zero, and only those nearer than 2.
    #[test]
    fn a_blast_reaches_the_cells_java_does() {
        let reach = |center: [f64; 3]| {
            let seen = std::cell::RefCell::new(Vec::new());
            chain_cell(
                center,
                |_| true,
                |c| {
                    seen.borrow_mut().push(c);
                    false
                },
            );
            seen.into_inner()
        };
        // An offset of -2 is 2 away, so the 27 offsets -1..=1 are looked at, x first.
        let near = reach([0.5, 0.5, 0.5]);
        assert_eq!(near.len(), 27);
        assert_eq!(near[0], [0, 0, 0], "-0.5 casts to 0, not -1");
        assert_eq!(near[26], [1, 1, 1]);
        assert_eq!(
            reach([-0.5, 0.0, 0.0])[13],
            [0, 0, 0],
            "the centre's own cell, cast"
        );
    }
}

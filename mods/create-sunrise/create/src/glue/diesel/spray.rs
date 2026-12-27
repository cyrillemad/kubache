//! The chemical sprayer's shot (`ChemicalSprayerProjectileEntity`, the rules are
//! `create_engine::diesel::tools`'): a 0.5 box carrying a drop of the sprayer's fluid, burning
//! (`fire`) or cooling. Each server tick it is pulled down, then looks for a block and an entity
//! along its move (`getHitResultOnMoveVector`), then moves and slows. What it hits: a burning
//! shot sets an entity on fire, a cooling one puts it out, a potion gives its effects (instant
//! ones at half strength), milk cures, anything else stings for half a heart; on a block a
//! cooling shot puts out fire round the face and a burning one sets fire there. A burning shot
//! cannot detonate fuel while CORE-EXPLODE-01's temporary restriction is in effect;
//! water before it puts it out, and a lava shot is gone.
//!
//! As in Java the shot has no owner (it may hit its holder once out of their box), no lifetime,
//! and never reads whether it is in water (its tick skips `baseTick`), so it always slows by
//! 0.95. The client draws no model: a drop of the fluid falls from it each tick, or a lava spark
//! every other tick from a burning one, which the game shows on fire.

use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec,
    BlockEntityDrawContext, ClientHost, ClipBlock, ClipFluid, ClipOutcome, CollisionContext,
    Compound, EntityPart, EntityRef, EntityRenderState, EntityRenderer, EntitySpawn,
    GeneralEntityCategory, GeneralEntityTickEvent, GeneralSavePolicy, Holder, HostBlockStates,
    HostTransaction, LevelRef, ParticleKey, ParticleOptions, PlayerRef, Registrar, ServerHost,
    SoundSource, SpawnBody, Tag,
};
use create_engine::diesel::fuel::fuels;
use create_engine::diesel::tools::{self as rules, InFluid, OnEntity, Shot};
use create_engine::tank::Fluid;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// `CDGEntityTypes.CHEMICAL_SPRAYER_PROJECTILE`.
pub(crate) const SHOT: &str = "createdieselgenerators:chemical_sprayer_projectile";

static SHOT_TYPE: OnceLock<crate::platform::EntityTypeKey> = OnceLock::new();

/// A shot's load (`stack`, `fire`, `cooling`, and the synced `DATA` the client reads).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Load {
    fluid: Option<Fluid>,
    shot: Shot,
}

static LOAD: RwLock<Option<AttachmentKey<Load>>> = RwLock::new(None);

fn load_key() -> Option<AttachmentKey<Load>> {
    LOAD.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `DATA`'s compound: `Fire`, `Cooling` and the `FluidStack` (1 mB of the fluid).
fn encode_load(load: &Load, with_kind: bool) -> Compound {
    let mut c = Compound::new();
    if with_kind {
        c.insert("Fire".into(), Tag::Byte(i8::from(load.shot.fire)));
        c.insert("Cooling".into(), Tag::Byte(i8::from(load.shot.cooling)));
    }
    if let Some(f) = load.fluid {
        c.insert(
            "FluidStack".into(),
            Tag::Compound(Compound::from([
                ("id".into(), Tag::String(f.key().as_str().into())),
                ("amount".into(), Tag::Int(1)),
            ])),
        );
    }
    c
}

fn decode_load(c: &Compound) -> Load {
    let flag = |k: &str| matches!(c.get(&k.into()), Some(Tag::Byte(1)));
    let fluid = match c.get(&"FluidStack".into()) {
        Some(Tag::Compound(s)) => match s.get(&"id".into()) {
            Some(Tag::String(id)) => Fluid::of_key(&id.to_string_lossy()),
            _ => None,
        },
        _ => None,
    };
    Load {
        fluid,
        shot: Shot {
            fire: flag("Fire"),
            cooling: flag("Cooling"),
        },
    }
}

/// Saved as Java saves it: the fluid only (`saveWithoutId`'s `FluidStack`); `fire` and `cooling`
/// are fields, so a reloaded shot is neither.
const LOAD_CODEC: AttachmentCodec<Load> = AttachmentCodec {
    encode: |load, _| Ok(Some(encode_load(load, false))),
    decode: |saved, _| Ok(decode_load(saved)),
};

/// Sent whole (`DATA`).
const LOAD_SYNC_CODEC: AttachmentSyncCodec<Load> = AttachmentSyncCodec {
    encode: |load, _, _initial| Ok(Some(encode_load(load, true))),
    decode: |saved, _| Ok(decode_load(saved)),
};

/// The particle types the shot shows.
struct Keys {
    item: ParticleKey,
    lava: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// The shot's type, data and parts.
pub(crate) fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        item: r.particle_key("minecraft:item"),
        lava: r.particle_key("minecraft:lava"),
    });
    // `sized(0.5f, 0.5f).clientTrackingRange(4).setUpdateInterval(20)`, `MobCategory.MISC`.
    match r.declare_general_entity(
        SHOT,
        GeneralEntityCategory::Misc,
        rules::SHOT_SIZE,
        rules::SHOT_SIZE,
        None,
        GeneralSavePolicy::Save,
        false,
        false,
        false,
        None,
        4,
        20,
        1,
        &[],
    ) {
        Ok(key) => {
            let _ = SHOT_TYPE.set(key);
        }
        Err(e) => {
            crate::create_log!("[createdieselgenerators] the sprayer's shot was refused: {e:?}")
        }
    }
    match r.register_attachment_type(
        AttachmentDescriptor::new("createdieselgenerators:sprayer_shot", Load::default)
            .serialize(LOAD_CODEC)
            .sync(LOAD_SYNC_CODEC),
    ) {
        Ok(key) => *LOAD.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[createdieselgenerators] the shot's data was refused: {e:?}"),
    }
    r.entity_part(SHOT, ShotPart);
}

pub(crate) fn entity_renderers(renderers: &mut dyn crate::platform::EntityRenderers) {
    renderers.register(SHOT.to_owned(), Arc::new(ShotPart));
}

/// `ChemicalSprayerProjectileEntity.spray`, placed and shot by `onUseTick`: from `player`'s feet
/// and 1.5 up, along their look turned up to 5° each way, with their own movement.
pub(crate) fn spray(
    host: &mut dyn ServerHost,
    level: LevelRef,
    player: PlayerRef,
    fluid: Fluid,
    shot: Shot,
) {
    let (Some(key), Some(_)) = (load_key(), SHOT_TYPE.get()) else {
        return;
    };
    let e = player.entity();
    let (Some(at), Some([yaw, pitch]), Some(motion)) = (
        e.position(&*host),
        e.rotation(&*host),
        e.delta_movement(&*host),
    ) else {
        return;
    };
    let on_ground = e.on_ground(&*host).unwrap_or(true);
    // `new Random().nextFloat(-5, 5)` for each angle, then `shoot`'s three triangles.
    let r: [f32; 8] = level
        .with_random(&mut *host, |r| std::array::from_fn(|_| r.next_float()))
        .unwrap_or([0.5; 8]);
    let spread = |v: f32| (v * 2.0 - 1.0) * rules::SPREAD;
    let triangle = [
        rules::triangle(f64::from(r[2]), f64::from(r[3])),
        rules::triangle(f64::from(r[4]), f64::from(r[5])),
        rules::triangle(f64::from(r[6]), f64::from(r[7])),
    ];
    let velocity = rules::aim(
        pitch + spread(r[0]),
        yaw + spread(r[1]),
        triangle,
        motion,
        on_ground,
    );
    let from = [at[0], at[1] + rules::SHOT_HEIGHT, at[2]];
    let load = Load {
        fluid: Some(fluid),
        shot,
    };
    let _ = host.transaction(|host, _| {
        let mut spawn = EntitySpawn::new(SpawnBody::General);
        spawn.velocity = velocity;
        let Some(e) = level.spawn_entity(host, SHOT, from, &spawn) else {
            return Err(AttachmentError::Decode);
        };
        key.set(host, Holder::Entity(e.id()), load)?;
        if shot.fire {
            e.set_remaining_fire_ticks(host, 1);
        }
        Ok::<_, AttachmentError>(())
    });
}

/// When enabled, shot blasts run after the entity pass (CORE-EXPLODE-01).
static BLASTS: Mutex<Vec<(String, [f64; 3])>> = Mutex::new(Vec::new());

/// The burning fluids explosions set off (`GameEvents.toExplode`): dimension and cell, each
/// once.
static CHAIN: Mutex<Vec<(String, [i32; 3])>> = Mutex::new(Vec::new());

/// The blasts this level's shots asked for (`level.explode(null, x, y, z, 3, NONE)`), then the
/// burning fluids explosions set off (`GameEvents.onServerTick`, `LevelTickEvent.Post`): each
/// cell, already emptied by [`explosion_detonated`], blows up (power 1, fire, breaking blocks).
/// Their own explosions set off the next cells for the next tick.
pub(crate) fn level_tick(lv: &mut crate::glue::server::ServerLevel<'_>) {
    if !rules::FUEL_EXPLOSIONS {
        return;
    }
    let mine: Vec<[f64; 3]> = take_mine(&BLASTS, lv.dimension);
    for at in mine {
        let _ = lv.level.explode(
            &mut *lv.host,
            None,
            at,
            rules::SHOT_EXPLOSION,
            false,
            crate::platform::ExplosionInteraction::None,
            crate::platform::ExplosionSettings::default(),
        );
    }
    let cells: Vec<[i32; 3]> = take_mine(&CHAIN, lv.dimension);
    for cell in cells {
        let _ = lv.level.explode(
            &mut *lv.host,
            None,
            cell.map(f64::from),
            rules::CHAIN_EXPLOSION,
            true,
            crate::platform::ExplosionInteraction::Block,
            crate::platform::ExplosionSettings::default(),
        );
    }
}

/// Takes this dimension's entries out of `queue`.
fn take_mine<T>(queue: &Mutex<Vec<(String, T)>>, dimension: &str) -> Vec<T> {
    let mut all = queue.lock().unwrap_or_else(|e| e.into_inner());
    if all.is_empty() {
        return Vec::new();
    }
    let (mine, rest): (Vec<_>, Vec<_>) = all.drain(..).partition(|(d, _)| d == dimension);
    *all = rest;
    mine.into_iter().map(|(_, t)| t).collect()
}

/// Whether the fluid at `cell` burns (`FuelType.getTypeFor(..).normal().speed() != 0`).
fn burns_at(host: &dyn ServerHost, level: LevelRef, cell: [i32; 3]) -> bool {
    fluid_at(host, level, cell).is_some_and(|f| rules::flammable(f, &fuels()))
}

/// `GameEvents.onExplosion` (`CDGConfig.COMBUSTIBLES_BLOW_UP`, on by default): an explosion
/// sets off the first burning fluid near its centre ([`rules::chain_cell`]). Java takes that
/// fluid away here, before the blast; it is taken away in [`level_tick`] of the same tick,
/// just before its own blast, as fluids keep a blast's blocks (resistance 100) either way.
pub(crate) fn explosion_detonated(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::ExplosionDetonateEvent<'_>,
) {
    // This chain removes fuel directly, outside the engine's block damage pass.
    if !rules::FUEL_EXPLOSIONS || !crate::explosion_block_damage() {
        return;
    }
    let Some(mut lv) = crate::glue::server::ServerLevel::new(host, event.dimension) else {
        return;
    };
    let bounds = lv.level.height(&*lv.host);
    let in_world = |c: [i32; 3]| {
        bounds.is_some_and(|(min, height)| c[1] >= min && c[1] < min + height)
            && c[0].abs() < 30_000_000
            && c[2].abs() < 30_000_000
    };
    let burns = |c: [i32; 3]| burns_at(&*lv.host, lv.level, c);
    let Some(cell) = rules::chain_cell(event.center, in_world, burns) else {
        return;
    };
    // `level.setBlockAndUpdate(pos, AIR)` at once, then `toExplode.add(pos)`: the next blast
    // of this tick already finds the cell gone and takes another.
    let Some(air) = crate::glue::trains::default_state(&*lv.host, "minecraft:air") else {
        return;
    };
    lv.set_state(cell, air, crate::glue::server::update_all());
    let mut chain = CHAIN.lock().unwrap_or_else(|e| e.into_inner());
    let entry = (event.dimension.to_owned(), cell);
    if !chain.contains(&entry) {
        chain.push(entry);
    }
}

/// The fluid at `cell`, if any, as the engine names it.
fn fluid_at(host: &dyn ServerHost, level: LevelRef, cell: [i32; 3]) -> Option<Fluid> {
    let state = level.fluid_state(host, cell).filter(|f| !f.is_empty())?;
    Fluid::of_registry_id(&state.fluid.name(host))
}

struct ShotPart;

#[crate::platform::sunrise_part]
impl EntityPart for ShotPart {
    fn general_entity_tick(&self, event: &mut GeneralEntityTickEvent<'_>) {
        let Some(e) = event.subject.with_view(|v| v.handle()) else {
            return;
        };
        let host = event.subject.host();
        if let Some(level) = e.level(host) {
            fly(host, level, e);
        }
    }
}

/// `ChemicalSprayerProjectileEntity.tick` on the server.
fn fly(host: &mut dyn ServerHost, level: LevelRef, e: EntityRef) {
    let Some(key) = load_key() else {
        return;
    };
    let holder = Holder::Entity(e.id());
    let Ok(Some(mut load)) = key.get_existing(host, holder, |v| v.copied()) else {
        e.remove(host, crate::platform::RemovalReason::Discarded);
        return;
    };
    let (Some(from), Some(velocity)) = (e.position(host), e.delta_movement(host)) else {
        return;
    };
    // `hasChunkAt(blockPosition())`: a shot whose cell isn't loaded goes; so does one fallen
    // past the void (Java's keeps falling; vanilla's own floor, 64 below the world, is kept).
    let cell = from.map(|v| v.floor() as i32);
    let (min_y, _) = level.height(&*host).unwrap_or((-64, 384));
    if from[1] < f64::from(min_y) - 64.0 {
        e.remove(host, crate::platform::RemovalReason::Discarded);
        return;
    }
    if level
        .block_state(&*host, [cell[0], cell[1].max(min_y), cell[2]])
        .is_none()
    {
        e.remove(host, crate::platform::RemovalReason::Discarded);
        return;
    }
    let motion = rules::pulled(velocity);
    if load.shot.fire {
        let here = fluid_at(host, level, cell);
        // `new BlockPos((int) x, (int) y, (int) z)`: truncated, not floored.
        let ahead_cell = from.map(|v| v as i32);
        let ahead_is_water = fluid_at(host, level, ahead_cell).is_some_and(Fluid::is_water);
        let carried = load.fluid.unwrap_or(Fluid::Water);
        match rules::in_fluid(load.shot, here, ahead_is_water, carried, &fuels()) {
            InFluid::Nothing => {}
            InFluid::Explode => {
                if let Some(dimension) = level.dimension().id(&*host) {
                    BLASTS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((dimension.to_owned(), from));
                }
            }
            InFluid::Doused { gone } => {
                load.shot.fire = false;
                let _ = key.set(host, holder, load);
                e.clear_fire(host);
                if gone {
                    e.remove(host, crate::platform::RemovalReason::Discarded);
                    return;
                }
            }
        }
        if load.shot.fire {
            // `shouldBurn`: the shot keeps burning, which the game shows.
            e.set_remaining_fire_ticks(host, 1);
        }
    }
    let to = std::array::from_fn(|i| from[i] + motion[i]);
    let (end, block) = match level.clip(
        host,
        from,
        to,
        ClipBlock::Collider,
        ClipFluid::None,
        CollisionContext::Entity(e),
    ) {
        Ok(ClipOutcome::Hit(hit)) => (hit.location, Some(hit)),
        Ok(ClipOutcome::Miss) => (to, None),
        // The ray enters a column that isn't loaded: the loaded part still meets entities.
        Ok(ClipOutcome::Unloaded { at }) => (at.map(f64::from), None),
        _ => {
            e.remove(host, crate::platform::RemovalReason::Discarded);
            return;
        }
    };
    if let Some(target) = target_on(host, level, e, from, end, motion) {
        hit_entity(host, load, target);
        e.remove(host, crate::platform::RemovalReason::Discarded);
        return;
    }
    if let Some(hit) = block {
        hit_block(host, level, load, hit);
        e.remove(host, crate::platform::RemovalReason::Discarded);
        return;
    }
    let _ = e.teleport_to(host, to, None);
    let _ = e.set_delta_movement(host, rules::slowed(motion, false));
}

/// `ProjectileUtil.getEntityHitResult` along `from`→`to`, round the shot's box grown by its
/// move and 1 (`expandTowards(motion).inflate(1)`): the nearest entity it may hit
/// (`canHitEntity`: alive, pickable, no spectator; the shot has no owner to spare).
fn target_on(
    host: &dyn ServerHost,
    level: LevelRef,
    e: EntityRef,
    from: [f64; 3],
    to: [f64; 3],
    motion: [f64; 3],
) -> Option<EntityRef> {
    let half = rules::SHOT_SIZE / 2.0;
    let mut lo = [from[0] - half, from[1], from[2] - half];
    let mut hi = [from[0] + half, from[1] + rules::SHOT_SIZE, from[2] + half];
    for i in 0..3 {
        if motion[i] < 0.0 {
            lo[i] += motion[i];
        } else {
            hi[i] += motion[i];
        }
        lo[i] -= 1.0;
        hi[i] += 1.0;
    }
    let boxes = level
        .entities_in(host, lo, hi)?
        .into_iter()
        .filter(|o| *o != e && pickable(host, *o))
        .filter_map(|o| Some((o, o.bounding_box(host)?)));
    rules::entity_hit(from, to, boxes).map(|(o, _)| o)
}

/// `Entity.isPickable` of what a shot may hit: living things alive and not spectating, and the
/// game's pickable non-living ones (minecarts, boats, frames, paintings, end crystals).
fn pickable(host: &dyn ServerHost, e: EntityRef) -> bool {
    if let Some(living) = host.living(e) {
        return living.alive(host) == Some(true) && e.spectator(host) != Some(true);
    }
    if host.minecart(e).is_some() {
        return true;
    }
    let Some(kind) = e.kind(host).map(|k| k.name(host)) else {
        return false;
    };
    kind.ends_with("_boat")
        || kind.ends_with("_raft")
        || matches!(
            kind.as_str(),
            "minecraft:item_frame"
                | "minecraft:glow_item_frame"
                | "minecraft:painting"
                | "minecraft:end_crystal"
        )
}

/// `onHitEntity`.
fn hit_entity(host: &mut dyn ServerHost, load: Load, target: EntityRef) {
    let fluid = load.fluid.unwrap_or(Fluid::Water);
    match rules::on_entity(load.shot, fluid) {
        OnEntity::Ignite { fire_ticks, damage } => {
            let ticks = target.fire_ticks(&*host).unwrap_or(0);
            target.set_remaining_fire_ticks(host, ticks + fire_ticks);
            let _ = target.hurt(host, "minecraft:in_fire", damage, None, None);
        }
        OnEntity::Cool { enderman_damage } => {
            target.clear_fire(host);
            if target.kind(&*host).map(|k| k.name(&*host)).as_deref() == Some("minecraft:enderman")
            {
                let _ = target.hurt(host, "minecraft:generic", enderman_damage, None, None);
            }
        }
        OnEntity::Potion { instant_scale } => {
            let Fluid::Potion(p) = fluid else {
                return;
            };
            if !affected_by_potions(&*host, target) {
                return;
            }
            potion_hit(host, target, p.contents, instant_scale);
        }
        OnEntity::Milk => {
            if affected_by_potions(&*host, target)
                && let Some(living) = host.living(target)
            {
                // `removeEffectsCuredBy(EffectCures.MILK)`: every effect the game has is cured
                // by milk.
                living.remove_all_effects(host);
            }
        }
        OnEntity::Hurt { damage } => {
            let _ = target.hurt(host, "minecraft:generic", damage, None, None);
        }
    }
}

/// `LivingEntity.isAffectedByPotions`: alive, and not an armor stand or a spectator.
fn affected_by_potions(host: &dyn ServerHost, e: EntityRef) -> bool {
    let Some(living) = host.living(e) else {
        return false;
    };
    living.alive(host) == Some(true)
        && e.spectator(host) != Some(true)
        && e.kind(host).map(|k| k.name(host)).as_deref() != Some("minecraft:armor_stand")
}

/// A potion shot's effects on `e` (`getAllEffects`): instant ones scaled
/// (`applyInstantenousEffect(.., scale)`), the others given whole.
fn potion_hit(
    host: &mut dyn ServerHost,
    e: EntityRef,
    contents: &create_engine::potion::Contents,
    scale: f64,
) {
    let inverted = e
        .kind(&*host)
        .map(|k| k.name(&*host))
        .is_some_and(|k| host.entity_type_in_tag(&k, "minecraft:inverted_healing_and_harm"));
    for (id, amplifier, ticks, ambient, particles, icon) in potion_effects(contents) {
        match create_engine::open_end::instant_at(&id, amplifier, inverted, scale) {
            Some(h) if h > 0.0 => {
                if let Some(living) = host.living(e) {
                    living.heal(host, h);
                }
            }
            Some(h) => {
                let _ = e.hurt(host, "minecraft:magic", -h, None, None);
            }
            None => {
                let (Some(living), Some(key)) = (host.living(e), host.effect_key(&id)) else {
                    continue;
                };
                let effect = crate::platform::ActiveEffect::new(
                    key, ticks, amplifier, ambient, particles, icon,
                );
                living.add_effect(host, &effect);
            }
        }
    }
}

/// `PotionContents.getAllEffects`: the registered potion's, then the custom ones as saved (id,
/// amplifier, duration, ambient, particles, icon).
fn potion_effects(
    c: &create_engine::potion::Contents,
) -> Vec<(String, i32, i32, bool, bool, bool)> {
    let mut out: Vec<_> = c
        .potion
        .as_deref()
        .map_or(&[][..], create_engine::open_end::potion_effects)
        .iter()
        .map(|&(e, amp, ticks)| (format!("minecraft:{e}"), amp, ticks, false, true, true))
        .collect();
    let Ok((Tag::List(custom), _)) = Tag::from_network_bytes(&c.custom_effects, None) else {
        return out;
    };
    let int = |t: Option<&Tag>, or: i32| match t {
        Some(Tag::Byte(v)) => i32::from(*v),
        Some(Tag::Short(v)) => i32::from(*v),
        Some(Tag::Int(v)) => *v,
        _ => or,
    };
    for e in custom {
        let Tag::Compound(e) = e else { continue };
        let Some(Tag::String(id)) = e.get(&"id".into()) else {
            continue;
        };
        let particles = int(e.get(&"show_particles".into()), 1) != 0;
        out.push((
            id.to_string_lossy(),
            int(e.get(&"amplifier".into()), 0),
            int(e.get(&"duration".into()), 0),
            int(e.get(&"ambient".into()), 0) != 0,
            particles,
            int(e.get(&"show_icon".into()), i32::from(particles)) != 0,
        ));
    }
    out
}

/// The cell next to `pos` through `face`.
fn beside(pos: [i32; 3], face: crate::platform::BlockFace) -> [i32; 3] {
    use crate::platform::BlockFace as F;
    let d = match face {
        F::Down => [0, -1, 0],
        F::Up => [0, 1, 0],
        F::North => [0, 0, -1],
        F::South => [0, 0, 1],
        F::West => [-1, 0, 0],
        F::East => [1, 0, 0],
        _ => [0, 0, 0],
    };
    std::array::from_fn(|i| pos[i] + d[i])
}

/// `onHitBlock`: a cooling shot puts out fire before the face and round it, with the hiss; a
/// burning one sets fire before the face where fire may go.
fn hit_block(
    host: &mut dyn ServerHost,
    level: LevelRef,
    load: Load,
    hit: crate::platform::ClipHit,
) {
    let face = beside(hit.block, hit.face);
    let Some(dimension) = level.dimension().id(&*host).map(str::to_owned) else {
        return;
    };
    let Some(mut lv) = crate::glue::server::ServerLevel::new(host, &dimension) else {
        return;
    };
    let is_fire = |lv: &crate::glue::server::ServerLevel<'_>, p: [i32; 3]| {
        lv.block_name(p).as_deref() == Some("minecraft:fire")
    };
    if load.shot.cooling {
        let air = crate::glue::trains::default_state(&*lv.host, "minecraft:air");
        let mut cells = vec![face];
        cells.extend(
            [
                [0, -1, 0],
                [0, 1, 0],
                [0, 0, -1],
                [0, 0, 1],
                [-1, 0, 0],
                [1, 0, 0],
            ]
            .map(|d: [i32; 3]| std::array::from_fn(|i| face[i] + d[i])),
        );
        if let Some(air) = air {
            for p in cells {
                if is_fire(&lv, p) {
                    lv.set_state(p, air, crate::glue::server::update_all());
                }
            }
        }
        // `playLocalSound(.., FIRE_EXTINGUISH, BLOCKS, 0.5, 2, true)` on the server plays for
        // nobody in Java; its clients run the same tick and hiss. Sent here to all near.
        let _ = lv.level.play_sound(
            &mut *lv.host,
            "minecraft:block.fire.extinguish",
            hit.location,
            SoundSource::Blocks,
            0.5,
            2.0,
            None,
        );
    }
    if load.shot.fire
        && lv
            .level
            .fluid_state(&*lv.host, face)
            .is_none_or(|f| f.is_empty())
        && lv
            .block_state(face)
            .and_then(|s| lv.host.block_states().replaceable(s))
            == Some(true)
        && let Some(fire) = super::tools::fire_for(&mut lv, face)
    {
        lv.set_state(face, fire, crate::glue::server::update_all());
    }
}

// ---- the client ----

/// The shots drawn last frame: their load and where they were (`id` → (load, position)).
type Seen = HashMap<u32, (Load, [f64; 3])>;

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::new(HashMap::new());
    /// Where each shot was at the last client tick, and whether it sparked then.
    static LAST: RefCell<HashMap<u32, ([f64; 3], bool)>> = RefCell::new(HashMap::new());
    static RNG: RefCell<create_engine::processing::Rng> =
        RefCell::new(create_engine::processing::Rng::new(0x5_9A7));
}

fn random() -> f64 {
    RNG.with_borrow_mut(|r| f64::from(r.next_float()))
}

impl EntityRenderer for ShotPart {
    /// `ChemicalSprayerProjectileRenderer`: nothing is drawn. The shot is noted for the client
    /// tick's drops.
    fn submit(
        &self,
        entity: &EntityRenderState,
        _draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(key) = load_key() else {
            return Ok(());
        };
        let load = entity
            .attachments
            .as_ref()
            .and_then(|a| a.get(&key).ok().flatten())
            .copied()
            .unwrap_or_default();
        SEEN.with_borrow_mut(|s| {
            s.insert(entity.id, (load, entity.position));
        });
        Ok(())
    }
}

/// The CDG fluids' still sprites (`CDGFluids`), which the host does not name.
fn still_sprite(fluid: Fluid) -> Option<String> {
    Some(match fluid.without_components() {
        Fluid::Water => "block/water_still".into(),
        Fluid::Lava => "block/lava_still".into(),
        Fluid::Honey => "create:fluid/honey_still".into(),
        Fluid::Chocolate => "create:fluid/chocolate_still".into(),
        Fluid::Milk => "create:fluid/milk_still".into(),
        Fluid::Tea => "create:fluid/tea_still".into(),
        Fluid::Potion(_) => "create:fluid/potion_still".into(),
        Fluid::Other(_) => {
            let name = fluid.id().strip_prefix("createdieselgenerators:")?;
            let name = name.strip_prefix("flowing_").unwrap_or(name);
            match name {
                "plant_oil" | "ethanol" => {
                    format!("createdieselgenerators:block/fluid/{name}_still")
                }
                n if n.ends_with("_cement") => format!(
                    "createdieselgenerators:block/cement/{}_still",
                    n.trim_end_matches("_cement")
                ),
                n => format!("createdieselgenerators:block/{n}_still"),
            }
        }
    })
}

/// `FluidFX.getFluidParticle`: a crumb of the fluid's still sprite in 0.8 times its tint.
fn fluid_particle(keys: &Keys, fluid: Fluid) -> Option<ParticleOptions> {
    let tint = match fluid {
        Fluid::Water => 0x3F_76E4,
        Fluid::Potion(p) => p.color(),
        _ => 0xFF_FFFF,
    };
    let [r, g, b] = [16, 8, 0].map(|s| 0.8 * ((tint >> s) & 0xFF) as f32 / 255.0);
    let sprite = still_sprite(fluid)?;
    Some(ParticleOptions::item(keys.item, vec![sprite]).with_color([r, g, b, 1.0]))
}

/// The client's tick of the shots drawn: a drop of the fluid (`FluidFX.getFluidParticle`) half
/// a block round each unburning one, falling with it; a lava spark every other tick from a
/// burning one. Their motion is how far they went since the last tick.
pub(crate) fn client_tick(host: &mut dyn ClientHost) {
    let Some(keys) = KEYS.get() else {
        return;
    };
    let seen = SEEN.with_borrow_mut(std::mem::take);
    LAST.with_borrow_mut(|last| {
        last.retain(|id, _| seen.contains_key(id));
        for (id, (load, at)) in &seen {
            let (before, sparked) = last.get(id).copied().unwrap_or((*at, true));
            let motion: [f64; 3] = std::array::from_fn(|i| at[i] - before[i]);
            let v = [motion[0], motion[1] - 0.1, motion[2]];
            if !load.shot.fire
                && let Some(options) = load.fluid.and_then(|f| fluid_particle(keys, f))
            {
                let p = [at[0] + random() - 0.5, at[1] + 0.3, at[2] + random() - 0.5];
                host.add_particle(&options, p, v);
            }
            let spark = !sparked;
            if spark && load.shot.fire {
                host.add_particle(&ParticleOptions::simple(keys.lava), *at, v);
            }
            last.insert(*id, (*at, spark));
        }
    });
}

pub(crate) fn client_reset() {
    SEEN.with_borrow_mut(HashMap::clear);
    LAST.with_borrow_mut(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_synced_load_carries_the_kind_and_the_saved_one_does_not() {
        let load = Load {
            fluid: Some(Fluid::Lava),
            shot: Shot {
                fire: true,
                cooling: false,
            },
        };
        assert_eq!(decode_load(&encode_load(&load, true)), load);
        let saved = decode_load(&encode_load(&load, false));
        assert_eq!(saved.fluid, Some(Fluid::Lava));
        assert_eq!(saved.shot, Shot::default());
    }

    #[test]
    fn cdg_fluids_have_their_still_sprites() {
        let of = |id: &str| still_sprite(Fluid::of_registry_id(id).unwrap());
        assert_eq!(
            of("createdieselgenerators:diesel").as_deref(),
            Some("createdieselgenerators:block/diesel_still")
        );
        assert_eq!(
            of("createdieselgenerators:plant_oil").as_deref(),
            Some("createdieselgenerators:block/fluid/plant_oil_still")
        );
        assert_eq!(
            of("createdieselgenerators:light_blue_cement").as_deref(),
            Some("createdieselgenerators:block/cement/light_blue_still")
        );
        assert_eq!(of("othermod:goo"), None);
        assert_eq!(
            still_sprite(Fluid::Water).as_deref(),
            Some("block/water_still")
        );
    }

    #[test]
    fn faces_point_to_their_neighbours() {
        use crate::platform::BlockFace as F;
        assert_eq!(beside([1, 2, 3], F::Up), [1, 3, 3]);
        assert_eq!(beside([1, 2, 3], F::West), [0, 2, 3]);
        assert_eq!(beside([1, 2, 3], F::South), [1, 2, 4]);
    }
}

//! Effects use existing cycle state or one-shot processing events. No extra
//! server ticks or per-frame packets for mixing, fire or smoke.
use super::{client, stacks};
use crate::glue::server::ServerLevel;
use crate::platform::{
    ClientHost, ParticleKey, ParticleOptions, Registrar, SoundPlay, SoundSource,
};
use create_engine::{Block, fan::Heat, processing::Rng};
use std::{cell::RefCell, sync::OnceLock};

struct Keys {
    item: ParticleKey,
    smoke: ParticleKey,
    flame: ParticleKey,
    soul: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();
thread_local! {
    static RANDOM: RefCell<Rng> = RefCell::new(Rng::new(0x5EED_A10));
}

fn random() -> f32 {
    RANDOM.with_borrow_mut(|r| r.next_float())
}

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        item: r.particle_key("minecraft:item"),
        smoke: r.particle_key("minecraft:large_smoke"),
        flame: r.particle_key("minecraft:flame"),
        soul: r.particle_key("minecraft:soul_fire_flame"),
    });
}

fn center(pos: [i32; 3]) -> [f64; 3] {
    pos.map(|v| f64::from(v) + 0.5)
}

fn near(host: &dyn ClientHost, at: [f64; 3], radius: f64) -> bool {
    host.camera_entity()
        .and_then(|e| e.position(host))
        .is_some_and(|p| {
            p.into_iter()
                .zip(at)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                < radius * radius
        })
}

/// AllSoundEvents.MECHANICAL_PRESS_ACTIVATION and its two softer belt layers.
pub(super) fn impact(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let below = [pos[0], pos[1] - 2, pos[2]];
    let soft = lv.info(below).is_some_and(|(b, _)| b == Block::Belt)
        || lv
            .block_name(below)
            .is_some_and(|id| id.ends_with("_wool") || id.ends_with("_carpet"));
    if soft {
        lv.play_block_sound("minecraft:block.wool.hit", pos, 0.75, 1.0);
        lv.play_block_sound("minecraft:entity.item.break", pos, 0.15, 0.75);
    } else {
        let pitch = 0.75 + lv.speed(pos).abs() / 1024.0;
        lv.play_block_sound("minecraft:block.anvil.land", pos, 0.0625, pitch);
        lv.play_block_sound("minecraft:entity.item.break", pos, 0.25, pitch);
    }
}

/// One vanilla particle batch per processed stack. The server sends the input
/// before it disappears so the client never substitutes the product's texture.
pub(super) fn fragments(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    height: f64,
    id: &str,
    count: i32,
) {
    let Some(keys) = KEYS.get() else {
        return;
    };
    let Some(stack) = stacks::stack(&*lv.host, id, 1) else {
        return;
    };
    let options = ParticleOptions::item_stack(keys.item, stack);
    let mut at = center(pos);
    at[1] = f64::from(pos[1]) + height;
    let _ = lv
        .level
        .send_particles(lv.host, &options, None, at, [0.12, 0.04, 0.12], 0.1, count);
}

/// MechanicalMixerBlockEntity.spillParticle: a tangential throw in the
/// direction of rotation from a quarter-block circle around the whisk.
fn throw(at: [f64; 3], angle: f64, speed: f32) -> ([f64; 3], [f64; 3]) {
    let (s, c) = angle.sin_cos();
    let (ns, nc) = (angle + f64::from(speed.signum()) * 25f64.to_radians()).sin_cos();
    (
        // Start just clear of the rim. At Java's -1.75 the client clips
        // most item particles against the basin before they rise.
        [at[0] + s * 0.25, at[1] - 1.4375, at[2] + c * 0.25],
        [(ns - s) * 0.25, 0.25, (nc - c) * 0.25],
    )
}

fn spill(host: &mut dyn ClientHost, at: [f64; 3], speed: f32, options: ParticleOptions) {
    let (start, mut v) = throw(at, f64::from(random()) * std::f64::consts::TAU, speed);
    for x in &mut v {
        *x += (f64::from(random()) - 0.5) / 64.0;
    }
    host.add_particle(&options, start, v);
}

fn mix_beat(speed: f32, tick: i64) -> bool {
    speed.abs() >= create_engine::gauge::MEDIUM_SPEED && (speed.abs() >= 65.0 || tick % 2 != 0)
}

/// The client particle path takes atlas sprites, unlike the server packet
/// which carries an ItemStack. Prefer the block texture for block items.
fn crumb(host: &dyn ClientHost, key: ParticleKey, id: &str) -> ParticleOptions {
    let (namespace, name) = id.split_once(':').unwrap_or(("minecraft", id));
    let kind = if host.block_key(id).is_some() {
        "block"
    } else {
        "item"
    };
    ParticleOptions::item(key, vec![format!("{namespace}:{kind}/{name}")])
}

/// `ItemParticleOption(ParticleTypes.ITEM, item)`.
pub(crate) fn item_crumb(host: &dyn ClientHost, id: &str) -> Option<ParticleOptions> {
    Some(crumb(host, KEYS.get()?.item, id))
}

pub(super) fn mixer(host: &mut dyn ClientHost, pos: [i32; 3], speed: f32, told: i32, start: i64) {
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let Some(now) = level.game_time(&*host) else {
        return;
    };
    if create_engine::basin::shown_ticks(told, now - start) != 20
        || speed.abs() < create_engine::gauge::MEDIUM_SPEED
    {
        return;
    }
    let at = center(pos);
    if !near(host, at, 32.0) {
        return;
    }
    let basin = [pos[0], pos[1] - 2, pos[2]];
    let Some(data) = host.block_entity(level, basin).and_then(|e| e.data(&*host)) else {
        return;
    };
    if mix_beat(speed, now) && near(host, at, 16.0) {
        for id in [
            "minecraft:block.gilded_blackstone.break",
            "minecraft:block.netherrack.break",
        ] {
            let sound = SoundPlay::at(id, SoundSource::Blocks, at)
                .with_volume(0.75 * 0.125)
                .with_pitch(0.5);
            host.play_local_sound(&sound, 0);
        }
    }
    let Some(keys) = KEYS.get() else {
        return;
    };
    for (item, _) in client::basin_items(&data) {
        let options = crumb(&*host, keys.item, &item);
        spill(host, at, speed, options);
    }
    for (fluid, _) in client::basin_fluids(&data) {
        if let Some(o) = crate::glue::fluids::splash(fluid) {
            spill(host, at, speed, o);
        }
    }
}

/// BlazeBurnerBlock.animateTick and BlazeBurnerBlockEntity.spawnParticles.
pub(super) fn blaze(host: &mut dyn ClientHost, pos: [i32; 3], heat: Heat, covered: bool) {
    let at = center(pos);
    if heat == Heat::None || !near(host, at, 32.0) {
        return;
    }
    // Vanilla samples animateTick around the listener, less often than the block entity tick.
    if random() < 0.01 && near(host, at, 16.0) {
        let sound = SoundPlay::at("minecraft:block.campfire.crackle", SoundSource::Blocks, at)
            .with_volume(0.5 + random())
            .with_pitch(0.6 + random() * 0.7);
        host.play_local_sound(&sound, 0);
    }
    if random() >= 0.25 {
        return;
    }
    let Some(keys) = KEYS.get() else {
        return;
    };
    let (s, c) = (f64::from(random()) * std::f64::consts::TAU).sin_cos();
    if !covered || random() < 0.125 {
        host.add_particle(
            &ParticleOptions::simple(keys.smoke),
            [at[0] + 0.12 * s, at[1], at[2] + 0.12 * c],
            [0.0; 3],
        );
    }
    if heat >= Heat::Fading {
        let radius = (if covered { 0.5 } else { 0.25 }) + f64::from(random()) * 0.125;
        let rise = if covered {
            f64::from(random()) * 0.0125
        } else {
            0.0625
        };
        let key = if heat == Heat::Seething {
            keys.soul
        } else {
            keys.flame
        };
        host.add_particle(
            &ParticleOptions::simple(key),
            [at[0] + radius * s, at[1] + 0.5, at[2] + radius * c],
            [0.0, rise, 0.0],
        );
    }
}

pub(super) const MILL_INPUT: &str = "MillingItem";

pub(super) fn mill(host: &mut dyn ClientHost, pos: [i32; 3], speed: f32, item: &str) {
    let at = center(pos);
    if speed == 0.0 || !near(host, at, 16.0) {
        return;
    }
    let Some(now) = host
        .level(host.dimension())
        .and_then(|l| l.game_time(&*host))
    else {
        return;
    };
    let pitch = (speed.abs() / 256.0 + 0.45).clamp(0.85, 1.0);
    let play = |host: &mut dyn ClientHost, id: &'static str, volume: f32| {
        let sound = SoundPlay::at(id, SoundSource::Ambient, at)
            .with_volume(volume * 0.05)
            .with_pitch(pitch * 0.75);
        host.play_local_sound(&sound, 0);
    };
    play(host, "minecraft:block.netherrack.hit", 1.545);
    if now % 2 == 0 {
        play(host, "minecraft:block.gravel.place", 0.425);
    }
    if random() < 0.5
        && let Some(keys) = KEYS.get()
    {
        let (s, c) = (f64::from(random()) * std::f64::consts::TAU).sin_cos();
        let options = crumb(&*host, keys.item, item);
        host.add_particle(
            &options,
            [at[0] + s * 0.28, at[1] + 0.5, at[2] + c * 0.28],
            [c * 0.1, 0.12, -s * 0.1],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_uses_absolute_speed_for_sound_and_signed_speed_for_spray() {
        assert!(!mix_beat(0.0, 1));
        assert!(!mix_beat(64.0, 2));
        assert!(mix_beat(-64.0, 1));
        assert!(mix_beat(65.0, 2));
        let (p, a) = throw([0.5, 2.5, 0.5], 0.0, 64.0);
        let (_, b) = throw([0.5, 2.5, 0.5], 0.0, -64.0);
        assert_eq!(p, [0.5, 1.0625, 0.75]);
        assert_eq!(a[0], -b[0]);
        assert!(a[0] > 0.0 && a[1] == 0.25 && a[2] < 0.0);
    }
}

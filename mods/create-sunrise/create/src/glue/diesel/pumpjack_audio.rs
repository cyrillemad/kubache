//! CDG PumpjackCrankBlockEntity.tickClient. The assembled arm already owns
//! the synchronized phase, so audio follows that phase even outside the view.
use crate::platform::{ClientHost, SoundPlay, SoundRef, SoundSource, SoundState};
use std::{cell::RefCell, collections::HashMap};

#[derive(Default)]
struct Crank {
    loops: [Option<SoundRef>; 2],
    pos: Option<[i32; 3]>,
    tick: Option<i64>,
}

thread_local! {
    static PLAYING: RefCell<HashMap<[i32;3],Crank>> = RefCell::new(HashMap::new());
}

pub(super) fn reset() {
    PLAYING.with_borrow_mut(HashMap::clear);
}

pub(crate) fn track(bearing: [i32; 3]) {
    PLAYING.with_borrow_mut(|active| {
        active.entry(bearing).or_default();
    });
}

fn stop(crank: &mut Crank, host: &dyn ClientHost) {
    for voice in &mut crank.loops {
        if let Some(s) = voice.take() {
            s.stop(host);
        }
    }
    crank.tick = None;
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    let Some(camera) = host.camera_entity().and_then(|e| e.position(&*host)) else {
        return;
    };
    let Some(now) = host
        .level(host.dimension())
        .and_then(|l| l.game_time(&*host))
    else {
        return;
    };
    PLAYING.with_borrow_mut(|active| {
        active.retain(|&bearing, crank| {
            let Some(swing) = crate::glue::contraptions::draw::swing_at(bearing) else {
                stop(crank, &*host);
                return false;
            };
            let at = swing.crank_pos.map(|v| f64::from(v) + 0.5);
            if swing.rpm == 0.0 || !super::in_audio_range(camera, at) {
                stop(crank, &*host);
                return true;
            }
            if crank.pos.replace(swing.crank_pos) != Some(swing.crank_pos) {
                stop(crank, &*host);
            }
            if crank.tick.replace(now) == Some(now) {
                return true;
            }
            for (voice, (id, volume, pitch)) in crank.loops.iter_mut().zip([
                ("minecraft:entity.minecart.riding", 0.3, 0.4),
                ("minecraft:block.blastfurnace.fire_crackle", 0.1, 1.2),
            ]) {
                if voice.is_none_or(|s| matches!(s.state(&*host), None | Some(SoundState::Stopped)))
                {
                    let play = SoundPlay::at(id, SoundSource::Blocks, at)
                        .with_volume(volume)
                        .with_pitch(pitch)
                        .looping(0);
                    *voice = host.play_local_sound(&play, 0);
                }
            }
            let before = swing.crank_at_tick(now - 1);
            let current = swing.crank_at_tick(now);
            let play = |id: &'static str, volume, pitch| {
                let sound = SoundPlay::at(id, SoundSource::Blocks, at)
                    .with_volume(volume)
                    .with_pitch(pitch);
                host.play_local_sound(&sound, 0);
            };
            if crossed(before, current, 10.0) {
                play("minecraft:block.piston.extend", 0.2, 0.3);
                play("minecraft:block.anvil.hit", 0.1, 0.5);
                if (now ^ i64::from(swing.crank_pos[0])).rem_euclid(10) < 3 {
                    play("minecraft:block.iron_door.open", 0.15, 0.5);
                }
            }
            if crossed(before, current, 190.0) {
                play("minecraft:block.piston.contract", 0.15, 0.3);
                play("minecraft:block.chain.step", 0.1, 0.6);
            }
            true
        });
    });
}

fn crossed(last: f32, now: f32, mark: f32) -> bool {
    (mark - last).rem_euclid(360.0) > 0.0
        && (mark - last).rem_euclid(360.0) <= (now - last).rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_stroke_per_threshold() {
        for mark in [10.0, 190.0] {
            assert_eq!(
                (0..360)
                    .filter(|&a| super::crossed(a as f32, ((a + 1) % 360) as f32, mark))
                    .count(),
                1
            );
            assert!(!super::crossed(mark, mark, mark));
        }
    }
}

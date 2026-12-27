//! The native effect list owns layout, timing, attribute modifiers and removal.
//! Stage timers only need writes on dose or stage changes. Nausea pulses run separately.
use super::alcohol::{Effects, HANGOVER, Stage};
use crate::platform::*;

pub(super) fn apply(host: &mut dyn ServerHost, entity: EntityRef, old: Effects, new: Effects) {
    let Some(living) = host.living(entity) else {
        return;
    };
    if old.stage != new.stage
        && let Some(id) = old.stage.effect()
        && let Some(key) = host.effect_key(id)
    {
        living.remove_effect(host, key);
    }
    for (id, ticks, changed) in [
        (
            new.stage.effect(),
            new.remaining,
            old.stage != new.stage || old.remaining != new.remaining,
        ),
        (Some(HANGOVER), new.hangover, old.hangover != new.hangover),
    ] {
        if changed
            && ticks > 0
            && let Some(key) = id.and_then(|s| host.effect_key(s))
        {
            living.add_effect(
                host,
                &ActiveEffect::new(key, ticks as i32, 0, false, false, true),
            );
        }
    }
}

pub(crate) fn removed(host: &mut dyn ServerHost, event: &MobEffectRemoveEvent) {
    let Some(id) = event.effect.id(&*host) else {
        return;
    };
    let id = match id {
        HANGOVER => HANGOVER,
        _ => {
            let Some(id) = Stage::by_effect(id).and_then(Stage::effect) else {
                return;
            };
            id
        }
    };
    let Some(uuid) = event.entity.entity().uuid(host) else {
        return;
    };
    let Some(key) = super::key() else { return };
    let _ = key.get_existing(host, Holder::Player(uuid), |state| {
        if let Some(state) = state {
            state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .alcohol
                .cure(id);
        }
    });
}

pub(crate) fn tooltip(host: &dyn ClientHost, event: &mut GatherEffectScreenTooltipsEvent<'_, '_>) {
    let Some(id) = event.effect.id.id(host) else {
        return;
    };
    let mut line = |key| {
        let _ = event
            .tooltip
            .push((Text::translate(key, Vec::new()), 0xffaaaaaa));
    };
    if id == HANGOVER {
        line("kubache.drinks.thirst");
        return;
    }
    let Some(stage) = Stage::by_effect(id) else {
        return;
    };
    if stage == Stage::Tipsy {
        line("kubache.drinks.warning");
    } else {
        line("kubache.drinks.nausea");
        line("kubache.drinks.aim");
    }
    if stage >= Stage::Weak {
        line("kubache.drinks.weak");
    }
    if stage >= Stage::Severe {
        line("kubache.drinks.stronger");
    }
    if stage == Stage::Poisoned {
        line("kubache.drinks.damage");
    }
}

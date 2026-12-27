//! Farmer's Delight meal effects. The native effect runner owns durations,
//! reapplication, milk removal, persistence and synchronization.
use crate::glue::subsystem::Subsystem;
use crate::platform::*;

const COMFORT: &str = "farmersdelight:comfort";
const NOURISHMENT: &str = "farmersdelight:nourishment";

pub(crate) struct Nutrition;

impl Subsystem for Nutrition {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let comfort = r.effect_key(COMFORT);
        if let Err(e) = r.mob_effect_part(&comfort, Comfort) {
            r.refuse(&format!(
                "Farmer's Delight Comfort registration failed: {e:?}"
            ));
            return;
        }
        let nourishment = r.effect_key(NOURISHMENT);
        if let Err(e) = r.mob_effect_part(&nourishment, Nourishment) {
            r.refuse(&format!(
                "Farmer's Delight Nourishment registration failed: {e:?}"
            ));
        }
    }
}

struct Comfort;

fn should_heal(health: f32, max: f32, saturation: f32, regeneration: bool) -> bool {
    health > 0.0 && health < max && saturation <= 0.0 && !regeneration
}

#[crate::platform::sunrise_part]
impl MobEffectPart for Comfort {
    fn should_apply_effect_tick_this_tick(
        &self,
        _: &dyn Host,
        event: &mut ShouldApplyEffectTickThisTickEvent,
    ) {
        // The API also supplies a monotonically increasing tick for infinite effects.
        event.apply = event.tick_count % 80 == 0;
    }

    fn apply_effect_tick(&self, host: &dyn Host, event: &mut ApplyEffectTickEvent<'_>) {
        let regeneration = host
            .effect_key("minecraft:regeneration")
            .is_some_and(|key| event.has_effect(key));
        if should_heal(
            event.health,
            event.max_health,
            event.food.as_ref().map_or(0.0, |f| f.saturation),
            regeneration,
        ) {
            event.heal(1.0);
        }
    }
}

struct Nourishment;

fn exhaustion_refund(
    exhaustion: f32,
    saturated_and_hurt: bool,
    natural_regen: impl FnOnce() -> bool,
) -> f32 {
    if exhaustion <= 0.0 || (saturated_and_hurt && natural_regen()) {
        0.0
    } else {
        exhaustion
    }
}

#[crate::platform::sunrise_part]
impl MobEffectPart for Nourishment {
    fn should_apply_effect_tick_this_tick(
        &self,
        _: &dyn Host,
        event: &mut ShouldApplyEffectTickThisTickEvent,
    ) {
        event.apply = true;
    }

    fn apply_effect_tick(&self, host: &dyn Host, event: &mut ApplyEffectTickEvent<'_>) {
        let Some(food) = event.food.as_ref() else {
            return;
        };
        let refund = exhaustion_refund(
            food.exhaustion,
            food.saturation > 0.0 && event.health < event.max_health,
            || {
                // The vanilla rule defaults to true. A disabled rule also disables
                // the exception for healing with saturation.
                !matches!(
                    host.level(event.dimension).and_then(|level| level
                        .game_rule(host, "minecraft:natural_health_regeneration")
                        .ok()
                        .flatten()),
                    Some(GameRuleValue::Bool(false))
                )
            },
        );
        if refund > 0.0 {
            event.add_exhaustion(-refund);
        }
    }
}

// Both the client's prediction and the server's admission consult the native effect.
pub(crate) fn can_eat(host: &dyn Host, event: &CanEatEvent<'_>) -> Option<bool> {
    if event.vanilla_can_eat {
        return None;
    }
    let living = host.living(event.player.entity())?;
    living.effect(host, host.effect_key(NOURISHMENT)?)?;
    Some(true)
}

pub(crate) fn tooltip(host: &dyn ClientHost, event: &mut GatherEffectScreenTooltipsEvent<'_, '_>) {
    let keys = match event.effect.id.id(host) {
        Some(COMFORT) => [
            "effect.farmersdelight.comfort.heal",
            "effect.farmersdelight.comfort.pause",
        ],
        Some(NOURISHMENT) => [
            "effect.farmersdelight.nourishment.save",
            "effect.farmersdelight.nourishment.eat",
        ],
        _ => return,
    };
    for key in keys {
        let _ = event
            .tooltip
            .push((Text::translate(key, Vec::new()), 0xffaaaaaa));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comfort_never_stacks_with_regeneration_or_saturation() {
        assert!(should_heal(15.0, 20.0, 0.0, false));
        assert!(!should_heal(15.0, 20.0, 0.0, true));
        assert!(!should_heal(15.0, 20.0, 0.1, false));
        assert!(!should_heal(20.0, 20.0, 0.0, false));
        assert!(!should_heal(0.0, 20.0, 0.0, false));
    }

    #[test]
    fn nourishment_preserves_only_the_cost_of_saturated_healing() {
        assert_eq!(exhaustion_refund(3.75, false, || unreachable!()), 3.75);
        assert_eq!(exhaustion_refund(0.0, true, || unreachable!()), 0.0);
        assert_eq!(exhaustion_refund(4.5, true, || true), 0.0);
        assert_eq!(exhaustion_refund(4.5, true, || false), 4.5);
    }
}

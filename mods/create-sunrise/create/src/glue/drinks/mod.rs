//! Server-owned hydration and intoxication. The player's attachment persists and sends data to the
//! player and their trackers. Respawn after death deliberately starts with a fresh reserve.
mod alcohol;
pub(crate) mod catalog;
pub(crate) mod effects;
mod hud;
mod rules;
pub(super) mod source;

use crate::glue::{logistics::items, subsystem::Subsystem};
use crate::platform::*;
use alcohol::{Alcohol, Effects, Stage};
use rules::{Action, FULL};
use std::cell::Cell;
use std::sync::{Mutex, RwLock};

pub struct Drinks;

#[derive(Clone, Copy)]
struct Reserve {
    water: u32,
    alcohol: Alcohol,
    shown: Effects,
    since_wave: Option<u32>,
    previous: Option<[f64; 3]>,
    mining: u8,
    empty_ticks: u8,
    since_sync: u8,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Update {
    sync: bool,
    refresh: bool,
    dehydrated: bool,
    slowed_by_drink: bool,
    effects: Option<(Effects, Effects)>,
    nausea: Option<u32>,
    starve: bool,
    poison: bool,
}

impl Reserve {
    fn new(water: u32) -> Self {
        Self {
            water,
            alcohol: Alcohol::default(),
            shown: Effects::default(),
            since_wave: None,
            previous: None,
            mining: 0,
            empty_ticks: 0,
            since_sync: 0,
        }
    }

    fn drink(&mut self, percent: u32, strength: u32) -> bool {
        let after = rules::drink(self.water, percent);
        if after == self.water && strength == 0 {
            return false;
        }
        self.water = after;
        self.alcohol.sip(50, strength);
        self.empty_ticks = 0;
        true
    }

    fn step(&mut self, pos: Option<[f64; 3]>, sprint: bool) -> Update {
        // Server players' previous_position is snapped to their current one after movement.
        let moved = self.previous.zip(pos).is_some_and(|(a, b)| {
            let d = (a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2);
            (0.0001..4.0).contains(&d)
        });
        self.previous = pos;
        let action = if moved && sprint {
            Action::Sprint
        } else if self.mining > 0 {
            Action::Mine
        } else if moved {
            Action::Walk
        } else {
            Action::Idle
        };
        self.mining = self.mining.saturating_sub(1);
        let before = self.water;
        self.water = rules::tick(before, action);
        self.water = self
            .water
            .saturating_sub(self.alcohol.extra_water(before - self.water));
        let poison = self.alcohol.tick();
        let expected = self.shown.countdown();
        self.shown = self.alcohol.effects();
        self.since_sync += 1;
        let changed =
            rules::band(before) != rules::band(self.water) || (before > 0 && self.water == 0);
        let refresh = changed || self.since_sync.is_multiple_of(20);
        let sync = changed || (self.since_sync == 100 && before != self.water);
        if self.since_sync == 100 {
            self.since_sync = 0;
        }
        if self.water == 0 {
            self.empty_ticks += 1;
        }
        let hurt = self.empty_ticks == 100;
        if hurt {
            self.empty_ticks = 0;
        }
        Update {
            sync,
            refresh,
            dehydrated: rules::dehydrated(self.water),
            slowed_by_drink: self.shown.stage >= Stage::Weak,
            effects: (expected != self.shown).then_some((expected, self.shown)),
            nausea: self.shown.nausea_wave(&mut self.since_wave),
            starve: hurt,
            poison,
        }
    }
}

// The save codec snapshots the current reserve, including interior changes between syncs.
type Water = Mutex<Reserve>;
static KEY: RwLock<Option<AttachmentKey<Water>>> = RwLock::new(None);
thread_local! {
    static LOCAL: Cell<Option<(u128, u32)>> = const { Cell::new(None) };
}

fn key() -> Option<AttachmentKey<Water>> {
    KEY.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn encode(state: &Water, _: &CodecContext) -> Result<Option<Compound>, AttachmentError> {
    let state = state.lock().unwrap_or_else(|e| e.into_inner());
    let mut tag = Compound::from([("water".into(), Tag::Int(state.water as i32))]);
    if state.alcohol != Alcohol::default() {
        tag.insert(
            "alcohol".into(),
            Tag::IntArray(state.alcohol.save().to_vec()),
        );
        if let Some(age) = state.since_wave {
            tag.insert("since_wave".into(), Tag::Int(age as i32));
        }
    }
    Ok(Some(tag))
}

fn decode(data: &Compound, _: &CodecContext) -> Result<Water, AttachmentError> {
    let Some(Tag::Int(water)) = data.get(&"water".into()) else {
        return Err(AttachmentError::Decode);
    };
    let mut state = Reserve::new((*water).clamp(0, FULL as i32) as u32);
    if let Some(Tag::IntArray(values)) = data.get(&"alcohol".into())
        && let Ok(saved) = values.as_slice().try_into()
    {
        state.alcohol = Alcohol::load(saved);
        if state.alcohol.stage() >= Stage::Drunk
            && let Some(Tag::Int(age)) = data.get(&"since_wave".into())
        {
            state.since_wave = u32::try_from(*age).ok();
        }
    }
    Ok(Mutex::new(state))
}

fn enabled(host: &dyn Host, player: PlayerRef) -> bool {
    matches!(
        player.game_mode(host),
        Some(GameMode::Survival | GameMode::Adventure)
    ) && player.entity().is_alive(host) == Some(true)
}

/// A completed drink from an item or a verified source. An unchanged reserve is not a drink.
pub(crate) fn hydrate(host: &mut dyn ServerHost, player: PlayerRef, percent: u32) -> bool {
    consume(host, player, percent, 0)
}

fn consume(host: &mut dyn ServerHost, player: PlayerRef, percent: u32, strength: u32) -> bool {
    if !enabled(&*host, player) {
        return false;
    }
    let Some(key) = key() else { return false };
    let holder = Holder::Player(player.uuid());
    let Ok(mut state) = key.get(host, holder, |s| {
        *s.lock().unwrap_or_else(|e| e.into_inner())
    }) else {
        return false;
    };
    state.drink(percent, strength) && key.set(host, holder, Mutex::new(state)).is_ok()
}

fn serving(id: &str, contents: Option<&Tag>) -> Option<(u32, u32)> {
    match id {
        "minecraft:potion" if contents.is_some_and(|v| items::contents_of_tag(v).is_water()) => {
            Some((25, 0))
        }
        _ => catalog::contents(id).map(|(fluid, amount, _)| (amount, catalog::strength(fluid))),
    }
}

impl Subsystem for Drinks {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let descriptor = AttachmentDescriptor::new("kubache_drinks:hydration", || {
            Mutex::new(Reserve::new(FULL))
        })
        .serialize(AttachmentCodec { encode, decode })
        .sync(AttachmentSyncCodec {
            encode: |s, _, _| {
                let water = s.lock().unwrap_or_else(|e| e.into_inner()).water;
                Ok(Some(Compound::from([(
                    "water".into(),
                    Tag::Int(water as i32),
                )])))
            },
            decode,
        });
        match r.register_attachment_type(descriptor) {
            Ok(key) => *KEY.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
            Err(e) => crate::create_log!("[create] declaring hydration: {e:?}"),
        }
    }

    fn use_item_finished(
        &self,
        host: &mut dyn ServerHost,
        event: &mut LivingEntityUseItemFinishEvent<'_>,
    ) {
        let Some(player) = host.players().acting_player() else {
            return;
        };
        if event
            .entity
            .is_some_and(|id| i64::from(id) != i64::from(player.entity().id()))
        {
            return;
        }
        let id = items::id_of(&*host, event.stack);
        let contents = event
            .stack
            .components()
            .and_then(|c| c.as_nbt().get(&items::POTION_CONTENTS.into()));
        if let Some((percent, strength)) = serving(&id, contents) {
            consume(host, player, percent, strength);
        }
    }

    fn left_click_block(&self, host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
        // Only the client has a continuous breaking flag. Estimate from the validated start,
        // capping the charge at a second in case the player lets go early.
        if let Some(player) = host.players().acting_player()
            && enabled(&*host, player)
            && let Some(level) = player.level(&*host)
            && let Some(speed) = player.destroy_progress(host, level, event.pos, event.state)
            && speed > 0.0
            && let Some(key) = key()
        {
            let _ = key.get(host, Holder::Player(player.uuid()), |s| {
                s.lock().unwrap_or_else(|e| e.into_inner()).mining =
                    speed.recip().ceil().clamp(1., 20.) as u8;
            });
        }
        Flow::Continue
    }

    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EntityJoinLevelEvent<'_>,
    ) -> Flow {
        // The owner is already set at spawn. Never alter a projectile on chunk load,
        // a move through a portal, or while it is in flight.
        if !event.loaded_from_disk
            && matches!(
                event.kind,
                "minecraft:arrow" | "minecraft:spectral_arrow" | "minecraft:trident"
            )
            && !event.subject.tick_count(&*host).is_some_and(|age| age > 0)
            && let Some(owner) = host.projectile(event.subject).and_then(|p| p.owner(&*host))
            && let Some(player) = owner.uuid(&mut *host).and_then(|id| host.player(id))
            && enabled(&*host, player)
            && let Some(key) = key()
            && let Ok(Some(stage)) = key.get_existing(host, Holder::Player(player.uuid()), |v| {
                v.map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).alcohol.stage())
            })
            && stage >= Stage::Drunk
            && let Some(velocity) = event.subject.delta_movement(&*host)
            && let Some(level) = event.subject.level(&*host)
            && let Some(noise) = level.with_random(&mut *host, |r| {
                std::array::from_fn(|_| r.next_double() - r.next_double())
            })
        {
            let _ = event
                .subject
                .set_delta_movement(host, stage.scatter(velocity, noise));
        }
        Flow::Continue
    }

    fn player_tick(&self, host: HostSide, event: &mut PlayerTickPostEvent) {
        let HostSide::Server(host) = host else { return };
        let player = event.player;
        if !enabled(&*host, player) {
            return;
        }
        let Some(key) = key() else { return };
        let holder = Holder::Player(player.uuid());
        let entity = player.entity();
        let pos = if entity.vehicle(&*host).is_none() {
            entity.position(&*host)
        } else {
            None
        };
        let sprint = entity.is_sprinting(&*host) == Some(true);
        let Ok(update) = key.get(host, holder, |s| {
            s.lock()
                .unwrap_or_else(|e| e.into_inner())
                .step(pos, sprint)
        }) else {
            return;
        };
        if update.sync {
            let _ = key.sync_data(host, holder);
        }
        if let Some((before, after)) = update.effects {
            effects::apply(host, entity, before, after);
        }
        if let Some(ticks) = update.nausea
            && let Some(living) = host.living(entity)
            && let Some(key) = host.effect_key("minecraft:nausea")
            && living.effect(&*host, key).is_none()
        {
            living.add_effect(
                host,
                &ActiveEffect::new(key, ticks as i32, 0, false, false, false),
            );
        }
        if update.refresh
            && update.dehydrated
            && let Some(living) = host.living(entity)
        {
            for id in ["minecraft:slowness", "minecraft:mining_fatigue"] {
                // The native dose effect already supplies the stronger speed penalty.
                if id == "minecraft:slowness" && update.slowed_by_drink {
                    continue;
                }
                if let Some(effect) = host.effect_key(id)
                    && living.effect(&*host, effect).is_none()
                {
                    living.add_effect(host, &ActiveEffect::new(effect, 20, 0, false, false, true));
                }
            }
        }
        if update.poison {
            let damage = if update.starve { 2.0 } else { 1.0 };
            let _ = entity.hurt(host, "minecraft:magic", damage, None, None);
        } else if update.starve {
            let _ = entity.hurt(host, "minecraft:starve", 1.0, None, None);
        }
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        let Some(player) = host.local_player() else {
            LOCAL.set(None);
            return;
        };
        let Some(key) = key() else { return };
        let uuid = player.uuid();
        let value = key.get_existing(host, Holder::Player(uuid), |v| {
            v.map(|s| {
                let state = s.lock().unwrap_or_else(|e| e.into_inner());
                (uuid, state.water)
            })
        });
        LOCAL.set(value.ok().flatten());
    }

    fn client_reset(&self) {
        LOCAL.set(None);
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        if let Some((uuid, water)) = LOCAL.get()
            && let Some(player) = host.local_player()
            && player.uuid() == uuid
            && enabled(host, player)
        {
            hud::draw(host, event, water);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_snapshots_the_latest_unsent_tick_without_copying_movement() {
        let ctx = CodecContext::empty();
        let state = Mutex::new(Reserve::new(FULL));
        state.lock().unwrap().step(Some([10., 20., 30.]), false);
        let data = encode(&state, &ctx).unwrap().unwrap();
        let read = decode(&data, &ctx).unwrap().into_inner().unwrap();
        assert_eq!(read.water, FULL - 1);
        assert_eq!(read.previous, None);
        assert_eq!(read.since_sync, 0);
        assert!(decode(&Compound::new(), &ctx).is_err());
    }

    #[test]
    fn nausea_starts_at_drunk_and_has_a_quiet_gap_at_every_dose() {
        for (dose, duration, period) in [
            (2900, 0, 500),
            (4900, 100, 500),
            (6900, 140, 400),
            (8900, 180, 320),
            (10000, 200, 260),
        ] {
            let mut state = Reserve::new(FULL);
            state.alcohol.sip(dose, 1);
            for tick in 0..=period {
                let expected = (duration > 0 && tick % period == 0).then_some(duration);
                assert_eq!(state.step(None, false).nausea, expected, "{dose} at {tick}");
            }
        }
    }

    #[test]
    fn a_wave_can_cross_a_boundary_between_two_impaired_stages() {
        let mut state = Reserve::new(FULL);
        state.alcohol = Alcohol::load([9000, 9000, 98, 0, 0]);
        assert_eq!(state.step(None, false).nausea, Some(200));
        assert_eq!(state.step(None, false).nausea, None);
        assert_eq!(state.alcohol.stage(), Stage::Severe);
    }

    #[test]
    fn nausea_respects_the_band_end_and_never_runs_during_a_hangover() {
        let mut state = Reserve::new(FULL);
        state.alcohol = Alcohol::load([3000, 3000, 20, 0, 0]);
        assert_eq!(state.step(None, false).nausea, Some(79));
        for _ in 0..3000 {
            assert_eq!(state.step(None, false).nausea, None);
        }
        assert!(state.alcohol.hangover > 0);
        assert_eq!(state.since_wave, None);
    }

    #[test]
    fn another_sip_and_save_reload_preserve_the_interval() {
        let mut state = Reserve::new(FULL);
        state.alcohol.sip(4900, 1);
        assert_eq!(state.step(None, false).nausea, Some(100));
        assert!(state.drink(1, 12));
        let ctx = CodecContext::empty();
        let data = encode(&Mutex::new(state), &ctx).unwrap().unwrap();
        let mut loaded = decode(&data, &ctx).unwrap().into_inner().unwrap();
        for _ in 1..400 {
            assert_eq!(loaded.step(None, false).nausea, None);
        }
        assert_eq!(loaded.step(None, false).nausea, Some(140));
        loaded.alcohol.cure(Stage::Weak.effect().unwrap());
        assert_eq!(loaded.step(None, false).nausea, None);
        assert_eq!(loaded.since_wave, None);
    }

    #[test]
    fn natural_countdown_never_reapplies_or_syncs_an_effect_every_second() {
        let mut state = Reserve::new(FULL);
        state.alcohol.sip(300, 12);
        for tick in 1..=4800 {
            let update = state.step(None, false);
            assert_eq!(update.sync, tick % 100 == 0);
            match tick {
                1 => assert_eq!(update.effects.unwrap().1.remaining, 699),
                700 => assert_eq!(update.effects.unwrap().1.stage, Stage::Tipsy),
                2700 => assert_eq!(update.effects.unwrap().1.stage, Stage::Sober),
                3600 => assert_eq!(update.effects.unwrap().1.hangover, 1200),
                _ => assert_eq!(update.effects, None),
            }
        }
    }

    #[test]
    fn sipping_extends_the_same_effect_and_old_saves_restore_it_once() {
        let mut state = Reserve::new(FULL);
        state.alcohol.sip(100, 12);
        let first = state.step(None, false).effects.unwrap().1;
        state.drink(1, 12);
        let (before, after) = state.step(None, false).effects.unwrap();
        assert_eq!(first.countdown(), before);
        assert_eq!(after.remaining, before.remaining + 600);
        let ctx = CodecContext::empty();
        let tag = encode(&Mutex::new(state), &ctx).unwrap().unwrap();
        let mut loaded = decode(&tag, &ctx).unwrap().into_inner().unwrap();
        assert_eq!(
            loaded.step(None, false).effects.unwrap().1,
            after.countdown()
        );
        assert_eq!(loaded.step(None, false).effects, None);
    }

    #[test]
    fn alcohol_counts_at_full_water_and_survives_saving_during_a_hangover() {
        let ctx = CodecContext::empty();
        let mut state = Reserve::new(FULL);
        for _ in 0..5 {
            assert!(state.drink(1, 12));
        }
        assert_eq!(state.alcohol.stage(), Stage::Drunk);
        for _ in 0..3000 {
            state.step(None, false);
        }
        assert_eq!(state.alcohol.hangover, 1200);
        assert!(state.drink(2, 6));
        state.step(None, false);
        assert_eq!(state.alcohol.hangover, 1199);
        let data = encode(&Mutex::new(state), &ctx).unwrap().unwrap();
        let read = decode(&data, &ctx).unwrap().into_inner().unwrap();
        assert_eq!(read.alcohol, state.alcohol);
        assert_eq!(read.water, state.water);
    }

    #[test]
    fn each_drinkable_remainder_has_the_same_dose_as_the_first_sip() {
        for (drink, water, strength) in [
            ("grape_juice", 6, 0),
            ("beer", 2, 5),
            ("cider", 2, 6),
            ("wine", 1, 12),
            ("mead", 1, 10),
            ("sparkling_wine", 1, 12),
            ("hot_chocolate", 3, 0),
        ] {
            for suffix in [
                "glass",
                "glass_1",
                "glass_2",
                "glass_3",
                "glass_4",
                "bottle_250",
                "bottle_500_s1",
                "bottle_750_s14",
                "bottle_1000_s5",
                "bottle_3000",
                "bottle_3000_1",
                "bottle_3000_2",
                "bottle_3000_s59",
            ] {
                let id = format!("kubache_drinks:{drink}_{suffix}");
                assert_eq!(serving(&id, None), Some((water, strength)));
            }
        }
        for id in ["beer_wort_glass", "beer", "glass_cup", "wine_glass_0"] {
            assert_eq!(serving(&format!("kubache_drinks:{id}"), None), None);
        }
    }

    #[test]
    fn only_water_and_the_five_drinkable_stages_restore_water() {
        let water = Tag::String("minecraft:water".into());
        assert_eq!(serving("minecraft:potion", Some(&water)), Some((25, 0)));
        assert_eq!(serving("minecraft:splash_potion", Some(&water)), None);
        assert_eq!(serving("minecraft:potion", None), None);
        let potion = Tag::Compound(Compound::from([(
            "potion".into(),
            Tag::String("minecraft:swiftness".into()),
        )]));
        assert_eq!(serving("minecraft:potion", Some(&potion)), None);
        let glass = "kubache_drinks:sparkling_water_glass";
        assert_eq!(serving(glass, None), Some((6, 0)));
        for stage in 1..=4 {
            assert_eq!(serving(&format!("{glass}_{stage}"), None), Some((6, 0)));
        }
        assert_eq!(serving(&format!("{glass}_0"), None), None);
    }

    #[test]
    fn sync_is_periodic_except_at_thresholds_and_stops_when_empty() {
        let mut state = Reserve::new(FULL);
        for tick in 1..=200 {
            let update = state.step(None, false);
            assert_eq!(update.sync, tick % 100 == 0);
            assert!(!update.dehydrated && !update.starve && !update.poison);
        }
        let mut low = Reserve::new(FULL / 10 + 1);
        let update = low.step(None, false);
        assert!(update.sync && update.refresh && update.dehydrated && !update.starve);
        let mut dry = Reserve::new(1);
        for tick in 1..=205 {
            let update = dry.step(None, false);
            assert_eq!(update.sync, tick == 1);
            assert_eq!(update.starve, tick % 100 == 0);
        }
    }

    #[test]
    fn movement_and_mining_charge_only_one_action_per_tick() {
        let mut state = Reserve::new(FULL);
        state.step(Some([0.0; 3]), true);
        assert_eq!(state.water, FULL - 1);
        state.step(Some([0.2, 0., 0.]), false);
        assert_eq!(state.water, FULL - 5);
        state.mining = 2;
        state.step(Some([0.3, 0., 0.]), false);
        assert_eq!(state.water, FULL - 11);
        state.step(Some([0.6, 0., 0.]), true);
        assert_eq!(state.water, FULL - 19);
        state.step(Some([2000., 0., 0.]), true);
        assert_eq!(state.water, FULL - 20);
    }
}

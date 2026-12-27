//! Ownerless locks. Only hardware configuration survives unloading.
use std::collections::HashMap;

pub const MAX_PIN_DIGITS: usize = 8;
pub const HOPPERS: u8 = 1;
pub const CREATE: u8 = 2;
pub const AUTOMATION: u8 = HOPPERS | CREATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Key,
    Safe,
    Pin,
    Reader,
}
impl Kind {
    pub fn from_byte(n: u8) -> Option<Self> {
        [Self::Key, Self::Safe, Self::Pin, Self::Reader]
            .get(n as usize)
            .copied()
    }
    pub fn item(self) -> &'static str {
        match self {
            Self::Key => "kubache_locks:lock_key",
            Self::Safe => "kubache_locks:lock_combo",
            Self::Pin => "kubache_locks:lock_keypad",
            Self::Reader => "kubache_locks:lock_card",
        }
    }
    pub fn from_item(id: &str) -> Option<Self> {
        [Self::Key, Self::Safe, Self::Pin, Self::Reader]
            .into_iter()
            .find(|k| k.item() == id)
    }
    pub fn electronic(self) -> bool {
        matches!(self, Self::Pin | Self::Reader)
    }
    pub fn accepts(self, code: &[u8]) -> bool {
        match self {
            Self::Key => code.is_empty(),
            Self::Safe => code.len() == 3 && code.iter().all(|v| *v < 100),
            _ => (4..=MAX_PIN_DIGITS).contains(&code.len()) && code.iter().all(|v| *v < 10),
        }
    }
}

pub fn paired_chest(id: &str) -> bool {
    matches!(
        id,
        "minecraft:chest" | "minecraft:trapped_chest" | "minecraft:copper_chest"
    ) || id.starts_with("minecraft:") && id.ends_with("_copper_chest")
}

/// Oxidation, waxing and scraping replace a copper block's registry key
/// without removing the door, hatch or inventory it represents.
pub fn copper_transition(old: &str, new: &str) -> bool {
    fn family(id: &str) -> Option<&str> {
        let (namespace, path) = id.split_once(':')?;
        let path = path.strip_prefix("waxed_").unwrap_or(path);
        let bare = ["exposed_", "weathered_", "oxidized_"]
            .into_iter()
            .find_map(|s| path.strip_prefix(s))
            .unwrap_or(path);
        match namespace {
            "minecraft" => {
                matches!(bare, "copper_chest" | "copper_door" | "copper_trapdoor").then_some(bare)
            }
            "create" => (bare.starts_with("copper_shingle") || bare.starts_with("copper_tile"))
                .then_some(bare),
            _ => None,
        }
    }
    family(old).is_some_and(|kind| family(new) == Some(kind))
}

pub fn lockable(id: &str) -> bool {
    let Some((namespace, path)) = id.split_once(':') else {
        return false;
    };
    if matches!(
        path,
        "lectern"
            | "anvil"
            | "chipped_anvil"
            | "damaged_anvil"
            | "crafting_table"
            | "stonecutter"
            | "grindstone"
            | "smithing_table"
            | "cartography_table"
            | "loom"
            | "enchanting_table"
    ) {
        return false;
    }
    match namespace {
        "minecraft" => include_str!("lockable.txt").lines().any(|rule| {
            rule.strip_prefix('*')
                .map_or(path == rule, |suffix| path.ends_with(suffix))
        }),
        // Only enclosed storage, dedicated terminals and access panels.
        "create" => include_str!("lockable_mods.txt")
            .lines()
            .any(|entry| entry == id),
        _ => false,
    }
}

// Indices are persisted in chunks and sent on the wire. Append new
// durations without moving existing entries; cycle in ascending time order.
pub const DURATIONS: [u64; 5] = [30, 300, 900, 3600, 60];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lock {
    pub serial: u64,
    pub kind: Kind,
    /// Surface picked on placement. Zero selects the block front for older saves.
    pub face: [i32; 3],
    pub code: Vec<u8>,
    pub tokens: Vec<u64>,
    pub duration: u8,
    /// Disabled item transports. Existing saves allow both by default.
    pub blocked: u8,
}
impl Lock {
    pub fn new(kind: Kind, serial: u64) -> Self {
        Self {
            kind,
            serial,
            face: [0; 3],
            code: vec![],
            tokens: vec![],
            duration: 1,
            blocked: 0,
        }
    }
    pub fn blocks(&self, transport: u8) -> bool {
        self.configured() && self.blocked & transport != 0
    }
    pub fn configured(&self) -> bool {
        !self.code.is_empty() || !self.tokens.is_empty()
    }
    pub fn configure(&mut self, code: &[u8], token: Option<u64>) -> bool {
        if self.configured()
            || !self.kind.accepts(code)
            || token == Some(0)
            || matches!(self.kind, Kind::Key | Kind::Reader) != token.is_some()
        {
            return false;
        }
        self.code = code.to_vec();
        self.tokens.extend(token);
        true
    }
    pub fn permits(&self, code: &[u8], token: Option<u64>) -> Option<Access> {
        if !self.configured() {
            return None;
        }
        if self.kind != Kind::Key && self.code == code {
            return Some(Access::Manage);
        }
        if token.is_some_and(|v| self.tokens.contains(&v)) {
            return match self.kind {
                Kind::Key => Some(Access::Manage),
                Kind::Reader => Some(Access::Use),
                _ => None,
            };
        }
        None
    }
    pub fn add_card(&mut self, token: u64) -> bool {
        if self.kind != Kind::Reader
            || !self.configured()
            || token == 0
            || self.tokens.len() >= 64
            || self.tokens.contains(&token)
        {
            return false;
        }
        self.tokens.push(token);
        true
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Use,
    Manage,
}
#[derive(Default)]
struct Attempt {
    grant: Option<(Access, u64)>,
    fails: u8,
    blocked_until: u64,
    last_attempt: u64,
}
#[derive(Default)]
pub struct Sessions {
    attempts: HashMap<(u128, u64), Attempt>,
    next_cleanup: u64,
}
impl Sessions {
    pub fn access(&self, player: u128, l: &Lock, now: u64) -> Option<Access> {
        let (access, end) = self.attempts.get(&(player, l.serial))?.grant?;
        (now < end).then_some(access)
    }
    pub fn remaining(&self, player: u128, l: &Lock, now: u64) -> u64 {
        self.attempts
            .get(&(player, l.serial))
            .map_or(0, |s| s.blocked_until.saturating_sub(now))
    }
    pub fn authorize(
        &mut self,
        player: u128,
        l: &Lock,
        now: u64,
        code: &[u8],
        token: Option<u64>,
    ) -> bool {
        if self.remaining(player, l, now) > 0 || !l.configured() {
            return false;
        }
        if now >= self.next_cleanup {
            self.next_cleanup = now + 60;
            self.attempts.retain(|_, a| {
                a.blocked_until > now
                    || a.grant.is_some_and(|(_, end)| end > now)
                    || (a.fails > 0 && now < a.last_attempt + 300)
            });
        }
        let s = self.attempts.entry((player, l.serial)).or_default();
        if let Some(access) = l.permits(code, token) {
            s.grant = Some((access, now + DURATIONS[l.duration as usize]));
            s.fails = 0;
            return true;
        }
        if l.kind.electronic() {
            if now >= s.last_attempt + 300 {
                s.fails = 0;
            }
            s.last_attempt = now;
            s.fails += 1;
            if s.fails >= 5 {
                s.fails = 0;
                s.blocked_until = now + 30;
            }
        }
        false
    }
    /// A time adjustment keeps the manager in the menu. It never grants
    /// access to an expired session or extends another player's time.
    pub fn cycle_duration(&mut self, player: u128, lock: &mut Lock, now: u64) -> bool {
        if self.access(player, lock, now) != Some(Access::Manage) {
            return false;
        }
        let current = DURATIONS[lock.duration as usize];
        let (index, seconds) = DURATIONS
            .iter()
            .copied()
            .enumerate()
            .min_by_key(|&(_, t)| (t <= current, t))
            .unwrap();
        lock.duration = index as u8;
        let deadline = now + seconds;
        for (&(id, serial), attempt) in &mut self.attempts {
            if serial == lock.serial
                && let Some((_, end)) = &mut attempt.grant
            {
                *end = if id == player {
                    deadline
                } else {
                    (*end).min(deadline)
                };
            }
        }
        true
    }
    pub fn revoke(&mut self, serial: u64) {
        self.attempts.retain(|&(_, s), _| s != serial)
    }
    pub fn leave(&mut self, player: u128) {
        for (&(p, _), a) in &mut self.attempts {
            if p == player {
                a.grant = None;
            }
        }
    }
}

/// Positive steps are clockwise. Reversal records the value *before* the step.
#[derive(Default, Debug)]
pub struct Dial {
    pub numbers: [u8; 3],
    pub stage: usize,
    started: bool,
}
impl Dial {
    pub fn turn(&mut self, steps: i32) {
        if steps == 0 {
            return;
        }
        if (steps > 0) != (self.stage != 1) {
            if !self.started || self.stage == 2 {
                return;
            }
            self.numbers[self.stage + 1] = self.numbers[self.stage];
            self.stage += 1;
        }
        self.started = true;
        self.numbers[self.stage] =
            (self.numbers[self.stage] as i32 - steps % 100).rem_euclid(100) as u8
    }
    pub fn combination(&self) -> Option<[u8; 3]> {
        (self.stage == 2).then_some(self.numbers)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_writer_wins_and_leading_zeroes_matter() {
        let mut l = Lock::new(Kind::Pin, 1);
        assert!(!l.configure(&[1, 2, 3], None));
        assert!(!l.configure(&[0, 1, 2, 10], None));
        assert!(l.configure(&[0, 0, 1, 2], None));
        assert!(!l.configure(&[1, 2, 3, 4], None));
        assert_eq!(l.permits(&[1, 2], None), None);
        assert_eq!(l.permits(&[0, 0, 1, 2], None), Some(Access::Manage))
    }
    #[test]
    fn pin_must_match_the_whole_input() {
        for kind in [Kind::Pin, Kind::Reader] {
            let mut l = Lock::new(kind, 1);
            assert!(!kind.accepts(&[1; 9]));
            assert!(kind.accepts(&[1; 8]));
            assert!(l.configure(&[1; 4], (kind == Kind::Reader).then_some(1)));
            assert_eq!(l.permits(&[1; 5], None), None);
            assert_eq!(l.permits(&[1; 4], None), Some(Access::Manage));
        }
    }
    #[test]
    fn player_and_lock_scoped_throttling() {
        let mut s = Sessions::default();
        let mut l = Lock::new(Kind::Pin, 1);
        l.configure(&[1; 4], None);
        for _ in 0..5 {
            assert!(!s.authorize(9, &l, 3, &[2; 4], None))
        }
        s.leave(9);
        assert!(!s.authorize(9, &l, 32, &[1; 4], None));
        assert!(s.authorize(10, &l, 4, &[1; 4], None));
        assert!(s.authorize(9, &l, 33, &[1; 4], None));
        assert!(s.access(9, &l, 332).is_some());
        assert!(s.access(9, &l, 333).is_none());
        l.serial = 2;
        assert!(s.access(10, &l, 8).is_none());
    }
    #[test]
    fn timer_keeps_management_and_cycles_without_changing_saved_indices() {
        assert_eq!(&DURATIONS[..4], &[30, 300, 900, 3600]);
        let mut s = Sessions::default();
        let mut l = Lock::new(Kind::Reader, 7);
        assert!(l.configure(&[1; 4], Some(88)));
        assert!(s.authorize(1, &l, 0, &[1; 4], None));
        assert!(s.authorize(2, &l, 0, &[], Some(88)));
        assert!(!s.cycle_duration(2, &mut l, 1));
        for (now, seconds) in [(1, 900), (2, 3600), (3, 30), (4, 60)] {
            assert!(s.cycle_duration(1, &mut l, now));
            assert_eq!(DURATIONS[l.duration as usize], seconds);
            assert_eq!(s.access(1, &l, now), Some(Access::Manage));
        }
        assert_eq!(s.access(2, &l, 32), Some(Access::Use));
        assert_eq!(s.access(2, &l, 33), None);
        assert_eq!(s.access(1, &l, 63), Some(Access::Manage));
        assert_eq!(s.access(1, &l, 64), None);
        assert!(!s.cycle_duration(1, &mut l, 64));
        assert!(s.authorize(1, &l, 65, &[1; 4], None));
        assert!(s.cycle_duration(1, &mut l, 66));
        assert_eq!(DURATIONS[l.duration as usize], 300);
    }
    #[test]
    fn card_is_not_admin_and_can_open_multiple_locks() {
        for id in 1..=2 {
            let mut l = Lock::new(Kind::Reader, id);
            assert!(l.configure(&[1; 4], Some(id)));
            assert!(l.add_card(3));
            assert_eq!(l.permits(&[], Some(3)), Some(Access::Use));
            assert_eq!(l.permits(&[1; 4], None), Some(Access::Manage));
            assert_eq!(l.permits(&[], None), None)
        }
    }
    #[test]
    fn key_copies_remain_valid_but_sessions_end_at_logout_or_revocation() {
        let mut s = Sessions::default();
        let mut l = Lock::new(Kind::Key, 7);
        assert!(!l.configure(&[], None));
        assert!(l.configure(&[], Some(88)));
        assert!(!s.authorize(9, &l, 0, &[], Some(87)));
        assert!(s.authorize(9, &l, 1, &[], Some(88)));
        assert!(s.authorize(10, &l, 1, &[], Some(88)));
        s.leave(9);
        assert!(s.access(9, &l, 2).is_none());
        assert_eq!(s.access(10, &l, 2), Some(Access::Manage));
        s.revoke(7);
        assert!(s.access(10, &l, 2).is_none());
    }
    #[test]
    fn dial_reversals_and_whole_turns() {
        let mut d = Dial::default();
        d.turn(-1);
        d.turn(134);
        assert_eq!(d.numbers[0], 66);
        d.turn(-51);
        assert_eq!(d.combination(), None);
        d.turn(55);
        assert_eq!(d.combination(), Some([66, 17, 62]));
        d.turn(100);
        assert_eq!(d.combination(), Some([66, 17, 62]))
    }
    #[test]
    fn weathering_preserves_only_the_same_copper_hardware() {
        for kind in ["chest", "door", "trapdoor"] {
            let plain = format!("minecraft:copper_{kind}");
            let weathered = format!("minecraft:weathered_copper_{kind}");
            let waxed = format!("minecraft:waxed_oxidized_copper_{kind}");
            assert!(copper_transition(&plain, &weathered));
            assert!(copper_transition(&weathered, &waxed));
            assert!(copper_transition(&waxed, &plain));
            assert!(!copper_transition(&waxed, "minecraft:air"));
            assert!(!copper_transition(&plain, "minecraft:chest"));
            assert!(!copper_transition(&plain, "create:copper_door"));
        }
        assert!(!copper_transition(
            "minecraft:copper_chest",
            "minecraft:copper_door"
        ));
        assert!(copper_transition(
            "create:copper_shingles",
            "create:exposed_copper_shingles"
        ));
    }
    #[test]
    fn public_workstations_are_excluded() {
        for id in [
            "minecraft:lectern",
            "minecraft:damaged_anvil",
            "minecraft:anvil",
            "minecraft:stone",
            "minecraft:oak_shelf",
            "minecraft:chiseled_bookshelf",
            "minecraft:composter",
            "minecraft:stone_button",
            "minecraft:oak_button",
            "minecraft:lever",
            "minecraft:repeater",
            "minecraft:comparator",
            "minecraft:bell",
            "create:clipboard",
            "create:analog_lever",
            "create:depot",
            "create:basin",
            "create:belt",
            "create:chain_conveyor",
            "create:mechanical_crafter",
            "create:rotation_speed_controller",
            "create:factory_gauge",
            "create:brass_funnel",
            "createdieselgenerators:diesel_engine",
            "createdieselgenerators:large_diesel_engine",
            "createdieselgenerators:huge_diesel_engine",
            "createdieselgenerators:oil_barrel",
            "createoreexcavation:drilling_machine",
            "create:andesite_bars",
            "create:industrial_iron_window",
            "create:copper_backtank",
            "create:netherite_backtank",
            "create:shaft",
            "create:gearbox",
            "create:cogwheel",
            "create:mechanical_press",
            "create:mechanical_mixer",
            "create:fake_track",
            "create:honey",
            "createdieselgenerators:asphalt_block",
            "createoreexcavation:unknown",
        ] {
            assert!(!lockable(id))
        }
        for id in [
            "minecraft:oak_door",
            "minecraft:oak_trapdoor",
            "minecraft:oak_fence_gate",
            "minecraft:hopper",
            "minecraft:crafter",
            "minecraft:waxed_weathered_copper_chest",
            "minecraft:barrel",
            "create:brass_door",
            "create:train_trapdoor",
            "create:black_toolbox",
            "create:blue_postbox",
            "create:item_vault",
            "create:stock_ticker",
            "create:schematicannon",
            "minecraft:blue_shulker_box",
        ] {
            assert!(lockable(id))
        }
    }
}

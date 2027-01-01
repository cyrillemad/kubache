use super::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::OnceLock,
    time::Instant,
};

type Pos = [i32; 3];
type Column = (usize, [i32; 2]);
const SAVE: &str = "kubache_locks_v1";
const TOKEN: &str = "kubache_locks:credential";
const SERIAL: &str = "kubache_locks:serial";
#[derive(Copy, Clone)]
struct Request {
    at: Pos,
    clicked: Pos,
    dim: usize,
    serial: u64,
    nonce: u64,
    mode: u8,
    until: u64,
}
#[derive(Default)]
struct State {
    columns: HashMap<Column, BTreeMap<Pos, Lock>>,
    dirty: HashMap<usize, BTreeSet<[i32; 2]>>,
    restricted: BTreeSet<Column>,
    // A player's normal loot event runs after the block (and its lock) is gone.
    breaking: HashMap<(usize, Pos, u128), (BlockState, ItemKey)>,
    sessions: Sessions,
    requests: HashMap<u128, Request>,
}
impl State {
    fn index_policy(&mut self, k: Column) {
        if self
            .columns
            .get(&k)
            .is_some_and(|c| c.values().any(|l| l.blocked != 0))
        {
            self.restricted.insert(k);
        } else {
            self.restricted.remove(&k);
        }
    }
}
thread_local! {static STATE:RefCell<State>=RefCell::new(State::default())}
fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}
fn column(d: usize, [x, _, z]: Pos) -> Column {
    (d, [x >> 4, z >> 4])
}
pub(super) fn reset() {
    STATE.with_borrow_mut(|s| *s = State::default())
}
pub(super) fn leave(id: u128) {
    STATE.with_borrow_mut(|s| {
        s.requests.remove(&id);
        s.sessions.leave(id)
    })
}
pub(super) fn unload(dim: usize, c: [i32; 2]) {
    STATE.with_borrow_mut(|s| {
        s.columns.remove(&(dim, c));
        s.restricted.remove(&(dim, c));
    })
}
pub(super) fn breaking(h: &mut dyn ServerHost, event: &BreakBlockEvent<'_>) {
    if event.cancelled || STATE.with_borrow(|s| s.columns.is_empty()) {
        return;
    }
    let Some(p) = h.players().acting_player() else {
        return;
    };
    let Some(dim) = p.dimension(h).map(|d| d.to_string()) else {
        return;
    };
    let Some(lv) = ServerLevel::new(h, &dim) else {
        return;
    };
    let key = (lv.dim, event.pos, p.uuid());
    STATE.with_borrow_mut(|s| s.breaking.remove(&key));
    if p.is_creative(lv.host) != Some(false) {
        return;
    }
    // Only the actual mount drops. A door's upper half shares the lower
    // mount, but the other half of a double chest is an independent block.
    if !occupied(lv.dim, event.pos)
        && !occupied(lv.dim, [event.pos[0], event.pos[1] - 1, event.pos[2]])
    {
        return;
    }
    let Some((at, _, _)) = target(&lv, event.pos) else {
        return;
    };
    let kind = STATE.with_borrow(|s| s.columns.get(&column(lv.dim, at))?.get(&at).map(|l| l.kind));
    if let Some(item) = kind.and_then(|k| stacks::key(lv.host, k.item())) {
        STATE.with_borrow_mut(|s| s.breaking.insert(key, (event.state, item)));
    }
}

pub(super) fn drops(event: &mut BlockDropsEvent<'_>) {
    let Some(id) = event.breaker else { return };
    let Some(dim) = crate::glue::world::level_index(event.dimension.key().id()) else {
        return;
    };
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    let Some((state, item)) = STATE.with_borrow_mut(|s| s.breaking.remove(&(dim, pos, id))) else {
        return;
    };
    if state != event.state {
        return;
    }
    let drop = ItemDrop::new(
        ItemStack::of(item),
        pos.map(|v| f64::from(v) + 0.5),
        [0., 0.2, 0.],
        10,
    );
    if let Err(error) = event.drops.push(drop) {
        crate::create_log!("[create] lock drop refused: {error:?}");
    }
}

pub(crate) fn replaced(h: &dyn LevelHost, d: usize, at: Pos, event: &BlockChangedEvent) {
    if !occupied(d, at) {
        return;
    }
    if let (Some(old), Some(new)) = (h.state_block(event.old), h.state_block(event.new))
        && locks::copper_transition(old, new)
    {
        return;
    }
    changed(d, at);
}
fn changed(d: usize, at: Pos) {
    STATE.with_borrow_mut(|s| {
        let k = column(d, at);
        if let Some(col) = s.columns.get_mut(&k)
            && let Some(lock) = col.remove(&at)
        {
            if col.is_empty() {
                s.columns.remove(&k);
            }
            s.dirty.entry(d).or_default().insert(k.1);
            s.index_policy(k);
            s.sessions.revoke(lock.serial);
            persist::mark_pos_unsaved(d, at)
        }
    })
}
fn pack(p: Pos, l: &Lock) -> Tag {
    Tag::Compound(Compound::from([
        ("pos".into(), Tag::IntArray(p.to_vec())),
        ("kind".into(), Tag::Int(l.kind as i32)),
        ("face".into(), Tag::Int(model::face_index(l.face) as i32)),
        ("serial".into(), Tag::Long(l.serial as i64)),
        ("duration".into(), Tag::Int(l.duration as i32)),
        ("blocked".into(), Tag::Int(i32::from(l.blocked))),
        ("code".into(), Tag::ByteArray(l.code.clone())),
        (
            "tokens".into(),
            Tag::List(l.tokens.iter().map(|&v| Tag::Long(v as i64)).collect()),
        ),
    ]))
}
fn unpack(t: &Tag) -> Option<(Pos, Lock)> {
    let Tag::Compound(c) = t else { return None };
    let Tag::IntArray(p) = c.get(&"pos".into())? else {
        return None;
    };
    let Tag::Long(serial) = c.get(&"serial".into())? else {
        return None;
    };
    let Tag::Int(kind) = c.get(&"kind".into())? else {
        return None;
    };
    let Tag::Int(duration) = c.get(&"duration".into())? else {
        return None;
    };
    let Tag::ByteArray(code) = c.get(&"code".into())? else {
        return None;
    };
    let Tag::List(ids) = c.get(&"tokens".into())? else {
        return None;
    };
    let kind = Kind::from_byte((*kind).try_into().ok()?)?;
    let tokens: Vec<u64> = ids
        .iter()
        .map(|v| match v {
            Tag::Long(n) if *n != 0 => Some(*n as u64),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let l = Lock {
        face: match c.get(&"face".into()) {
            Some(Tag::Int(index)) => model::FACES
                .get(*index as usize)
                .copied()
                .unwrap_or_default(),
            _ => [0; 3],
        },
        serial: *serial as u64,
        kind,
        duration: (*duration).try_into().ok()?,
        blocked: match c.get(&"blocked".into()) {
            Some(Tag::Int(mask)) => *mask as u8 & locks::AUTOMATION,
            _ => 0,
        },
        code: code.clone(),
        tokens,
    };
    if l.duration as usize >= locks::DURATIONS.len()
        || l.tokens.len() > 64
        || l.configured()
            && (!kind.accepts(&l.code)
                || match kind {
                    Kind::Key => l.tokens.len() != 1,
                    Kind::Reader => false,
                    _ => !l.tokens.is_empty(),
                })
    {
        return None;
    }
    Some((p.as_slice().try_into().ok()?, l))
}
pub(super) fn load(d: usize, c: [i32; 2], data: &Compound) {
    let Some(Tag::List(list)) = data.get(&SAVE.into()) else {
        return;
    };
    STATE.with_borrow_mut(|s| {
        let col = s.columns.entry((d, c)).or_default();
        for entry in list {
            if let Some((pos, l)) = unpack(entry)
                && column(d, pos) == (d, c)
            {
                col.insert(pos, l);
            }
        }
        if !col.is_empty() {
            s.dirty.entry(d).or_default().insert(c);
        }
        s.index_policy((d, c));
    })
}
pub(super) fn save(d: usize, c: [i32; 2], data: &mut Compound) {
    STATE.with_borrow(|s| {
        if let Some(col) = s.columns.get(&(d, c))
            && !col.is_empty()
        {
            data.insert(
                SAVE.into(),
                Tag::List(col.iter().map(|(&p, l)| pack(p, l)).collect()),
            );
        }
    })
}

// Only the appearance travels to a viewer. Send whole columns so a new snapshot
// replaces every older mount there, including the last one when it is removed.
fn send(lv: &mut ServerLevel<'_>, viewers: &[PlayerRef], c: [i32; 2], empty: bool) {
    if viewers.is_empty() {
        return;
    }
    let bytes = STATE.with_borrow(|s| {
        let col = s.columns.get(&(lv.dim, c));
        if !empty && col.is_none() {
            return None;
        }
        Some(model::encode(
            c,
            col.into_iter().flatten().map(|(&p, l)| (p, l.kind, l.face)),
        ))
    });
    if let Some(data) = bytes {
        net::send_latest_to_players(lv.host, viewers, model::CHANNEL, &data[..8], &data);
    }
}
pub(crate) fn chunk_sent(
    lv: &mut ServerLevel<'_>,
    p: PlayerRef,
    columns: &[[i32; 2]],
    replay: bool,
) {
    for &c in columns {
        // A delayed viewer may have missed removal of the last lock.
        send(lv, &[p], c, replay);
    }
}
pub(super) fn entered(h: &mut dyn ServerHost, p: PlayerRef) {
    if net::track_chunks() && !p.is_singleplayer_owner(h) {
        return;
    }
    let Some(dim) = p.dimension(h).map(|v| v.to_string()) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(h, &dim) else {
        return;
    };
    let columns: Vec<_> = STATE.with_borrow(|s| {
        s.columns
            .keys()
            .filter_map(|&(d, c)| (d == lv.dim).then_some(c))
            .collect()
    });
    chunk_sent(&mut lv, p, &columns, false)
}
pub(super) fn publish(lv: &mut ServerLevel<'_>) {
    let Some(dirty) = STATE.with_borrow_mut(|s| {
        // No loot hook for a cancelled break or the wrong tool.
        s.breaking.retain(|&(d, _, _), _| d != lv.dim);
        s.dirty.remove(&lv.dim)
    }) else {
        return;
    };
    let positions: Vec<_> = dirty
        .into_iter()
        .map(|[x, z]| [x << 4, 0, z << 4])
        .collect();
    net::for_viewers(lv, &positions, |lv, players, batch| {
        for &[x, _, z] in batch {
            send(lv, players, [x >> 4, z >> 4], true);
        }
    });
}

fn number(stack: &ItemStack, key: &str) -> Option<u64> {
    let Tag::Compound(custom) = stack
        .components()?
        .as_nbt()
        .get(&"minecraft:custom_data".into())?
    else {
        return None;
    };
    match custom.get(&key.into())? {
        Tag::Long(n) if *n != 0 => Some(*n as u64),
        _ => None,
    }
}
fn token(stack: &ItemStack) -> Option<u64> {
    number(stack, TOKEN)
}

/// A public label belongs to the physical item. Copies share access, never a label.
pub(super) fn label(stack: &ItemStack) -> Option<String> {
    let credential = token(stack)?;
    let id = number(stack, SERIAL).unwrap_or_else(|| {
        // Pre-alpha items have no serial. Give them a repeatable label without
        // displaying their access token or rewriting stacks in existing worlds.
        use std::hash::{DefaultHasher, Hasher};
        let mut h = DefaultHasher::new();
        h.write(b"kubache_locks:legacy");
        h.write_u64(credential);
        h.finish()
    });
    let [a, b, c, d] = [48, 32, 16, 0].map(|shift| (id >> shift) as u16);
    Some(format!("ID {a:04X}-{b:04X}-{c:04X}-{d:04X}"))
}
pub(super) fn marked(h: &dyn Host, id: &str, n: u64) -> Option<ItemStack> {
    let mut st = stacks::stack(h, id, 1)?;
    let serial = fresh()?;
    let custom = Compound::from([
        (TOKEN.into(), Tag::Long(n as i64)),
        (SERIAL.into(), Tag::Long(serial as i64)),
    ]);
    let _ = st.apply_components(&Compound::from([(
        "minecraft:custom_data".into(),
        Tag::Compound(custom),
    )]));
    (token(&st) == Some(n) && number(&st, SERIAL) == Some(serial)).then_some(st)
}
fn fresh() -> Option<u64> {
    let mut bytes = [0; 8];
    getrandom::getrandom(&mut bytes).ok()?;
    let n = u64::from_le_bytes(bytes);
    (n != 0).then_some(n)
}
fn denied(d: usize, p: Pos, transport: u8) -> bool {
    STATE.with_borrow(|s| {
        s.columns
            .get(&column(d, p))
            .and_then(|col| col.get(&p))
            .is_some_and(|l| l.blocks(transport))
    })
}

// A hopper or Create handler can address the unlocked half of a double chest.
// Avoid world reads unless there is actually a restricted neighbour.
fn blocked(host: &dyn Host, level: LevelRef, d: usize, pos: Pos, transport: u8) -> bool {
    if STATE.with_borrow(|s| s.restricted.is_empty()) {
        return false;
    }
    if denied(d, pos, transport) {
        return true;
    }
    if super::super::world::try_with_world(|w| w.dims.get(d)?.vaults.inventory(pos))
        .flatten()
        .is_some_and(|parts| parts.into_iter().any(|p| denied(d, p, transport)))
    {
        return true;
    }
    let [x, y, z] = pos;
    if ![[x - 1, y, z], [x + 1, y, z], [x, y, z - 1], [x, y, z + 1]]
        .into_iter()
        .any(|q| denied(d, q, transport))
    {
        return false;
    }
    let Some(state) = level
        .block_state(host, pos)
        .and_then(|b| host.block_state_string(b))
    else {
        return false;
    };
    let (id, props) = super::super::states::split(&state);
    if !locks::paired_chest(id) {
        return false;
    }
    let prop = |k| props.iter().find(|(name, _)| *name == k).map(|(_, v)| *v);
    chest_mate(pos, prop("facing"), prop("type")).is_some_and(|q| denied(d, q, transport))
}
pub(crate) fn create_blocked(lv: &ServerLevel<'_>, pos: Pos) -> bool {
    blocked(lv.host, lv.level, lv.dim, pos, locks::CREATE)
}
pub(crate) fn hopper_move(h: &dyn Host, e: &mut InventoryMoveItemEvent<'_>) -> Flow {
    if STATE.with_borrow(|s| s.restricted.is_empty()) {
        return Flow::Continue;
    }
    if let Some(d) = super::super::world::known_level_index(h.dimension())
        && let Some(level) = h.level(h.dimension())
        && [e.source, e.destination]
            .into_iter()
            .any(|pos| blocked(h, level, d, pos, locks::HOPPERS))
    {
        return Flow::Cancel;
    }
    Flow::Continue
}
pub(crate) fn hopper_pickup(e: &HopperPickupItemEvent<'_>) -> Flow {
    let pos = [e.pos.x, e.pos.y, e.pos.z];
    if super::super::world::known_level_index(e.dimension.key().id())
        .is_some_and(|d| denied(d, pos, locks::HOPPERS))
    {
        return Flow::Cancel;
    }
    Flow::Continue
}
pub(super) fn chest_mate([x, y, z]: Pos, facing: Option<&str>, side: Option<&str>) -> Option<Pos> {
    let sign = match side? {
        "left" => 1,
        "right" => -1,
        _ => return None,
    };
    Some(match facing? {
        "north" => [x + sign, y, z],
        "south" => [x - sign, y, z],
        "west" => [x, y, z - sign],
        "east" => [x, y, z + sign],
        _ => return None,
    })
}

fn occupied(d: usize, p: Pos) -> bool {
    STATE.with_borrow(|s| {
        s.columns
            .get(&column(d, p))
            .is_some_and(|c| c.contains_key(&p))
    })
}

// Both door halves refer to one lock. A double chest must check both inventories.
fn target(lv: &ServerLevel<'_>, clicked: Pos) -> Option<(Pos, Option<Pos>, String)> {
    let text = lv.host.block_state_string(lv.block_state(clicked)?)?;
    let (id, props) = super::super::states::split(&text);
    let get = |k| props.iter().find(|(name, _)| *name == k).map(|(_, v)| *v);
    let mut p = clicked;
    let mut other = None;
    if id.ends_with("_door") && get("half") == Some("upper") {
        p[1] -= 1;
        if lv.block_name(p)? != id {
            return None;
        }
    }
    if locks::paired_chest(id) && matches!(get("type"), Some("left" | "right")) {
        let q = chest_mate(p, get("facing"), get("type"))?;
        if lv.block_name(q)? != id {
            return None;
        }
        other = Some(q)
    }
    // A click on either sliding leaf opens the entire pair in Create.
    if id.ends_with("_door")
        && id.starts_with("create:")
        && let Some((block, info, _)) = super::super::blocks::block_at(lv, p)
        && create_engine::dye::is_sliding_door(block)
        && let Some(door) = create_engine::door::Door::of(&info)
    {
        let q = door.partner(p);
        if let Some((b, info, _)) = super::super::blocks::block_at(lv, q)
            && b == block
            && let Some(mate) = create_engine::door::Door::of(&info)
            && mate.partner(q) == p
            && mate.facing == door.facing
            && !mate.upper
        {
            other = Some(q);
        }
    }
    Some((p, other, id.to_string()))
}
fn request(lv: &mut ServerLevel<'_>, p: PlayerRef, at: Pos, clicked: Pos, l: &Lock, mode: u8) {
    let Some(nonce) = fresh() else { return };
    let r = Request {
        at,
        clicked,
        dim: lv.dim,
        serial: l.serial,
        nonce,
        mode,
        until: now() + 120,
    };
    STATE.with_borrow_mut(|s| s.requests.insert(p.uuid(), r));
    net::send_to_player(lv.host, p, CHANNEL, &screen_packet(mode, l, nonce))
}
fn screen_packet(mode: u8, l: &Lock, nonce: u64) -> [u8; 12] {
    // Keep the v1 length byte for older clients, but disclose only the keypad capacity.
    let mut msg = [0; 12];
    let options = if mode == MANAGE {
        l.blocked
    } else {
        locks::MAX_PIN_DIGITS as u8
    };
    msg[..4].copy_from_slice(&[mode, l.kind as u8, options, l.duration]);
    msg[4..].copy_from_slice(&nonce.to_le_bytes());
    msg
}
#[derive(Debug, PartialEq, Eq)]
enum LockClick {
    Use,
    Tab,
    Manage,
    Prompt(u8),
    Wait(u8),
}

// A matching item follows the same timed grant as the manual prompt. Never
// renew an active grant on use or replace a PIN manager's grant with card access.
fn lock_click(
    sessions: &mut Sessions,
    player: u128,
    lock: &Lock,
    time: u64,
    held: Option<u64>,
    empty: bool,
    sneaking: bool,
) -> LockClick {
    let remaining = sessions.remaining(player, lock, time);
    if remaining > 0 {
        return LockClick::Wait(remaining as u8);
    }
    if !lock.configured() {
        return LockClick::Prompt(SETUP);
    }
    let matching = held.is_some_and(|n| lock.tokens.contains(&n));
    if matching && sessions.access(player, lock, time).is_none() {
        sessions.authorize(player, lock, time, &[], held);
    }
    let settings = sneaking && (empty || matching);
    match sessions.access(player, lock, time) {
        Some(Access::Manage) if settings => LockClick::Manage,
        Some(Access::Manage) => LockClick::Tab,
        Some(Access::Use) if !settings => LockClick::Use,
        _ => LockClick::Prompt(AUTH),
    }
}

pub(super) fn click(h: &mut dyn ServerHost, e: &mut RightClickBlockEvent<'_>) -> bool {
    let c = e.click;
    let Some(p) = h.player(c.player) else {
        return false;
    };
    let installing = c
        .stack
        .and_then(|s| s.item().id(h))
        .and_then(Kind::from_item)
        .filter(|_| items::sneaking(h, p));
    if installing.is_none() && STATE.with_borrow(|s| s.columns.is_empty()) {
        return false;
    }
    let dimension = c.dimension.key().id().to_owned();
    let Some(mut lv) = ServerLevel::new(h, &dimension) else {
        return false;
    };
    let Some((at, other, id)) = target(&lv, c.pos) else {
        return true;
    };
    let mut managed = None;
    let mut guarded = false;
    for pos in [Some(at), other].into_iter().flatten() {
        let Some(lock) =
            STATE.with_borrow(|s| s.columns.get(&column(lv.dim, pos))?.get(&pos).cloned())
        else {
            continue;
        };
        if p.is_spectator(lv.host) != Some(false) || p.may_interact_at(lv.host, c.pos) != Some(true)
        {
            return true;
        }
        guarded = true;
        let held = items::held(lv.host, p, c.hand);
        let token = held
            .as_ref()
            .and_then(|st| credential(lv.host, st, lock.kind));
        let sneaking = items::sneaking(lv.host, p);
        let action = STATE.with_borrow_mut(|s| {
            lock_click(
                &mut s.sessions,
                p.uuid(),
                &lock,
                now(),
                token,
                held.is_none(),
                sneaking,
            )
        });
        match action {
            LockClick::Wait(seconds) => {
                request(&mut lv, p, pos, c.pos, &lock, AUTH);
                net::send_to_player(lv.host, p, CHANNEL, &[WAIT, seconds]);
                return true;
            }
            LockClick::Prompt(mode) => {
                request(&mut lv, p, pos, c.pos, &lock, mode);
                return true;
            }
            // Check both halves before opening either inventory or settings.
            LockClick::Manage if !matches!(managed, Some((_, _, true))) => {
                managed = Some((pos, lock, true));
            }
            LockClick::Tab if managed.is_none() => managed = Some((pos, lock, false)),
            _ => {}
        }
    }
    // Only after every lock has granted this click. Actual block consumption
    // decides whether there is a swing or sound to return to the player.
    if guarded {
        e.server_feedback = true;
    }
    if let Some((pos, l, manage)) = managed {
        if !manage
            && (id.ends_with("_door")
                || id.ends_with("_trapdoor")
                || id.ends_with("_button")
                || id.ends_with("_fence_gate")
                || id == "minecraft:lever")
        {
            return installing.is_some();
        }
        request(
            &mut lv,
            p,
            pos,
            c.pos,
            &l,
            if manage { MANAGE } else { TAB },
        );
        return manage || installing.is_some();
    }
    let Some(kind) = installing else { return false };
    if occupied(lv.dim, at)
        || other.is_some_and(|o| occupied(lv.dim, o))
        || !locks::lockable(&id)
        || net::configurable(lv.host, p, c.pos, 0.).is_none()
        || p.may_interact_at(lv.host, c.pos) != Some(true)
    {
        items::action_bar(lv.host, p, "locks.invalid");
        return true;
    }
    let Some(serial) = fresh() else { return true };
    if items::held(lv.host, p, c.hand).and_then(|s| Kind::from_item(&stacks::id(lv.host, &s)))
        != Some(kind)
        || !items::use_one(lv.host, p, c.hand)
    {
        return true;
    }
    let mut lock = Lock::new(kind, serial);
    lock.face = c.hit.face;
    STATE.with_borrow_mut(|s| {
        s.dirty
            .entry(lv.dim)
            .or_default()
            .insert(column(lv.dim, at).1);
        s.columns
            .entry(column(lv.dim, at))
            .or_default()
            .insert(at, lock)
    });
    persist::mark_pos_unsaved(lv.dim, at);
    items::action_bar(lv.host, p, "locks.installed");
    true
}

fn inventory(h: &dyn Host, p: PlayerRef, slot: u8) -> Option<ItemStack> {
    if slot >= 36 {
        return None;
    }
    p.with_inventory(h, |v| v.get(slot as u32)?.project())?
}
pub(super) fn credential(h: &dyn Host, st: &ItemStack, kind: Kind) -> Option<u64> {
    let id = match kind {
        Kind::Key => KEY,
        Kind::Reader => CARD,
        _ => return None,
    };
    (st.item().id(h) == Some(id) && st.count() == 1).then(|| token(st))?
}
fn prepare(
    h: &dyn Host,
    p: PlayerRef,
    slot: u8,
    l: &Lock,
    copy: bool,
) -> Option<(u64, Option<ItemStack>)> {
    let held = inventory(h, p, slot)?;
    if !copy && let Some(n) = credential(h, &held, l.kind) {
        return Some((n, None));
    }
    let (blank, ready) = match l.kind {
        Kind::Key => (BLANK, KEY),
        Kind::Reader => (MAG, CARD),
        _ => return None,
    };
    if held.item().id(h) != Some(blank) {
        return None;
    }
    let n = if copy { *l.tokens.first()? } else { fresh()? };
    let mut issued = marked(h, ready, n)?;
    if l.kind == Kind::Reader {
        issued = cards::program(&held, issued)?;
    }
    Some((n, Some(issued)))
}
// Keep the issued item in the selected slot. Blanks stack, but two
// credentials must never share a single token just because they were crafted together.
fn issue(h: &mut dyn ServerHost, p: PlayerRef, slot: u8, stack: ItemStack) -> Result<(), u8> {
    let source = u32::from(slot);
    let mut blanks = inventory(h, p, slot).ok_or(RETRY)?;
    if blanks.count() == 1 {
        return p
            .set_inventory_slot(h, source, Some(stack))
            .map_err(|_| RETRY);
    }
    let empty = p
        .with_inventory(h, |v| (0..36).find(|&i| i != source && v.get(i).is_none()))
        .flatten()
        .ok_or(FULL)?;
    blanks.set_count(blanks.count() - 1).map_err(|_| RETRY)?;
    p.set_inventory_slot(h, empty, Some(blanks))
        .map_err(|_| RETRY)?;
    if p.set_inventory_slot(h, source, Some(stack)).is_err() {
        let _ = p.set_inventory_slot(h, empty, None);
        return Err(RETRY);
    }
    Ok(())
}

fn wake_transport(dim: usize, pos: Pos, other: Option<Pos>) {
    super::super::world::with_world(|w| {
        for p in [Some(pos), other].into_iter().flatten() {
            w.container_changed(dim, p);
            w.wake_funnel(dim, p);
            w.dims[dim].arms.touched(p);
            let [x, y, z] = p;
            for at in [p, [x, y - 1, z], [x, y + 1, z]] {
                w.dims[dim].chute_pulls.wake(at);
            }
        }
    });
}
fn store(r: Request, l: Lock) {
    STATE.with_borrow_mut(|s| {
        s.columns
            .entry(column(r.dim, r.at))
            .or_default()
            .insert(r.at, l);
        s.index_policy(column(r.dim, r.at));
    });
    persist::mark_pos_unsaved(r.dim, r.at);
}
fn respond(h: &mut dyn ServerHost, p: PlayerRef, r: Request, b: &[u8]) -> Option<u8> {
    let (&op, body) = b.split_first()?;
    let (&slot, code) = body.split_first()?;
    if code.len() > locks::MAX_PIN_DIGITS
        || now() >= r.until
        || p.entity().is_alive(h) != Some(true)
        || p.may_interact_at(h, r.clicked) != Some(true)
    {
        return None;
    }
    let dim = net::configurable(h, p, r.clicked, 0.)?;
    let lv = ServerLevel::new(h, &dim)?;
    if lv.dim != r.dim {
        return None;
    }
    let (pos, alt, _) = target(&lv, r.clicked)?;
    if pos != r.at && alt != Some(r.at) {
        return None;
    }
    let mut l = STATE.with_borrow(|s| s.columns.get(&column(r.dim, r.at))?.get(&r.at).cloned())?;
    if l.serial != r.serial {
        return None;
    }
    let id = p.uuid();
    let h = lv.host;
    let rights = STATE.with_borrow(|s| s.sessions.access(id, &l, now()));
    if r.mode == AUTH && op == AUTH && l.configured() {
        let number = inventory(h, p, slot).and_then(|v| credential(h, &v, l.kind));
        return Some(STATE.with_borrow_mut(|s| {
            if s.sessions.authorize(id, &l, now(), code, number) {
                DONE
            } else if s.sessions.remaining(id, &l, now()) > 0 {
                WAIT
            } else {
                RETRY
            }
        }));
    }
    if r.mode == SETUP && op == SETUP {
        if l.configured() {
            return None;
        }
        let (v, replacement) = if matches!(l.kind, Kind::Key | Kind::Reader) {
            let Some((n, replace)) = prepare(h, p, slot, &l, false) else {
                return Some(RETRY);
            };
            (Some(n), replace)
        } else {
            (None, None)
        };
        if !l.configure(code, v) {
            return Some(RETRY);
        }
        if let Some(stack) = replacement
            && let Err(status) = issue(h, p, slot, stack)
        {
            return Some(status);
        }
        STATE.with_borrow_mut(|s| s.sessions.authorize(id, &l, now(), code, v));
        store(r, l);
        return Some(DONE);
    }
    if !matches!(r.mode, MANAGE | TAB) || rights != Some(Access::Manage) {
        return None;
    }
    if op == MANAGE {
        let mut lv = ServerLevel::new(h, &dim)?;
        request(&mut lv, p, r.at, r.clicked, &l, MANAGE);
        return Some(MANAGE);
    }
    if r.mode != MANAGE {
        return None;
    }
    match op {
        TOGGLE_HOPPERS | TOGGLE_CREATE => {
            l.blocked ^= if op == TOGGLE_HOPPERS {
                locks::HOPPERS
            } else {
                locks::CREATE
            };
            let mask = l.blocked;
            store(r, l);
            if op == TOGGLE_CREATE {
                wake_transport(r.dim, pos, alt);
            }
            net::send_to_player(h, p, CHANNEL, &[TRANSPORT, mask]);
            return Some(MANAGE);
        }
        ISSUE => {
            let Some((n, replace)) = prepare(h, p, slot, &l, l.kind == Kind::Key) else {
                return Some(RETRY);
            };
            if l.kind == Kind::Reader && !l.add_card(n) {
                return Some(RETRY);
            }
            if let Some(stack) = replace
                && let Err(status) = issue(h, p, slot, stack)
            {
                return Some(status);
            }
        }
        TIMER => {
            if !STATE.with_borrow_mut(|s| s.sessions.cycle_duration(id, &mut l, now())) {
                return None;
            }
            let duration = l.duration;
            store(r, l);
            net::send_to_player(h, p, CHANNEL, &[TIMER, duration]);
            return Some(MANAGE);
        }
        CHANGE if l.kind != Kind::Key && l.kind.accepts(code) => {
            l.code = code.to_vec();
        }
        REVOKE if l.kind == Kind::Reader => l.tokens.clear(),
        REMOVE => {
            if !items::creative(h, p) {
                let st = stacks::stack(h, l.kind.item(), 1)?;
                p.give_stack(h, st).ok()?;
            }
            changed(r.dim, r.at);
            if l.blocks(locks::CREATE) {
                wake_transport(r.dim, pos, alt);
            }
            return Some(REMOVE);
        }
        _ => return None,
    }
    if op != ISSUE {
        STATE.with_borrow_mut(|s| s.sessions.revoke(l.serial));
    }
    store(r, l);
    Some(if op == CHANGE { DONE } else { DISMISS })
}

pub(super) fn receive(h: &mut dyn ServerHost, p: PlayerRef, data: &[u8]) {
    if !(10..=10 + locks::MAX_PIN_DIGITS).contains(&data.len()) {
        return;
    }
    let nonce = u64::from_le_bytes(data[..8].try_into().unwrap());
    let Some(r) = STATE.with_borrow(|s| s.requests.get(&p.uuid()).copied()) else {
        return;
    };
    if r.nonce != nonce {
        return;
    }
    let status = respond(h, p, r, &data[8..]);
    if status == Some(MANAGE) {
        return;
    }
    if status == Some(WAIT) {
        // Keep the challenge usable after the countdown; retries are still
        // gated by the server's own per-player timer.
        let seconds = STATE
            .with_borrow_mut(|s| {
                let lock = s.columns.get(&column(r.dim, r.at))?.get(&r.at)?;
                let seconds = s.sessions.remaining(p.uuid(), lock, now());
                s.requests.get_mut(&p.uuid())?.until = now() + 120;
                Some(seconds)
            })
            .unwrap_or(0);
        net::send_to_player(h, p, CHANNEL, &[WAIT, seconds as u8]);
        return;
    }
    if !matches!(status, Some(RETRY | FULL)) {
        STATE.with_borrow_mut(|s| s.requests.remove(&p.uuid()));
        items::action_bar(
            h,
            p,
            match status {
                Some(DONE) => "locks.again",
                Some(REMOVE) => "locks.removed",
                Some(DISMISS) => "locks.changed",
                _ => "locks.busy",
            },
        );
    }
    net::send_to_player(h, p, CHANNEL, &[status.unwrap_or(DISMISS)])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keypad_packet_hides_pin_length() {
        for kind in [Kind::Pin, Kind::Reader] {
            let empty = Lock::new(kind, 1);
            let packet = screen_packet(AUTH, &empty, 42);
            assert_eq!(packet[2], 8);
            for len in 4..=8 {
                let mut l = empty.clone();
                assert!(l.configure(&vec![0; len], (kind == Kind::Reader).then_some(1)));
                assert_eq!(screen_packet(AUTH, &l, 42), packet);
            }
        }
    }
    #[test]
    fn matching_hand_opens_and_shift_checks_management() {
        use crate::platform::{Identifier, testing::FakeHost};
        let mut host = FakeHost::new();
        host.registries
            .resolve_items([KEY, CARD].map(|id| Identifier::parse(id).unwrap()))
            .unwrap();
        let mut key_lock = Lock::new(Kind::Key, 1);
        let mut reader = Lock::new(Kind::Reader, 2);
        assert!(key_lock.configure(&[], Some(71)));
        assert!(reader.configure(&[1, 2, 3, 4], Some(72)));
        let mut sessions = Sessions::default();
        for (lock, item, id, normal, shift) in [
            (&key_lock, KEY, 71, LockClick::Tab, LockClick::Manage),
            (&reader, CARD, 72, LockClick::Use, LockClick::Prompt(AUTH)),
        ] {
            let stack = marked(&host, item, id).unwrap();
            let held = credential(&host, &stack, lock.kind);
            assert_eq!(
                lock_click(&mut sessions, 1, lock, 10, held, false, false),
                normal
            );
            assert_eq!(
                lock_click(&mut sessions, 2, lock, 10, held, false, true),
                shift
            );
            assert_eq!(
                lock_click(&mut sessions, 3, lock, 10, Some(99), false, false),
                LockClick::Prompt(AUTH)
            );
            assert_eq!(sessions.access(3, lock, 10), None);
            assert_eq!(credential(&host, &stack, lock.kind), Some(id));
            assert_eq!(stack.count(), 1);
        }
        assert_eq!(sessions.access(1, &reader, 11), Some(Access::Use));
        assert!(sessions.authorize(1, &reader, 12, &[1, 2, 3, 4], None));
        assert_eq!(
            lock_click(&mut sessions, 1, &reader, 13, Some(72), false, true),
            LockClick::Manage
        );
        assert_eq!(
            lock_click(&mut sessions, 1, &reader, 14, None, true, true),
            LockClick::Manage
        );
        assert_eq!(sessions.access(1, &reader, 312), None);
    }

    #[test]
    fn held_items_respect_setup_cooldowns_and_independent_locks() {
        let mut s = Sessions::default();
        let mut reader = Lock::new(Kind::Reader, 1);
        assert_eq!(
            lock_click(&mut s, 1, &reader, 0, Some(7), false, false),
            LockClick::Prompt(SETUP)
        );
        assert!(reader.configure(&[0; 4], Some(7)));
        for _ in 0..5 {
            assert!(!s.authorize(1, &reader, 10, &[1; 4], None));
        }
        assert_eq!(
            lock_click(&mut s, 1, &reader, 11, Some(7), false, false),
            LockClick::Wait(29)
        );
        assert_eq!(
            lock_click(&mut s, 1, &reader, 40, Some(7), false, false),
            LockClick::Use
        );
        let mut other = Lock::new(Kind::Reader, 2);
        assert!(other.configure(&[0; 4], Some(8)));
        assert_eq!(
            lock_click(&mut s, 1, &other, 40, Some(7), false, false),
            LockClick::Prompt(AUTH)
        );
    }

    #[test]
    fn only_marked_credentials_of_the_right_kind_work() {
        use crate::platform::{Identifier, testing::FakeHost};
        let mut h = FakeHost::new();
        h.registries
            .resolve_items([KEY, CARD, BLANK, MAG].map(|id| Identifier::parse(id).unwrap()))
            .unwrap();
        for (id, kind, wrong_kind) in [
            (KEY, Kind::Key, Kind::Reader),
            (CARD, Kind::Reader, Kind::Key),
        ] {
            assert_eq!(
                credential(&h, &stacks::stack(&h, id, 1).unwrap(), kind),
                None
            );
            let issued = marked(&h, id, u64::MAX).unwrap();
            assert_eq!(credential(&h, &issued, kind), Some(u64::MAX));
            assert_eq!(credential(&h, &issued, wrong_kind), None);
        }
    }
    #[test]
    fn labels_identify_individual_copies_and_keep_legacy_items_usable() {
        use crate::platform::{Identifier, testing::FakeHost};
        let mut h = FakeHost::new();
        h.registries
            .resolve_items([KEY, CARD, BLANK, MAG].map(|id| Identifier::parse(id).unwrap()))
            .unwrap();
        for id in [KEY, CARD, BLANK, MAG] {
            assert_eq!(label(&stacks::stack(&h, id, 1).unwrap()), None);
        }
        for id in [KEY, CARD] {
            let first = marked(&h, id, 42).unwrap();
            let second = marked(&h, id, 42).unwrap();
            assert_eq!(token(&first), token(&second));
            assert_ne!(label(&first), label(&second));
            assert_eq!(label(&first), label(&first.clone()));

            let mut legacy = stacks::stack(&h, id, 1).unwrap();
            let custom = Compound::from([(TOKEN.into(), Tag::Long(42))]);
            legacy
                .apply_components(&Compound::from([(
                    "minecraft:custom_data".into(),
                    Tag::Compound(custom),
                )]))
                .unwrap();
            let text = label(&legacy).unwrap();
            assert_eq!(text, label(&legacy.clone()).unwrap());
            assert_ne!(text, "ID 0000-0000-0000-002A");
            assert_eq!(token(&legacy), Some(42));
        }
    }
    #[test]
    fn chunk_roundtrip_and_break() {
        reset();
        let pos = [-1, 62, 17];
        let mut l = Lock::new(Kind::Reader, u64::MAX);
        l.face = [0, 0, -1];
        assert!(l.configure(&[0, 1, 2, 3], Some(8)));
        assert!(l.add_card(9));
        let mut data = Compound::new();
        data.insert(SAVE.into(), Tag::List(vec![pack(pos, &l)]));
        load(0, [-1, 1], &data);
        assert!(occupied(0, pos));
        assert!(!occupied(1, pos));
        let mut saved = Compound::new();
        save(0, [-1, 1], &mut saved);
        assert_eq!(data, saved);
        unload(0, [-1, 1]);
        assert!(!occupied(0, pos));
        load(0, [-1, 1], &saved);
        changed(0, pos);
        let mut cleared = Compound::new();
        save(0, [-1, 1], &mut cleared);
        assert!(cleared.is_empty());
        reset();
        persist::clear()
    }
    #[test]
    fn transport_choices_are_independent_and_survive_reload() {
        let p = [15, 69, 0];
        let mut l = Lock::new(Kind::Pin, 7);
        assert!(l.configure(&[0; 4], None));
        let Tag::Compound(mut old) = pack(p, &l) else {
            unreachable!()
        };
        old.remove(&"blocked".into());
        assert_eq!(unpack(&Tag::Compound(old)).unwrap().1.blocked, 0);
        for flags in 0..=3 {
            l.blocked = flags;
            let stored = unpack(&pack(p, &l)).unwrap().1;
            assert_eq!(stored.blocks(locks::HOPPERS), flags & 1 != 0);
            assert_eq!(stored.blocks(locks::CREATE), flags & 2 != 0);
            assert_eq!(screen_packet(MANAGE, &stored, 42)[2], flags);
            assert_eq!(screen_packet(AUTH, &stored, 42)[2], 8);
        }
        assert_eq!(
            chest_mate(p, Some("north"), Some("left")),
            Some([16, 69, 0])
        );
        assert_eq!(chest_mate(p, Some("north"), Some("single")), None);
    }

    #[test]
    fn unconfigured_lock_survives_restart() {
        let l = Lock::new(Kind::Safe, 99);
        assert_eq!(unpack(&pack([1, 2, 3], &l)), Some(([1, 2, 3], l)));
    }
}

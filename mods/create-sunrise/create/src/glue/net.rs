//! Create's network messages: one play payload, `create:net`, both ways. Each message carries
//! the name of the feature's channel (`create:depot`, `create:kinetics`...) and its bytes, so
//! the engine's encoders keep their channels and the glue declares one payload.
//!
//! A send the connection cannot take now (backpressure) waits in an outbox, per player in the
//! order sent, and goes first at the next level tick. Create sends through the connection and has
//! no such queue, so its bounds are the port's own: past [`MAX_WAITING`] bytes for a player, or
//! [`MAX_WAITING_ALL`] for everyone, the biggest backlog's stream can't be kept in order, so that
//! player is disconnected and what waited for them is dropped. A send of a whole state
//! (`send_latest_to_players`) replaces the one of the same state still waiting.
//!
//! A slow client (NET-02): once more than [`BEHIND`] bytes wait for a player's connection
//! (`PlayerRef::send_backlog`), the player is behind. Its sends wait in the outbox instead of the
//! connection, where the newest whole state replaces the older one, and the machines of the chunks
//! it watches are not sent to it at all ([`for_viewers`]): their columns are noted, and once the
//! connection is down to [`CAUGHT_UP`] bytes it gets those columns whole, as when a chunk is
//! sent ([`catch_up`]). So what a slow client costs is bounded by what it sees, not by how long it
//! lags, and it ends up with the current state. The single-player owner's connection is local and
//! never behind.

use super::subsystem::Subsystem;
use crate::platform::{
    ClientHost, IPayloadContext, IPayloadHandler, PayloadBytes, PayloadHandleError, PayloadId,
    PayloadSendError, PlayerRef, Registrar, ServerHost, Text,
    wire::{Reader, Writer},
};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

/// The one payload's id.
pub const PAYLOAD: &str = "create:net";

/// Its schema version: bump when a message's layout changes.
const VERSION: &str = "1";

/// The largest message body.
const MAX_BODY: usize = 1 << 20;

fn id() -> PayloadId {
    PayloadId(PAYLOAD.to_owned())
}

fn encode(channel: &str, data: &[u8]) -> PayloadBytes {
    let mut w = Writer::new();
    w.limit(MAX_BODY + 4096);
    w.put_str(channel);
    if data.len() <= MAX_BODY {
        w.put_len(data.len());
        w.put_bytes(data);
    }
    // Within the limit by construction: a channel name and at most `MAX_BODY` bytes.
    PayloadBytes(if w.error().is_none() {
        w.into_bytes()
    } else {
        Vec::new()
    })
}

fn decode(bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut r = Reader::new(bytes);
    let channel: String = r.take().ok()?;
    let len = r.take_len(1).ok()?;
    if len > MAX_BODY {
        return None;
    }
    let data = r.take_bytes(len).ok()?.to_vec();
    r.rest().is_empty().then_some((channel, data))
}

/// The server's receiver: hands each message to the subsystem that owns its channel.
struct FromClient(&'static [&'static dyn Subsystem]);

impl IPayloadHandler for FromClient {
    fn handle(
        &self,
        payload: PayloadBytes,
        cx: &mut dyn IPayloadContext,
    ) -> Result<(), PayloadHandleError> {
        let Some((channel, data)) = decode(&payload.0) else {
            return Err(PayloadHandleError::Failed(
                "malformed create:net message".into(),
            ));
        };
        let player = cx
            .player()
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))?;
        let host = cx
            .server_host()
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))?;
        if super::world::is_open() {
            for s in self.0 {
                if s.client_message(host, player, &channel, &data) {
                    break;
                }
            }
        }
        Ok(())
    }
}

/// The client's receiver.
struct FromServer(&'static [&'static dyn Subsystem]);

impl IPayloadHandler for FromServer {
    fn handle(
        &self,
        payload: PayloadBytes,
        cx: &mut dyn IPayloadContext,
    ) -> Result<(), PayloadHandleError> {
        let Some((channel, data)) = decode(&payload.0) else {
            return Err(PayloadHandleError::Failed(
                "malformed create:net message".into(),
            ));
        };
        let host = cx
            .client_host()
            .map_err(|e| PayloadHandleError::Failed(format!("{e:?}")))?;
        for s in self.0 {
            if s.server_message(host, &channel, &data) {
                break;
            }
        }
        Ok(())
    }
}

/// Declares `create:net` with its two receivers.
pub fn register(r: &mut dyn Registrar, systems: &'static [&'static dyn Subsystem]) {
    r.payload_handlers().registrar(VERSION).play_bidirectional(
        id(),
        Arc::new(FromClient(systems)),
        Some(Arc::new(FromServer(systems))),
    );
}

/// The most bytes that may wait for one player: four of the largest message (`MAX_BODY`, the
/// 1 MiB of vanilla's custom payload), so a client a few full messages behind catches up, while
/// one that stopped reading costs the server a bounded amount for as long as it stays.
const MAX_WAITING: usize = 4 * MAX_BODY;

/// The most bytes that may wait for everyone: eight players at the cap. Past it, backlogs are
/// building server-wide and the biggest goes first.
const MAX_WAITING_ALL: usize = 8 * MAX_WAITING;

/// A send waiting for its player's connection: its bytes and the key of the whole state it
/// carries, if any (the channel and the sender's key, joined); both none once a later send of
/// the same state replaced it.
struct Waiting {
    bytes: Option<PayloadBytes>,
    state: Option<Vec<u8>>,
}

impl Waiting {
    /// What it holds, the slot included.
    fn held(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.bytes.as_ref().map_or(0, |b| b.0.len())
            + self.state.as_ref().map_or(0, Vec::len)
    }
}

/// What waits for one player, oldest first, with all it holds and the place of the latest send
/// of each state. Places count every send queued, so the front's is `head`.
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Waiting>,
    head: usize,
    bytes: usize,
    latest: HashMap<Vec<u8>, usize>,
    /// Sends replaced by a later one of their state, still in `waiting`.
    dead: usize,
}

impl Queue {
    fn push(&mut self, bytes: PayloadBytes, state: Option<Vec<u8>>) {
        if let Some(key) = &state {
            let place = self.head + self.waiting.len();
            if let Some(old) = self.latest.insert(key.clone(), place) {
                let old = &mut self.waiting[old - self.head];
                let before = old.held();
                old.bytes = None;
                old.state = None;
                self.bytes -= before - old.held();
                self.dead += 1;
            }
        }
        let w = Waiting {
            bytes: Some(bytes),
            state,
        };
        self.bytes += w.held();
        self.waiting.push_back(w);
        if self.dead > 64 && self.dead * 2 > self.waiting.len() {
            self.compact();
        }
    }

    /// Drops the replaced sends, so a state sent again and again while its player is behind
    /// holds one slot, not one per send. Places are renumbered from `head`.
    fn compact(&mut self) {
        let before = std::mem::take(&mut self.waiting);
        self.latest.clear();
        for w in before {
            if w.bytes.is_none() {
                self.bytes -= w.held();
                continue;
            }
            if let Some(key) = &w.state {
                self.latest
                    .insert(key.clone(), self.head + self.waiting.len());
            }
            self.waiting.push_back(w);
        }
        self.dead = 0;
    }

    /// The oldest send still live, the replaced ones before it dropped.
    fn front(&mut self) -> Option<&PayloadBytes> {
        while self.waiting.front().is_some_and(|w| w.bytes.is_none()) {
            self.pop();
        }
        self.waiting.front().and_then(|w| w.bytes.as_ref())
    }

    fn pop(&mut self) {
        let Some(w) = self.waiting.pop_front() else {
            return;
        };
        if w.bytes.is_none() {
            self.dead -= 1;
        }
        if let Some(key) = &w.state
            && self.latest.get(key) == Some(&self.head)
        {
            self.latest.remove(key);
        }
        self.head += 1;
        self.bytes -= w.held();
    }
}

/// A player whose connection has more than this waiting is behind: about 20 s of a busy
/// factory's traffic (24 KiB/s a player on MP10). A join's chunks come paced by the client's
/// acknowledgements and stay well under it.
pub const BEHIND: u64 = 512 * 1024;

/// A behind player has caught up once its connection is down to this.
pub const CAUGHT_UP: u64 = 128 * 1024;

/// A player who is behind: the columns, by level, whose machines changed and weren't sent to
/// it, and whether its connection is back under [`CAUGHT_UP`] (those columns then go whole at
/// its level's next tick).
#[derive(Default)]
struct Behind {
    dirty: HashMap<usize, BTreeSet<[i32; 2]>>,
    caught_up: bool,
}

thread_local! {
    /// What waits for each player.
    static OUTBOX: RefCell<HashMap<u128, Queue>> = RefCell::new(HashMap::new());
    /// The players who are behind.
    static BEHIND_PLAYERS: RefCell<HashMap<u128, Behind>> = RefCell::new(HashMap::new());
}

/// Whether `player` is behind and its sends wait (see the module doc).
pub fn is_behind(player: u128) -> bool {
    BEHIND_PLAYERS.with_borrow(|b| b.get(&player).is_some_and(|b| !b.caught_up))
}

/// The bytes waiting for `player`'s connection; 0 for the single-player owner (local) and for a
/// player the host can't tell about.
fn backlog(host: &dyn ServerHost, player: PlayerRef) -> u64 {
    if player.is_singleplayer_owner(host) {
        return 0;
    }
    player.send_backlog(host).unwrap_or(0)
}

/// Whether `player` is behind now: it already was, or its connection just went past [`BEHIND`].
fn behind_now(host: &dyn ServerHost, player: PlayerRef) -> bool {
    let uuid = player.uuid();
    if is_behind(uuid) {
        return true;
    }
    if backlog(host, player) <= BEHIND {
        return false;
    }
    super::probe::count("net.behind", 1);
    BEHIND_PLAYERS.with_borrow_mut(|b| b.entry(uuid).or_default().caught_up = false);
    true
}

/// `columns` of level `dim` changed while `player` was behind: they go whole once it catches up.
pub fn note_dirty(player: u128, dim: usize, columns: impl IntoIterator<Item = [i32; 2]>) {
    BEHIND_PLAYERS.with_borrow_mut(|b| {
        if let Some(b) = b.get_mut(&player) {
            b.dirty.entry(dim).or_default().extend(columns);
        }
    });
}

/// The players of level `dim` who caught up, each with the columns it is owed; they are no
/// longer behind once this returns.
fn take_caught_up(dim: usize) -> Vec<(u128, BTreeSet<[i32; 2]>)> {
    BEHIND_PLAYERS.with_borrow_mut(|b| {
        let mut out = Vec::new();
        b.retain(|&uuid, p| {
            if !p.caught_up {
                return true;
            }
            if let Some(columns) = p.dirty.remove(&dim) {
                out.push((uuid, columns));
            }
            // Columns of another level wait for its tick.
            !p.dirty.is_empty()
        });
        out
    })
}

/// At the start of level `lv`'s tick, after [`flush`]: each player who caught up gets the
/// machines of the columns it missed and still watches, as a chunk sent brings them.
/// Nothing to do, and no work, while no one is behind.
pub fn catch_up(lv: &mut super::server::ServerLevel<'_>) {
    if BEHIND_PLAYERS.with_borrow(HashMap::is_empty) {
        return;
    }
    for (uuid, columns) in take_caught_up(lv.dim) {
        let Some(player) = lv.host.player(uuid) else {
            continue;
        };
        let watched: Vec<[i32; 2]> = columns
            .into_iter()
            .filter(|&c| watches(lv, player, c))
            .collect();
        super::probe::count("net.caught_up_columns", watched.len() as u64);
        #[cfg(feature = "kubache")]
        super::locks::chunk_sent(lv, player, &watched, true);
        super::chunk_sent_columns(lv, player, &watched);
    }
}

/// Whether `player`'s client holds column `column` of `lv` (a chunk watcher, or the owner).
fn watches(lv: &super::server::ServerLevel<'_>, player: PlayerRef, column: [i32; 2]) -> bool {
    if player.is_singleplayer_owner(&*lv.host) {
        return true;
    }
    let Some(chunk) = lv.level.chunk_ref(&*lv.host, column) else {
        return false;
    };
    let mut found = false;
    let _ = chunk.visit_watchers(&*lv.host, &mut |p| {
        if p == player {
            found = true;
            return std::ops::ControlFlow::Break(());
        }
        std::ops::ControlFlow::Continue(())
    });
    found
}

/// Whether the connection took `bytes`. A player who left, or a client without Create, just
/// misses it.
fn try_send(host: &mut dyn ServerHost, player: PlayerRef, bytes: &PayloadBytes) -> bool {
    let sent = player.send_payload(host, &id(), PayloadBytes(bytes.0.clone()));
    !matches!(sent, Err(PayloadSendError::Backpressure))
}

fn send(host: &mut dyn ServerHost, player: PlayerRef, bytes: PayloadBytes, state: Option<Vec<u8>>) {
    let key = player.uuid();
    let waiting = OUTBOX.with_borrow(|o| o.get(&key).is_some_and(|q| !q.waiting.is_empty()));
    if !waiting && !behind_now(&*host, player) && try_send(host, player, &bytes) {
        return;
    }
    super::probe::count("net.queued", 1);
    OUTBOX.with_borrow_mut(|o| o.entry(key).or_default().push(bytes, state));
    trim(host);
}

/// Disconnects players, the biggest backlog first, and drops what waited for them, until each
/// backlog is within `MAX_WAITING` and all within `MAX_WAITING_ALL`. A player who can't be
/// disconnected (the single-player owner) keeps theirs, and it leaves the total: their
/// connection is local, so only their own memory is at stake.
fn trim(host: &mut dyn ServerHost) {
    let mut kept: Vec<u128> = Vec::new();
    loop {
        let biggest = OUTBOX.with_borrow(|o| {
            let rest = || o.iter().filter(|(k, _)| !kept.contains(k));
            let total: usize = rest().map(|(_, q)| q.bytes).sum();
            rest()
                .max_by_key(|(_, q)| q.bytes)
                .filter(|(_, q)| q.bytes > MAX_WAITING || total > MAX_WAITING_ALL)
                .map(|(&k, _)| k)
        });
        let Some(uuid) = biggest else {
            return;
        };
        let reason = Text::literal("Create: the connection fell too far behind the server");
        let disconnected = host
            .player(uuid)
            .is_some_and(|p| p.disconnect(host, reason).unwrap_or(false));
        if disconnected {
            let dropped = OUTBOX.with_borrow_mut(|o| o.remove(&uuid).map_or(0, |q| q.bytes));
            crate::create_log!("[create] {dropped} bytes waited for {uuid:032x}: disconnected");
        } else {
            kept.push(uuid);
        }
    }
}

/// Sends `data` on `channel` to `player`'s client, after whatever already waits for them.
pub fn send_to_player(host: &mut dyn ServerHost, player: PlayerRef, channel: &str, data: &[u8]) {
    let bytes = encode(channel, data);
    count_send(channel, &bytes);
    send(host, player, bytes, None);
}

/// The probe's count of a payload sent on `channel`, to one player.
fn count_send(channel: &str, bytes: &PayloadBytes) {
    if super::probe::on() {
        super::probe::count_keyed("net", channel, "msgs", 1);
        super::probe::count_keyed("net", channel, "bytes", bytes.0.len() as u64);
    }
}

/// Guests receive a snapshot when their chunk arrives, then only its changes.
/// The integrated owner does not appear in the network chunk watcher list.
pub(crate) fn track_chunks() -> bool {
    static TRACK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACK.get_or_init(|| {
        !matches!(
            std::env::var("KUBACHE_TRACK_CHUNKS").as_deref(),
            Ok("0" | "off")
        )
    })
}

type Batch = (Vec<PlayerRef>, Vec<[i32; 3]>);

/// Resolve each column once. Keep the order within a batch, and combine columns
/// with the same recipients so a factory spanning several chunks still batches.
fn batches(
    positions: &[[i32; 3]],
    mut watchers: impl FnMut([i32; 2]) -> Vec<PlayerRef>,
) -> Vec<Batch> {
    let mut groups: Vec<Batch> = Vec::new();
    let mut columns = HashMap::new();
    for &pos in positions {
        let column = [pos[0] >> 4, pos[2] >> 4];
        let index = *columns.entry(column).or_insert_with(|| {
            let players = watchers(column);
            groups
                .iter()
                .position(|(group, _)| *group == players)
                .unwrap_or_else(|| {
                    groups.push((players, Vec::new()));
                    groups.len() - 1
                })
        });
        groups[index].1.push(pos);
    }
    groups
}

/// Empty groups still run: the belt publisher also updates the world's Shown state.
pub(super) fn for_viewers(
    lv: &mut super::server::ServerLevel<'_>,
    positions: &[[i32; 3]],
    mut deliver: impl FnMut(&mut super::server::ServerLevel<'_>, &[PlayerRef], &[[i32; 3]]),
) {
    let players = lv.players();
    let owner = players
        .iter()
        .copied()
        .find(|p| p.is_singleplayer_owner(&*lv.host));
    if !track_chunks() || players.len() == usize::from(owner.is_some()) {
        deliver(lv, &players, positions);
        return;
    }
    let groups = batches(positions, |column| {
        let mut viewers = Vec::new();
        let Some(chunk) = lv.level.chunk_ref(&*lv.host, column) else {
            return players.clone();
        };
        if chunk
            .visit_watchers(&*lv.host, &mut |p| {
                viewers.push(p);
                std::ops::ControlFlow::Continue(())
            })
            .is_err()
        {
            return players.clone();
        }
        if let Some(p) = owner
            && !viewers.contains(&p)
        {
            viewers.push(p);
        }
        viewers
    });
    for (recipients, batch) in groups {
        // A behind player misses these machines: their columns go whole once it caught up.
        let (late, live): (Vec<PlayerRef>, Vec<PlayerRef>) =
            if BEHIND_PLAYERS.with_borrow(HashMap::is_empty) {
                (Vec::new(), recipients)
            } else {
                recipients.into_iter().partition(|p| is_behind(p.uuid()))
            };
        for p in late {
            note_dirty(
                p.uuid(),
                lv.dim,
                batch.iter().map(|pos| [pos[0] >> 4, pos[2] >> 4]),
            );
        }
        deliver(lv, &live, &batch);
    }
}

/// Sends `data` on `channel` to each of `players`.
pub fn send_to_players(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    channel: &str,
    data: &[u8],
) {
    let Some((&last, rest)) = players.split_last() else {
        return;
    };
    let bytes = encode(channel, data);
    for &p in rest {
        count_send(channel, &bytes);
        send(host, p, PayloadBytes(bytes.0.clone()), None);
    }
    count_send(channel, &bytes);
    send(host, last, bytes, None);
}

/// Sends `data`, the whole of the state `key` names on `channel`, to each of `players`: an
/// earlier send of that state still waiting for one of them is dropped, as this one replaces it.
pub fn send_latest_to_players(
    host: &mut dyn ServerHost,
    players: &[PlayerRef],
    channel: &str,
    key: &[u8],
    data: &[u8],
) {
    let state = [channel.as_bytes(), &[0], key].concat();
    for &p in players {
        let bytes = encode(channel, data);
        count_send(channel, &bytes);
        send(host, p, bytes, Some(state.clone()));
    }
}

/// Sends what waits, in order, as far as each connection takes it: a behind player's once its
/// connection is down to [`CAUGHT_UP`], and only until [`BEHIND`] waits there again.
pub fn flush(host: &mut dyn ServerHost) {
    if !BEHIND_PLAYERS.with_borrow(HashMap::is_empty) {
        let behind: Vec<u128> = BEHIND_PLAYERS.with_borrow(|b| {
            b.iter()
                .filter(|(_, p)| !p.caught_up)
                .map(|(&k, _)| k)
                .collect()
        });
        for uuid in behind {
            let Some(player) = host.player(uuid) else {
                BEHIND_PLAYERS.with_borrow_mut(|b| b.remove(&uuid));
                continue;
            };
            if backlog(&*host, player) <= CAUGHT_UP {
                super::probe::count("net.caught_up", 1);
                BEHIND_PLAYERS.with_borrow_mut(|b| {
                    if let Some(p) = b.get_mut(&uuid) {
                        p.caught_up = true;
                    }
                });
            }
        }
    }
    if OUTBOX.with_borrow(HashMap::is_empty) {
        return;
    }
    let mut outbox = OUTBOX.with_borrow_mut(std::mem::take);
    outbox.retain(|&uuid, queue| {
        let Some(player) = host.player(uuid) else {
            return false;
        };
        if is_behind(uuid) {
            return true;
        }
        // At most `BEHIND` a tick into the engine's queue, but always one message: one bigger than
        // that still goes alone.
        let mut room = BEHIND.saturating_sub(backlog(&*host, player));
        let mut first = true;
        while let Some(bytes) = queue.front() {
            let len = bytes.0.len() as u64;
            if (len > room && !first) || !try_send(host, player, bytes) {
                return true;
            }
            room = room.saturating_sub(len);
            first = false;
            queue.pop();
        }
        false
    });
    OUTBOX.with_borrow_mut(|o| {
        // Sends made while flushing queued behind what was waiting.
        for (k, q) in std::mem::take(o) {
            let queue = outbox.entry(k).or_default();
            for w in q.waiting {
                if let Some(bytes) = w.bytes {
                    queue.push(bytes, w.state);
                }
            }
        }
        *o = outbox;
        if super::probe::on() {
            let waiting: usize = o.values().map(|q| q.bytes).sum();
            super::probe::peak("net.outbox_bytes", waiting as u64);
        }
    });
}

/// `player` left: what waited for its connection goes (a reconnect is a new client).
pub fn player_left(player: u128) {
    OUTBOX.with_borrow_mut(|o| o.remove(&player));
    BEHIND_PLAYERS.with_borrow_mut(|b| b.remove(&player));
}

/// `player` went to another level (`PlayerChangedDimensionEvent`): its client drops the old
/// level's machines, so the columns it missed there are moot, and so is what still waits for it
/// from there (it would land in the new level's client).
pub fn player_changed_level(player: u128) {
    OUTBOX.with_borrow_mut(|o| o.remove(&player));
    BEHIND_PLAYERS.with_borrow_mut(|b| {
        if let Some(p) = b.get_mut(&player) {
            p.dirty.clear();
        }
    });
}

/// Forgets what waits (the world closed).
pub fn clear() {
    OUTBOX.with_borrow_mut(HashMap::clear);
    BEHIND_PLAYERS.with_borrow_mut(HashMap::clear);
}

/// Sends `data` on `channel` to the server, from the client. False when it was not taken.
pub fn send_to_server(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    host.send_payload_to_server(&id(), encode(channel, data))
        .is_ok()
}

/// `BlockEntityConfigurationPacket.handle`'s checks on a client's message naming the block at
/// `pos`: not a spectator or an adventure player, the block loaded, and its box within the
/// player's block reach and `max_range` more of its eyes (`canInteractWithBlock`). The player's
/// level.
pub fn configurable(
    host: &dyn ServerHost,
    player: PlayerRef,
    pos: [i32; 3],
    max_range: f64,
) -> Option<String> {
    if player.is_spectator(host) != Some(false) || player.may_build(host) != Some(true) {
        return None;
    }
    let dimension = player.dimension(host)?.to_string();
    if !host.level(&dimension)?.is_loaded(host, pos) {
        return None;
    }
    let entity = player.entity();
    let range = host
        .living(entity)
        .and_then(|l| l.attribute_value(host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5)
        + max_range;
    let eye = entity.eye_position(host)?;
    let d: f64 = (0..3)
        .map(|i| {
            let lo = f64::from(pos[i]);
            let c = eye[i].clamp(lo, lo + 1.0);
            (eye[i] - c).powi(2)
        })
        .sum();
    (d < range * range).then_some(dimension)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::__private::game::{BackendMutRefOf, BackendRefOf};
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{
        Backend, BackendMut, BackendMutRef, BackendRef, Host, PayloadAccepted, PayloadBundle,
        PlayerWorldRefusal, TextFormError,
    };

    /// The players' connections: together they take `room` more bytes, then push back. `owner`
    /// can't be disconnected, as the single-player owner.
    struct Link {
        players: Vec<PlayerRef>,
        owner: Option<u128>,
        room: usize,
        delivered: Vec<(u128, String, Vec<u8>)>,
        disconnected: Vec<u128>,
        /// The bytes waiting in each player's connection (`send_backlog`).
        backlog: HashMap<u128, u64>,
    }

    crate::platform::__mod_api_impl_host_areas!(Link, except(players));
    crate::platform::__mod_api_impl_server_host_areas!(Link);
    crate::platform::__mod_api_impl_backend_areas!(Link, except(player_session));
    impl PlayerSessionBackend for Link {
        fn player_send_backlog(&self, player: PlayerRef) -> Result<u64, PlayerWorldRefusal> {
            Ok(self.backlog.get(&player.uuid()).copied().unwrap_or(0))
        }
        fn player_is_singleplayer_owner(&self, player: PlayerRef) -> bool {
            self.owner == Some(player.uuid())
        }
    }
    crate::platform::__mod_api_impl_backend_mut_areas!(Link, except(payloads, player_session));
    impl Host for Link {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl ServerHost for Link {
        fn backend_mut(&mut self) -> Option<BackendMutRef<'_>> {
            Some(BackendMutRef::of(self))
        }
    }
    impl Backend for Link {}
    impl BackendMut for Link {}
    impl PlayersHost for Link {
        fn player(&self, uuid: u128) -> Option<PlayerRef> {
            self.players.iter().copied().find(|p| p.uuid() == uuid)
        }
    }
    impl PayloadsBackendMut for Link {
        fn player_send_payload(
            &mut self,
            player: PlayerRef,
            id: &PayloadId,
            bytes: PayloadBytes,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            assert_eq!(id.0, PAYLOAD);
            if bytes.0.len() > self.room {
                return Err(PayloadSendError::Backpressure);
            }
            self.room -= bytes.0.len();
            let (channel, data) = decode(&bytes.0).unwrap();
            self.delivered.push((player.uuid(), channel, data));
            Ok(PayloadAccepted::Queued)
        }
        fn player_send_bundled_payloads(
            &mut self,
            _: PlayerRef,
            _: &PayloadBundle,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            Err(PayloadSendError::Disconnected)
        }
    }
    impl PlayerSessionBackendMut for Link {
        fn player_disconnect(&mut self, player: PlayerRef, _: Text) -> Result<bool, TextFormError> {
            if self.owner == Some(player.uuid()) {
                return Ok(false);
            }
            self.disconnected.push(player.uuid());
            Ok(true)
        }
    }

    /// Connections for players 1 to `n` that take nothing yet.
    fn stalled(n: u128) -> Link {
        clear();
        let mut fixture = FakeHost::new();
        for uuid in 1..=n {
            fixture.join(uuid, uuid as u32);
        }
        Link {
            players: (1..=n).map(|uuid| fixture.player(uuid).unwrap()).collect(),
            owner: None,
            room: 0,
            delivered: Vec::new(),
            disconnected: Vec::new(),
            backlog: HashMap::new(),
        }
    }

    fn to(host: &Link, uuid: u128) -> Vec<Vec<u8>> {
        host.delivered
            .iter()
            .filter(|(t, _, _)| *t == uuid)
            .map(|(_, _, d)| d.clone())
            .collect()
    }

    #[test]
    fn a_player_behind_waits_while_the_others_get_everything_at_once() {
        let mut host = stalled(2);
        host.room = usize::MAX;
        let [a, b] = host.players[..] else { panic!() };
        host.backlog.insert(2, BEHIND + 1);
        for k in 0..100u8 {
            send_to_players(&mut host, &[a, b], "create:arm", &[k]);
        }
        assert_eq!(to(&host, 1).len(), 100);
        assert!(to(&host, 2).is_empty());
        assert!(is_behind(2) && !is_behind(1));
        // Still behind under BEHIND: it catches up only at CAUGHT_UP.
        host.backlog.insert(2, CAUGHT_UP + 1);
        flush(&mut host);
        assert!(to(&host, 2).is_empty());
        host.backlog.insert(2, 0);
        flush(&mut host);
        let got = to(&host, 2);
        assert_eq!(
            got,
            (0..100u8).map(|k| vec![k]).collect::<Vec<_>>(),
            "in order"
        );
        clear();
    }

    #[test]
    fn a_behind_players_wait_keeps_only_the_latest_of_each_state() {
        let mut host = stalled(1);
        host.room = usize::MAX;
        let p = host.players[0];
        host.backlog.insert(1, BEHIND + 1);
        for k in 0..10_000u32 {
            send_latest_to_players(&mut host, &[p], "create:air", b"level", &k.to_le_bytes());
            send_latest_to_players(&mut host, &[p], "create:chain", &[1], &k.to_le_bytes());
        }
        let (held, slots) = OUTBOX.with_borrow(|o| (o[&1].bytes, o[&1].waiting.len()));
        assert!(
            held < 16 * 1024,
            "{held} bytes wait for 20 000 sends of two states"
        );
        assert!(slots < 200, "{slots} slots");
        assert!(host.disconnected.is_empty());
        host.backlog.insert(1, 0);
        flush(&mut host);
        assert_eq!(
            to(&host, 1),
            [
                9_999u32.to_le_bytes().to_vec(),
                9_999u32.to_le_bytes().to_vec()
            ]
        );
        clear();
    }

    #[test]
    fn a_caught_up_player_is_fed_only_up_to_behind_a_tick() {
        let mut host = stalled(1);
        host.room = usize::MAX;
        let p = host.players[0];
        host.backlog.insert(1, BEHIND + 1);
        for _ in 0..16 {
            send_to_player(&mut host, p, "create:depot", &CHUNK);
        }
        host.backlog.insert(1, 0);
        flush(&mut host);
        // 512 KiB of room: seven 64 KiB messages and their headers, the rest next tick.
        assert_eq!(to(&host, 1).len(), 7);
        flush(&mut host);
        assert_eq!(to(&host, 1).len(), 14);
        clear();
    }

    #[test]
    fn a_message_bigger_than_a_ticks_room_still_goes_alone() {
        let mut host = stalled(1);
        let p = host.players[0];
        let big = vec![3u8; BEHIND as usize + 1];
        send_to_player(&mut host, p, "create:depot", &big);
        send_to_player(&mut host, p, "create:depot", &CHUNK);
        host.room = usize::MAX;
        flush(&mut host);
        assert_eq!(to(&host, 1).len(), 1);
        flush(&mut host);
        assert_eq!(to(&host, 1).len(), 2);
        clear();
    }

    #[test]
    fn a_player_behind_with_unbounded_sends_is_disconnected_at_the_cap() {
        let mut host = stalled(2);
        host.room = usize::MAX;
        let [a, b] = host.players[..] else { panic!() };
        host.backlog.insert(1, BEHIND + 1);
        for _ in 0..96 {
            send_to_players(&mut host, &[a, b], "create:depot", &CHUNK);
        }
        assert_eq!(host.disconnected, [1]);
        assert_eq!(
            bytes_to(&host, 2),
            96 * CHUNK.len(),
            "the other player is not held back"
        );
        clear();
    }

    #[test]
    fn columns_missed_while_behind_go_once_caught_up_and_not_before() {
        let mut host = stalled(1);
        host.room = usize::MAX;
        let p = host.players[0];
        host.backlog.insert(1, BEHIND + 1);
        send_to_player(&mut host, p, "create:arm", &[1]);
        note_dirty(1, 0, [[0, 0], [1, 0]]);
        note_dirty(1, 2, [[5, 5]]);
        note_dirty(1, 0, [[0, 0]]);
        assert!(take_caught_up(0).is_empty(), "still behind");
        host.backlog.insert(1, 0);
        flush(&mut host);
        assert_eq!(take_caught_up(0), [(1, BTreeSet::from([[0, 0], [1, 0]]))]);
        // The other level's columns wait for its own tick; the player is no longer behind.
        assert!(!is_behind(1));
        assert_eq!(take_caught_up(2), [(1, BTreeSet::from([[5, 5]]))]);
        assert!(BEHIND_PLAYERS.with_borrow(HashMap::is_empty));
        // A player who isn't behind has nothing noted.
        note_dirty(1, 0, [[3, 3]]);
        assert!(BEHIND_PLAYERS.with_borrow(HashMap::is_empty));
        clear();
    }

    #[test]
    fn what_waited_from_the_old_level_is_dropped_when_the_player_enters_another() {
        let mut host = stalled(1);
        host.room = usize::MAX;
        let p = host.players[0];
        host.backlog.insert(1, BEHIND + 1);
        send_to_player(&mut host, p, "create:air", b"old level");
        note_dirty(1, 0, [[0, 0]]);
        player_changed_level(1);
        host.backlog.insert(1, 0);
        flush(&mut host);
        assert!(to(&host, 1).is_empty());
        assert!(take_caught_up(0).is_empty());
        clear();
    }

    #[test]
    fn a_player_who_left_is_no_longer_behind() {
        let mut host = stalled(1);
        host.room = usize::MAX;
        let p = host.players[0];
        host.backlog.insert(1, BEHIND + 1);
        send_to_player(&mut host, p, "create:arm", &[1]);
        note_dirty(1, 0, [[0, 0]]);
        player_left(1);
        assert!(!is_behind(1));
        assert!(BEHIND_PLAYERS.with_borrow(HashMap::is_empty));
        clear();
    }

    #[test]
    fn changes_are_batched_by_watchers_including_negative_and_unwatched_chunks() {
        let link = stalled(2);
        let [a, b] = link.players[..] else { panic!() };
        let positions = [[-1, 2, -1], [0, 2, 0], [1, 3, 1], [16, 3, 0], [32, 2, 0]];
        let mut visits = 0;
        let groups = batches(&positions, |column| {
            visits += 1;
            match column {
                [-1, -1] => vec![a],
                [0, 0] | [1, 0] => vec![b],
                [2, 0] => vec![],
                _ => panic!(),
            }
        });
        assert_eq!(visits, 4);
        assert_eq!(
            groups,
            vec![
                (vec![a], positions[..1].to_vec()),
                (vec![b], positions[1..4].to_vec()),
                (vec![], positions[4..].to_vec())
            ]
        );
    }

    /// 64 KiB: sixty-four of them waiting, with their channel and slots, pass `MAX_WAITING`.
    static CHUNK: [u8; 64 * 1024] = [7; 64 * 1024];

    /// Flushes tick after tick until nothing waits (a flush feeds at most `BEHIND` a player).
    fn flush_all(host: &mut Link) {
        for _ in 0..1000 {
            flush(host);
            if OUTBOX.with_borrow(HashMap::is_empty) {
                return;
            }
        }
        panic!("the outbox never empties");
    }

    fn bytes_to(host: &Link, uuid: u128) -> usize {
        host.delivered
            .iter()
            .filter(|(to, _, _)| *to == uuid)
            .map(|(_, _, d)| d.len())
            .sum()
    }

    #[test]
    fn a_client_that_stops_reading_is_disconnected_and_its_backlog_stays_under_the_cap() {
        let mut host = stalled(1);
        let player = host.players[0];
        for _ in 0..96 {
            send_to_player(&mut host, player, "create:depot", &CHUNK);
        }
        assert_eq!(host.disconnected, [1]);
        host.room = usize::MAX;
        flush_all(&mut host);
        // What came after the disconnect, until the connection closes.
        assert_eq!(bytes_to(&host, 1), 32 * CHUNK.len());
    }

    #[test]
    fn what_waited_for_a_player_who_left_is_not_sent_to_their_next_connection() {
        let mut host = stalled(2);
        let [a, b] = host.players[..] else { panic!() };
        send_to_player(&mut host, a, "create:depot", b"old");
        send_to_player(&mut host, b, "create:depot", b"kept");
        player_left(1);
        // Player 1 connects again (same uuid): only what is sent from now on reaches it.
        host.room = usize::MAX;
        send_to_player(&mut host, a, "create:depot", b"new");
        flush(&mut host);
        let to = |uuid| -> Vec<Vec<u8>> {
            host.delivered
                .iter()
                .filter(|(t, _, _)| *t == uuid)
                .map(|(_, _, d)| d.clone())
                .collect()
        };
        assert_eq!(to(1), [b"new".to_vec()]);
        assert_eq!(to(2), [b"kept".to_vec()]);
    }

    #[test]
    fn the_owner_who_cant_be_disconnected_keeps_their_backlog() {
        let mut host = stalled(1);
        host.owner = Some(1);
        let player = host.players[0];
        for _ in 0..96 {
            send_to_player(&mut host, player, "create:depot", &CHUNK);
        }
        host.room = usize::MAX;
        flush_all(&mut host);
        assert_eq!(bytes_to(&host, 1), 96 * CHUNK.len());
        assert!(host.disconnected.is_empty());
    }

    #[test]
    fn past_the_total_cap_the_biggest_backlog_is_dropped() {
        let mut host = stalled(10);
        let players = host.players.clone();
        // 62 chunks for player 1, then 56 for each of players 2 to 10: the 512th chunk, the
        // second to player 10, passes `MAX_WAITING_ALL` with every backlog under `MAX_WAITING`.
        for (k, &p) in players.iter().enumerate() {
            let chunks = if k == 0 { 62 } else { 56 };
            for _ in 0..chunks {
                send_to_player(&mut host, p, "create:depot", &CHUNK);
            }
        }
        assert_eq!(host.disconnected, [1]);
        host.room = usize::MAX;
        flush_all(&mut host);
        assert_eq!(bytes_to(&host, 1), 0);
        for uuid in 2..=10 {
            assert_eq!(bytes_to(&host, uuid), 56 * CHUNK.len());
        }
    }

    #[test]
    fn a_whole_state_replaces_its_send_still_waiting_and_the_rest_keeps_its_order() {
        let mut host = stalled(1);
        let players = [host.players[0]];
        send_to_player(&mut host, players[0], "create:depot", &[1]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[10]);
        send_latest_to_players(&mut host, &players, "create:train", &[6], &[20]);
        send_to_player(&mut host, players[0], "create:depot", &[2]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[11]);
        send_latest_to_players(&mut host, &players, "create:train", &[5], &[12]);
        host.room = usize::MAX;
        flush(&mut host);
        let sent = |channel: &str, data: u8| (1, channel.to_owned(), vec![data]);
        assert_eq!(
            host.delivered,
            [
                sent("create:depot", 1),
                sent("create:train", 20),
                sent("create:depot", 2),
                sent("create:train", 12),
            ]
        );
        assert!(host.disconnected.is_empty());
    }

    #[test]
    fn messages_keep_their_channel_and_bytes() {
        let bytes = encode("create:depot", &[1, 2, 3]);
        assert_eq!(
            decode(&bytes.0),
            Some(("create:depot".to_owned(), vec![1, 2, 3]))
        );
        assert_eq!(decode(&[0xff]), None);
    }
}

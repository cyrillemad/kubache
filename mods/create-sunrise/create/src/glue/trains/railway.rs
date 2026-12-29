//! The railway's tick and the trains' save: trains move over the graph (`Train.tick`,
//! `Navigation.tick`, `ScheduleRuntime.tick`), signals follow them (`SignalBoundary.tickState`),
//! track observers light (`TrackObserverBlockEntity.tick`), and clients hear of each train as
//! it starts, stops, arrives, runs a curve or passes onto another edge. A track observer's
//! cargo filter is set on its filter slot (`Observer`); it is saved with the contraptions'
//! `create_glue`.

use super::super::net;
use super::super::server::{ServerLevel, update_all};
use super::super::subsystem::Subsystem;
use super::super::world::{level_id, level_index, with_world};
use super::super::{kinetics, persist, states};
use super::{assembly, railway_data, riding, saved, tracks};
use crate::glue::names::Named as _;
use crate::platform::{
    BlockClick, BlockPart, BlockSignalEvent, ClientHost, Compound, Flow, Host, InteractionResult,
    IsSignalSourceEvent, LevelHost, PlayerRef, Registrar, RegistrationContext,
    ScreenCharTypedPreEvent, ScreenClosingEvent, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ServerHost, Tag, Text, UseItemOnEvent, UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::network::Place;
use create_engine::trains::{CURVE_UPDATE_TICKS, Event};
use std::cell::RefCell;

/// Create's channel for a train's motion (`create_engine::trains::Motion`).
pub const TRAIN_CHANNEL: &str = create_engine::trains::CHANNEL;

/// The states a train's blocks name that are not Create's, before the train's blocks reach a
/// client: each id, then its state as `/setblock` writes it.
pub const STATES_CHANNEL: &str = "create:train_states";

const CONNECTIONS: &str = "Connections";
const BOUND_LOCATION: &str = "BoundLocation";
const BOUND_DIMENSION: &str = "BoundDimension";

pub struct Trains;

thread_local! {
    /// Scratch for a tick's train events, kept to not allocate.
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    /// The levels each train was last sent to, to tell the clients of a level it left and send
    /// a level it entered the whole train.
    static SENT: RefCell<std::collections::HashMap<u32, Vec<usize>>> =
        RefCell::new(std::collections::HashMap::new());
}

impl Subsystem for Trains {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        tracks::register(r);
        railway_data::register(r);
        super::schedule_screen::register(r);
        super::conductor::register(r);
        super::structure_renderer::register(r);
        super::bogey_draw::register(r);
        r.block_part(states::key(Block::TrackStation), assembly::Station);
        r.block_part(states::key(Block::Track), assembly::TrackClick);
        r.block_part(states::key(Block::TrackObserver), Observer);
        let Some(kind) = kinetics::kind() else {
            return;
        };
        if let Err(e) = r.block_entity_part(&kind, tracks::TrackEntity) {
            crate::create_log!("[create] the track block entity's part was refused: {e:?}");
        }
        if let Err(e) = r.block_entity_part(&kind, super::station_draw::StationFlag) {
            crate::create_log!("[create] the station flag's part was refused: {e:?}");
        }
    }

    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        super::structure_renderer::renderers(renderers);
    }

    fn world_opened(&self, host: &mut dyn ServerHost) {
        super::fuel::world_opened(&host.instance_dir());
    }

    fn world_closed(&self) {
        super::fuel::forget();
        super::doors::forget();
        tracks::forget();
        railway_data::forget();
        super::portal::forget();
        super::cargo::forget();
        assembly::forget();
        super::conductor::forget();
        super::relocate::forget();
        super::track_preview::forget();
        super::station_screen::forget();
        super::station_draw::forget();
        super::carriage_draw::forget();
        super::structure_renderer::forget();
        super::actors::forget();
        riding::forget();
        SENT.with_borrow_mut(std::collections::HashMap::clear);
    }

    /// A rider getting off a carriage's seat is let off where Create lets them off.
    fn entity_mount(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityMountEvent<'_>,
    ) -> crate::platform::Flow {
        if !event.mounting && event.vehicle_kind == "minecraft:item_display" {
            riding::dismounted(host, event.vehicle, event.entity);
            crate::glue::contraptions::moving_seats::dismounted(host, event.vehicle);
        }
        crate::platform::Flow::Continue
    }

    /// A seat stand-in of ours came back with its chunk or its rider's file: one no seat holds is
    /// let off at the level's next tick.
    fn entity_join_level(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::EntityJoinLevelEvent<'_>,
    ) -> crate::platform::Flow {
        use crate::glue::contraptions::moving_seats;
        if riding::DISPLAY_KINDS.contains(&event.kind)
            && event.loaded_from_disk
            && let Some(dim) = level_index(event.dimension)
            && let Some(tags) = event.subject.tags(&*host)
        {
            let item_display = event.kind == "minecraft:item_display";
            if tags.contains(riding::DISPLAYS) {
                riding::old_display_joined(dim, event.subject);
            } else if item_display && tags.contains(riding::TAG) {
                riding::joined(dim, event.subject);
            } else if item_display && tags.contains(moving_seats::TAG) {
                moving_seats::joined(dim, event.subject);
            }
        }
        crate::platform::Flow::Continue
    }

    /// A column saved before the railway was kept with the level (`trains`, `station_names`,
    /// `track_curves`): moved into it once, the column then written without them.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        let dim = lv.dim;
        let trains = saved::trains_from_nbt(&*lv.host, dim, data);
        let names = saved::stations_of(data.get(&"station_names".into()));
        let curves = saved::curves_of(data.get(&"track_curves".into()));
        if trains.is_empty() && names.is_empty() && curves.is_empty() {
            return;
        }
        let held = with_world(|w| {
            let held = railway_data::put_trains(w, trains);
            w.railway.load_stations(dim, names);
            for c in curves {
                w.dims[dim].track_curves.add(c);
            }
            held
        })
        .unwrap_or_default();
        for (id, c) in held {
            super::cargo::from_nbt(lv, id, c.as_ref());
        }
        railway_data::mark_unsaved();
    }

    /// `TrackBlockEntity.write`'s `Connections`: the curves whose primary end is the track, and
    /// a portal track's `BoundLocation` and `BoundDimension`.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut crate::glue::entity_data::Entities,
    ) {
        let dim = lv.dim;
        let curves =
            with_world(|w| w.dims[dim].track_curves.column(chunk[0], chunk[1])).unwrap_or_default();
        let mut by_track: std::collections::BTreeMap<[i32; 3], Vec<_>> = Default::default();
        for c in curves {
            by_track.entry(c.from).or_default().push(c);
        }
        for (p, list) in by_track {
            out.entry(p)
                .or_default()
                .insert(CONNECTIONS.into(), saved::curves_to_nbt(&list));
        }
        let bound = with_world(|w| {
            w.railway
                .portals
                .iter()
                .filter(|(p, _)| {
                    p.dim == dim && (p.pos[0] >> 4, p.pos[2] >> 4) == (chunk[0], chunk[1])
                })
                .map(|(p, b)| (p.pos, *b))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        for (pos, to) in bound {
            // A level the server no longer names has nowhere to keep the binding.
            let Some(id) = level_id(to.dim) else {
                continue;
            };
            let entry = out.entry(pos).or_default();
            entry.insert(BOUND_LOCATION.into(), Tag::IntArray(to.pos.to_vec()));
            entry.insert(BOUND_DIMENSION.into(), Tag::String(id.as_str().into()));
        }
    }

    /// `TrackBlockEntity.read`.
    fn load_entity(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        tag: &Compound,
    ) {
        if block != create_engine::Block::Track {
            return;
        }
        let curves = saved::curves_of(tag.get(&CONNECTIONS.into()));
        let dim = lv.dim;
        let bound = match (
            tag.get(&BOUND_LOCATION.into()),
            tag.get(&BOUND_DIMENSION.into()),
        ) {
            (Some(Tag::IntArray(at)), Some(Tag::String(id))) => at
                .as_chunks::<3>()
                .0
                .first()
                .and_then(|at_pos| Some((*at_pos, level_index(&id.to_string_lossy())?))),
            _ => None,
        };
        with_world(|w| {
            for c in curves {
                w.dims[dim].track_curves.add(c);
            }
            if let Some((to_pos, to)) = bound {
                w.railway.set_portal(
                    Place { dim, pos },
                    Some(Place {
                        dim: to,
                        pos: to_pos,
                    }),
                );
            }
        });
    }

    fn saved_keys(&self, block: create_engine::Block) -> &'static [&'static str] {
        if block == create_engine::Block::Track {
            &[CONNECTIONS, BOUND_LOCATION, BOUND_DIMENSION]
        } else {
            &[]
        }
    }

    /// `Create.RAILWAYS.tick` runs from `LevelTickEvent.Post`, frozen or not.
    fn runs_frozen(&self) -> bool {
        true
    }

    fn overworld_open(&self) -> bool {
        railway_data::loaded()
    }

    fn open_overworld(&self, overworld: &mut ServerLevel<'_>) {
        // A player who joined before the railway was read was sent an empty table and no
        // trains; tell everyone what the load put back.
        if railway_data::open(overworld) {
            super::station_map::broadcast(overworld);
            send_all_trains(overworld);
        }
    }

    fn overworld_unsaved(&self) -> bool {
        railway_data::unsaved()
    }

    fn save_overworld(&self, overworld: &mut ServerLevel<'_>) {
        railway_data::flush(overworld);
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        let loaded = railway_data::open(lv);
        let removed =
            with_world(|w| std::mem::take(&mut w.railway.removed_stations)).unwrap_or_default();
        super::station_map::stations_removed(lv, &removed);
        // Told after the removed stations, which the table no longer names.
        if loaded {
            super::station_map::broadcast(lv);
            send_all_trains(lv);
        }
        // The controls drive before the trains move; their HUD hears of the move after.
        super::controls::before_trains(lv);
        tick_trains(lv);
        super::actors::tick(lv);
        super::cargo::tick_interfaces(lv);
        super::carriage_draw::tick(lv);
        if lv.game_time() % 4 == 0 {
            super::doors::tick(lv);
        }
        if lv.game_time() % 100 == 0 {
            super::cargo::prune(lv);
        }
        if lv.game_time() % 10 == 0 {
            super::station_draw::refresh(lv);
            super::station_draw::refresh_marks(lv);
            super::station_map::refresh(lv);
        }
        riding::tick(lv);
        super::controls::after_trains(lv);
        tracks::sync(lv);
        super::portal::tick(lv);
        super::conductor::tick(lv);
        super::station_screen::tick(lv);
        super::relocate::preview(lv);
        super::track_preview::tick(lv);
    }

    fn entity_interact(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return None;
        };
        super::conductor::interact(host, event)
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        match channel {
            super::station_screen::CHANNEL => {
                super::station_screen::client_message(host, player, data);
            }
            tracks::CURVE_PICK => tracks::curve_pick_message(host, player, data),
            tracks::CURVE_TURN_START => tracks::turn_start_message(host, player, data),
            tracks::CURVE_DESTROY => tracks::curve_destroy_message(host, player, data),
            tracks::CURVE_DIG => tracks::curve_dig_message(host, player, data),
            tracks::TARGET_CHECK => tracks::target_check_message(host, player, data),
            super::schedule_screen::CHANNEL => {
                super::schedule_screen::client_message(host, player, data);
            }
            super::relocate::CHANNEL => super::relocate::client_message(player, data),
            super::track_preview::CHANNEL => super::track_preview::client_message(player, data),
            _ => return false,
        }
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        match channel {
            TRAIN_CHANNEL => super::client::trains_from_server(&*host, data),
            super::carriage_draw::CHANNEL => super::carriage_draw::server_message(data),
            STATES_CHANNEL => super::client::states_from_server(&*host, data),
            super::station_screen::CHANNEL => super::station_screen::server_message(host, data),
            super::relocate::CHANNEL => super::relocate::server_message(data),
            super::track_preview::CHANNEL => super::track_preview::server_message(data),
            super::station_map::CHANNEL => super::station_map::from_server(data),
            tracks::CURVE_DIG => super::curve_pick::dig_answered(data),
            tracks::CURVE_PARTICLES => super::curve_pick::destroy_particles(host, data),
            tracks::TARGET_CHECK => super::curve_pick::hover_answered(data),
            _ => return false,
        }
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        super::station_screen::tick_client(host);
        super::schedule_screen::tick_client(host);
        super::relocate::client_tick(host);
        super::track_preview::client_tick(host);
        super::client::tick(host);
        super::structure_renderer::client_tick(host);
        super::curve_pick::tick(host);
    }

    fn map_decorations(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::MapDecorationsEvent<'_>,
    ) {
        super::station_map::decorations(event.map, event.decorations);
    }

    fn client_chunk_unload(&self, chunk: [i32; 2]) {
        super::station_draw::chunk_unloaded(chunk);
        super::curve_pick::chunk_unloaded(chunk);
    }

    fn interaction_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> crate::platform::Flow {
        super::curve_pick::interaction_key(host, event)
    }

    /// `TrackBlock.RenderProperties.getExtraPositions`: `TrackBlockEntity.connections`' keys.
    fn crack_parts(
        &self,
        host: &dyn ClientHost,
        level: crate::platform::LevelRef,
        block: Block,
        pos: [i32; 3],
        _info: &create_engine::parts::StateInfo,
    ) -> Option<Vec<[i32; 3]>> {
        if block != Block::Track {
            return None;
        }
        let data = host.block_entity(level, pos).and_then(|e| e.data(host))?;
        Some(tracks::connected_of(&data))
    }

    fn input_handled(&self, host: &mut dyn ClientHost) {
        super::station_screen::tick_client(host);
        super::schedule_screen::flush(host);
    }

    /// A station's flag, marker and assembly track, a track's curves and the tracks it is
    /// connected to, and a signal's light and state (its indicator, and a nixie tube on it), for
    /// its clients.
    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            super::station_draw::KEY,
            super::station_draw::MARK,
            super::tracks::CURVES,
            super::tracks::CONNECTED,
            super::tracks::LIGHT,
            super::tracks::SIGNAL_STATE,
        ]
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(super::station_draw::MODELS.iter().map(|m| (*m).to_owned()));
        models.extend(super::carriage_draw::MODELS.iter().map(|m| (*m).to_owned()));
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        super::carriage_draw::models_baked(&*host);
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        super::carriage_draw::submit_custom_geometry(host, event);
        super::structure_renderer::submit_carried_boards(host, event);
        super::curve_pick::submit_custom_geometry(host, event);
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        super::relocate::prepare_render_buffers(event);
        super::track_preview::prepare_render_buffers(event);
        super::curve_pick::prepare_render_buffers(host, event);
    }

    /// A station's flag moving and an invalid signal's blink (`SignalRenderer`) are drawn every
    /// frame.
    fn animated(
        &self,
        block: create_engine::Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        (block == create_engine::Block::TrackStation
            && super::station_draw::animating(pos, entity.nbt()))
            || (block == create_engine::Block::TrackSignal && super::tracks::blinking(entity.nbt()))
    }

    /// `SignalBlock.onWrenched`: a signal on a track turns its side from an entry signal to a
    /// cross signal and back (`cycleSignalType`), every block on that side with it (each
    /// `SignalBlockEntity` takes its side's type), and says which it is now; one on no track
    /// says it cannot.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: create_engine::kinetics::Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if block != Block::TrackSignal || sneaking {
            return false;
        }
        use create_engine::network::SignalType;
        let place = Place { dim: lv.dim, pos };
        let side = with_world(|w| {
            w.railway.net.signals.iter().find_map(|b| {
                let side = b.blocks.iter().position(|bs| bs.contains(&place))?;
                Some((b.blocks[side].clone(), b.types[side]))
            })
        })
        .flatten();
        let Some((blocks, kind)) = side else {
            super::action_bar(
                &mut *lv.host,
                player,
                Text::translate("create.track_signal.cannot_change_mode", Vec::new()),
            );
            return true;
        };
        let name = match kind {
            SignalType::Entry => "cross_signal",
            SignalType::Cross => "entry_signal",
        };
        let dim = lv.dim;
        for p in blocks.iter().filter(|p| p.dim == dim) {
            lv.set_property(p.pos, "type", name, update_all());
        }
        super::action_bar(
            &mut *lv.host,
            player,
            Text::translate(
                &format!("create.track_signal.mode_change.{name}"),
                Vec::new(),
            ),
        );
        true
    }

    /// The track preview's items and the sprint key's tip over the hotbar.
    fn render_gui_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        super::track_preview::hud(host, event.draw);
    }

    fn client_reset(&self) {
        super::curve_pick::reset();
        super::station_draw::client_reset();
        super::station_map::client_reset();
        super::relocate::client_reset();
        super::track_preview::client_reset();
        super::carriage_draw::reset();
        super::client::reset();
        super::structure_renderer::reset();
        super::station_screen::reset();
        super::schedule_screen::reset();
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        super::station_screen::screen_render_post(host, event);
        super::schedule_screen::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_mouse_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_mouse_pressed(host, event)
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_mouse_scrolled(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_mouse_scrolled(host, event)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_key_pressed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_key_pressed(host, event)
    }

    fn screen_char_typed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        if super::station_screen::screen_char_typed(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        super::schedule_screen::screen_char_typed(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, event: &mut ScreenClosingEvent<'_>) {
        super::station_screen::screen_closing(host, event);
        super::schedule_screen::screen_closing(host, event);
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        send_level_trains(host, player);
        super::station_map::send_all(host, player);
    }

    fn player_entered_level(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        send_level_trains(host, player);
    }
}

/// The trains of the level `player` is in, sent whole (`GlobalRailwayManager.playerLogin` sends
/// every train to a client, which then knows them in any level; here a client knows the trains
/// of its level, so a player who comes into one is sent them).
fn send_level_trains(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(dimension) = player
        .level(&*host)
        .and_then(|l| l.dimension().id(&*host).map(str::to_owned))
    else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let dim = lv.dim;
    let ids: Vec<u32> =
        with_world(|w| w.railway.present_in(dim).map(|t| t.id).collect()).unwrap_or_default();
    send_trains_to(&mut lv, &[player], &ids, true);
}

/// Sends every train in the players' level, for a load that put trains back after a player
/// joined.
pub fn send_all_trains(lv: &mut ServerLevel<'_>) {
    let players = lv.players();
    let dim = lv.dim;
    let ids: Vec<u32> =
        with_world(|w| w.railway.present_in(dim).map(|t| t.id).collect()).unwrap_or_default();
    send_trains_to(lv, &players, &ids, true);
}

/// Sends trains `ids` to the players in `lv` as they are (with their blocks when `full`, for
/// clients that don't know them yet).
pub fn send_trains(lv: &mut ServerLevel<'_>, ids: &[u32], full: bool) {
    let players = lv.players();
    send_trains_to(lv, &players, ids, full);
}

fn send_trains_to(lv: &mut ServerLevel<'_>, players: &[PlayerRef], ids: &[u32], full: bool) {
    if players.is_empty() || ids.is_empty() {
        return;
    }
    let tick = lv.game_time().max(0) as u64;
    let dim = lv.dim;
    let motions = with_world(|w| {
        let r = &mut w.railway;
        let mut out = Vec::new();
        for t in r.trains.iter_mut().filter(|t| ids.contains(&t.id)) {
            if !t.train.bound || !t.train.in_levels().any(|d| d == dim) {
                continue;
            }
            let full = full || t.fresh;
            t.fresh = false;
            t.sent_tick = tick;
            t.sent_edge = t.train.points.first().map_or(0, |p| p.edge);
            out.push(t.motion(&r.net, CURVE_UPDATE_TICKS, full, dim));
        }
        out
    })
    .unwrap_or_default();
    for m in &motions {
        if let Some(cars) = &m.blocks {
            let names = state_names(&*lv.host, cars);
            if !names.is_empty() {
                net::send_to_players(lv.host, players, STATES_CHANNEL, &names);
            }
        }
        if m.blocks.is_some() {
            net::send_to_players(lv.host, players, TRAIN_CHANNEL, &m.encode());
        } else {
            let id = m.id.to_le_bytes();
            net::send_latest_to_players(lv.host, players, TRAIN_CHANNEL, &id, &m.encode());
        }
    }
}

/// The states of `cars` that are not Create's, for `STATES_CHANNEL`.
fn state_names(host: &dyn Host, cars: &[Vec<([i32; 3], u32)>]) -> Vec<u8> {
    let mut seen: Vec<u32> = cars
        .iter()
        .flatten()
        .map(|(_, s)| *s)
        .filter(|&s| s < states::FIRST)
        .collect();
    seen.sort_unstable();
    seen.dedup();
    let mut out = Vec::new();
    for id in seen {
        let Some(text) = super::car_text(host, id) else {
            continue;
        };
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(text.len() as u16).to_le_bytes());
        out.extend_from_slice(text.as_bytes());
    }
    out
}

/// `STATES_CHANNEL`'s entries.
pub fn decode_state_names(mut d: &[u8]) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    while d.len() >= 6 {
        let id = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
        let n = usize::from(u16::from_le_bytes([d[4], d[5]]));
        let Some(text) = d.get(6..6 + n) else {
            break;
        };
        out.push((id, String::from_utf8_lossy(text).into_owned()));
        d = &d[6 + n..];
    }
    out
}

/// Clients forget train `id`.
pub fn send_train_clear(lv: &mut ServerLevel<'_>, id: u32) {
    let players = lv.players();
    net::send_to_players(lv.host, &players, TRAIN_CHANNEL, &id.to_le_bytes());
}

/// The graph as the world has it now (built again only if track changed, and then saved, as
/// the trains' tick does).
pub fn railway_ready() {
    if with_world(|w| w.ensure_railway()) == Some(true) {
        railway_data::mark_unsaved();
    }
}

/// The trains and signals: nothing without trains unless track or a signal changed; the graph
/// is built again first if track changed. Clients are told of a train when it starts, stops or
/// arrives, every few ticks on a curve, as it passes onto another edge, and every ten ticks
/// while its speed changes; trains found on the graph again (loaded) are sent whole; signal
/// lights only when one turns red or back.
pub(super) fn tick_trains(lv: &mut ServerLevel<'_>) {
    // `GlobalRailwayManager.tick`: the one railway ticks once, from the overworld.
    if lv.dimension != "minecraft:overworld" || with_world(|w| w.railway_idle()) != Some(false) {
        return;
    }
    let tick = lv.game_time().max(0) as u64;
    // What the schedules' conditions read: the day time, the stations trains stand at with a
    // redstone signal (only for a train waiting on `StationPoweredCondition`), each train's
    // seated players.
    let day_time = lv.level.day_time(&*lv.host).unwrap_or(0);
    let standing: Vec<Place> = with_world(|w| {
        w.railway
            .trains
            .iter()
            .filter(|t| {
                t.schedule
                    .as_ref()
                    .is_some_and(|s| t.runtime.reads_power(s))
            })
            .filter_map(|t| t.train.at_station)
            .collect()
    })
    .unwrap_or_default();
    let mut powered = std::collections::HashSet::new();
    for p in standing {
        if let Some(id) = level_id(p.dim)
            && let Some(at) = ServerLevel::new(&mut *lv.host, &id)
            && at.is_loaded(p.pos)
            && at.has_neighbor_signal(p.pos)
        {
            powered.insert(p);
        }
    }
    let seated = riding::passengers();
    let waiting_for_chunks = chunk_waits(&mut *lv.host);
    let levels = with_world(|w| w.dims.len()).unwrap_or(0);
    let mut probes = Vec::new();
    for dim in 0..levels {
        if let Some(id) = level_id(dim)
            && let Some(mut at) = ServerLevel::new(&mut *lv.host, &id)
        {
            probes.extend(probe_schedules(&mut at));
        }
    }
    with_world(|w| {
        let r = &mut w.railway;
        r.day_time = day_time;
        r.powered = powered;
        r.waiting_for_chunks = waiting_for_chunks;
        for t in &mut r.trains {
            t.players = seated.get(&t.id).copied().unwrap_or(0);
        }
        for (id, p) in probes {
            if let Some(t) = r.trains.iter_mut().find(|t| t.id == id) {
                t.probes = p;
            }
        }
    });
    let mut events = EVENTS.take();
    let mut observed = Vec::new();
    let mut crashes = Vec::new();
    let mut statuses = Vec::new();
    let (due, fresh, left, lights) = with_world(|w| {
        if w.ensure_railway() || !w.railway.trains.is_empty() {
            railway_data::mark_unsaved();
        }
        w.railway.speeds = super::fuel::speeds();
        let mut fuel = super::fuel::TankFuel;
        w.railway.tick_fuelled(&mut events, &mut fuel);
        // A station's comparators read `trainPresent`.
        for p in w.railway.present_changes() {
            w.dims[p.dim].analog_checks.push(p.pos);
        }
        crashes = std::mem::take(&mut w.railway.crashes);
        statuses = status_lines(&mut w.railway);
        let lights = std::mem::take(&mut w.railway.lights_changed);
        for (p, _) in lights.iter().filter(|l| l.1.is_some()) {
            w.dims[p.dim].analog_checks.push(p.pos);
        }
        observed.append(&mut w.railway.observer_changes);
        let r = &w.railway;
        // Each train goes to the players of every level it is in.
        let mut due: Vec<(usize, u32)> = Vec::new();
        for e in events.iter() {
            if let Some(t) = r.trains.iter().find(|t| t.id == e.id)
                && t.due(&r.net, tick, e)
            {
                due.extend(t.train.in_levels().map(|d| (d, e.id)));
            }
        }
        let mut fresh: Vec<(usize, u32)> = Vec::new();
        for t in r.trains.iter().filter(|t| t.fresh && t.train.bound) {
            fresh.extend(t.train.in_levels().map(|d| (d, t.id)));
        }
        // A level a train came into gets it whole, a level it left is told to forget it.
        let mut left: Vec<(usize, u32)> = Vec::new();
        SENT.with_borrow_mut(|sent| {
            for t in r.trains.iter().filter(|t| t.train.bound) {
                let known = sent.get(&t.id);
                if known.is_some_and(|k| {
                    t.train.in_levels().all(|d| k.contains(&d))
                        && k.iter().all(|d| t.train.in_levels().any(|x| x == *d))
                }) {
                    continue;
                }
                let mut now: Vec<usize> = t.train.in_levels().collect();
                now.sort_unstable();
                now.dedup();
                if let Some(k) = known {
                    left.extend(k.iter().filter(|d| !now.contains(d)).map(|d| (*d, t.id)));
                    fresh.extend(now.iter().filter(|d| !k.contains(d)).map(|d| (*d, t.id)));
                } else if !t.fresh {
                    fresh.extend(now.iter().map(|d| (*d, t.id)));
                }
                sent.insert(t.id, now);
            }
            if sent.len() > r.trains.len() {
                sent.retain(|id, _| r.trains.iter().any(|t| t.id == *id));
            }
        });
        for list in [&mut due, &mut fresh] {
            list.sort_unstable();
            list.dedup();
        }
        (due, fresh, left, lights)
    })
    .unwrap_or_default();
    events.clear();
    EVENTS.set(events);
    tell_statuses(&mut *lv.host, statuses);
    if observed.is_empty()
        && fresh.is_empty()
        && due.is_empty()
        && left.is_empty()
        && lights.is_empty()
        && crashes.is_empty()
    {
        return;
    }
    // What changed is applied in the level it is in.
    for dim in 0..levels {
        let Some(id) = level_id(dim) else {
            continue;
        };
        let Some(mut at) = ServerLevel::new(&mut *lv.host, &id) else {
            continue;
        };
        // `TrackObserverBlockEntity.tick`: the block's `powered` follows its observer
        // (`setBlock(..., UPDATE_ALL)`).
        for &(place, lit) in observed.iter().filter(|o| o.0.dim == dim) {
            if observer_powered(at.block(place.pos)).is_some_and(|p| p != lit) {
                let value = if lit { "true" } else { "false" };
                at.set_property(place.pos, "powered", value, update_all());
            }
        }
        for (list, full) in [(&fresh, true), (&due, false)] {
            let ids: Vec<u32> = list.iter().filter(|t| t.0 == dim).map(|t| t.1).collect();
            if !ids.is_empty() {
                send_trains(&mut at, &ids, full);
            }
        }
        for &(_, id) in left.iter().filter(|l| l.0 == dim) {
            send_train_clear(&mut at, id);
        }
        tracks::lights_changed(&mut at, &lights);
        for c in crashes.iter().filter(|c| c.dim == dim) {
            crashed(&mut at, c);
        }
    }
}

/// What a train tells its owner (`TrainStatus.tick`): who hears it (its owner, else, for a train
/// assembled before owners were kept, whoever holds its controls), its name, the message, and
/// for a crash where its carriages are (`train.status.collision.where`: each level and place).
type StatusLine = (
    Vec<u128>,
    String,
    create_engine::trains::Status,
    Vec<(String, [i32; 3])>,
);

/// The railway's statuses of this tick, taken, as [`StatusLine`]s.
fn status_lines(r: &mut create_engine::trains::Railway) -> Vec<StatusLine> {
    use create_engine::trains::Status;
    let statuses = std::mem::take(&mut r.statuses);
    let mut out = Vec::with_capacity(statuses.len());
    for (id, s) in statuses {
        let Some(t) = r.trains.iter().find(|t| t.id == id) else {
            continue;
        };
        let to = match t.owner {
            Some(o) => vec![o],
            None => super::controls::drivers(id),
        };
        let mut wheres = Vec::new();
        if s == Status::Collision {
            for d in t.train.in_levels() {
                let Some((pivot, _)) = t.train.level_pose(&r.net.graph, 0, d, t.heading) else {
                    continue;
                };
                if let Some(level) = level_id(d) {
                    wheres.push((level, pivot.map(|v| v.floor() as i32)));
                }
            }
        }
        out.push((to, t.name.clone(), s, wheres));
    }
    out
}

/// `TrainStatus.tick`: each message to its train's owner if they are on the server, after the
/// train's name in gold (`train.status`); a line each, after a grey dash, light green when good
/// news, else light red.
fn tell_statuses(host: &mut dyn ServerHost, lines: Vec<StatusLine>) {
    fn coloured(text: Text, rgb: &str) -> Text {
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some(rgb.to_owned());
        text.with_style(style)
    }
    let dash = |line: Text| coloured(Text::literal(" - ").append(line), "gray");
    for (to, name, status, wheres) in lines {
        let (key, arg, good) = status.key();
        let args: Vec<Text> = arg.map(Text::literal).into_iter().collect();
        let colour = if good { "#D5ECC2" } else { "#FFD3B4" };
        let name = if name.is_empty() {
            Text::translate("create.train.unnamed", Vec::new())
        } else {
            Text::literal(name)
        };
        let mut said = vec![
            coloured(Text::translate("create.train.status", vec![name]), "gold"),
            dash(coloured(Text::translate(key, args), colour)),
        ];
        for (level, at) in wheres {
            let place = format!("{}, {}, {}", at[0], at[1], at[2]);
            let line = Text::translate(
                "create.train.status.collision.where",
                vec![Text::literal(level), Text::literal(place)],
            );
            said.push(dash(coloured(line, colour)));
        }
        for uuid in to {
            let Some(player) = host.player(uuid) else {
                continue;
            };
            for line in &said {
                let _ = player.tell(host, line.clone());
            }
        }
    }
}

/// `Train.collideWithOtherTrains` and `crash` after two trains met: a blast that breaks nothing
/// where they met when they came together faster than 0.2 blocks a tick (`explode`, `NONE`,
/// `min(3 × speed, 5)`); each train's seated players but its drivers get `TRAIN_CRASH`, a
/// driver driving backwards `TRAIN_CRASH_BACKWARDS`. Their clients see them stop.
fn crashed(lv: &mut ServerLevel<'_>, c: &create_engine::trains::Crash) {
    if c.combined_speed > 0.2 {
        let radius = (3.0 * c.combined_speed).min(5.0) as f32;
        let _ = lv.level.explode(
            &mut *lv.host,
            None,
            c.at,
            radius,
            false,
            crate::platform::ExplosionInteraction::None,
            crate::platform::ExplosionSettings::default(),
        );
    }
    for (k, &train) in c.trains.iter().enumerate() {
        let drivers = super::controls::drivers(train);
        for (_, _, rider) in riding::riders_of(train) {
            if drivers.contains(&rider) {
                continue;
            }
            if let Some(p) = lv.host.player(rider) {
                crate::glue::advancements::award(&mut *lv.host, p, "train_crash");
            }
        }
        if c.backwards[k] {
            for d in drivers {
                if let Some(p) = lv.host.player(d) {
                    crate::glue::advancements::award(&mut *lv.host, p, "train_crash_backwards");
                }
            }
        }
    }
    send_trains(lv, &c.trains, false);
}

/// `carriageWaitingForChunks`, for each moving train a player rides: the carriage that holds it
/// because the chunks ahead of it do not tick yet (`Carriage.alignEntity`). The engine moves a
/// train held so no distance this tick, keeping its speed (`Train.tick`).
fn chunk_waits(host: &mut dyn ServerHost) -> std::collections::HashMap<u32, usize> {
    /// A moving train: its id, its speed and each carriage's pose in each level it is in.
    type Moving = (u32, f64, Vec<(usize, usize, [f64; 3], [f64; 3])>);
    let mut out = std::collections::HashMap::new();
    let moving: Vec<Moving> = with_world(|w| {
        let r = &w.railway;
        let g = &r.net.graph;
        let mut out = Vec::new();
        for t in &r.trains {
            let tr = &t.train;
            if !tr.bound || tr.derailed || tr.speed == 0.0 {
                continue;
            }
            let mut poses = Vec::new();
            for (c, ds) in tr.presence.iter().enumerate() {
                for d in ds {
                    if let Some((pivot, front)) = tr.level_pose(g, c, d.dim, t.heading) {
                        poses.push((c, d.dim, pivot, front));
                    }
                }
            }
            out.push((t.id, tr.speed, poses));
        }
        out
    })
    .unwrap_or_default();
    for (id, speed, poses) in moving {
        let riders = riding::riders_of(id);
        if riders.is_empty() {
            continue;
        }
        // Each player passenger: the carriage they ride, its pose where they are, and them.
        let mut seated = Vec::new();
        for (car, _, rider) in riders {
            let Some(player) = host.player(rider) else {
                continue;
            };
            let (Some(at), Some(dim)) = (
                player.entity().position(&*host),
                player
                    .dimension(&*host)
                    .and_then(|d| level_index(&d.to_string())),
            ) else {
                continue;
            };
            let car = usize::from(car);
            if let Some(&(_, _, pivot, front)) = poses.iter().find(|p| p.0 == car && p.1 == dim) {
                seated.push((car, dim, pivot, front, at));
            }
        }
        let host = &*host;
        let waiting = first_waiting_car(&seated, speed, |dim, ahead| {
            let ticking = level_id(dim)
                .and_then(|id| host.level(&id))
                .and_then(|l| l.entity_ticking(host, ahead))
                .unwrap_or(true);
            LAST_LOOK.with_borrow_mut(|l| {
                l.insert(id, (ahead, ticking));
            });
            ticking
        });
        if let Some(car) = waiting {
            out.insert(id, car);
        }
    }
    CHUNK_WAIT_TICKS.with_borrow_mut(|n| {
        for id in out.keys() {
            *n.entry(*id).or_insert(0) += 1;
        }
    });
    out
}

/// `Carriage.alignEntity`'s look ahead, carriage by carriage: of each carriage's player
/// passengers in `seated` (their carriage, its level, pivot and front, and where they are), the
/// first within 32 blocks of it looks at the block 16 ahead of its pivot, the way the train runs
/// (`speed`'s sign); where that is not `ticking` in its level (`isPositionEntityTicking`), the
/// carriage holds the train (`carriageWaitingForChunks`). The first such carriage.
fn first_waiting_car(
    seated: &[(usize, usize, [f64; 3], [f64; 3], [f64; 3])],
    speed: f64,
    mut ticking: impl FnMut(usize, [i32; 3]) -> bool,
) -> Option<usize> {
    let way = speed.signum();
    let mut decided: Vec<usize> = Vec::new();
    for &(car, dim, pivot, front, at) in seated {
        if decided.contains(&car) {
            continue;
        }
        let d2: f64 = (0..3).map(|k| (at[k] - pivot[k]).powi(2)).sum();
        if d2 > 32.0 * 32.0 {
            continue;
        }
        decided.push(car);
        let ahead = [0, 1, 2].map(|k| (pivot[k] + front[k] * way * 16.0).floor() as i32);
        // `break`: this carriage's chunks tick, it lets the train go.
        if !ticking(dim, ahead) {
            return Some(car);
        }
    }
    None
}

thread_local! {
    /// For the debug readout: the ticks each train has waited for chunks since the world opened.
    static CHUNK_WAIT_TICKS: RefCell<std::collections::HashMap<u32, u32>> =
        RefCell::new(std::collections::HashMap::new());
    /// For the debug readout: each ridden train's last look ahead and whether it ticked.
    static LAST_LOOK: RefCell<std::collections::HashMap<u32, ([i32; 3], bool)>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Train `id`'s last look ahead for chunks and whether it ticked, for the debug readout.
pub(super) fn last_chunk_look(id: u32) -> Option<([i32; 3], bool)> {
    LAST_LOOK.with_borrow(|l| l.get(&id).copied())
}

/// The ticks train `id` has waited for chunks (`carriageWaitingForChunks`), for the debug
/// readout.
pub(super) fn chunk_wait_ticks(id: u32) -> u32 {
    CHUNK_WAIT_TICKS.with_borrow(|n| n.get(&id).copied().unwrap_or(0))
}

/// What the schedules' conditions about to be looked at read of the world (`Probes`): the
/// items or fluid the train carries matching a threshold's item, whether a link network is
/// powered (`hasAnyLoadedPower`), whether the station's chunk is unloaded; and the stations a
/// package instruction may go to (none: no postbox is linked to a station here).
fn probe_schedules(lv: &mut ServerLevel<'_>) -> Vec<(u32, create_engine::schedule::Probes)> {
    use create_engine::schedule::{Condition, Probes};
    let dim = lv.dim;
    // Each train's wanted measures: its id, carriages, station, the conditions and whether it
    // carries packages wanted.
    type Wanted = (
        u32,
        usize,
        Option<Place>,
        Vec<((usize, usize), Condition)>,
        Option<create_engine::schedule::Instruction>,
    );
    let wanted: Vec<Wanted> = with_world(|w| {
        w.railway
            .homed_in(dim)
            .filter_map(|t| {
                let s = t.schedule.as_ref()?;
                let at = t.runtime.probes_wanted(s);
                let packages = t.runtime.packages_wanted(s);
                if at.is_empty() && !packages {
                    return None;
                }
                let entry = s.entries.get(t.runtime.current)?;
                let conditions = at
                    .into_iter()
                    .filter_map(|(g, r)| Some(((g, r), entry.conditions.get(g)?.get(r)?.clone())))
                    .collect();
                let packages = packages.then(|| entry.instruction.clone());
                Some((t.id, t.cars.len(), t.train.at_station, conditions, packages))
            })
            .collect()
    })
    .unwrap_or_default();
    let mut out = Vec::new();
    for (id, cars, station, conditions, packages) in wanted {
        let mut p = Probes::default();
        let needs_items = packages.is_some()
            || conditions
                .iter()
                .any(|(_, c)| matches!(c, Condition::ItemThreshold { .. }));
        let stacks = if needs_items {
            super::cargo::stacks(dim, id, cars)
        } else {
            Vec::new()
        };
        for (at, c) in conditions {
            let v = match &c {
                Condition::ItemThreshold {
                    stacks: full, item, ..
                } => {
                    let filter = (!item.is_empty())
                        .then(|| crate::glue::items::filter_screen::stack_of(&*lv.host, item))
                        .flatten();
                    stacks
                        .iter()
                        .filter(|s| filter.as_ref().is_none_or(|f| matches_item(lv, f, s)))
                        .map(|s| {
                            if *full {
                                let max = lv.host.max_stack_size(s.item()).unwrap_or(64);
                                i32::from(s.count() == max)
                            } else {
                                s.count() as i32
                            }
                        })
                        .sum()
                }
                // Carriages carry no fluid here (tanks keep only their block when moved).
                Condition::FluidThreshold { .. } => 0,
                Condition::RedstoneLink { freq, .. } => {
                    // Each frequency's key is worked out from its stack once, not every tick.
                    let name = |b: &Vec<u8>| {
                        if b.is_empty() {
                            return String::new();
                        }
                        if let Some(k) = FREQUENCY_KEYS.with_borrow(|m| m.get(b).cloned()) {
                            return k;
                        }
                        let s = crate::glue::items::filter_screen::stack_of(&*lv.host, b);
                        let k = crate::glue::redstone::frequency_key(&*lv.host, s.as_ref());
                        FREQUENCY_KEYS.with_borrow_mut(|m| {
                            if m.len() > 256 {
                                m.clear();
                            }
                            m.insert(b.clone(), k.clone());
                        });
                        k
                    };
                    let key = (name(&freq[0]), name(&freq[1]));
                    with_world(|w| w.dims[dim].links.any_power(&key)).map_or(0, i32::from)
                }
                // The station's own level (`Train.getCurrentStation` is in its dimension).
                Condition::Unloaded => station.map_or(0, |s| {
                    let ticking = level_id(s.dim)
                        .and_then(|id| lv.host.level(&id))
                        .and_then(|l| l.entity_ticking(&*lv.host, s.pos))
                        .unwrap_or(true);
                    i32::from(!ticking)
                }),
                _ => 0,
            };
            p.measures.push((at, v));
        }
        if let Some(instruction) = packages {
            // The stations whose postboxes (`GlobalPackagePort`) take the packages aboard, or
            // hold packages to fetch; whether packages are aboard decides what a delivery with
            // none does.
            let any = stacks.iter().any(|s| {
                create_engine::package::is_package(&crate::glue::packages::body::item_id(
                    &*lv.host, s,
                ))
            });
            let fetch = match &instruction {
                create_engine::schedule::Instruction::FetchPackages(f) => Some(f.as_str()),
                _ => None,
            };
            let stations = crate::glue::packages::package_stations(lv, fetch, &stacks);
            p.packages = Some((stations, any));
        }
        out.push((id, p));
    }
    out
}

/// `FilterItemStack.test` for a threshold's item: a filter tests as filters do, any other
/// item matches itself.
fn matches_item(
    lv: &ServerLevel<'_>,
    filter: &crate::platform::ItemStack,
    s: &crate::platform::ItemStack,
) -> bool {
    let h: &dyn crate::platform::Host = &*lv.host;
    let f = crate::glue::items::filters::filter_of(h, filter);
    crate::glue::items::filters::passes(h, Some(&f), s)
}

thread_local! {
    /// The redstone link keys of schedule conditions' frequency stacks, by the stack's bytes.
    static FREQUENCY_KEYS: RefCell<std::collections::HashMap<Vec<u8>, String>> =
        RefCell::new(std::collections::HashMap::new());
}

/// A track observer's `powered`, None for any other block.
fn observer_powered(state: u32) -> Option<bool> {
    with_world(|w| {
        let (b, info) = w.table.get(state)?;
        (b == Block::TrackObserver).then_some(info.powered)
    })
    .flatten()
}

/// Whether `click` lands on a track observer's filter slot and is the slot's
/// (`ValueSettingsInputHandler.onBlockActivated`).
fn on_filter_slot(host: &dyn Host, player: PlayerRef, click: &BlockClick<'_>) -> bool {
    if click.hit.face != [0, 1, 0]
        || !crate::glue::interaction::values::may_use_value_box(host, player)
    {
        return false;
    }
    let local = [0, 1, 2].map(|i| click.hit.point[i] - f64::from(click.pos[i]));
    if !create_engine::board::hits_box(create_engine::board::TRACK_FILTER_SLOT, local) {
        return false;
    }
    // `canShortInteract`: a wrench or a mechanical arm is used on the block instead.
    let held = click.stack.map(|s| s.item().name(host));
    !held
        .as_deref()
        .is_some_and(|h| matches!(h, "create:wrench" | "create:mechanical_arm"))
}

/// The filter slot's click on the client: `ValueSettingsInputHandler` cancels it with SUCCESS.
fn predict_observer(
    host: &mut dyn crate::platform::ClientHost,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let player = host.player(click.player)?;
    on_filter_slot(&*host, player, click).then_some(InteractionResult::Success)
}

/// A track observer's part: the click on its filter slot.
struct Observer;

#[crate::platform::sunrise_part]
impl BlockPart for Observer {
    fn use_item_on(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => use_observer(host, event.click),
            crate::platform::HostSide::Client(host) => predict_observer(host, event.click),
        }
    }

    fn use_without_item(
        &self,
        host: crate::platform::HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => use_observer(host, event.click),
            crate::platform::HostSide::Client(host) => predict_observer(host, event.click),
        }
    }

    /// `TrackObserverBlock.isSignalSource`: always.
    fn is_signal_source(&self, _level: &dyn LevelHost, event: &mut IsSignalSourceEvent) {
        event.source = true;
    }

    /// `TrackObserverBlock.getSignal`: 15 while powered, to every side (no direct signal).
    fn block_signal(&self, level: &dyn LevelHost, event: &mut BlockSignalEvent) {
        let powered = level
            .state_string(event.state)
            .is_some_and(|s| s.contains("powered=true"));
        if !event.direct && powered {
            event.signal = 15;
        }
    }
}

/// A click on a track observer: on its filter slot
/// (`TrackObserverBlockEntity.createFilter`: on top, 15.5 px up; `FilteringBehaviour
/// .onShortInteract` through `ValueSettingsInputHandler`) the held stack becomes its cargo filter
/// (a filter item taken from the hand, the one it held given back), an empty hand clears it
/// (`onFilterChanged` → `setFilterAndNotify`). Trains carry no cargo in this port: a filtered
/// observer sees none.
fn use_observer(host: &mut dyn ServerHost, click: &BlockClick<'_>) -> Option<InteractionResult> {
    use crate::glue::items::filters;
    let player = host.player(click.player)?;
    if !on_filter_slot(&*host, player, click) {
        return None;
    }
    let pos = click.pos;
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let Some(filter) = filters::take_filter(lv.host, player, click.hand) else {
        return Some(InteractionResult::Fail);
    };
    let dim = lv.dim;
    let old = with_world(|w| {
        let d = &mut w.dims[dim];
        w.railway
            .set_observer_filtered(Place { dim, pos }, filter.is_some());
        match filter {
            Some(f) => d.observer_filters.insert(pos, f),
            None => d.observer_filters.remove(&pos),
        }
    })
    .flatten();
    persist::mark_pos_unsaved(dim, pos);
    filters::return_filter(&mut lv, player, pos, old);
    Some(InteractionResult::Success)
}

#[cfg(test)]
mod tests {
    use super::{decode_state_names, first_waiting_car};

    #[test]
    fn a_carriage_with_a_player_waits_for_the_chunks_ahead_as_create() {
        // Carriage 0 at x = 100 facing east, carriage 1 at x = 90; level 0.
        let (east, at0, at1) = ([1.0, 0.0, 0.0], [100.5, 64.0, 0.5], [90.5, 64.0, 0.5]);
        let ticks_below_116 = |_: usize, p: [i32; 3]| p[0] < 116;
        // No player: nothing waits, ticking or not.
        assert_eq!(first_waiting_car(&[], 20.0, |_, _| false), None);
        // A player on carriage 0, running east: it looks at x = 116, which does not tick.
        let on0 = (0, 0, at0, east, [100.0, 65.0, 0.0]);
        assert_eq!(first_waiting_car(&[on0], 20.0, ticks_below_116), Some(0));
        // Backwards it looks at x = 84, which ticks.
        assert_eq!(first_waiting_car(&[on0], -20.0, ticks_below_116), None);
        // Once the chunks tick it goes on.
        assert_eq!(first_waiting_car(&[on0], 20.0, |_, _| true), None);
        // The block it looks at: 16 ahead of the pivot, in the rider's level.
        let mut seen = Vec::new();
        first_waiting_car(&[(0, 2, at0, east, at0)], 1.0, |d, p| {
            seen.push((d, p));
            true
        });
        assert_eq!(seen, vec![(2, [116, 64, 0])]);
        // A player more than 32 blocks from their carriage does not count.
        let far = (0, 0, at0, east, [140.0, 64.0, 0.5]);
        assert_eq!(first_waiting_car(&[far], 20.0, |_, _| false), None);
        // Each carriage on its own: carriage 1 sees x = 106, ticking; carriage 0 holds the train.
        let on1 = (1, 0, at1, east, at1);
        assert_eq!(
            first_waiting_car(&[on1, on0], 20.0, ticks_below_116),
            Some(0)
        );
        // In one carriage the first player near it decides (`break`).
        let behind = (0, 0, at0, east, at0);
        let mut calls = 0;
        assert_eq!(
            first_waiting_car(&[behind, on0], 20.0, |_, _| {
                calls += 1;
                true
            }),
            None
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn state_names_read_back() {
        let mut d = Vec::new();
        for (id, text) in [(3u32, "minecraft:oak_planks"), (7, "minecraft:stone")] {
            d.extend_from_slice(&id.to_le_bytes());
            d.extend_from_slice(&(text.len() as u16).to_le_bytes());
            d.extend_from_slice(text.as_bytes());
        }
        assert_eq!(
            decode_state_names(&d),
            vec![
                (3, "minecraft:oak_planks".to_owned()),
                (7, "minecraft:stone".to_owned())
            ]
        );
    }
}

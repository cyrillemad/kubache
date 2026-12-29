//! Driving Create's trains: the rules are `create_engine::train_controls`'s and the railway's
//! (`Railway::control`). The client half sees a use click aimed at a carriage it knows
//! (`ContraptionHandlerClient`) and sends it; while its player controls a train it captures the
//! movement bindings and sends their physical state as Create's
//! `ControlsHandler` does, and draws Create's `TrainHUD` (speed, throttle set by the wheel, the
//! prompt box, the direction arrow). The server half gives players a carriage's controls
//! (`ControlsInteractionBehaviour`), keeps their keys alive (`ControlsServerHandler`) and
//! drives the train by them. Nothing runs without a controlling player's word or a click
//! waiting: each hook's miss is one emptiness check. Carriage seats are `riding`'s.

use super::super::contraptions::controller::{movement_buttons, sync_movement_capture};
use super::super::net;
use super::super::server::ServerLevel;
use super::super::states;
use super::super::subsystem::Subsystem;
use super::super::world::with_world;
use super::client;
use crate::glue::names::Named as _;

use crate::platform::text::TextStyle;
use crate::platform::{
    BlockState, ClientHost, CrosshairTarget, Flow, Hand, Host, InteractionKey,
    InteractionKeyMappingTriggeredEvent, MouseScrollingEvent, PlayerRef, RenderGuiPostEvent,
    ServerHost, Text,
};
use create_engine::Block;
use create_engine::train_controls::{
    self as tc, Driver, Driving, Frame, Inputs, Prompt, Target, ToClient, ToServer,
};
use create_engine::train_hud::{self as th, Hud};
use std::cell::{Cell, RefCell};

pub struct TrainControls;

pub(crate) fn is_driving() -> bool {
    DRIVING.get()
}

/// A carriage's controls held (`AbstractContraptionEntity.controllingPlayer`): by whom, whether
/// they face the train's back, what `control` keeps between ticks, and the ticks to the
/// holder's next HUD word (`hudPacketCooldown`).
#[derive(Clone, Copy, Debug)]
struct Controlling {
    dim: usize,
    at: Target,
    player: u128,
    inverted: bool,
    driving: Driving,
    hud: u8,
}

thread_local! {
    /// The client's hold on a carriage's controls, and whether it has one (the key hooks', the
    /// client tick's, the HUD's and the wheel's one test); its HUD (`TrainHUD`) and the HUD's
    /// prompt (`currentPrompt`, with `currentPromptShadow`).
    static DRIVER: RefCell<Driver> = RefCell::new(Driver::default());
    static DRIVING: Cell<bool> = const { Cell::new(false) };
    static HUD: RefCell<Hud> = RefCell::new(Hud::default());
    static PROMPT: RefCell<Option<(Text, bool)>> = const { RefCell::new(None) };
    /// The server's: clicks on carriages waiting for the level's tick (player, level, the
    /// block, a wrench in hand), every player's keys by level, and the controls held.
    static CLICKS: RefCell<Vec<(u128, usize, Target,bool)>> = const { RefCell::new(Vec::new()) };
    static INPUTS: RefCell<Vec<(usize, Inputs)>> = const { RefCell::new(Vec::new()) };
    static CONTROLLING: RefCell<Vec<Controlling>> = const { RefCell::new(Vec::new()) };
}

/// The players holding train `train`'s controls, in whichever level (`getControllingPlayer`).
pub(crate) fn drivers(train: u32) -> Vec<u128> {
    CONTROLLING.with_borrow(|c| {
        c.iter()
            .filter(|c| c.at.train == train)
            .map(|c| c.player)
            .collect()
    })
}

impl Subsystem for TrainControls {
    fn world_closed(&self) {
        CLICKS.with_borrow_mut(Vec::clear);
        INPUTS.with_borrow_mut(Vec::clear);
        CONTROLLING.with_borrow_mut(Vec::clear);
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == super::horn::CHANNEL {
            super::horn::from_client(host, player, data);
            return true;
        }
        if channel != tc::CHANNEL {
            return false;
        }
        net_from_client(host, player, data);
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel == super::horn::CHANNEL {
            super::horn::from_server(data);
            return true;
        }
        if channel != tc::CHANNEL {
            return false;
        }
        net_from_server(host, data);
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        client_tick(host);
        super::horn::client_tick(host);
    }

    fn client_reset(&self) {
        DRIVER.with_borrow_mut(|d| *d = Driver::default());
        DRIVING.set(false);
        HUD.with_borrow_mut(|h| *h = Hud::default());
        PROMPT.with_borrow_mut(|p| *p = None);
        super::horn::reset();
    }

    fn interaction_key(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        interaction(host, event)
    }

    fn movement_input_update(
        &self,
        _host: &dyn ClientHost,
        input: &mut crate::platform::MovementInput,
    ) {
        // Keep this tick's already sampled input from moving the player between clears.
        if !DRIVING.get() {
            return;
        }
        input.move_vector = [0.0, 0.0];
        let keys = &mut input.key_presses;
        keys.jump = false;
        keys.sneak = false;
        keys.forward = false;
        keys.backward = false;
        keys.left = false;
        keys.right = false;
    }

    fn mouse_scrolling(&self, _host: &mut dyn ClientHost, event: &mut MouseScrollingEvent) -> Flow {
        // `TrainHUD.onScroll`: while controlling, the wheel sets the train's throttle (a notch
        // is 1/18) and nothing else hears it.
        let steps = event.scroll[1] as f32;
        if !DRIVING.get() || steps == 0.0 {
            return Flow::Continue;
        }
        HUD.with_borrow_mut(|h| h.scroll(steps));
        Flow::Cancel
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        hud(host, event);
    }
}

// ---------------------------------------------------------------------------------------------
// Client

/// A component in colour `rgb`.
fn colored(text: impl Into<String>, rgb: u32) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(format!("#{:06X}", rgb & 0xFF_FF_FF));
    Text::literal(text).with_style(style)
}

/// `ContraptionHandlerClient.rightClickingOnContraptionsGetsHandledLocally`: a use click by a
/// player who isn't a spectator, along their look from their eyes (`getRayInputs`: the player's
/// eye position and rotation, not the camera's, so a third-person view clicks what the player
/// faces) as far as their reach or the block the crosshair is on, that hits a carriage's block
/// is the carriage's: it goes to the server and nothing else happens, without a swing. Nothing
/// is looked at without trains known.
fn interaction(host: &mut dyn ClientHost, event: &mut InteractionKeyMappingTriggeredEvent) -> Flow {
    if event.key != InteractionKey::Use
        || event.hand != Hand::Main
        || event.cancelled
        || !client::knows_trains()
    {
        return Flow::Continue;
    }
    let Some(player) = host.local_player() else {
        return Flow::Continue;
    };
    if player.is_spectator(&*host) == Some(true) {
        return Flow::Continue;
    }
    let body = player.entity();
    let (Some(eye), Some([yaw, pitch])) = (body.eye_position(&*host), body.rotation(&*host)) else {
        return Flow::Continue;
    };
    let look = look_from(yaw, pitch);
    let mut reach: f64 = if player.is_creative(&*host) == Some(true) {
        5.0
    } else {
        4.5
    };
    // `getRayInputs`: no further than what the crosshair is on, a block or an entity (a mob on
    // a carriage seat is clicked, not the seat).
    let point = match host.crosshair_target() {
        Some(CrosshairTarget::Block { hit, .. }) => Some(hit.point),
        // An entity under the crosshair (a conductor on a carriage seat) is what is clicked:
        // it stands before the carriage's blocks behind it.
        Some(CrosshairTarget::Entity { entity, .. }) if client::is_carrier(entity.id()) => None,
        Some(CrosshairTarget::Entity { .. }) => return Flow::Continue,
        _ => None,
    };
    if let Some(point) = point {
        let d: f64 = (0..3).map(|i| (point[i] - eye[i]).powi(2)).sum();
        reach = d.sqrt().min(reach);
    }
    let target = std::array::from_fn(|i| eye[i] + look[i] * reach);
    let Some((at, _)) = client::carriage_hit(&*host, eye, target) else {
        return Flow::Continue;
    };
    let wrench = holding_wrench(&*host, player);
    // Keep the carriage in front of the world even for an inert block. Don't
    // send a server click for plain chassis, decoration or bogeys without a wrench.
    if wrench || client::carriage_view(host, at).is_none_or(|(_, _, s)| interactive(host, s)) {
        let click = ToServer::Click { target: at, wrench };
        net::send_to_server(host, tc::CHANNEL, &click.encode());
    }
    event.cancelled = true;
    event.swing_hand = false;
    Flow::Cancel
}

fn interactive(host: &dyn Host, state: BlockState) -> bool {
    let Some(text) = host.block_state_string(state) else {
        return true;
    };
    let (name, _) = states::split(&text);
    let block = super::super::client_state(host, state).map(|(b, _)| b);
    let in_tag =
        |tag: &str| crate::glue::block_in_tag(host.tags(), state.block(), tag) == Some(true);
    if block == Some(Block::Controls)
        || create_engine::moving_use::interactor(name, block, in_tag).is_some()
        || crate::glue::contraptions::moving_seats::is_seat(host, state)
        || create_engine::mounted_menu::storage(name, in_tag).is_some()
    {
        return true;
    }
    // The client may not have received the server's block tags yet.
    name.ends_with("_door")
        || name.ends_with("_trapdoor")
        || name.ends_with("_fence_gate")
        || name.ends_with("_seat")
        || name.ends_with("shulker_box")
        || matches!(
            name,
            "minecraft:chest"
                | "minecraft:trapped_chest"
                | "minecraft:barrel"
                | "create:controls"
                | "create:contraption_controls"
                | "create:deployer"
                | "create:depot"
        )
}

pub(super) fn holding_wrench(host: &dyn Host, p: PlayerRef) -> bool {
    crate::glue::items::held(host, p, Hand::Main)
        .is_some_and(|s| s.item().name(host) == "create:wrench")
}

/// `getTraceTarget`'s direction: yaw and pitch in degrees to a unit vector.
fn look_from(yaw: f32, pitch: f32) -> [f64; 3] {
    let (yaw, pitch) = (f64::from(yaw).to_radians(), f64::from(pitch).to_radians());
    [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ]
}

fn send_server(host: &mut dyn ClientHost, packets: Vec<ToServer>) {
    for p in packets {
        net::send_to_server(host, tc::CHANNEL, &p.encode());
    }
}

/// The server's word: this player controls a carriage's controls now, or no more
/// (`ControlsStopControllingPacket`: the keys held are released to the server).
fn net_from_server(host: &mut dyn ClientHost, data: &[u8]) {
    let message = ToClient::decode(data);
    if matches!(message, Some(ToClient::Start(_) | ToClient::Stop)) {
        HUD.with_borrow_mut(|h| *h = Hud::default());
        PROMPT.with_borrow_mut(|p| *p = None);
    }
    let line = match &message {
        Some(ToClient::Prompt(p)) => prompt_text(&*host, p),
        _ => None,
    };
    if let Some(line) = line {
        PROMPT.with_borrow_mut(|c| *c = Some(line));
        HUD.with_borrow_mut(Hud::prompted);
    }
    let packets = DRIVER.with_borrow_mut(|d| match message {
        Some(ToClient::Start(at)) => {
            d.start(at);
            Vec::new()
        }
        Some(ToClient::Stop) => d.stop(),
        Some(ToClient::Hud { speed, throttle }) => {
            HUD.with_borrow_mut(|h| {
                h.speed = speed;
                h.throttle = th::throttle(throttle) as f32;
            });
            Vec::new()
        }
        Some(ToClient::Prompt(_)) | None => Vec::new(),
    });
    send_server(host, packets);
    let driving = DRIVER.with_borrow(|d| d.controls.is_some());
    if DRIVING.replace(driving) != driving {
        sync_movement_capture(host);
    }
}

/// A prompt as the HUD shows it (`TrainPromptPacket`'s component), with whether it has a
/// shadow (an approach's progress).
fn prompt_text(host: &dyn ClientHost, p: &Prompt) -> Option<(Text, bool)> {
    let station = |key: &str, name: &str| Text::translate(key, vec![colored(name, 0x70_46_30)]);
    Some(match p {
        Prompt::None | Prompt::Clear => return None,
        Prompt::Arrived(name) => (station("create.train.arrived_at", name), false),
        Prompt::Departing(name) => (station("create.train.departing_from", name), false),
        Prompt::Approach(name) => {
            // `Component.keybind("key.jump")`: the key the player bound.
            let key = crate::glue::keys::label(host, "key.jump")
                .unwrap_or_else(|| Text::translate("key.keyboard.space", Vec::new()));
            let line = Text::translate(
                "create.contraption.controls.approach_station",
                vec![key, Text::literal(name.as_str())],
            );
            (line, false)
        }
        Prompt::Progress(progress) => {
            let (mixed, rest) = tc::progress_colors(*progress);
            let gone = "|".repeat(usize::from(30 - (*progress).min(30)));
            let to_go = "|".repeat(usize::from((*progress).min(30)));
            (colored(gone, mixed).append(colored(to_go, rest)), true)
        }
    })
}

/// `ControlsHandler.tick`: the six keys held on the keyboard itself and escape, sent as Create
/// sends them. Nothing runs while not controlling.
fn client_tick(host: &mut dyn ClientHost) {
    if !DRIVING.get() {
        return;
    }
    if host.local_player().is_none() {
        DRIVER.with_borrow_mut(|d| *d = Driver::default());
        DRIVING.set(false);
        return;
    }
    if !host.playing() || host.is_key_down("key.keyboard.escape") {
        // With the world still open, release held train keys and stop on the server
        // before handing movement back to the game.
        let packets = DRIVER.with_borrow_mut(|d| d.tick(0, true));
        send_server(host, packets);
        DRIVING.set(false);
        sync_movement_capture(host);
        return;
    }
    let down = movement_buttons(host);
    let mut packets = DRIVER.with_borrow_mut(|d| d.tick(down, false));
    // `TrainHUD.tick`: the bars chase the train, the prompt lives 30 ticks, and a throttle set
    // by the wheel goes to the server until it agrees.
    let width = PROMPT.with_borrow(|p| {
        p.as_ref()
            .map(|(t, _)| host.text_width(t))
            .map(|w| w as f32)
    });
    let throttle = HUD.with_borrow_mut(|h| {
        let send = h.tick(width);
        if !h.prompt_alive() {
            PROMPT.with_borrow_mut(|p| *p = None);
        }
        send
    });
    if let (Some(steps), Some(target)) = (throttle, DRIVER.with_borrow(|d| d.controls)) {
        packets.push(ToServer::Throttle { target, steps });
    }
    let controls = DRIVER.with_borrow(|d| d.controls);
    if let Some(target) = controls {
        super::horn::driving_tick(host, target.train);
    }
    send_server(host, packets);
    DRIVING.set(controls.is_some());
    sync_movement_capture(host);
}

/// `TrainHUD.renderOverlay`, only while controlling: the speed and throttle bars over the
/// hotbar and the prompt box above them, from Create's `widgets` texture, at the latest tick's
/// values (no partial tick here), and the direction arrow over its plate.
fn hud(host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
    if !DRIVING.get() {
        return;
    }
    let draw = &mut *event.draw;
    let size = draw.size();
    let prompt = PROMPT.with_borrow(Clone::clone);
    let width = prompt
        .as_ref()
        .map(|(t, _)| host.text_width(t))
        .map(|w| w as f32);
    let drawn = HUD.with_borrow(|h| th::layout(h, size, 1.0, width));
    for (src, dst) in &drawn.parts {
        if !draw.sprite(th::TEXTURE, *src, *dst, None) {
            return;
        }
    }
    let driving = DRIVER.with_borrow(|d| d.controls.map(|at| (at, d.pressed)));
    if let Some((at, pressed)) = driving
        && let Some((yaw, heading, state)) = client::carriage_view(host, at)
        && let Some([player_yaw, _]) = host.local_player().and_then(|p| p.entity().rotation(host))
    {
        let angle = th::arrow_angle(player_yaw, yaw, inverted(host, state, heading), pressed);
        let (src, dst) = th::arrow(size, angle);
        draw.sprite(th::ARROW_TEXTURE, src, dst, None);
    }
    if let (Some([x, y]), Some((text, shadow))) = (drawn.text, prompt) {
        let _ = draw.draw_gui(&mut |canvas| {
            canvas.text(
                &text,
                [x as i32 as f32, y as i32 as f32],
                0xFF00_0000 | th::PROMPT_TEXT,
                shadow,
            )?;
            Ok(())
        });
    }
}

/// Whether the controls' block faces away from the way the train was assembled toward
/// (`control`'s `inverted`: its facing isn't the carriage's `getInitialOrientation`
/// counterclockwise, the assembly direction, which is opposite the train's heading).
fn inverted(host: &dyn Host, state: BlockState, heading: [i32; 2]) -> bool {
    let assembly = match [-heading[0], -heading[1]] {
        [1, _] => "east",
        [-1, _] => "west",
        [_, 1] => "south",
        _ => "north",
    };
    super::property(host, state, "facing").is_none_or(|f| f != assembly)
}

// ---------------------------------------------------------------------------------------------
// Server

/// A carriage's pose in level `dim` (`Carriage`'s entity there): its frame, from the train on
/// the graph; none while it is not in `dim`.
fn frame(dim: usize, train: u32, car: u16) -> Option<Frame> {
    with_world(|w| {
        let r = &w.railway;
        let t = r.trains.iter().find(|t| t.id == train && t.train.bound)?;
        let (pivot, front) = t
            .train
            .level_pose(&r.net.graph, usize::from(car), dim, t.heading)?;
        Some(Frame::new(pivot, front, t.heading))
    })
    .flatten()
}

/// The state of a carriage's block, and the carriage's size along x and up
/// (`getBoundingBox`'s widest sides, for the click's reach).
fn carriage_block(at: Target) -> Option<(u32, f64)> {
    with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.id == at.train)?;
        let car = t.cars.get(usize::from(at.car))?;
        let state = car.iter().find(|(o, _)| *o == at.local)?.1;
        let size = |k: usize| {
            let (lo, hi) = car.iter().fold((i32::MAX, i32::MIN), |(lo, hi), (o, _)| {
                (lo.min(o[k]), hi.max(o[k]))
            });
            f64::from(hi - lo + 1)
        };
        Some((state, size(0).max(size(2)).max(size(1))))
    })
    .flatten()
}

/// A server player: their level's index, where they stand, and whether they are a spectator
/// or in creative.
fn server_player(host: &dyn ServerHost, uuid: u128) -> Option<(usize, [f64; 3], bool, bool)> {
    let p = host.player(uuid)?;
    let dimension = p.level(host)?.dimension().id(host).map(str::to_owned)?;
    let dim = super::super::world::level_index(&dimension)?;
    let at = p.entity().position(host)?;
    let (spectator, creative) = super::player_mode(host, p);
    Some((dim, at, spectator, creative))
}

/// Their eyes (`getEyePosition`) and reach (`blockInteractionRange`).
fn eye_and_reach(at: [f64; 3], creative: bool) -> ([f64; 3], f64) {
    (
        [at[0], at[1] + 1.62, at[2]],
        if creative { 5.0 } else { 4.5 },
    )
}

/// A player's message: a click on a carriage waits for the level's tick; keys go to the
/// player's controls (`ControlsInputPacket.handle`: a spectator presses nothing; the controls
/// within 16 past their reach), or let them go.
fn net_from_client(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(message) = ToServer::decode(data) else {
        return;
    };
    let uuid = player.uuid();
    let Some((dim, at, spectator, creative)) = server_player(&*host, uuid) else {
        return;
    };
    match message {
        ToServer::Click { target, wrench } => {
            if spectator {
                return;
            }
            CLICKS.with_borrow_mut(|c| c.push((uuid, dim, target, wrench)));
        }
        ToServer::Input { target, stop, .. } if stop => stop_controlling(host, target),
        // `TrainHUDUpdatePacket.Serverbound.handle`: the train's throttle.
        ToServer::Throttle { target, steps } => {
            with_world(|w| {
                let r = &mut w.railway;
                if let Some(t) = r.trains.iter_mut().find(|t| t.id == target.train) {
                    t.train.throttle = th::throttle(steps);
                }
            });
        }
        ToServer::Input {
            target,
            keys,
            press,
            ..
        } => {
            if spectator && press {
                return;
            }
            let (eye, reach) = eye_and_reach(at, creative);
            let Some(f) = frame(dim, target.train, target.car) else {
                // No such carriage here (`ControlsHandler.tick`: its entity `isRemoved`): the
                // player lets go, rather than holding controls whose keys go nowhere.
                let held = CONTROLLING.with_borrow(|c| {
                    c.iter().any(|c| {
                        c.at.train == target.train && c.at.car == target.car && c.player == uuid
                    })
                });
                stop_controlling(host, target);
                if !held {
                    send_client(host, uuid, ToClient::Stop);
                }
                return;
            };
            if !f.within(target.local, eye, reach, tc::INPUT_RANGE) {
                return;
            }
            INPUTS.with_borrow_mut(|all| {
                let i = match all.iter().position(|(d, _)| *d == dim) {
                    Some(i) => i,
                    None => {
                        all.push((dim, Inputs::default()));
                        all.len() - 1
                    }
                };
                all[i].1.receive(uuid, target, keys, press);
            });
        }
    }
}

fn send_client(host: &mut dyn ServerHost, player: u128, m: ToClient) {
    if let Some(p) = host.player(player) {
        net::send_to_player(host, p, tc::CHANNEL, &m.encode());
    }
}

/// `AbstractContraptionEntity.stopControlling`: the carriage's controlling player is told
/// (`ControlsStopControllingPacket`) and it has none.
fn stop_controlling(host: &mut dyn ServerHost, at: Target) {
    let gone = CONTROLLING.with_borrow_mut(|c| {
        let i = c
            .iter()
            .position(|c| c.at.train == at.train && c.at.car == at.car)?;
        Some(c.remove(i).player)
    });
    if let Some(player) = gone {
        send_client(host, player, ToClient::Stop);
        if let Some(p) = host.player(player) {
            let line = Text::translate("create.contraption.controls.stop_controlling", Vec::new());
            super::action_bar(host, p, line);
        }
    }
}

/// The state numbered `id`, as a host's handle.
fn state(id: u32) -> Option<BlockState> {
    super::car_state(id)
}

/// `ControlsInteractionBehaviour.handlePlayerInteraction`: not with a wrench; whoever holds
/// the carriage's controls lets go (a second click of the same player only does that); else
/// the player takes them (`startControlling`: not a spectator, the train on the graph) and is
/// told.
fn use_controls(
    host: &mut dyn ServerHost,
    dim: usize,
    player: u128,
    spectator: bool,
    at: Target,
    id: u32,
) {
    let holder = CONTROLLING.with_borrow(|c| {
        c.iter()
            .find(|c| c.at.train == at.train && c.at.car == at.car)
            .map(|c| c.player)
    });
    if let Some(holder) = holder {
        stop_controlling(host, at);
        if holder == player {
            return;
        }
    }
    if spectator {
        return;
    }
    let Some(heading) = with_world(|w| {
        let r = &mut w.railway;
        let heading = r.trains.iter().find(|t| t.id == at.train)?.heading;
        r.start_controlling(at.train).then_some(heading)
    })
    .flatten() else {
        return;
    };
    let inverted = state(id).is_some_and(|s| inverted(&*host, s, heading));
    CONTROLLING.with_borrow_mut(|c| {
        c.push(Controlling {
            dim,
            at,
            player,
            inverted,
            driving: Driving::default(),
            hud: 0,
        })
    });
    send_client(host, player, ToClient::Start(at));
    if let Some(p) = host.player(player) {
        let name = Text::translate("create.train.unnamed", Vec::new());
        let line = Text::translate("create.contraption.controls.start_controlling", vec![name]);
        super::action_bar(host, p, line);
    }
}

/// `ContraptionInteractionPacket.handle`: the clicking player within their reach, 10 and the
/// carriage's widest side of it (Create takes 3 off without a line of sight; not here), then
/// the carriage's block: its controls (not with a wrench), else a seat to sit on, else carried
/// storage to open (`handlePlayerStorageInteraction`).
fn click(lv: &mut ServerLevel<'_>, player: u128, at: Target, predicted_wrench: bool) {
    let (host, dim) = (&mut *lv.host, lv.dim);
    let Some((player_dim, pos, spectator, creative)) = server_player(&*host, player) else {
        return;
    };
    let (Some((id, size)), Some(f)) = (carriage_block(at), frame(dim, at.train, at.car)) else {
        return;
    };
    let reach = eye_and_reach(pos, creative).1 + 10.0 + size;
    let d2: f64 = (0..3).map(|i| (f.pivot[i] - pos[i]).powi(2)).sum();
    if player_dim != dim || d2 > reach * reach {
        return;
    }
    if spectator {
        return;
    }
    let Some(p) = host.player(player) else { return };
    let world = f.to_world(at.local.map(|n| f64::from(n) + 0.5));
    let (eye, range) = eye_and_reach(pos, creative);
    if (0..3).map(|i| (world[i] - eye[i]).powi(2)).sum::<f64>() > (range + 2.0).powi(2) {
        return;
    }
    // The packet's prediction may be stale after switching slots.
    let actual = holding_wrench(&*host, p);
    if predicted_wrench != actual {
        return;
    }
    if actual {
        super::relocate::wrenched(host, dim, p, at.train, f.pivot);
        return;
    }
    let car = usize::from(at.car);
    let block = state(id).map(|s| s.block());
    if block == Some(states::key(Block::Depot)) {
        if crate::glue::contraptions::actors::interact_depot(
            lv,
            p,
            super::cargo::key(at.train, car),
            at.local,
        ) {
            super::railway_data::mark_unsaved();
            super::structure_renderer::refresh_actors(at.train, car);
            let (sound, volume, pitch) = create_engine::moving_use::DEPOT_PLOP;
            let _ = lv.level.play_sound(
                lv.host,
                sound,
                world,
                crate::platform::SoundSource::Blocks,
                volume,
                pitch,
                None,
            );
            if let Some(l) = lv.host.living(p.entity()) {
                let _ = l.swing(lv.host, Hand::Main, true);
            }
        }
        return;
    }
    if block == Some(states::key(Block::ContraptionControls))
        || block == Some(states::key(Block::Deployer))
    {
        let handled = if block == Some(states::key(Block::ContraptionControls)) {
            super::actors::switch_controls(
                lv,
                Some(p),
                at.train,
                car,
                at.local,
                world.map(|n| n.floor() as i32),
            )
        } else {
            crate::glue::contraptions::actors::interact_deployer(
                lv,
                p,
                super::cargo::key(at.train, car),
                at.local,
            )
        };
        if handled {
            super::structure_renderer::refresh_actors(at.train, car);
            if let Some(l) = lv.host.living(p.entity()) {
                let _ = l.swing(&mut *lv.host, Hand::Main, true);
            }
        }
        return;
    }
    if block == Some(states::key(Block::Controls)) {
        use_controls(host, dim, player, spectator, at, id);
        return;
    }
    // `handlePlayerInteraction`'s seat: the player sits on it (not a spectator).
    if state(id).is_some_and(|s| super::riding::is_seat(&*host, s)) {
        super::riding::sit(host, dim, player, at);
        return;
    }
    interact_block(lv, player, at, world);
}

/// Dispatch interactions in carriage-local coordinates.
fn interact_block(lv: &mut ServerLevel<'_>, player: u128, at: Target, world: [f64; 3]) {
    use crate::glue::contraptions::colliders::{self, Owner};
    let (Some(p), Some(blocks)) = (
        lv.host.player(player),
        super::carriage_blocks(at.train, usize::from(at.car)),
    ) else {
        return;
    };

    let blocks: Vec<([i32; 3], BlockState)> = blocks
        .into_iter()
        .filter_map(|(o, s)| Some((o, super::car_state(s)?)))
        .collect();
    let owner = Owner::Carriage(at.train, usize::from(at.car));
    if (super::doors::interact(lv, at, &blocks, world)
        || colliders::carrier(lv.dim, owner).is_some_and(|carrier| {
            crate::glue::contraptions::open_carried(lv, p, owner, carrier, at.local, &blocks)
        }))
        && let Some(l) = lv.host.living(p.entity())
    {
        let _ = l.swing(&mut *lv.host, Hand::Main, true);
    }
}

/// What the train tells its driver: the HUD's prompt (`TrainPromptPacket`), or the approach
/// prompt taken away from the action bar (`cleanUpApproachStationMessage`).
fn prompt(host: &mut dyn ServerHost, player: u128, p: Prompt) {
    match p {
        Prompt::None => {}
        Prompt::Clear => {
            if let Some(pl) = host.player(player) {
                super::action_bar(host, pl, Text::literal(""));
            }
        }
        p => send_client(host, player, ToClient::Prompt(p)),
    }
}

/// `CarriageContraptionEntity.control`'s `TrainHUDUpdatePacket.Clientbound`: every 5 ticks,
/// each player holding a carriage's controls is told its train's speed (as a share of its top
/// speed by hand, the powered one while it has fuel: Create's packet carries `fuelTicks` for the
/// client's `maxSpeed`) and throttle. Create sends it while keys are held, its clients running the
/// trains between; here it goes while the controls are held. Nothing without controls held.
pub fn after_trains(lv: &mut ServerLevel<'_>) {
    if CONTROLLING.with_borrow(Vec::is_empty) {
        return;
    }
    let dim = lv.dim;
    let due: Vec<(u128, u32)> = CONTROLLING.with_borrow_mut(|c| {
        c.iter_mut()
            .filter(|c| c.dim == dim)
            .filter_map(|c| {
                if c.hud > 0 {
                    c.hud -= 1;
                    return None;
                }
                c.hud = th::PACKET_COOLDOWN;
                Some((c.player, c.at.train))
            })
            .collect()
    });
    for (player, train) in due {
        let Some((speed, throttle)) = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            // A train out of required fuel has a top speed of 0: its bar is a share of its last
            // fuel's.
            let speeds = &w.railway.speeds;
            let fuelled = speeds.tier(t.train.fuel_tier).top_speed / 20.0;
            let top = t.train.max_speed(speeds).max(fuelled).max(1e-6)
                * create_engine::trains::MANUAL_SPEED;
            let speed = (t.train.speed.abs() / top) as f32;
            Some((speed, th::steps(t.train.throttle as f32)))
        })
        .flatten() else {
            continue;
        };
        send_client(lv.host, player, ToClient::Hud { speed, throttle });
    }
}

/// Before the trains move in a server level's tick: the clicks on carriages, then
/// `ControlsServerHandler.tick`: each player's keys count down; a player gone lets go; else
/// the train is driven by the keys still held (`control`), and the controls are let go when it
/// says so (a spectator, out of reach (8 past theirs), sneak held, the train gone); keys all
/// released end the word, and the train runs on by itself. Nothing without clicks or keys.
pub fn before_trains(lv: &mut ServerLevel<'_>) {
    if CLICKS.with_borrow(Vec::is_empty) && INPUTS.with_borrow(Vec::is_empty) {
        return;
    }
    let dim = lv.dim;
    let clicks: Vec<(u128, usize, Target, bool)> = CLICKS.with_borrow_mut(|c| {
        let (here, rest) = std::mem::take(c).into_iter().partition(|c| c.1 == dim);
        *c = rest;
        here
    });
    for (player, _, at, wrench) in clicks {
        click(lv, player, at, wrench);
    }
    let Some(mut inputs) = INPUTS.with_borrow_mut(|all| {
        let i = all.iter().position(|(d, _)| *d == dim)?;
        Some(all.swap_remove(i).1)
    }) else {
        return;
    };
    inputs.count_down();
    let mut let_go = Vec::new();
    for (player, ctx) in &inputs.players {
        let at = ctx.controls;
        let Some((_, pos, spectator, creative)) =
            server_player(&*lv.host, *player).filter(|p| p.0 == dim)
        else {
            stop_controlling(lv.host, at);
            let_go.push(*player);
            continue;
        };
        let held = ctx.held();
        let (eye, reach) = eye_and_reach(pos, creative);
        let in_reach = frame(dim, at.train, at.car)
            .is_some_and(|f| f.within(at.local, eye, reach, tc::CONTROL_RANGE));
        // Its facing and what `control` kept: the holder's, else read again (Create drives by
        // keys that outlive the hold, from the block's state each tick).
        let kept = CONTROLLING.with_borrow(|c| {
            c.iter()
                .find(|c| c.at == at)
                .map(|c| (c.inverted, c.driving))
        });
        let (inverted, mut driving) = match kept {
            Some(k) => k,
            None => {
                let heading = with_world(|w| {
                    let r = &w.railway;
                    r.trains
                        .iter()
                        .find(|t| t.id == at.train)
                        .map(|t| t.heading)
                })
                .flatten();
                let facing = carriage_block(at)
                    .zip(heading)
                    .and_then(|((id, _), h)| Some(inverted(&*lv.host, state(id)?, h)))
                    .unwrap_or(false);
                (facing, Driving::default())
            }
        };
        let result = if spectator || !in_reach || held & (1 << tc::SNEAK) != 0 {
            None
        } else {
            with_world(|w| w.railway.control(at.train, held, inverted, &mut driving)).flatten()
        };
        CONTROLLING.with_borrow_mut(|c| {
            if let Some(c) = c.iter_mut().find(|c| c.at == at) {
                c.driving = driving;
            }
        });
        match result {
            Some(p) => prompt(lv.host, *player, p),
            None => stop_controlling(lv.host, at),
        }
    }
    inputs.players.retain(|(p, _)| !let_go.contains(p));
    let before: Vec<u32> = inputs
        .players
        .iter()
        .map(|(_, c)| c.controls.train)
        .collect();
    inputs.drop_released();
    for train in before {
        if !inputs
            .players
            .iter()
            .any(|(_, c)| c.controls.train == train)
        {
            with_world(|w| w.railway.release(train));
        }
    }
    if !inputs.is_empty() {
        INPUTS.with_borrow_mut(|all| all.push((dim, inputs)));
    }
}

/// The controls this client holds on carriage `car` of train `train`
/// (`ControlsHandler.getControlsPos`): their block in the carriage and the keys held
/// (`currentlyPressed`, a bit per control).
pub fn driving(train: u32, car: usize) -> Option<([i32; 3], u8)> {
    DRIVER.with_borrow(|d| {
        let t = d
            .controls
            .filter(|t| t.train == train && usize::from(t.car) == car)?;
        Some((t.local, d.pressed))
    })
}

/// `ControlsMovementBehaviour.stopMoving`: train `train` was taken apart; its controls are let
/// go.
pub fn disassembled(lv: &mut ServerLevel<'_>, train: u32) {
    let held: Vec<Target> = CONTROLLING.with_borrow(|c| {
        c.iter()
            .filter(|c| c.at.train == train)
            .map(|c| c.at)
            .collect()
    });
    for at in held {
        stop_controlling(lv.host, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::__private::game::{BackendRefOf, ClientBackendMutRefOf};
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::wire::Reader;
    use crate::platform::{
        BackendRef, ClientBackendMutRef, ClientModifiers, MappingError, ModKeyMappingRef,
        ModKeyRefusal, PayloadAccepted, PayloadBytes, PayloadId, PayloadSendError, Text,
        VanillaKeyMappingRef,
    };

    const NAMES: [&str; 6] = [
        "key.forward",
        "key.back",
        "key.left",
        "key.right",
        "key.jump",
        "key.sneak",
    ];

    fn name(mapping: VanillaKeyMappingRef) -> &'static str {
        NAMES[crate::platform::__private::vanilla_key_mapping_parts(mapping).1]
    }

    const TARGET: Target = Target {
        train: 1,
        car: 2,
        local: [0, 1, 0],
    };

    #[derive(Debug, PartialEq, Eq)]
    enum Effect {
        Packet(ToServer),
        Mapping(String, bool),
    }

    #[derive(Default)]
    struct Client {
        player: Option<PlayerRef>,
        playing: bool,
        effects: Vec<Effect>,
    }

    crate::platform::__mod_api_impl_host_areas!(Client);
    crate::platform::__mod_api_impl_client_host_areas!(
        Client,
        except(client_input, menus, payloads)
    );
    crate::platform::__mod_api_impl_backend_areas!(Client, except(client_input));
    crate::platform::__mod_api_impl_client_backend_mut_areas!(Client, except(client_input));
    impl Host for Client {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl ClientHost for Client {
        fn client_backend_mut(&mut self) -> Option<ClientBackendMutRef<'_>> {
            Some(ClientBackendMutRef::of(self))
        }
    }
    impl crate::platform::Backend for Client {}
    impl crate::platform::ClientBackendMut for Client {}
    impl ClientInputClientBackend for Client {
        fn vanilla_key_mapping_binding(
            &self,
            _: VanillaKeyMappingRef,
        ) -> Result<&str, MappingError> {
            Err(MappingError::Unavailable)
        }
        fn vanilla_key_mapping_is_down(
            &self,
            _: VanillaKeyMappingRef,
        ) -> Result<bool, MappingError> {
            Err(MappingError::Unavailable)
        }
        fn vanilla_key_mapping_physical_down(
            &self,
            mapping: VanillaKeyMappingRef,
        ) -> Result<bool, MappingError> {
            Ok(matches!(name(mapping), "key.forward" | "key.sneak"))
        }
        fn vanilla_key_mapping_translated_key_message(
            &self,
            _: VanillaKeyMappingRef,
        ) -> Result<Text, MappingError> {
            Err(MappingError::Unavailable)
        }
        fn mod_key_mapping_binding(
            &self,
            _: ModKeyMappingRef,
        ) -> Result<(&str, ClientModifiers), ModKeyRefusal> {
            Err(ModKeyRefusal::Unavailable)
        }
        fn mod_key_mapping_is_down(&self, _: ModKeyMappingRef) -> Result<bool, ModKeyRefusal> {
            Err(ModKeyRefusal::Unavailable)
        }
        fn mod_key_mapping_translated_key_message(
            &self,
            _: ModKeyMappingRef,
        ) -> Result<Text, MappingError> {
            Err(MappingError::Unavailable)
        }
    }
    impl ClientInputClientBackendMut for Client {
        fn vanilla_key_mapping_set_down(
            &mut self,
            mapping: VanillaKeyMappingRef,
            down: bool,
        ) -> Result<(), MappingError> {
            self.effects
                .push(Effect::Mapping(name(mapping).to_owned(), down));
            Ok(())
        }
        fn vanilla_key_mapping_click(
            &mut self,
            _: VanillaKeyMappingRef,
        ) -> Result<(), MappingError> {
            Err(MappingError::Unavailable)
        }
    }
    impl MenusClientHost for Client {
        fn local_player(&self) -> Option<PlayerRef> {
            self.player
        }
    }
    impl ClientInputClientHost for Client {
        fn playing(&self) -> bool {
            self.playing
        }
        fn vanilla_key_mapping(&self, key: &str) -> Result<VanillaKeyMappingRef, MappingError> {
            let slot = NAMES
                .iter()
                .position(|n| *n == key)
                .ok_or(MappingError::Unknown {
                    key: key.to_owned(),
                })?;
            Ok(crate::platform::__private::vanilla_key_mapping_ref(
                std::num::NonZeroU64::MIN,
                slot,
            ))
        }
    }
    impl PayloadsClientHost for Client {
        fn send_payload_to_server(
            &mut self,
            id: &PayloadId,
            bytes: PayloadBytes,
        ) -> Result<PayloadAccepted, PayloadSendError> {
            assert_eq!(id.0, net::PAYLOAD);
            let mut reader = Reader::new(&bytes.0);
            assert_eq!(reader.take::<String>().unwrap(), tc::CHANNEL);
            let len = reader.take_len(1).unwrap();
            let packet = ToServer::decode(reader.take_bytes(len).unwrap()).unwrap();
            assert!(reader.rest().is_empty());
            self.effects.push(Effect::Packet(packet));
            Ok(PayloadAccepted::Queued)
        }
    }

    #[test]
    fn a_train_captures_a_movement_press_but_allows_release() {
        let mut host = Client::default();
        net_from_server(&mut host, &ToClient::Start(TARGET).encode());
        assert!(crate::glue::contraptions::controller::captures(
            "key.forward",
            true
        ));
        assert!(!crate::glue::contraptions::controller::captures(
            "key.forward",
            false
        ));
        TrainControls.client_reset();
    }

    /// RAIL-BUGS-02: the game forgets the physical press of a key whose press the capture
    /// cancels, so W pressed while holding the controls never reached the train (the wheel's
    /// throttle still did). The press is kept until its release or the end of driving.
    #[test]
    fn a_movement_press_taken_while_driving_drives_the_train_until_let_go() {
        use crate::glue::contraptions::controller as c;
        let mut host = Client::default();
        net_from_server(&mut host, &ToClient::Start(TARGET).encode());
        // The fake's keyboard holds forward and sneak; back is pressed while driving.
        c::note_captured_press("key.back", true);
        assert!(c::captures("key.back", true));
        assert_eq!(c::movement_buttons(&host), 0b10_0011);
        c::note_captured_press("key.back", false);
        assert_eq!(c::movement_buttons(&host), 0b10_0001);
        // Held when driving ends: forgotten, so it doesn't drive a later train.
        c::note_captured_press("key.left", true);
        assert_eq!(c::movement_buttons(&host) & 0b100, 0b100);
        TrainControls.client_reset();
        c::sync_movement_capture(&mut host);
        assert_eq!(c::movement_buttons(&host), 0b10_0001);
        // Not driving: a press isn't the train's.
        c::note_captured_press("key.left", true);
        assert_eq!(c::movement_buttons(&host), 0b10_0001);
    }

    #[test]
    fn opening_a_screen_releases_then_stops_before_restoring_input_but_logout_is_silent() {
        let mut fixture = FakeHost::new();
        fixture.join(1, 1);
        let player = fixture.player(1).unwrap();
        for keep_player in [true, false] {
            let mut host = Client {
                player: keep_player.then_some(player),
                ..Client::default()
            };
            net_from_server(&mut host, &ToClient::Start(TARGET).encode());
            DRIVER.with_borrow_mut(|d| d.pressed = 1);
            host.effects.clear();
            client_tick(&mut host);
            assert!(!is_driving());
            assert!(DRIVER.with_borrow(|d| d.controls.is_none()));
            if keep_player {
                let (packets, restored) = host.effects.split_at(2);
                assert_eq!(
                    packets,
                    [
                        Effect::Packet(ToServer::Input {
                            target: TARGET,
                            keys: 1,
                            press: false,
                            stop: false
                        }),
                        Effect::Packet(ToServer::Input {
                            target: TARGET,
                            keys: 0,
                            press: false,
                            stop: true
                        }),
                    ]
                );
                let expected = [
                    ("key.forward", true),
                    ("key.back", false),
                    ("key.left", false),
                    ("key.right", false),
                    ("key.jump", false),
                    ("key.sneak", true),
                ];
                assert_eq!(restored.len(), expected.len());
                for (key, down) in expected {
                    assert!(
                        restored.contains(&Effect::Mapping(key.into(), down)),
                        "expected {key}={down} in {restored:?}",
                    );
                }
            } else {
                assert!(host.effects.is_empty());
            }
        }
    }

    /// A click looks where the player faces (`getTraceTarget`): yaw 0 is south (+z), 90 west
    /// (-x), pitch 90 straight down.
    #[test]
    fn mounted_depot_returns_the_stack_once() {
        use crate::glue::contraptions::actors::interact_depot;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::trains::controls::tests::mounted_depot_returns_the_stack_once",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                s.join(1);
                s.standing.push((1, [0.; 3]));
                let p = s.player(1).unwrap();
                let item = s
                    .item_key(&crate::platform::Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                s.fake
                    .join(1, 100)
                    .slots
                    .insert(0, crate::platform::ItemStack::new(item, 3).unwrap());
                let key = super::super::cargo::key(11, 0);
                assert!(interact_depot(
                    &mut TestServer::level(&mut s),
                    p,
                    key,
                    [0; 3]
                ));
                assert!(s.fake.join(1, 100).main_hand().is_none());
                assert!(!interact_depot(
                    &mut TestServer::level(&mut s),
                    p,
                    key,
                    [1, 0, 0]
                ));
                assert!(interact_depot(
                    &mut TestServer::level(&mut s),
                    p,
                    key,
                    [0; 3]
                ));
                assert_eq!(s.fake.join(1, 100).main_hand().unwrap().count(), 3);
            },
        );
    }

    #[test]
    fn carriage_client_filters_only_plain_blocks() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::trains::controls::tests::carriage_client_filters_only_plain_blocks",
            || {
                let (s, _) = TestServer::with_carts(&[], |_| {});
                assert!(!interactive(&s, s.state("minecraft:stone")));
                assert!(interactive(&s, s.state("minecraft:chest")));
                assert!(interactive(
                    &s,
                    s.state("minecraft:oak_door[half=upper,open=false]")
                ));
            },
        );
    }

    #[test]
    fn relocation_uses_actual_hand_with_gaps_in_hotbar() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::trains::controls::tests::relocation_uses_actual_hand_with_gaps_in_hotbar",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                s.join(1);
                s.standing.push((1, [0.; 3]));
                let p = s.player(1).unwrap();
                let key = s
                    .item_key(&crate::platform::Identifier::parse("create:wrench").unwrap())
                    .unwrap();
                s.fake
                    .join(1, 100)
                    .slots
                    .insert(7, crate::platform::ItemStack::new(key, 1).unwrap());
                assert!(!holding_wrench(&s, p));
                s.fake.join(1, 100).selected_slot = 7;
                assert!(holding_wrench(&s, p));
                s.fake.join(1, 100).selected_slot = 2;
                assert!(!holding_wrench(&s, p));
            },
        );
    }

    #[test]
    fn a_click_looks_where_the_player_faces() {
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9);
        assert!(near(look_from(0.0, 0.0), [0.0, 0.0, 1.0]));
        assert!(near(look_from(90.0, 0.0), [-1.0, 0.0, 0.0]));
        assert!(near(look_from(180.0, 0.0), [0.0, 0.0, -1.0]));
        assert!(near(look_from(0.0, 90.0), [0.0, -1.0, 0.0]));
    }
}

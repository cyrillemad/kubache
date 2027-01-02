//! Connectionless test players. Decisions run once before each budgeted world tick.
use crate::game::ServerGame;
use mod_api::{ActionOutcome, PlayerAction, PlayerInput, PlayerRef};
use serde::Deserialize;
use serde_json::{Value, json};
use sunrise_core::geometry::Vec3;
use sunrise_gameplay_common::game::native_entity_refs_common::NativeEntityRefsCommonGameExt1 as _;

type Pos = [f64; 3];

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Idle,
    Hunt,
    Flee,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Command {
    Spawn {
        name: String,
        pos: Pos,
    },
    Order {
        name: String,
        mode: Mode,
        target: String,
    },
    Remove {
        name: String,
    },
    List,
    Summon {
        kind: String,
        pos: Pos,
        stationary: bool,
    },
}

#[derive(Default)]
pub(super) struct Roster {
    players: Vec<Bot>,
    sequence: u64,
}

struct Bot {
    name: String,
    player: PlayerRef,
    conn: u32,
    mode: Mode,
    kind: String,
    state: &'static str,
    target: Option<u32>,
    hits: u64,
    kills: u64,
    blocked: bool,
}

fn open(game: &ServerGame<'_>, pos: Pos) -> bool {
    let [x, y, z] = pos.map(|p| p.floor() as i32);
    let world = &game.common.world;
    game.clone_writable([x, y, z])
        && y + 1 < world.shape.max_y()
        && world.is_air(world.block(x, y, z))
        && world.is_air(world.block(x, y + 1, z))
}

fn valid_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b":_./-".contains(&c))
}

impl Roster {
    pub(super) fn execute(&mut self, game: &mut ServerGame<'_>, command: Command) -> Value {
        let tick = game.common.world.game_time;
        match command {
            Command::Summon {
                kind,
                pos: [x, y, z],
                stationary,
            } => {
                if !valid_kind(&kind) || !open(game, [x, y, z]) {
                    return json!({"error":"invalid mob or position"});
                }
                let nbt = if stationary {
                    " {NoAI:1b,PersistenceRequired:1b}"
                } else {
                    ""
                };
                let result =
                    game.native_run_command_with_output(&format!("summon {kind} {x} {y} {z}{nbt}"));
                if !result.success {
                    return json!({"error":"summon failed","feedback":result.feedback});
                }
            }
            Command::Spawn { name, pos } => {
                if !open(game, pos) || self.players.iter().any(|b| b.name == name) {
                    return json!({"error":"occupied, unloaded or duplicate bot"});
                }
                let Some(level) = game.level(game.common.dim.id()) else {
                    return json!({"error":"no level"});
                };
                self.sequence += 1;
                let uuid = (0x4b55424143484500_u128 << 64) | u128::from(self.sequence);
                let Some(player) = game.fake_player(level, uuid, &name) else {
                    return json!({"error":"cannot create player"});
                };
                let hub = &mut game.server.lan.as_mut().unwrap().hub;
                let conn = hub.guests.iter().find(|g| g.uuid == uuid).unwrap().conn;
                hub.update_guest(conn, |g| {
                    g.accept_move(pos);
                    g.game_mode = 0;
                    g.abilities.update_for_mode(0);
                    g.on_ground = false;
                    if let Some(body) = g.motion.as_mut() {
                        body.position = Vec3::new(pos[0], pos[1], pos[2]);
                    }
                });
                self.players.push(Bot {
                    name,
                    player,
                    conn,
                    mode: Mode::Idle,
                    kind: String::new(),
                    state: "idle",
                    target: None,
                    hits: 0,
                    kills: 0,
                    blocked: false,
                });
            }
            Command::Order { name, mode, target } => {
                let Some(bot) = self.players.iter_mut().find(|b| b.name == name) else {
                    return json!({"error":"unknown bot"});
                };
                if !matches!(mode, Mode::Idle) && !valid_kind(&target) {
                    return json!({"error":"invalid mob kind"});
                }
                bot.mode = mode;
                bot.kind = target;
                bot.target = None;
                bot.state = "ordered";
            }
            Command::Remove { name } => {
                let Some(i) = self.players.iter().position(|b| b.name == name) else {
                    return json!({"error":"unknown bot"});
                };
                if !game.player_remove_fake(self.players[i].player) {
                    return json!({"error":"cannot remove player"});
                }
                self.players.remove(i);
            }
            Command::List => {}
        }
        let players: Vec<_> = self.players.iter().map(|bot| bot.snapshot(game)).collect();
        json!({"tick":tick,"players":players})
    }

    pub(super) fn tick(&mut self, game: &mut ServerGame<'_>) {
        for bot in &mut self.players {
            if bot.tick(game).is_none() {
                bot.state = "unavailable";
            }
        }
    }
}

impl Bot {
    fn snapshot(&self, game: &ServerGame<'_>) -> Value {
        let guest = game
            .server
            .lan
            .as_ref()
            .and_then(|h| h.hub.guest(self.conn));
        let hp = self.target.and_then(|id| {
            game.common
                .entities
                .mobs
                .iter()
                .find(|m| m.core.id == id)
                .map(|m| m.health)
        });
        json!({
            "name": self.name, "state": self.state,
            "pos": guest.map(|g| g.position), "health": guest.map(|g| g.health),
            "target": self.target, "target_health": hp,
            "hits": self.hits, "kills": self.kills
        })
    }

    fn tick(&mut self, game: &mut ServerGame<'_>) -> Option<()> {
        let level = game.level(game.common.dim.id())?;
        let host = game.server.lan.as_mut()?;
        let g = host.hub.guest(self.conn)?;
        if !g.is_fake()
            || g.uuid != self.player.uuid()
            || g.dead
            || g.dimension != game.common.dim.id()
        {
            return None;
        }
        let [x, y, z] = g.position;
        let mut input = PlayerInput::default();
        input.yaw = g.yaw;
        // Connectionless guests are skipped by the online player tick.
        let play = host.play.get_mut(&self.conn)?;
        play.attack_ticks = play.attack_ticks.saturating_add(1);
        let mut attack = None;
        self.target = None;
        self.state = "idle";
        if !matches!(self.mode, Mode::Idle) {
            self.state = "searching";
            let nearest = game
                .common
                .entities
                .mobs
                .iter()
                .filter_map(|m| {
                    if m.removed
                        || m.health <= 0.0
                        || m.kind.id.trim_start_matches("minecraft:")
                            != self.kind.trim_start_matches("minecraft:")
                    {
                        return None;
                    }
                    let p = m.core.position;
                    let ds = (p.x - x).powi(2) + (p.y - y).powi(2) + (p.z - z).powi(2);
                    (ds <= 256.0
                        && game
                            .common
                            .world
                            .loaded(p.x.floor() as i32, p.z.floor() as i32))
                    .then_some((ds, m.core.id, p))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            if let Some((ds, id, p)) = nearest {
                self.target = Some(id);
                let flee = matches!(self.mode, Mode::Flee);
                let yaw = (x - p.x).atan2(p.z - z).to_degrees() as f32;
                input.yaw = if flee { yaw + 180.0 } else { yaw };
                if flee && ds >= 64.0 {
                    self.state = "safe";
                } else if !flee
                    && ds <= 4.0
                    && game.level_line_of_sight(level, [x, y + 1.62, z], [p.x, p.y + 0.8, p.z])
                        == Some(true)
                {
                    self.state = "attacking";
                    if game.player_attack_strength_scale(self.player, 0.5)? >= 1.0 {
                        attack = Some(id)
                    }
                } else {
                    self.state = if flee { "fleeing" } else { "chasing" };
                    input.forward = 1.0;
                    input.sprint = flee || ds > 16.0;
                    input.jump = self.blocked;
                }
            }
        }
        let movement = game.simulate_player_body(self.player, input)?;
        let [a, b, c] = movement.position;
        if !game.clone_writable([a.floor() as i32, b.floor() as i32, c.floor() as i32]) {
            self.state = "unloaded";
            return Some(());
        }
        self.blocked = movement.horizontal_collision;
        game.server.lan.as_mut()?.hub.update_guest(self.conn, |g| {
            g.accept_move(movement.position);
            g.yaw = input.yaw;
            g.on_ground = movement.on_ground;
            g.sprinting = movement.sprinting;
            if let Some(body) = g.motion.as_mut() {
                body.position = Vec3::new(a, b, c);
                let [vx, vy, vz] = movement.velocity;
                body.velocity = Vec3::new(vx, vy, vz);
                body.ground.on_ground = g.on_ground;
                body.yaw = g.yaw;
                body.sprinting = g.sprinting;
            }
        })?;
        if let Some(id) = attack {
            let target = game.entity(id)?;
            match game.player_perform_action(self.player, PlayerAction::Attack { target }) {
                Ok(ActionOutcome::Consumed) => {
                    self.hits += 1;
                    if game
                        .common
                        .entities
                        .mobs
                        .iter()
                        .any(|m| m.core.id == id && m.health <= 0.0)
                    {
                        self.kills += 1;
                    }
                }
                _ => self.state = "refused",
            }
        }
        Some(())
    }
}

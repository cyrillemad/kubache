//! Single-owner tick gate. Only the dedicated process's stdin can issue requests.
//! Reads and edits happen on the server thread, outside the timed tick loop.
use super::{ServerProperties, ServerState, Watchdog};
use crate::game::ServerGame;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::mpsc::RecvTimeoutError,
    time::{Duration, Instant},
};
use sunrise_game_data::Result;

mod blueprint;
mod bots;
mod timeline;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Bot {
        command: bots::Command,
    },
    Status,
    Timing {
        pos: [i32; 3],
    },
    Step {
        ticks: u32,
        until: Option<Watch>,
        timeline: Option<timeline::Spec>,
    },
    Blocks {
        positions: Vec<[i32; 3]>,
    },
    Inspect {
        positions: Vec<[i32; 3]>,
    },
    Capture {
        name: String,
        origin: [i32; 3],
        size: [i32; 3],
    },
    Deploy {
        name: String,
        origins: Vec<[i32; 3]>,
    },
    Items {
        min: [f64; 3],
        max: [f64; 3],
    },
    Edit {
        edits: Vec<Edit>,
    },
    Stop,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Set {
        pos: [i32; 3],
        block: String,
    },
    Fill {
        start: [i32; 3],
        end: [i32; 3],
        block: String,
    },
    Drop {
        pos: [f64; 3],
        item: String,
        count: u8,
    },
    Put {
        pos: [i32; 3],
        slot: u16,
        item: String,
        count: u8,
    },
}

impl Edit {
    // Use the game's placement, neighbour updates and item spawning semantics.
    fn command(self) -> Option<String> {
        let valid = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":_./-".contains(&b))
        };
        let block_id = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":_./-[]=,".contains(&b))
        };
        match self {
            Self::Put {
                pos: [x, y, z],
                slot,
                item,
                count,
            } if valid(&item) && (1..=64).contains(&count) => Some(format!(
                "item replace block {x} {y} {z} container.{slot} with {item} {count}"
            )),
            Self::Set {
                pos: [x, y, z],
                block,
            } if block_id(&block) => Some(format!("setblock {x} {y} {z} {block}")),
            Self::Fill {
                start: [x, y, z],
                end: [a, b, c],
                block,
            } if block_id(&block) => Some(format!("fill {x} {y} {z} {a} {b} {c} {block}")),
            Self::Drop {
                pos: [x, y, z],
                item,
                count,
            } if valid(&item) && (1..=64).contains(&count) => Some(format!(
                r#"summon item {x} {y} {z} {{Item:{{id:"{item}",count:{count}}},PickupDelay:32767s}}"#
            )),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Watch {
    pos: [i32; 3],
    condition: Condition,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Condition {
    Equals { path: String, value: Value },
    Changed { path: String },
    Inventory { item: String, at_least: u32 },
}

impl Watch {
    fn valid(&self, first: &Value) -> bool {
        match &self.condition {
            Condition::Equals { path, .. } => path.starts_with('/'),
            Condition::Changed { path } => path.starts_with('/') && first.pointer(path).is_some(),
            Condition::Inventory { item, at_least } => !item.is_empty() && *at_least > 0,
        }
    }

    fn matches(&self, row: &Value, first: &Value) -> bool {
        match &self.condition {
            Condition::Equals { path, value } => row.pointer(path) == Some(value),
            Condition::Changed { path } => row
                .pointer(path)
                .is_some_and(|v| Some(v) != first.pointer(path)),
            Condition::Inventory { item, at_least } => row
                .pointer("/inventory/stacks")
                .and_then(Value::as_array)
                .is_some_and(|stacks| {
                    stacks
                        .iter()
                        .filter(|s| s["item"].as_str() == Some(item.as_str()))
                        .filter_map(|s| s["count"].as_u64())
                        .sum::<u64>()
                        >= u64::from(*at_least)
                }),
        }
    }
}

pub(super) struct Lab {
    timeline: Option<timeline::Recording>,
    watch: Option<(Watch, Value)>,
    bots: bots::Roster,
    left: u32,
    start_tick: i64,
    started: Instant,
    ticks: u32,
}

// Read stored slots without opening a menu, generating loot, or loading columns.
fn inspect(game: &ServerGame<'_>, pos: [i32; 3]) -> Value {
    let [x, y, z] = pos;
    let world = &game.common.world;
    if !world.loaded(x, z) {
        return json!({"pos":pos,"loaded":false});
    }
    let block = world.block(x, y, z);
    let name = game.common.res.facts().get(block).name.to_string();
    let inventory = game.block_container_size(pos).map(|size| {
        let slots = world.block_entities.get(&(x, y, z)).unwrap().slots();
        let stacks: Vec<_> = slots
            .iter()
            .enumerate()
            .filter_map(|(slot, stack)| {
                let stack = stack.as_ref()?;
                Some(json!({"slot":slot,"item":stack.item.to_string(),"count":stack.count}))
            })
            .collect();
        json!({"size":size,"stacks":stacks})
    });
    let data = crate::LAB_INSPECTOR
        .get()
        .map(|read| read(game.common.dim.id(), pos));
    json!({"pos":pos,"loaded":true,"block":name,"inventory":inventory,"mod":data})
}

fn reply(value: Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "KUBACHE_LAB/1 {value}")?;
    out.flush()?;
    Ok(())
}

impl Lab {
    pub(super) fn from_env(props: &ServerProperties) -> Result<Option<Self>> {
        if std::env::var("KUBACHE_TEST_LAB").as_deref() != Ok("1") {
            return Ok(None);
        }
        if props.server_ip != "127.0.0.1"
            || props.enable_rcon
            || props.enable_query
            || props.pause_when_empty_seconds != 0
            || std::env::var("SUNRISE_TEST_SCENE_TICKS").as_deref() == Ok("1")
        {
            return Err("test lab requires loopback, no RCON/query, no pause or scene gate".into());
        }
        Ok(Some(Self {
            watch: None,
            timeline: None,
            bots: bots::Roster::default(),
            left: 0,
            start_tick: 0,
            started: Instant::now(),
            ticks: 0,
        }))
    }

    pub(super) fn before_tick(
        &mut self,
        game: &mut ServerGame<'_>,
        state: &mut ServerState,
        watchdog: Option<&Watchdog>,
    ) -> Result<bool> {
        while self.left == 0 {
            if game.stop_now(state) {
                return Ok(false);
            }
            if let Some(watchdog) = watchdog {
                watchdog.tick_due(Instant::now(), game.common.clock.tick_duration());
            }
            let line = match state.console.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(false),
            };
            let request = match serde_json::from_str::<Request>(&line) {
                Ok(r) => r,
                Err(e) => {
                    reply(json!({"error": e.to_string()}))?;
                    continue;
                }
            };
            let tick = game.common.world.game_time;
            let value = match request {
                Request::Bot { command } => self.bots.execute(game, command),
                Request::Timing { pos: [x, y, z] } => {
                    let world = &game.common.world;
                    let loaded = world.loaded(x, z);
                    let hopper = loaded
                        && game
                            .common
                            .res
                            .facts()
                            .get(world.block(x, y, z))
                            .name
                            .as_ref()
                            == "minecraft:hopper";
                    let cooldown = hopper.then(|| game.hopper_cooldown((x, y, z)));
                    json!({"tick":tick,"timing":{"pos":[x,y,z],"loaded":loaded,
                        "block_ticking":loaded && game.block_ticking_at(x,z),
                        "hopper_cooldown":cooldown}})
                }
                Request::Capture { name, origin, size } => {
                    blueprint::capture(game, &name, origin, size)
                }
                Request::Deploy { name, origins } => blueprint::deploy(game, &name, origins),
                Request::Stop => {
                    reply(json!({"stopping":true}))?;
                    return Ok(false);
                }
                Request::Step {
                    ticks,
                    until,
                    timeline,
                } if (1..=1_000_000).contains(&ticks) => {
                    let recording = if let Some(spec) = timeline {
                        let Some(mut recording) = spec.start().filter(|_| until.is_none()) else {
                            reply(json!({"error":"invalid timeline or conflicting watch"}))?;
                            continue;
                        };
                        if recording.sample(game) {
                            reply(
                                json!({"tick":tick,"ticks":0,"elapsed_ns":0,"timeline":recording.finish(),
                                "metrics":crate::lab_metrics(),"mod_tickets":game.mod_tickets_hold_any()}),
                            )?;
                            continue;
                        }
                        Some(recording)
                    } else {
                        None
                    };
                    let watch = if let Some(watch) = until {
                        let first = inspect(game, watch.pos);
                        if !watch.valid(&first) {
                            reply(
                                json!({"error":"invalid watch or missing initial field","row":first}),
                            )?;
                            continue;
                        }
                        if watch.matches(&first, &first) {
                            reply(json!({"tick":tick,"ticks":0,"elapsed_ns":0,"matched":true,
                                "row":first,"metrics":crate::lab_metrics(),"mod_tickets":game.mod_tickets_hold_any()}))?;
                            continue;
                        }
                        Some((watch, first))
                    } else {
                        None
                    };
                    // SUNRISE_STILL seeds deterministic fixtures and starts the
                    // world frozen. Give the simulation clock the same budget
                    // as the outer server loop, including on the very first tick.
                    game.common.clock.set_frozen(true);
                    if !game.common.clock.start_step(ticks) {
                        reply(json!({"error":"clock refused step"}))?;
                        continue;
                    }
                    self.watch = watch;
                    self.timeline = recording;
                    self.ticks = ticks;
                    self.left = ticks;
                    self.start_tick = tick;
                    self.started = Instant::now();
                    break;
                }
                Request::Status => json!({"tick":tick,"dimension":game.common.dim.id(),
                    "metrics":crate::lab_metrics(),"mod_tickets":game.mod_tickets_hold_any()}),
                Request::Inspect { positions } if positions.len() <= 4096 => {
                    let rows: Vec<_> = positions
                        .into_iter()
                        .map(|pos| inspect(game, pos))
                        .collect();
                    json!({"tick":tick,"inspect":rows})
                }
                Request::Blocks { positions } if positions.len() <= 4096 => {
                    let blocks: Vec<_> = positions
                        .into_iter()
                        .map(|[x, y, z]| {
                            let world = &game.common.world;
                            world.loaded(x, z).then(|| {
                                let block = world.block(x, y, z);
                                game.common.res.facts().get(block).name.to_string()
                            })
                        })
                        .collect();
                    json!({"tick":tick,"blocks":blocks})
                }
                Request::Items { min, max } if (0..3).all(|a| min[a] < max[a]) => {
                    let items: Vec<_> = game
                        .common
                        .entities
                        .dropped
                        .iter()
                        .filter_map(|d| {
                            let p = d.core.position;
                            let pos = [p.x, p.y, p.z];
                            (0..3).all(|a| (min[a]..max[a]).contains(&pos[a])).then(|| {
                                json!({"id":d.core.id,"pos":pos,"item":d.stack.item.to_string(),
                                   "count":d.stack.count,"age":d.age})
                            })
                        })
                        .collect();
                    json!({"tick":tick,"items":items})
                }
                Request::Edit { edits } if edits.len() <= 4096 => {
                    let Some(commands) = edits
                        .into_iter()
                        .map(Edit::command)
                        .collect::<Option<Vec<_>>>()
                    else {
                        reply(json!({"error":"invalid edit"}))?;
                        continue;
                    };
                    let mut result = json!({"tick":tick,"applied":commands.len()});
                    for (index, cmd) in commands.iter().enumerate() {
                        let outcome = game.native_run_command_with_output(cmd);
                        if !outcome.success {
                            result = json!({"error":"edit failed","applied":index,
                                            "command":cmd,"feedback":outcome.feedback});
                            break;
                        }
                    }
                    result
                }
                _ => json!({"error":"request outside test lab limits"}),
            };
            reply(value)?;
        }
        self.bots.tick(game);
        Ok(true)
    }

    pub(super) fn after_tick(&mut self, game: &mut ServerGame<'_>) -> Result<()> {
        self.left -= 1;
        let mut observation = None;
        if let Some((watch, first)) = &self.watch {
            let row = inspect(game, watch.pos);
            let matched = watch.matches(&row, first);
            if matched || self.left == 0 {
                observation = Some((matched, row));
                self.watch = None;
            }
        }
        let failed = self.timeline.as_mut().is_some_and(|rec| rec.sample(game));
        if self.left > 0 && (failed || observation.is_some()) {
            game.common.clock.stop_step();
            self.ticks -= self.left;
            self.left = 0;
        }
        if self.left == 0 {
            let elapsed = self.started.elapsed().as_nanos() as u64;
            let tick = game.common.world.game_time;
            if tick - self.start_tick != i64::from(self.ticks) {
                return reply(
                    json!({"error":"world tick mismatch","start":self.start_tick,"tick":tick}),
                );
            }
            let mut response = json!({"tick":tick,"ticks":self.ticks,"elapsed_ns":elapsed,
                         "metrics":crate::lab_metrics(),"mod_tickets":game.mod_tickets_hold_any()});
            if let Some((matched, row)) = observation {
                response["matched"] = Value::Bool(matched);
                response["row"] = row;
            }
            if let Some(rec) = self.timeline.take() {
                response["timeline"] = rec.finish();
            }
            reply(response)?;
        }
        Ok(())
    }
}

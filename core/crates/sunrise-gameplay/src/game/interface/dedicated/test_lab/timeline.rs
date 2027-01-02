//! Record only changed rows, but evaluate invariants on the complete tick snapshot.
use super::{ServerGame, inspect};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

type Pos = [i32; 3];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Spec {
    positions: Vec<Pos>,
    #[serde(default)]
    assertions: Vec<Assertion>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Assertion {
    Equals {
        pos: Pos,
        path: String,
        value: Value,
    },
    ItemTotal {
        positions: Vec<Pos>,
        item: String,
        count: u64,
    },
    // Closed cells of a 1:1 recipe. Include both inventory slots and physical drops.
    ItemBalance {
        positions: Vec<Pos>,
        items: Vec<String>,
        count: u64,
    },
}

fn distinct(positions: &[Pos]) -> bool {
    !positions.is_empty()
        && positions
            .iter()
            .enumerate()
            .all(|(i, p)| !positions[..i].contains(p))
}

impl Spec {
    pub(super) fn start(self) -> Option<Recording> {
        if self.positions.len() > 64 || !distinct(&self.positions) || self.assertions.len() > 64 {
            return None;
        }
        let mut cells = HashMap::new();
        for rule in &self.assertions {
            let valid = match rule {
                Assertion::ItemBalance {
                    positions, items, ..
                } => {
                    if positions.len() > self.positions.len()
                        || !distinct(positions)
                        || !positions.iter().all(|p| self.positions.contains(p))
                        || items.is_empty()
                        || items.len() > 64
                        || items.iter().any(String::is_empty)
                    {
                        return None;
                    }
                    for &pos in positions {
                        cells.entry(pos).or_insert_with(BTreeMap::new);
                    }
                    true
                }
                Assertion::Equals { pos, path, .. } => {
                    self.positions.contains(pos) && path.starts_with('/')
                }
                Assertion::ItemTotal {
                    positions, item, ..
                } => {
                    !item.is_empty()
                        && positions.len() <= self.positions.len()
                        && distinct(positions)
                        && positions.iter().all(|p| self.positions.contains(p))
                }
            };
            if !valid {
                return None;
            }
        }
        Some(Recording {
            spec: self,
            cells,
            rows: Vec::new(),
            events: Vec::new(),
            failure: None,
            bytes: 0,
        })
    }
}

pub(super) struct Recording {
    spec: Spec,
    cells: HashMap<Pos, BTreeMap<String, u64>>,
    rows: Vec<Value>,
    events: Vec<Value>,
    failure: Option<Value>,
    bytes: usize,
}

impl Recording {
    fn check(&self, rule: &Assertion) -> Option<Value> {
        let row =
            |pos: &Pos| &self.rows[self.spec.positions.iter().position(|p| p == pos).unwrap()];
        match rule {
            Assertion::ItemBalance {
                positions,
                items,
                count,
            } => {
                let mut total = 0u64;
                for pos in positions {
                    let current = row(pos);
                    if current["loaded"] != true {
                        return Some(json!({"pos":pos,"reason":"balance cell unloaded"}));
                    }
                    let slots = current
                        .pointer("/inventory/stacks")
                        .and_then(Value::as_array);
                    let Some(drops) = current["drops"].as_array() else {
                        return Some(json!({"pos":pos,"reason":"missing drop observation"}));
                    };
                    for stack in slots.into_iter().flatten().chain(drops) {
                        let id = stack["item"].as_str().unwrap_or_default();
                        if !items.iter().any(|item| item == id) {
                            return Some(
                                json!({"pos":pos,"reason":"unexpected item","actual":id,"expected":items}),
                            );
                        }
                        total += stack["count"].as_u64().unwrap_or_default();
                    }
                }
                (total != *count).then(|| json!({"items":items,"expected":count,"actual":total}))
            }
            Assertion::Equals { pos, path, value } => {
                let actual = row(pos).pointer(path);
                (actual != Some(value)).then(|| {
                    json!({"pos":pos,"path":path,"expected":value,
                    "actual":actual,"missing":actual.is_none()})
                })
            }
            Assertion::ItemTotal {
                positions,
                item,
                count,
            } => {
                let mut total = 0u64;
                for pos in positions {
                    let Some(stacks) = row(pos)
                        .pointer("/inventory/stacks")
                        .and_then(Value::as_array)
                    else {
                        return Some(json!({"pos":pos,"reason":"inventory unavailable"}));
                    };
                    total += stacks
                        .iter()
                        .filter(|s| s["item"].as_str() == Some(item.as_str()))
                        .filter_map(|s| s["count"].as_u64())
                        .sum::<u64>();
                }
                (total != *count).then(|| json!({"item":item,"expected":count,"actual":total}))
            }
        }
    }

    pub(super) fn sample(&mut self, game: &ServerGame<'_>) -> bool {
        let tick = game.common.world.game_time;
        let mut changes = Vec::new();
        // At most one pass over dropped entities per tick, regardless of rule count.
        if !self.cells.is_empty() {
            for bucket in self.cells.values_mut() {
                bucket.clear();
            }
            for drop in &game.common.entities.dropped {
                let p = drop.core.position;
                let pos = [p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32];
                if let Some(bucket) = self.cells.get_mut(&pos) {
                    *bucket.entry(drop.stack.item.to_string()).or_default() +=
                        drop.stack.count as u64;
                }
            }
        }
        for (i, &pos) in self.spec.positions.iter().enumerate() {
            let mut row = inspect(game, pos);
            if let Some(bucket) = self.cells.get(&pos) {
                row["drops"] = Value::Array(
                    bucket
                        .iter()
                        .map(|(item, count)| json!({"item":item,"count":count}))
                        .collect(),
                );
            }
            if self.rows.get(i) == Some(&row) {
                continue;
            }
            changes.push(row.clone());
            if i == self.rows.len() {
                self.rows.push(row);
            } else {
                self.rows[i] = row;
            }
        }
        if changes.is_empty() {
            return false;
        }
        let event = json!({"tick":tick,"rows":changes});
        self.bytes += event.to_string().len();
        if self.bytes > 4 * 1024 * 1024 {
            self.failure = Some(json!({"tick":tick,"reason":"timeline exceeds 4 MiB"}));
            return true;
        }
        self.events.push(event);
        for (index, rule) in self.spec.assertions.iter().enumerate() {
            if let Some(mut failure) = self.check(rule) {
                failure["tick"] = tick.into();
                failure["assertion"] = index.into();
                self.failure = Some(failure);
                return true;
            }
        }
        false
    }

    pub(super) fn finish(self) -> Value {
        json!({"events":self.events,"failure":self.failure})
    }
}

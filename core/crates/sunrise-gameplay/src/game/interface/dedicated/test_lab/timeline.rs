//! Record only changed rows, but evaluate invariants on the complete tick snapshot.
use super::{ServerGame, inspect};
use serde::Deserialize;
use serde_json::{Value, json};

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
        for rule in &self.assertions {
            let valid = match rule {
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
            rows: Vec::new(),
            events: Vec::new(),
            failure: None,
            bytes: 0,
        })
    }
}

pub(super) struct Recording {
    spec: Spec,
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
        for (i, &pos) in self.spec.positions.iter().enumerate() {
            let row = inspect(game, pos);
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

use super::*;
use crate::glue::{owned::OwnedInventory as _, server::update_all};
use std::collections::HashMap;

struct First {
    pos: Pos,
    face: BlockFace,
    seed: u32,
    dim: usize,
    materials: Vec<(ItemStack, BlockState)>,
}
struct Record {
    time: Instant,
    dim: usize,
    paid: bool,
    blocks: Vec<(Pos, BlockState, ItemStack)>,
}
#[derive(Default)]
struct Player {
    first: Option<First>,
    undo: Option<Record>,
    last: Option<Instant>,
    hit: Option<Instant>,
    notify: bool,
}
#[derive(Default)]
struct Sessions {
    ids: HashMap<i32, u128>,
    players: HashMap<u128, Player>,
    // A position stops belonging to the operation on the very first external change.
    watch: HashMap<(usize, Pos), u128>,
}
impl Sessions {
    fn forget(&mut self, id: u128) {
        if let Some(r) = self.players.get_mut(&id).and_then(|p| p.undo.take()) {
            for (at, _, _) in r.blocks {
                if self.watch.get(&(r.dim, at)) == Some(&id) {
                    self.watch.remove(&(r.dim, at));
                }
            }
        }
    }
    fn clear(&mut self, id: u128) {
        self.forget(id);
        if let Some(p) = self.players.get_mut(&id) {
            p.first = None
        }
    }
    fn combat(&mut self, id: u128) {
        self.clear(id);
        let p = self.players.entry(id).or_default();
        p.hit = Some(Instant::now());
        p.notify = true;
    }
}
thread_local! {static S:RefCell<Sessions>=RefCell::new(Sessions::default());}
pub(super) fn reset() {
    S.with_borrow_mut(|s| *s = Sessions::default())
}
pub(super) fn join(p: PlayerRef) {
    leave(p.uuid());
    S.with_borrow_mut(|s| {
        s.ids.insert(p.entity().id() as i32, p.uuid());
        s.players.entry(p.uuid()).or_default().notify = true;
    })
}
pub(super) fn leave(id: u128) {
    S.with_borrow_mut(|s| {
        s.clear(id);
        s.ids.retain(|_, who| *who != id);
        s.players.retain(|_, p| {
            p.hit.is_some_and(|t| t.elapsed().as_secs() < COMBAT)
                || p.first.is_some()
                || p.undo.is_some()
                || p.last
                    .is_some_and(|t| t.elapsed().as_millis() < DELAY_MS as u128)
        });
    })
}
pub(crate) fn damage(victim: i32, source: i32) {
    if source == 0 || source == victim {
        return;
    }
    S.with_borrow_mut(|s| {
        for entity in [victim, source] {
            if let Some(&id) = s.ids.get(&entity) {
                s.combat(id)
            }
        }
    })
}
pub(crate) fn changed(dim: usize, at: Pos, new: BlockState) {
    S.with_borrow_mut(|s| {
        let Some(&id) = s.watch.get(&(dim, at)) else {
            return;
        };
        // The placement's own notification can arrive after the enclosing
        // transaction commits. Only a transition away from our state revokes it.
        let own = s
            .players
            .get(&id)
            .and_then(|p| p.undo.as_ref())
            .is_some_and(|r| r.blocks.iter().any(|(p, st, _)| *p == at && *st == new));
        if !own {
            s.watch.remove(&(dim, at));
        }
    })
}
fn locked(p: &Player) -> u8 {
    p.hit
        .map_or(0, |t| COMBAT.saturating_sub(t.elapsed().as_secs()) as u8)
}
pub(super) fn tick(h: &mut dyn ServerHost, p: PlayerRef) {
    let id = p.uuid();
    let seconds = S.with_borrow_mut(|s| {
        if s.players
            .get(&id)
            .and_then(|p| p.undo.as_ref())
            .is_some_and(|r| r.time.elapsed().as_secs() >= UNDO)
        {
            s.forget(id)
        }
        let user = s.players.get_mut(&id)?;
        std::mem::take(&mut user.notify).then(|| locked(user))
    });
    if let Some(n @ 1..) = seconds {
        net::send_to_player(h, p, CHANNEL, &[COMBAT_LOCK, n])
    }
}
fn read_u32(b: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?))
}
fn begin(lv: &ServerLevel<'_>, p: PlayerRef, b: &[u8]) -> Option<Vec<u8>> {
    if !(17..=880).contains(&b.len()) {
        return None;
    }
    let h = &*lv.host;
    let seed = read_u32(b)?;
    let pos = [
        read_u32(&b[4..])? as i32,
        read_u32(&b[8..])? as i32,
        read_u32(&b[12..])? as i32,
    ];
    let reach = h
        .living(p.entity())?
        .attribute_value(h, "minecraft:block_interaction_range")
        .unwrap_or(4.5);
    let hit = p.entity().pick(h, reach, false)?;
    if hit.miss
        || offset(hit.block, normal(hit.face)) != pos
        || p.may_interact_at(h, pos) != Some(true)
        || !air(h, lv.block_state(pos)?)
    {
        return None;
    }
    let mut materials = Vec::new();
    for id in std::str::from_utf8(&b[16..]).ok()?.split('|') {
        if materials.len() >= SLOTS || id.len() > 90 {
            return None;
        }
        materials.push(plain(h, id)?);
    }
    let mut reply = vec![BEGIN];
    reply.extend(seed.to_le_bytes());
    let boxes = toolbelt::building_slots(lv, p);
    for (sample, _) in &materials {
        let amount = boxes
            .iter()
            .filter(|(_, _, s)| s.is_stackable_with(sample))
            .map(|(_, _, s)| s.count())
            .sum::<u32>();
        reply.push(amount.min(255) as u8);
    }
    S.with_borrow_mut(|s| {
        s.players.entry(p.uuid()).or_default().first = Some(First {
            pos,
            face: hit.face,
            seed,
            dim: lv.dim,
            materials,
        })
    });
    Some(reply)
}
fn selection(first: &First, b: &[u8]) -> Option<(Plan, u16)> {
    if b.len() != 12 || read_u32(b)? != first.seed {
        return None;
    }
    let s = Selection {
        anchor: first.pos,
        axis: b[4] as usize,
        shape: b[5],
        pattern: b[6],
        u: b[7] as i8 as i32,
        v: b[8] as i8 as i32,
        depth: b[9] as i8 as i32,
        seed: first.seed,
    };
    Some((
        s.plan(first.materials.len())?,
        u16::from_le_bytes([b[10], b[11]]),
    ))
}
/// Spend from the selected slot, then the rest of the hotbar, backpack and
/// linked toolbox compartments. All writes share the placement transaction.
fn spend(
    lv: &mut ServerLevel<'_>,
    p: PlayerRef,
    items: &[(Pos, BlockState, ItemStack)],
) -> Result<(), u8> {
    let mut inv = p.inventory_slots(lv.host).ok_or(REFUSED)?;
    let selected = p.selected_slot(lv.host).ok_or(REFUSED)? as u32;
    inv.retain(|(i, _)| *i < 36);
    inv.sort_by_key(|(i, _)| (*i != selected, *i));
    let mut needs: Vec<(&ItemStack, u32)> = Vec::new();
    for (_, _, item) in items {
        if let Some((_, n)) = needs.iter_mut().find(|(s, _)| s.item() == item.item()) {
            *n += 1
        } else {
            needs.push((item, 1))
        }
    }
    let mut debit = |mut stack: ItemStack| -> Option<Option<ItemStack>> {
        let (_, n) = needs
            .iter_mut()
            .find(|(s, n)| *n > 0 && stack.is_stackable_with(s))?;
        let take = stack.count().min(*n);
        *n -= take;
        if take == stack.count() {
            Some(None)
        } else {
            stack.set_count(stack.count() - take).ok()?;
            Some(Some(stack))
        }
    };
    for (slot, item) in inv {
        if let Some(new) = debit(item) {
            p.set_inventory_slot(lv.host, slot, new)
                .map_err(|_| REFUSED)?
        }
    }
    for (pos, slot, item) in toolbelt::building_slots(lv, p) {
        if let Some(new) = debit(item)
            && !lv.set_slots(pos, &[(slot, new)])
        {
            return Err(REFUSED);
        }
    }
    if needs.iter().any(|(_, n)| *n > 0) {
        return Err(MISSING);
    }
    Ok(())
}
fn place(lv: &mut ServerLevel<'_>, p: PlayerRef, b: &[u8]) -> Result<Vec<u8>, u8> {
    let id = p.uuid();
    let first = S
        .with_borrow_mut(|s| s.players.get_mut(&id)?.first.take())
        .ok_or(STALE)?;
    if first.dim != lv.dim {
        return Err(STALE);
    }
    let (plan, mask) = selection(&first, b).ok_or(STALE)?;
    let eye = p.entity().eye_position(lv.host).ok_or(REFUSED)?;
    let paid = p.has_infinite_materials(lv.host) != Some(true);
    let others: Vec<_> = lv
        .players()
        .into_iter()
        .filter(|o| o.uuid() != id && o.is_spectator(lv.host) != Some(true))
        .filter_map(|o| o.entity().bounding_box(lv.host))
        .collect();
    let mut cells = Vec::new();
    for (i, (at, k)) in plan.cells.into_iter().enumerate() {
        let (item, state) = &first.materials[k];
        let empty = air(lv.host, lv.block_state(at).ok_or(REFUSED)?);
        if empty != (mask & (1 << i) != 0) {
            return Err(STALE);
        }
        if !empty {
            continue;
        }
        if crate::glue::placement::forbidden(&*lv.host, *state)
            || p.may_interact_at(lv.host, at) != Some(true)
            || p.may_use_item_at(lv.host, at, first.face, item) != Some(true)
            || lv.level.is_unobstructed(lv.host, at, *state) != Ok(true)
            || others.iter().any(|bb| overlaps(at, *bb, 1.0))
        {
            return Err(REFUSED);
        }
        cells.push((at, *state, item.clone()));
    }
    if cells.is_empty() || !cells.iter().any(|(at, _, _)| near(eye, *at)) {
        return Err(REFUSED);
    }
    let dimension = lv.dimension;
    let level = lv.level;
    let dim = lv.dim;
    let result = lv.host.transaction(|h, _| {
        if paid {
            spend(
                &mut ServerLevel {
                    host: h,
                    dimension,
                    level,
                    dim,
                },
                p,
                &cells,
            )?
        }
        for (at, state, _) in &cells {
            if !air(h, level.block_state(h, *at).ok_or(REFUSED)?) {
                return Err(STALE);
            }
            p.place_block(h, level, *at, *state, first.face, true)
                .map_err(|_| REFUSED)?;
        }
        if cells
            .iter()
            .any(|(at, s, _)| level.block_state(h, *at) != Some(*s))
        {
            return Err(STALE);
        }
        Ok::<(), u8>(())
    });
    if let Err(e) = result {
        return Err(match e {
            TransactionError::Aborted(code) => code,
            _ => REFUSED,
        });
    }
    let count = cells.len() as u8;
    S.with_borrow_mut(|s| {
        s.forget(id);
        let user = s.players.entry(id).or_default();
        user.last = Some(Instant::now());
        if locked(user) == 0 {
            for (at, _, _) in &cells {
                s.watch.insert((dim, *at), id);
            }
            user.undo = Some(Record {
                time: Instant::now(),
                dim,
                paid,
                blocks: cells,
            })
        }
    });
    Ok(vec![PLACE, count])
}
fn undo(lv: &mut ServerLevel<'_>, p: PlayerRef) -> Result<Vec<u8>, u8> {
    let id = p.uuid();
    let r = S
        .with_borrow_mut(|s| {
            let mut r = s.players.get_mut(&id)?.undo.take()?;
            r.blocks.retain(|(pos, _, _)| {
                let k = (r.dim, *pos);
                if s.watch.get(&k) == Some(&id) {
                    s.watch.remove(&k);
                    true
                } else {
                    false
                }
            });
            Some(r)
        })
        .ok_or(STALE)?;
    if r.dim != lv.dim || r.time.elapsed().as_secs() >= UNDO {
        return Err(STALE);
    }
    let level = lv.level;
    let empty = lv.host.block_state_id("minecraft:air").ok_or(REFUSED)?;
    let n = lv
        .host
        .transaction(|h, _| {
            let mut n = 0u8;
            for (pos, state, item) in r.blocks {
                if level.block_state(h, pos) != Some(state)
                    || p.may_interact_at(h, pos) != Some(true)
                    || p.break_canceled(h, pos) != Some(false)
                {
                    continue;
                }
                if level.block_state(h, pos) != Some(state)
                    || level.set_block(h, pos, empty, update_all()) != Ok(true)
                {
                    return Err(());
                }
                if r.paid && !matches!(p.give_stack(h, item), Ok(None)) {
                    return Err(());
                }
                n += 1;
            }
            Ok(n)
        })
        .map_err(|_| REFUSED)?;
    if n == 0 {
        return Err(STALE);
    }
    Ok(vec![REVERT, n])
}
pub(super) fn receive(h: &mut dyn ServerHost, p: PlayerRef, data: &[u8]) {
    let Some((&op, body)) = data.split_first() else {
        return;
    };
    let id = p.uuid();
    let (lock, slow) = S.with_borrow_mut(|s| {
        let user = s.players.entry(id).or_default();
        (
            locked(user),
            user.last
                .is_some_and(|t| t.elapsed() < Duration::from_millis(DELAY_MS)),
        )
    });
    let result = if lock > 0 {
        Ok(vec![COMBAT_LOCK, lock])
    } else if slow && op == PLACE {
        Err(SLOW)
    } else if p.may_build(h) != Some(true) || p.entity().is_alive(h) != Some(true) {
        Err(REFUSED)
    } else if let Some(dimension) = p.dimension(h).map(|d| d.to_string())
        && let Some(mut lv) = ServerLevel::new(h, &dimension)
    {
        match op {
            BEGIN => {
                S.with_borrow_mut(|s| s.players.entry(id).or_default().first = None);
                begin(&lv, p, body).ok_or(REFUSED)
            }
            PLACE => place(&mut lv, p, body),
            REVERT if body.is_empty() => undo(&mut lv, p),
            _ => return,
        }
    } else {
        Err(REFUSED)
    };
    net::send_to_player(h, p, CHANNEL, &result.unwrap_or_else(|code| vec![code]));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() {
        reset();
        S.with_borrow_mut(|s| {
            s.ids.extend([(11, 101), (12, 102)]);
            for id in [101, 102] {
                s.players.entry(id).or_default().undo = Some(Record {
                    time: Instant::now(),
                    dim: 0,
                    paid: true,
                    blocks: vec![],
                });
            }
        });
    }
    fn check(id: u128, blocked: bool) {
        S.with_borrow(|s| {
            let p = &s.players[&id];
            assert_eq!(locked(p) > 0, blocked);
            assert_eq!(p.undo.is_none(), blocked);
        })
    }
    #[test]
    fn combat_separates_world_damage_from_mobs_and_pvp() {
        setup();
        damage(11, 0);
        damage(11, 11);
        check(101, false);
        damage(11, 12);
        check(101, true);
        check(102, true);
        setup();
        damage(11, 99);
        check(101, true);
        check(102, false);
        damage(99, 12);
        check(102, true);
        reset()
    }
    #[test]
    fn reconnect_does_not_reset_combat() {
        setup();
        damage(11, 99);
        leave(101);
        check(101, true);
        S.with_borrow_mut(|s| {
            let p = s.players.get_mut(&101).unwrap();
            p.hit = Some(Instant::now() - Duration::from_secs(COMBAT));
            assert_eq!(locked(p), 0)
        });
        reset()
    }
}

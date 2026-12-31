//! A single local chest shared at one end only. Refuse ambiguous turns.
use super::{HashMap, Pos, ServerLevel, Ticket, column, commit, simulate::ResultLine};
use factory::math::component::first_full;

#[derive(Default)]
pub(super) struct Reading {
    pub at: u64,
    pub space: u64,
    pub given: u64,
    pub stock: u64,
    pub fed: u64,
    pub order: Option<u64>,
    pub line_index: Option<u32>,
}

impl Ticket {
    pub(super) fn common_port(&self) -> Pos {
        if self.input_turn.is_some() {
            self.route.source
        } else {
            self.route.target
        }
    }
}

pub(super) fn valid(lanes: &[&Ticket]) -> bool {
    let Some(first) = lanes.first() else {
        return false;
    };
    let home = column(first.route.target);
    let mut room = first.space;
    let mut turns = std::collections::BTreeSet::new();
    (2..=4).contains(&lanes.len())
        && lanes.iter().all(|t| {
            if t.group_size as usize != lanes.len()
                || t.common_port() != first.common_port()
                || t.input_turn.is_some() != first.input_turn.is_some()
                || t.output_turn.is_some() != first.output_turn.is_some()
                || t.at != first.at
                || (first.input_turn.is_some()
                    && (t.input != first.input || t.supply != first.supply))
                || (first.input_turn.is_none()
                    && (t.output != first.output || t.space != first.space))
                || t.power.is_none()
                || t.resources().iter().any(|&p| column(p) != home)
            {
                return false;
            }
            let units = t.supply + t.belt.to_save().items.len() as u32;
            if first.input_turn.is_some() {
                return units <= t.space
                    && t.input_turn
                        .is_some_and(|i| usize::from(i) < lanes.len() && turns.insert(i));
            }
            if let Some(i) = t.output_turn {
                return usize::from(i) < lanes.len() && turns.insert(i);
            }
            let Some(left) = room.checked_sub(units) else {
                return false;
            };
            room = left;
            true
        })
}

// Each batch sampled the same chest before the first delivery. Subtract
// all observed receipts once. A mixed epoch or missing lane is ambiguous.
pub(super) fn select(
    tickets: Vec<Ticket>,
    uses: &HashMap<Pos, usize>,
    readings: &HashMap<Pos, Reading>,
) -> Vec<Ticket> {
    let mut out = Vec::new();
    let mut groups = std::collections::BTreeMap::<Pos, Vec<Ticket>>::new();
    for t in tickets {
        if uses[&t.route.source] != 1 {
            if uses[&t.route.target] == 1 {
                groups.entry(t.route.source).or_default().push(t);
            }
            continue;
        }
        if uses[&t.route.target] == 1 {
            if t.group_size == 1 {
                out.push(t);
            }
        } else {
            groups.entry(t.route.target).or_default().push(t);
        }
    }
    for (target, mut group) in groups {
        let n = group.len();
        if uses[&target] != n || !(2..=4).contains(&n) {
            continue;
        }
        if group[0].route.source == target {
            if source_stock(&mut group, readings).is_some()
                && valid(&group.iter().collect::<Vec<_>>())
            {
                out.extend(group);
            }
            continue;
        }
        let Some(&Reading {
            at: tick,
            space: capacity,
            ..
        }) = readings.get(&group[0].shape.controller)
        else {
            continue;
        };
        let Some(free) = group
            .iter()
            .try_fold(capacity, |room, t| {
                let &Reading {
                    at, space, given, ..
                } = readings.get(&t.shape.controller)?;
                if at != tick || capacity != space {
                    return None;
                }
                room.checked_sub(given)
            })
            .and_then(|n| u32::try_from(n).ok())
        else {
            continue;
        };
        let scarce = group.iter().map(|t| t.delivery().units).sum::<u64>() > u64::from(free);
        if scarce {
            // Lines::tick walks awake slots by pool index. Persist only the
            // relative order, since indices can change on reattachment.
            group.sort_by_key(|t| readings[&t.shape.controller].line_index);
            if readings[&group[0].shape.controller].line_index.is_none()
                || group.windows(2).any(|p| {
                    readings[&p[0].shape.controller].line_index
                        == readings[&p[1].shape.controller].line_index
                })
            {
                continue;
            }
        }
        for (i, t) in group.iter_mut().enumerate() {
            t.output_turn = scarce.then_some(i as u8);
            t.space = free;
            t.group_size = n as u8;
        }
        if valid(&group.iter().collect::<Vec<_>>()) {
            out.extend(group);
        }
    }
    out
}

// Each sample includes its own withdrawal. In one tick successive
// consumers must see a contiguous descending sequence of stock counts.
fn source_stock(group: &mut [Ticket], readings: &HashMap<Pos, Reading>) -> Option<()> {
    let n = group.len();
    let tick = readings.get(&group[0].shape.controller)?.at;
    let mut samples = Vec::new();
    let mut total = 0u64;
    for t in group.iter() {
        let &Reading {
            at,
            stock,
            fed,
            order,
            ..
        } = readings.get(&t.shape.controller)?;
        if at != tick || fed == 0 || stock.checked_sub(fed)? != u64::from(t.supply) {
            return None;
        }
        samples.push((order?, stock));
        total = total.checked_add(fed)?;
    }
    samples.sort_unstable();
    if samples
        .windows(2)
        .any(|w| w[0].0 == w[1].0 || w[1].1.checked_add(1) != Some(w[0].1))
    {
        return None;
    }
    let left = u32::try_from(samples.first()?.1.checked_sub(total)?).ok()?;
    for t in group {
        t.supply = left;
        let order = readings.get(&t.shape.controller)?.order?;
        t.input_turn = Some(samples.iter().position(|s| s.0 == order)? as u8);
        t.group_size = n as u8;
    }
    Some(())
}

// Count actual intake turns (including compressed periods), not exits.
// Only the final tick needs registration order. All earlier requests fit.
pub(super) fn distribute(lanes: &[&Ticket], now: u64) -> Option<Vec<ResultLine>> {
    let first = lanes.first()?;
    let stock = u64::from(first.supply);
    let mut feeds = Vec::new();
    let mut plans = Vec::new();
    let mut ranges = Vec::new();
    let mut demand = 0u64;
    for t in lanes {
        let start = feeds.len();
        let r = t.project_tracking(now, |d| feeds.push(d))?;
        demand += u64::from(r.taken);
        plans.push(r);
        ranges.push(start..feeds.len());
    }
    if demand <= stock {
        return Some(plans);
    }
    let cut = first_full(first.at, now, stock, &feeds).ok()??;
    let mut remaining = stock;
    let mut quotas = Vec::new();
    let mut last = Vec::new();
    for (i, range) in ranges.into_iter().enumerate() {
        let count = |tick| {
            feeds[range.clone()]
                .iter()
                .try_fold(0u64, |sum, d| sum.checked_add(d.by(tick)?))
        };
        let before = count(cut.checked_sub(1)?)?;
        remaining = remaining.checked_sub(before)?;
        quotas.push(before);
        if count(cut)? > before {
            last.push((lanes[i].input_turn?, i));
        }
    }
    last.sort_unstable();
    for (_, i) in last {
        if remaining == 0 {
            break;
        }
        quotas[i] += 1;
        remaining -= 1;
    }
    for ((t, quota), r) in lanes.iter().zip(quotas).zip(&mut plans) {
        if quota < u64::from(r.taken) {
            let mut limited = (*t).clone();
            limited.supply = quota.try_into().ok()?;
            *r = limited.project(now)?;
            if u64::from(r.taken) != quota {
                return None;
            }
        }
    }
    (remaining == 0).then_some(plans)
}

// Up to the first full tick all requests fit. After it each private
// belt runs independently against a blocked port, including backpressure.
pub(super) fn outlets(lanes: &[&Ticket], now: u64) -> Option<Vec<ResultLine>> {
    let first = lanes.first()?;
    let clocks = lanes.iter().map(|t| t.delivery()).collect::<Vec<_>>();
    let mut room = u64::from(first.space);
    let Some(cut) = first_full(first.at, now, room, &clocks).ok()? else {
        return lanes.iter().map(|t| t.project(now)).collect();
    };
    let mut quotas = vec![0u32; lanes.len()];
    let mut last = Vec::new();
    if room > 0 {
        for (i, clock) in clocks.iter().enumerate() {
            let before = clock.by(cut.checked_sub(1)?)?;
            quotas[i] = before.try_into().ok()?;
            room = room.checked_sub(before)?;
            if clock.by(cut)? > before {
                last.push((lanes[i].output_turn?, i));
            }
        }
        last.sort_unstable();
        for (_, i) in last {
            if room == 0 {
                break;
            }
            quotas[i] += 1;
            room -= 1;
        }
    }
    if room != 0 {
        return None;
    }
    lanes
        .iter()
        .zip(quotas)
        .map(|(&t, quota)| {
            let mut limited = t.clone();
            limited.space = quota;
            let r = limited.project(now)?;
            (r.given == quota).then_some(r)
        })
        .collect()
}

pub(super) fn resume(
    lv: &mut ServerLevel<'_>,
    group: Vec<(Ticket, bool, Option<ResultLine>)>,
) -> Option<()> {
    if !valid(&group.iter().map(|(t, _, _)| t).collect::<Vec<_>>()) {
        return None;
    }
    let tick = u64::try_from(lv.game_time()).ok()?;
    let now = tick.checked_sub(1)?;
    let mut plans = if group[0].0.output_turn.is_some() && now > group[0].0.at {
        Some(outlets(&group.iter().map(|v| &v.0).collect::<Vec<_>>(), now)?.into_iter())
    } else if group[0].0.input_turn.is_some() && now > group[0].0.at {
        Some(distribute(&group.iter().map(|v| &v.0).collect::<Vec<_>>(), now)?.into_iter())
    } else {
        None
    };
    let mut ready = Vec::new();
    for (t, frozen, settled) in group {
        if !frozen || !t.can_publish(lv) {
            return None;
        }
        let src = t.validate(lv)?;
        let result = match &mut plans {
            Some(p) => p.next()?,
            None => t.result_at(now, settled)?,
        };
        ready.push((t, src, result));
    }
    let lanes = ready
        .iter()
        .map(|(t, src, r)| (t, src, r))
        .collect::<Vec<_>>();
    commit::commit_all(lv, tick, &lanes)?;
    crate::glue::probe::count("factory.shared_commits", 1);
    crate::glue::probe::count("factory.offline_applied", ready.len() as u64);
    for (t, _, r) in ready {
        crate::create_log!(
            "[math] offline controller={:?} dim={} apply=true elapsed={} steps={} taken={} delivered={} on_belt={} shared={}",
            t.shape.controller,
            lv.dim,
            now - t.at,
            r.steps,
            r.taken,
            r.given,
            r.belt.to_save().items.len(),
            t.group_size
        );
    }
    Some(())
}

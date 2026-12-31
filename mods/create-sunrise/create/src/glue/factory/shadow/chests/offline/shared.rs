//! One local output chest, disjoint inputs and one transaction. Never
//! arbitrate a scarce output by controller coordinates.
use super::{HashMap, Pos, ServerLevel, Ticket, column, commit, simulate::ResultLine};

pub(super) fn valid(lanes: &[&Ticket]) -> bool {
    let Some(first) = lanes.first() else {
        return false;
    };
    let home = column(first.route.target);
    let mut room = first.space;
    (2..=4).contains(&lanes.len())
        && lanes.iter().all(|t| {
            if t.outlets as usize != lanes.len()
                || t.route.target != first.route.target
                || t.at != first.at
                || t.output != first.output
                || t.space != first.space
                || t.power.is_none()
                || t.resources().iter().any(|&p| column(p) != home)
            {
                return false;
            }
            let units = t.supply + t.belt.to_save().items.len() as u32;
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
    readings: &HashMap<Pos, (u64, u64, u64)>,
) -> Vec<Ticket> {
    let mut out = Vec::new();
    let mut groups = std::collections::BTreeMap::<Pos, Vec<Ticket>>::new();
    for t in tickets {
        if uses[&t.route.source] != 1 {
            continue;
        }
        if uses[&t.route.target] == 1 {
            if t.outlets == 1 {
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
        let Some(&(tick, capacity, _)) = readings.get(&group[0].shape.controller) else {
            continue;
        };
        let Some(free) = group
            .iter()
            .try_fold(capacity, |room, t| {
                let &(at, space, given) = readings.get(&t.shape.controller)?;
                if at != tick || capacity != space {
                    return None;
                }
                room.checked_sub(given)
            })
            .and_then(|n| u32::try_from(n).ok())
        else {
            continue;
        };
        for t in &mut group {
            t.space = free;
            t.outlets = n as u8;
        }
        if valid(&group.iter().collect::<Vec<_>>()) {
            out.extend(group);
        }
    }
    out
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
    let mut ready = Vec::new();
    for (t, frozen, settled) in group {
        if !frozen || !t.can_publish(lv) {
            return None;
        }
        let src = t.validate(lv)?;
        let result = t.result_at(now, settled)?;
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
            t.outlets
        );
    }
    Some(())
}

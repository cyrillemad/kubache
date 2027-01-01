//! Same-column handoff. Enlist both vanilla chests and the belt in the
//! host transaction; keep the two machine clocks in that same rollback.
use super::Pos;
use super::{Ticket, bridge, items, simulate::ResultLine, with_world};
use crate::{
    glue::{factory, journal::StoreJournal, server::ServerLevel},
    platform::{HostTransaction, ItemResource, ServerHost, SnapshotJournal, TransactionContext},
};
use create_engine::{journal::Store, press::Press};
use std::sync::Arc;

struct Clocks {
    dim: usize,
    press: Pos,
    inlet: Pos,
}

impl SnapshotJournal for Clocks {
    type Snapshot = Option<(Press, u64)>;
    fn create_snapshot(&self) -> Self::Snapshot {
        with_world(|w| {
            let d = &w.dims[self.dim];
            Some((*d.presses.get(&self.press)?, *d.funnels.get(&self.inlet)?))
        })
        .flatten()
    }
    fn revert_to_snapshot(&self, snapshot: Self::Snapshot) {
        if let Some((press, due)) = snapshot {
            with_world(|w| {
                let d = &mut w.dims[self.dim];
                d.presses.insert(self.press, press);
                d.funnels.insert(self.inlet, due);
            });
        }
    }
    fn on_root_commit(&self, _: Self::Snapshot, _: &mut dyn ServerHost) {
        with_world(|w| w.dims[self.dim].press_changes.push(self.press));
        crate::glue::persist::mark_pos_unsaved(self.dim, self.press);
    }
}

impl Ticket {
    pub(super) fn install(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        dim: usize,
        due: u64,
        r: &ResultLine,
    ) -> Result<(), ()> {
        let c = self.shape.controller;
        if with_world(|w| self.matches(w, dim)) != Some(true) {
            return Err(());
        }
        StoreJournal::enlist(host, tx, dim, Store::Belt, c).map_err(|_| ())?;
        let clocks = Arc::new(Clocks {
            dim,
            press: self.press_pos,
            inlet: self.inlet_pos,
        });
        clocks.update_snapshots(host, tx).map_err(|_| ())?;
        bridge::with_store(dim, |s| {
            s.detach(c).ok_or(())?;
            s.attach_projected(c, r.belt.clone());
            Ok(())
        })
        .ok_or(())??;
        with_world(|w| {
            let d = &mut w.dims[dim];
            let p = d.presses.get_mut(&self.press_pos).ok_or(())?;
            // Preserve the live basin checker, which is not part of a belt stroke.
            p.mode = r.press.mode;
            p.ticks = r.press.ticks;
            p.running = r.press.running;
            p.finished = r.press.finished;
            *d.funnels.get_mut(&self.inlet_pos).ok_or(())? = due;
            Ok(())
        })
        .ok_or(())?
    }

    pub(super) fn commit(
        &self,
        lv: &mut ServerLevel<'_>,
        source: &items::Items,
        game_tick: u64,
        r: &ResultLine,
    ) -> Option<()> {
        commit_all(lv, game_tick, &[(self, source, r)])
    }
}

pub(super) fn commit_all(
    lv: &mut ServerLevel<'_>,
    game_tick: u64,
    lanes: &[(&Ticket, &items::Items, &ResultLine)],
) -> Option<()> {
    let (first, _, _) = *lanes.first()?;
    let dim = lv.dim;
    let mut free = first.space;
    let mut stock = first.supply;
    let mut prepared = Vec::new();
    for &(ticket, source, r) in lanes {
        if ticket.common_port() != first.common_port()
            || ticket.input_turn.is_some() != first.input_turn.is_some()
            || (first.input_turn.is_some()
                && (ticket.supply != first.supply || ticket.input != first.input))
            || (first.input_turn.is_none()
                && (ticket.space != first.space || ticket.output != first.output))
            || super::column(ticket.shape.controller) != super::column(first.shape.controller)
            || usize::from(ticket.group_size) != lanes.len()
        {
            return None;
        }
        if first.input_turn.is_some() {
            stock = stock.checked_sub(r.taken)?;
        } else {
            free = free.checked_sub(r.given)?;
        }
        // Validate the exchange at the ownership boundary as well as in
        // the projector. A pending press result counts as one belt item.
        if r.taken > ticket.supply
            || r.given > ticket.space
            || ticket.belt.to_save().items.len() as u64 + u64::from(r.taken)
                != r.belt.to_save().items.len() as u64 + u64::from(r.given)
            || !ticket.local_writes(r.taken, r.given)
        {
            return None;
        }

        let target = items::items_at(
            lv,
            ticket.route.target,
            Some(items::face(ticket.moving.opposite())),
        )?;
        let input = ItemResource::of(&items::stack_of(&*lv.host, &ticket.input, 1)?);
        let output = ItemResource::of(&items::stack_of(&*lv.host, &ticket.output, 1)?);
        let limit = u32::from(items::stack_limit(&*lv.host, &ticket.output).min(64));
        let due = game_tick.checked_add(r.cooldown.into())?;
        prepared.push((ticket, source, r, target, input, output, limit, due));
    }
    factory::persist::prepare_exchange(lv, first.shape.controller)?;
    lv.host
        .transaction(|host, tx| {
            for (ticket, source, r, target, input, output, limit, due) in prepared {
                let mut left = r.taken;
                for i in 0..27 {
                    if left == 0 {
                        break;
                    }
                    let n = source.amount(host, i).min(left);
                    if n > 0 {
                        if source.extract_at(host, tx, i, &input, n).map_err(|_| ())? != n {
                            return Err(());
                        }
                        left -= n;
                    }
                }
                if left != 0
                    || (r.given > 0
                        && items::insert_stacked(host, tx, &target, &output, r.given, limit)?
                            != r.given)
                {
                    return Err(());
                }
                ticket.install(host, tx, dim, due, r)?;
            }
            Ok(())
        })
        .ok()?;
    factory::persist::changed(lv, first.shape.controller);
    Some(())
}

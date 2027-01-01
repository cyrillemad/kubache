//! One upstream stock, one output, one settled normal diesel controller.
//! Inlet positions are addresses of distinct ports, not independent stocks.
use super::{Group, first_full};
use factory::math::{component::Delivery, runtime::Tank};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Supply {
    pub stock: u32,
    pub tank: Tank,
}

impl Supply {
    pub(super) fn valid(self, group: &Group) -> Option<()> {
        self.tank.project(0)?;
        let key = &group.0.first()?.input;
        (self.stock <= 1728
            && self.tank.amount <= create_engine::diesel::engine::TANK
            && group.0.iter().all(|t| t.supply == 0 && t.input == *key))
        .then_some(())
    }

    // Local envelope only. The existing column format and engine save
    // contract remain untouched. Preserve both fractional values bitwise.
    #[cfg(test)]
    pub(super) fn encode(self, mut column: Vec<u8>) -> Vec<u8> {
        for v in [
            self.stock,
            self.tank.amount,
            self.tank.debt.to_bits(),
            self.tank.rate.to_bits(),
        ] {
            column.extend(v.to_le_bytes());
        }
        column
    }

    #[cfg(test)]
    pub(super) fn decode(bytes: &[u8]) -> Option<(Group, Self)> {
        let (column, tail) = bytes.split_at_checked(bytes.len().checked_sub(16)?)?;
        let [stock, amount, debt, rate]: [u32; 4] =
            std::array::from_fn(|i| u32::from_le_bytes(tail.as_chunks::<4>().0[i]));
        let supply = Self {
            stock,
            tank: Tank {
                amount,
                debt: f32::from_bits(debt),
                rate: f32::from_bits(rate),
            },
        };
        let group = Group::load(column)?;
        supply.valid(&group)?;
        Some((group, supply))
    }
}

impl Group {
    pub(super) fn project_shared(mut self, until: u64, supply: &mut Supply) -> Option<(Self, u64)> {
        supply.valid(&self)?;
        let mut now = self.0.first()?.at;
        let elapsed = until.checked_sub(now)?;
        let burn = supply.tank.project(elapsed)?;
        if elapsed != 0 && (burn.elapsed != elapsed || burn.tank.amount == 0) {
            return None; // The final drain belongs to the ordinary dispatcher.
        }
        let mut stock = supply.stock;
        let mut room = self.0[0].space;
        let before = self.total()? + u64::from(stock);
        let mut work = 0;
        while now < until {
            // Probe each lane independently. No debit yet. Even when the
            // output jams, a packed inlet may take several more items.
            let mut feeds = Vec::new();
            let mut exits = Vec::new();
            let mut plans = Vec::new();
            let (mut taken, mut given) = (0u64, 0u64);
            for t in &mut self.0 {
                t.supply = stock;
                let r = t.project_tracking(until, |clock| feeds.push(clock))?;
                work += r.steps;
                taken += u64::from(r.taken);
                given += u64::from(r.given);
                if r.given > 0 {
                    exits.push(Delivery {
                        units: r.given.into(),
                        ..t.delivery()
                    });
                }
                plans.push(r);
            }
            if taken <= u64::from(stock) && given <= u64::from(room) {
                stock -= taken as u32;
                room -= given as u32;
                for (t, r) in self.0.iter_mut().zip(plans) {
                    t.advance(until, r)?;
                    t.supply = 0;
                    t.space = room;
                }
                break;
            }
            // Never use a later unconstrained demand to arbitrate an
            // earlier shortage. After either cut, re-probe the other port.
            let mut cut = until;
            if taken > u64::from(stock) {
                cut = first_full(now, until, stock.into(), &feeds).ok()??;
            }
            if given > u64::from(room) {
                cut = cut.min(first_full(now, until, room.into(), &exits).ok()??);
            }
            if cut <= now {
                return None;
            }
            let old = (stock, room);
            for end in [cut - 1, cut] {
                if end == now {
                    continue;
                }
                let (available, free) = (stock, room);
                for t in &mut self.0 {
                    // Only the contested turn sees earlier lanes' writes.
                    t.supply = if end == cut { stock } else { available };
                    t.space = if end == cut { room } else { free };
                    let r = t.project(end)?;
                    work += r.steps;
                    stock = stock.checked_sub(r.taken)?;
                    room = room.checked_sub(r.given)?;
                    t.advance(end, r)?;
                    t.supply = 0;
                }
                for t in &mut self.0 {
                    t.space = room;
                }
                now = end;
            }
            if !(old.0 > 0 && stock == 0 || old.1 > 0 && room == 0) {
                return None;
            }
        }
        if self.total()? + u64::from(stock) != before {
            return None;
        }
        *supply = Supply {
            stock,
            tank: burn.tank,
        };
        Some((self, work))
    }
}

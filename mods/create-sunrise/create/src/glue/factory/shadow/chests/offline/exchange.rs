//! Size the redo payload for a projected line. These are logical images,
//! never durable chunk revisions or a substitute for slot-level validation.
use super::{Ticket, column, simulate};
use crate::glue::factory::persist;
use factory::math::exchange::{Column, Exchange, Image};
use std::collections::BTreeMap;

impl Ticket {
    fn images(&self) -> Option<BTreeMap<Column, Vec<u8>>> {
        let c = self.shape.controller;
        let line = persist::to_saved(c, &self.belt.to_save());
        let mut images = BTreeMap::<Column, Vec<u8>>::new();
        for (role, pos, n) in [
            (0, self.route.source, self.supply),
            (1, self.route.target, self.space),
            (2, self.inlet_pos, self.cooldown),
            (3, self.press_pos, self.press.ticks as u32),
        ] {
            let b = images.entry(column(pos)).or_default();
            b.push(role);
            for v in pos {
                b.extend(v.to_le_bytes());
            }
            b.extend(n.to_le_bytes());
            if role == 3 {
                b.extend([
                    self.press.mode.index() as u8,
                    self.press.running as u8,
                    self.press.finished as u8,
                ]);
            }
        }
        let b = images.entry(column(c)).or_default();
        let meta = self.metadata(&line)?.to_network_bytes().ok()?;
        b.push(4);
        b.extend((meta.len() as u64).to_le_bytes());
        b.extend(meta);
        b.extend(factory::save::encode(&[line]));
        Some(images)
    }

    pub(super) fn preview_exchange(&self, now: u64, r: &simulate::ResultLine) -> Option<Exchange> {
        let mut after = self.clone();
        after.advance(now, r.clone())?;
        let mut before = self.images()?;
        let mut x = Exchange::new("preview".into());
        for (c, data) in after.images()? {
            let old = before.remove(&c)?;
            if old != data {
                x.add(
                    c,
                    Image {
                        revision: 0,
                        data: old,
                    },
                    data,
                )
                .ok()?;
            }
        }
        Some(x)
    }
}

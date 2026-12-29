//! Per-dimension owner for explicitly closed graphs. An observer or an external
//! event names any member position. No sweep of inactive plants or chunk reads.
use super::{Error, Plant};
use crate::Pos;
use std::collections::{BTreeMap, BTreeSet};

struct Site {
    members: BTreeSet<Pos>,
    plant: Plant,
}

#[derive(Default)]
pub struct Detached {
    sites: BTreeMap<Pos, Site>,
    owner: BTreeMap<Pos, Pos>,
}

impl Detached {
    /// Transfer a plant with all its machine and inventory positions at once.
    /// Return ownership untouched on conflict, including shared warehouses.
    pub fn park(
        &mut self,
        positions: impl IntoIterator<Item = Pos>,
        plant: Plant,
    ) -> Result<(), Box<Plant>> {
        let members: BTreeSet<_> = positions.into_iter().collect();
        let Some(&id) = members.first() else {
            return Err(Box::new(plant));
        };
        if members.iter().any(|pos| self.owner.contains_key(pos)) {
            return Err(Box::new(plant));
        }
        for &pos in &members {
            self.owner.insert(pos, id);
        }
        self.sites.insert(id, Site { members, plant });
        Ok(())
    }

    /// Catch up before applying the caller's change. Deliver all changes in
    /// timestamp order, including ones from trains and other unloaded sites.
    pub fn at(&mut self, pos: Pos, tick: u64) -> Result<&mut Plant, Error> {
        let id = self.owner.get(&pos).ok_or(Error::UnknownSite)?;
        let site = self.sites.get_mut(id).expect("registered owner");
        site.plant.advance_to(tick)?;
        Ok(&mut site.plant)
    }

    /// On any topology change return the entire connected plant for revalidation.
    /// A failed time check leaves it registered, and a second take cannot succeed.
    pub fn resume(&mut self, pos: Pos, tick: u64) -> Result<Plant, Error> {
        self.at(pos, tick)?;
        let site = self
            .sites
            .remove(&self.owner[&pos])
            .expect("registered owner");
        for block in site.members {
            self.owner.remove(&block);
        }
        Ok(site.plant)
    }
}

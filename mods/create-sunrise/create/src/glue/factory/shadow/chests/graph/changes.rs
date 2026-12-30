//! Physical lookups include failed paths. Only confirmed edges join components.
use super::{Dir, Index, Node, Pos, count};

#[cfg(test)]
mod tests;

impl Node {
    pub(super) fn pos(self) -> Pos {
        match self {
            Self::Inventory(p)
            | Self::Inlet(p)
            | Self::Belt(p)
            | Self::Press(p)
            | Self::Outlet(p)
            | Self::Generator(p)
            | Self::Tank(p)
            | Self::Pump(p)
            | Self::Pipe(p)
            | Self::Air(p)
            | Self::Collector(p) => p,
        }
    }
}

impl Index {
    // A block beside an existing pipe can introduce the very first branch.
    // Speed changes only affect the traced path itself. Coalesce before
    // reading the final world at the end of the belt phase.
    pub(in crate::glue::factory::shadow::chests) fn changed(&mut self, pos: Pos) {
        self.nearby(pos, true);
    }

    pub(in crate::glue::factory::shadow::chests) fn flow_changed(&mut self, pos: Pos) {
        self.nearby(pos, false);
    }

    fn nearby(&mut self, pos: Pos, block: bool) {
        self.touch(pos, block);
        for side in Dir::ALL {
            let d = side.offset();
            let Some(x) = pos[0].checked_add(d[0]) else {
                continue;
            };
            let Some(y) = pos[1].checked_add(d[1]) else {
                continue;
            };
            let Some(z) = pos[2].checked_add(d[2]) else {
                continue;
            };
            self.touch([x, y, z], block);
        }
    }

    pub(in crate::glue::factory::shadow::chests) fn speed_changed(&mut self, pos: Pos) {
        self.touch(pos, false);
    }

    // A real physical pickup can change the recipient even if its item
    // entity merged and no longer has a trustworthy launch record.
    pub(super) fn external_transfer(&mut self, target: Pos) {
        self.touch(target, true);
    }

    fn touch(&mut self, p: Pos, block: bool) {
        let Some(lines) = self.watches.get(&p) else {
            return;
        };
        if block && let Some(users) = self.users.get(&Node::Inventory(p)) {
            self.stale_stock.extend(users);
        }
        for &c in lines {
            self.checks.cancel(c);
            if self.pending.insert(c) {
                count("factory.graph_invalidated", 1);
            }
        }
    }

    pub(in crate::glue::factory::shadow::chests) fn needs_stock(&self, c: Pos) -> bool {
        self.stale_stock.contains(&c)
    }

    pub(in crate::glue::factory::shadow::chests) fn sampled(&mut self, c: Pos) {
        if self.stale_stock.remove(&c) {
            self.pending.insert(c);
            count("factory.graph_resampled", 1);
        }
    }
}

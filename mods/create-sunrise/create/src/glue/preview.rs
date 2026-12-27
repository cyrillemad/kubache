//! Terrain for local edits until the server publishes the new models and groups.
//! Never runs in a per-frame draw, never places extra blocks or moves contents.
use super::{client_state, group_id, kinetics::dir_name, logistics::funnel};
use crate::platform::{BlockState, ClientBlockPreviewEvent, ClientHost, HostBlockStates, LevelRef};
use create_engine::Block;
use create_engine::chute;
use create_engine::connected_preview::{self, Kind};
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;

type Pos = [i32; 3];
type Models = Vec<(Pos, BlockState, Option<u64>)>;

struct View<'a> {
    host: &'a dyn ClientHost,
    level: LevelRef,
}

fn step(p: Pos, d: Dir) -> Pos {
    let o = d.offset();
    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
}

fn flag(b: bool) -> &'static str {
    if b { "true" } else { "false" }
}

impl View<'_> {
    fn at(&self, pos: Pos) -> Option<(Block, StateInfo, BlockState)> {
        let state = self.level.block_state(self.host, pos)?;
        let (block, info) = client_state(self.host, state)?;
        Some((block, info, state))
    }

    fn multi(&self, start: Pos, block: Block, axis: Option<Axis>, out: &mut Models) -> Option<()> {
        let kind = match block {
            Block::ItemVault => Kind::Vault(axis?),
            Block::FluidTank | Block::CreativeFluidTank => Kind::Tank,
            _ => return None,
        };
        let f =
            connected_preview::form(kind, start, |p| {
                let state = self.level.block_state(self.host, p)?;
                Some(client_state(self.host, state).is_some_and(|(b, info)| {
                    b == block && (kind == Kind::Tank || info.axis == axis)
                }))
            })?;
        let meta = self.host.block_states();
        let mut models = Vec::new();
        for &p in &f.cells {
            let state = self.level.block_state(self.host, p)?;
            let next = match kind {
                Kind::Tank => {
                    // A boiler, opaque tank or a contents-dependent merge needs the server.
                    if state.property(&meta, "shape").ok().flatten() == Some("plain") {
                        return None;
                    }
                    if let Some(data) = self
                        .host
                        .block_entity(self.level, p)
                        .and_then(|b| b.data(self.host))
                        && let Some(m) = super::fluids::tank_in(&data)
                        && (!m.window || m.tank.amount > 0)
                    {
                        return None;
                    }
                    let shape = f.tank_shape(p);
                    state
                        .with(&meta, "top", flag(shape.top))
                        .ok()?
                        .with(&meta, "bottom", flag(shape.bottom))
                        .ok()?
                        .with(&meta, "shape", shape.shape.name())
                        .ok()?
                }
                Kind::Vault(_) => state.with(&meta, "large", flag(f.width > 2)).ok()?,
            };
            models.push((p, next, Some(group_id(f.origin))));
        }
        out.extend(models);
        Some(())
    }

    fn chute(&self, p: Pos, out: &mut Models) -> Option<()> {
        let (Block::Chute, info, state) = self.at(p)? else {
            return None;
        };
        let meta = self.host.block_states();
        let facing = info.facing.unwrap_or(Dir::Down);
        let shape = chute::Shape::read(state.property(&meta, "shape").ok()??)?;
        // An unloaded chunk must not turn a diagonal into a straight chute.
        let above = step(p, Dir::Up);
        self.level.block_state(self.host, above)?;
        for d in [Dir::North, Dir::South, Dir::West, Dir::East] {
            self.level.block_state(self.host, step(above, d))?;
        }
        if facing != Dir::Down {
            self.level
                .block_state(self.host, chute::target(p, facing))?;
        }
        let funnel_down = self.at(above).is_some_and(|(b, i, _)| {
            matches!(b, Block::BrassFunnel | Block::AndesiteFunnel) && i.facing == Some(Dir::Down)
        });
        let (f, s) = chute::update_state(
            p,
            facing,
            shape,
            |at| match self.at(at)? {
                (Block::Chute, i, _) => Some(i.facing.unwrap_or(Dir::Down)),
                (Block::SmartChute, _, _) => Some(Dir::Down),
                _ => None,
            },
            funnel_down,
        );
        if (f, s) != (facing, shape) {
            let next = state
                .with(&meta, "shape", s.name())
                .ok()?
                .with(&meta, "facing", dir_name(f))
                .ok()?;
            out.push((p, next, None));
        }
        Some(())
    }

    fn funnel(&self, p: Pos, out: &mut Models) -> Option<()> {
        let (b, i, state) = self.at(p)?;
        let next = self.funnel_model(p, b, i, state)?;
        out.push((p, next, None));
        Some(())
    }

    fn funnel_model(
        &self,
        p: Pos,
        b: Block,
        i: StateInfo,
        state: BlockState,
    ) -> Option<BlockState> {
        let f = funnel::funnel_state(b, i)?;
        if f.facing.axis() == Axis::Y {
            return None;
        }
        let below = self.level.block_state(self.host, step(p, Dir::Down))?;
        let support = client_state(self.host, below).and_then(|(b, i)| {
            if let Some(seg) = i.belt
                && seg.transports()
            {
                return Some(Some(seg.facing));
            }
            (matches!(b, Block::Depot | Block::WeightedEjector | Block::ItemDrain)
                || b == Block::MechanicalSaw && i.facing == Some(Dir::Up))
            .then_some(None)
        });
        funnel::shaped(self.host, state, f, support)
    }
}

/// A funnel's swinging flap and filter are submitted separately from terrain.
/// Apply the same support rule to their pose, keeping the real entity and NBT.
pub(crate) fn funnel_parts(
    host: &dyn ClientHost,
    event: &mut super::Submit<'_>,
    block: Block,
    info: StateInfo,
) -> Option<(Block, StateInfo)> {
    if !create_engine::funnel::is_funnel(block) || !event.draw.watch_neighbors() {
        return None;
    }
    let level = host.level(host.dimension())?;
    let model = View { host, level }.funnel_model(event.pos, block, info, event.state)?;
    client_state(host, model)
}

pub(crate) fn changed(host: &dyn ClientHost, event: &mut ClientBlockPreviewEvent<'_>) {
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let view = View { host, level };
    let p = event.pos;
    let new = client_state(host, event.new);
    let old = client_state(host, event.old);
    let Some((b, i)) = new.or(old) else { return };
    if matches!(
        b,
        Block::FluidTank | Block::CreativeFluidTank | Block::ItemVault
    ) {
        if new.is_some() {
            view.multi(p, b, i.axis, event.models);
        } else {
            for d in Dir::ALL {
                let at = step(p, d);
                if !event.models.iter().any(|(q, _, _)| *q == at)
                    && view.at(at).is_some_and(|(block, _, _)| block == b)
                {
                    view.multi(at, b, i.axis, event.models);
                }
            }
        }
        return;
    }
    if matches!(
        b,
        Block::Chute | Block::SmartChute | Block::AndesiteFunnel | Block::BrassFunnel
    ) {
        view.chute(step(p, Dir::Down), event.models);
        if b == Block::Chute
            && let Some(facing) = i.facing
            && facing != Dir::Down
        {
            view.chute(chute::target(p, facing), event.models);
        }
        if new.is_none() && matches!(b, Block::Chute | Block::SmartChute) {
            for d in [Dir::North, Dir::South, Dir::West, Dir::East] {
                view.chute(step(step(p, Dir::Up), d), event.models);
            }
        }
    }
    if create_engine::funnel::is_funnel(b) {
        view.funnel(p, event.models);
    }
    if matches!(
        b,
        Block::Depot
            | Block::WeightedEjector
            | Block::ItemDrain
            | Block::MechanicalSaw
            | Block::Belt
    ) {
        view.funnel(step(p, Dir::Up), event.models);
    }
}

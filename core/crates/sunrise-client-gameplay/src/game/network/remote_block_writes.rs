//! What follows a block a client writes from the server or a prediction (vanilla's
//! `Level.setBlock` on a `ClientLevel`), out of remote.rs, which may not grow: the moving piston
//! it replaces stops, the block parts hear `on_block_state_change` and the mods hear
//! `client_block_changed`.
use crate::game::ClientGame;
use sunrise_core::position::BlockPos;
use sunrise_world::registry::BlockStateId;

impl ClientGame<'_> {
    /// The block at `pos` went from `previous` to `state` in the client's world.
    pub(in crate::game) fn client_block_written(
        &mut self,
        pos: [i32; 3],
        previous: BlockStateId,
        state: BlockStateId,
        predicted: bool,
    ) {
        let at = BlockPos::new(pos[0], pos[1], pos[2]);
        // LevelChunk.setBlockState removes the block entity of a block
        // that changes: the moving piston the client's moveBlocks made
        // stops when the server places what it moved (#3002).
        let facts = self.common.res.facts();
        let moving = |s: BlockStateId| &*facts.get(s).name == "minecraft:moving_piston";
        if moving(previous) && !moving(state) {
            self.forget_moving_piston(at);
            self.client.moving_pistons_stale = true;
        }
        if previous == state {
            return;
        }
        self.client.kept_block_entities.get_mut().block_changed(pos);
        self.update_terrain_previews(pos, previous, state, predicted);
        let listens = |s| {
            sunrise_gameplay_common::game::api_values::block_state::block_listens(
                mod_api::HookId::OnBlockStateChange,
                s,
            )
        };
        // No event values or level adapter while no part listens: one flag check.
        if mod_api::__private::has_scoped_hook(mod_api::HookId::OnBlockStateChange)
            && (listens(previous) || listens(state))
        {
            self.with_level(|_, level, _| level.block_state_change(at, previous, state, predicted));
        }
        // Then the client-wide listeners, a map's invalidation among them.
        if mod_api::__private::listened(mod_api::HookId::ClientBlockChanged)
            && let Some(dimension) = self
                .client
                .remote
                .as_ref()
                .and_then(|r| r.heard_level.as_deref())
        {
            self.native_client_block_changed(dimension, at, previous, state, predicted);
        }
    }
}

use sunrise_gameplay_common::game::GameGameExt1 as _;

#[cfg(feature = "client")]
impl ClientGame<'_> {
    /// Resolve predictions on the main thread. The mesher sees a separate layer,
    /// never a replacement in the world that collision, item use and the next click read.
    fn update_terrain_previews(
        &mut self,
        pos: [i32; 3],
        previous: BlockStateId,
        state: BlockStateId,
        predicted: bool,
    ) {
        let Some(remote) = self.client.remote.as_mut() else {
            return;
        };
        if !remote.terrain_previews.is_empty() {
            let removed: Vec<_> = remote
                .terrain_previews
                .extract_if(|at, (source, _)| *source == pos || *at == pos)
                .map(|(at, _)| at)
                .collect();
            for at in removed {
                self.write_terrain_preview(at, None);
            }
        }
        if !predicted || !mod_api::__private::listened(mod_api::HookId::ClientBlockPreview) {
            return;
        }
        let Ok(index) = sunrise_gameplay_common::game::api_values::block_state::current() else {
            return;
        };
        let (Ok(old), Ok(new)) = (index.to_api(previous), index.to_api(state)) else {
            return;
        };
        let mut models = Vec::new();
        self.native_client_block_preview(mod_api::__private::ClientBlockPreviewCall {
            pos,
            old,
            new,
            models: &mut models,
        });
        for (at, model, group) in models.into_iter().take(512) {
            let [x, y, z] = at;
            if at.iter().zip(pos).any(|(a, b)| a.abs_diff(b) > 32)
                || !self.common.world.is_loaded_at(x, y, z)
            {
                continue;
            }
            let Ok(model) = index.to_engine(model) else {
                continue;
            };
            let current = self.common.world.block(x, y, z);
            let facts = self.common.res.facts();
            if facts.is_air(current) || facts.is_air(model) {
                continue;
            }
            let Some(remote) = self.client.remote.as_mut() else {
                break;
            };
            if remote.terrain_previews.len() >= 4096 && !remote.terrain_previews.contains_key(&at) {
                continue;
            }
            // The server can acknowledge before its block entities publish their groups.
            remote.terrain_previews.insert(at, (pos, 4));
            self.write_terrain_preview(at, Some((model.0, group)));
        }
    }

    pub(in crate::game::client_side) fn expire_terrain_previews(&mut self) {
        let Some(remote) = self.client.remote.as_mut() else {
            return;
        };
        if remote.terrain_previews.is_empty() {
            return;
        }
        let expired: Vec<_> = remote
            .terrain_previews
            .extract_if(|_, (source, left)| {
                if remote.predictions.contains_key(source) {
                    return false;
                }
                *left -= 1;
                *left == 0
            })
            .map(|(at, _)| at)
            .collect();
        for at in expired {
            self.write_terrain_preview(at, None);
        }
    }

    fn write_terrain_preview(&mut self, [x, y, z]: [i32; 3], value: Option<(u32, Option<u64>)>) {
        let world = &mut self.common.world;
        let Some(chunk) = world.chunks.get_mut(&(x >> 4, z >> 4)) else {
            return;
        };
        let Some(key) = chunk.dynamic_cell(x & 15, y, z & 15) else {
            return;
        };
        if chunk.terrain_previews.get(&key).copied() == value {
            return;
        }
        let chunk = std::sync::Arc::make_mut(chunk);
        if let Some(value) = value {
            chunk.terrain_previews.insert(key, value);
        } else {
            chunk.terrain_previews.remove(&key);
        }
        let min_y = chunk.min_y();
        let sections = chunk.sections.len() as i32;
        world.mark_remesh_at(x, y, z, min_y, sections, true);
    }
}

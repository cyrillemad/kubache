//! Terrain following a predicted client edit.

pub trait Hooks {
    /// Immediately after a remote client predicts a block change at `pos`, append nearby
    /// terrain models and optional connected-texture groups to show while waiting for
    /// the server. Each entry is (world position, model state, optional group override).
    /// Only loaded non-air cells within 32 blocks on each axis are eligible. The first
    /// 512 entries are considered. No collision, block entity, inventory or level data
    /// changes. Rejection removes the preview. On acceptance a short grace period lets
    /// deferred server shape updates arrive. Client only, beyond NeoForge.
    #[hook(
        receiver = "read",
        dispatch = "api_carrier",
        side = "client",
        contract = "collect",
        out = "models",
        neoforge = "none (client terrain prediction)"
    )]
    fn client_block_preview(
        pos: [i32; 3],
        old: BlockState,
        new: BlockState,
        models: &mut Vec<([i32; 3], BlockState, Option<u64>)>,
    );
}

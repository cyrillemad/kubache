use crate::game::client_side::native_scene::{SceneBlock, SceneSection};
use sunrise_gameplay_common::game::api_values::block_state;

/// Prepare borrowed scene blocks, with a refusal naming the invalid block.
/// Conversion allocates one engine vector per scene draw, but never clones entity
/// identifiers or saved fields, and never resolves names.
#[cfg(feature = "client")]
pub fn scene_blocks(
    blocks: &[mod_api::SceneBlock],
) -> Result<Vec<SceneBlock<'_>>, mod_api::SceneError> {
    if blocks.len() > mod_api::SCENE_MAX_BLOCKS {
        return Err(mod_api::SceneError::TooManyBlocks);
    }
    let index = block_state::current().map_err(|_| mod_api::SceneError::Unavailable)?;
    (0u32..)
        .zip(blocks)
        .map(|(at, block)| {
            Ok(SceneBlock {
                pos: block.pos,
                state: index
                    .to_engine(block.state)
                    .map_err(|_| mod_api::SceneError::BadBlock { index: at })?,
                entity: block.entity.as_ref(),
            })
        })
        .collect()
}

/// Prepare a scene's sections as [`scene_blocks`] prepares its blocks; `blocks` are the scene's
/// own, counted against the same cap.
#[cfg(feature = "client")]
pub fn scene_sections(
    sections: &[mod_api::SceneSection],
    blocks: usize,
) -> Result<Vec<SceneSection<'_>>, mod_api::SceneError> {
    let total = sections.iter().map(|s| s.blocks.len()).sum::<usize>();
    if total.saturating_add(blocks) > mod_api::SCENE_MAX_BLOCKS {
        return Err(mod_api::SceneError::TooManyBlocks);
    }
    (0u32..)
        .zip(sections)
        .map(|(index, section)| {
            let finite = section.brightness.is_finite()
                && section.transform.iter().flatten().all(|v| v.is_finite());
            if !finite {
                return Err(mod_api::SceneError::BadSection { index });
            }
            let blocks = scene_blocks(&section.blocks).map_err(|error| match error {
                mod_api::SceneError::BadBlock { .. } => mod_api::SceneError::BadSection { index },
                other => other,
            })?;
            Ok(SceneSection::new(
                blocks,
                section.transform,
                section.brightness,
            ))
        })
        .collect()
}

//! Validates the complete visual batch before importing original bytes into Timeline.
use std::io::Read;

use thiserror::Error;

use crate::vision::{
    self, ImageInput, MAX_FILE_BYTES, Perspective, Trigger, VisualProvenance, VisualSource,
    VisualValidationError,
};

use super::storage::assets::{TimelineAssetError, TimelineAssetRef, TimelineAssetStore};

#[derive(Debug, Error)]
pub(crate) enum VisualError {
    #[error("invalid visual image: {0}")]
    Invalid(String),
    #[error(transparent)]
    Asset(#[from] TimelineAssetError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<VisualValidationError> for VisualError {
    fn from(error: VisualValidationError) -> Self {
        match error {
            VisualValidationError::Invalid(reason) => Self::Invalid(reason),
            VisualValidationError::TooLarge => Self::Asset(TimelineAssetError::TooLarge),
        }
    }
}

pub(crate) struct PreparedVisual {
    pub assets: Vec<TimelineAssetRef>,
    pub provenance: VisualProvenance,
}

pub(crate) fn read_visual_file(
    store: &TimelineAssetStore,
    reader: impl Read,
) -> Result<Vec<u8>, VisualError> {
    let limit = store.max_bytes().min(MAX_FILE_BYTES as u64);
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(TimelineAssetError::TooLarge.into());
    }
    Ok(bytes)
}

pub(crate) fn prepare(
    store: &TimelineAssetStore,
    source: VisualSource,
    perspective: Perspective,
    trigger: Trigger,
    frames: &[ImageInput<'_>],
) -> Result<PreparedVisual, VisualError> {
    vision::validate_batch(source, store.max_bytes(), frames)?;
    let assets = frames
        .iter()
        .map(|frame| store.import(frame.media_type, frame.bytes))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PreparedVisual {
        assets,
        provenance: VisualProvenance::new(source, perspective, trigger, frames.len()),
    })
}

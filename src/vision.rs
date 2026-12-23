//! Visual byte validation and provenance, independent of storage and transport.
use std::io::Cursor;

use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use serde::Serialize;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

pub(crate) const MAX_CAPTURE_FRAMES: usize = 4;
pub(crate) const MAX_GAME_CAMERA_FRAMES: usize = 8;
pub(crate) const MAX_TV_FRAMES: usize = 8;
pub(crate) const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CAPTURE_PIXELS: u64 = 4096 * 2048;
const MAX_FILE_PIXELS: u64 = 8192 * 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VisualSource {
    File,
    Screen,
    Webcam,
    Easel,
    MitaCamera,
    TvObserver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Perspective {
    Player,
    Character,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger {
    ExplicitSend,
    OnDemand,
    PlayerTurn,
    AutomaticReaction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Representation {
    Text,
    Frame,
    Sequence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct VisualProvenance {
    source: VisualSource,
    perspective: Perspective,
    representation: Representation,
    trigger: Trigger,
}

impl VisualProvenance {
    pub(crate) fn new(
        source: VisualSource,
        perspective: Perspective,
        trigger: Trigger,
        count: usize,
    ) -> Self {
        Self {
            source,
            perspective,
            representation: match count {
                0 => Representation::Text,
                1 => Representation::Frame,
                _ => Representation::Sequence,
            },
            trigger,
        }
    }
}

#[derive(Debug)]
pub(crate) enum VisualValidationError {
    Invalid(String),
    TooLarge,
}

impl VisualSource {
    fn byte_limit(self) -> usize {
        match self {
            Self::File | Self::Easel => MAX_FILE_BYTES,
            _ => MAX_CAPTURE_BYTES,
        }
    }

    fn decoded_limits(self) -> (u32, u64) {
        match self {
            Self::File | Self::Easel => (8192, MAX_FILE_PIXELS),
            _ => (4096, MAX_CAPTURE_PIXELS),
        }
    }
}

pub(crate) struct ImageInput<'a> {
    pub media_type: &'a str,
    pub bytes: &'a [u8],
}

pub(crate) fn validate_batch(
    source: VisualSource,
    max_asset_bytes: u64,
    frames: &[ImageInput<'_>],
) -> Result<(), VisualValidationError> {
    let max_frames = match source {
        VisualSource::File | VisualSource::Easel => 1,
        VisualSource::TvObserver => MAX_TV_FRAMES,
        VisualSource::MitaCamera => MAX_GAME_CAMERA_FRAMES,
        _ => MAX_CAPTURE_FRAMES,
    };
    if frames.is_empty() || frames.len() > max_frames {
        return Err(VisualValidationError::Invalid("invalid frame count".into()));
    }
    for frame in frames {
        if frame.bytes.len() as u64 > max_asset_bytes || frame.bytes.len() > source.byte_limit() {
            return Err(VisualValidationError::TooLarge);
        }
        validate(source, frame)?;
    }
    Ok(())
}

fn validate(source: VisualSource, frame: &ImageInput<'_>) -> Result<(), VisualValidationError> {
    let format = match frame.media_type {
        "image/jpeg" => ImageFormat::Jpeg,
        "image/png" => ImageFormat::Png,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        _ => {
            return Err(VisualValidationError::Invalid(
                "unsupported media type".into(),
            ));
        }
    };
    match (source, format) {
        (VisualSource::File, _)
        | (_, ImageFormat::Jpeg)
        | (VisualSource::Easel, ImageFormat::Png) => {}
        (VisualSource::Easel, _) => {
            return Err(VisualValidationError::Invalid(
                "easel drawing must be JPEG or PNG".into(),
            ));
        }
        _ => {
            return Err(VisualValidationError::Invalid(
                "capture must be JPEG".into(),
            ));
        }
    }
    if image::guess_format(frame.bytes).ok() != Some(format) {
        return Err(VisualValidationError::Invalid(
            "image bytes do not match declared format".into(),
        ));
    }
    let (max_dimension, max_pixels) = source.decoded_limits();
    let check_dimensions = |width: u64, height: u64| {
        if width == 0
            || height == 0
            || width > u64::from(max_dimension)
            || height > u64::from(max_dimension)
            || width.saturating_mul(height) > max_pixels
        {
            return Err(VisualValidationError::Invalid(
                "image exceeds decoded pixel limit".into(),
            ));
        }
        Ok(())
    };
    if format == ImageFormat::Jpeg {
        if !frame.bytes.ends_with(&[255, 217]) {
            return Err(VisualValidationError::Invalid("incomplete JPEG".into()));
        }
        let options = DecoderOptions::default()
            .set_max_width(max_dimension as usize)
            .set_max_height(max_dimension as usize)
            .set_strict_mode(true)
            .set_use_unsafe(false)
            .jpeg_set_max_scans(64);
        let mut decoder = JpegDecoder::new_with_options(Cursor::new(frame.bytes), options);
        decoder
            .decode_headers()
            .map_err(|e| VisualValidationError::Invalid(format!("JPEG: {e:?}")))?;
        let (width, height) = decoder
            .dimensions()
            .ok_or_else(|| VisualValidationError::Invalid("JPEG has no dimensions".into()))?;
        check_dimensions(width as u64, height as u64)?;
        decoder
            .decode()
            .map_err(|e| VisualValidationError::Invalid(format!("JPEG: {e:?}")))?;
    } else {
        let mut reader = ImageReader::with_format(Cursor::new(frame.bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(max_dimension);
        limits.max_image_height = Some(max_dimension);
        limits.max_alloc = Some(max_pixels * 8);
        reader.limits(limits);
        let decoder = reader
            .into_decoder()
            .map_err(|e| VisualValidationError::Invalid(e.to_string()))?;
        let (width, height) = decoder.dimensions();
        check_dimensions(u64::from(width), u64::from(height))?;
        // Decode the primary image, not merely its signature or dimensions.
        let size = decoder.total_bytes();
        if size > max_pixels * 8 {
            return Err(VisualValidationError::Invalid(
                "image exceeds decoded byte limit".into(),
            ));
        }
        let mut decoded = vec![0; size as usize];
        decoder
            .read_image(&mut decoded)
            .map_err(|e| VisualValidationError::Invalid(e.to_string()))?;
    }
    Ok(())
}

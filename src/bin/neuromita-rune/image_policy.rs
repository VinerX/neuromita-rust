//! Static, display-sized decode policy shared by desktop media owners.
use rune::ImageLimits;

pub(super) fn physical_side(points: f32, scale: f32, cap: u32) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (points * scale).ceil().clamp(1.0, cap as f32) as u32
}

pub(super) fn static_limits(output_side: u32, source_pixels: u64) -> ImageLimits {
    let pixels = u64::from(output_side).pow(2);
    ImageLimits::new()
        .with_max_side(output_side)
        .with_max_pixels(pixels)
        .with_max_alloc(pixels * 4)
        .with_max_source_side(8192)
        .with_max_source_pixels(source_pixels)
        .with_max_source_alloc(source_pixels * 4)
        .with_first_frame_only(true)
}

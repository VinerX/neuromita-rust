//! Shared CPU paint oracle for desktop diagnostics; never used by the native host.
use rune::{
    Runtime,
    render::{
        Instance,
        cpu_boot::{CpuPainter, NeedsGpu, Scene, Target},
    },
};

pub(super) fn raster<S: 'static>(
    rt: &mut Runtime<S>,
    instances: &[Instance],
    px: [u32; 2],
) -> Result<Vec<u8>, NeedsGpu> {
    for index in 0..rt.images.pages.len() {
        rt.images
            .drain_page_uploads(index, false, |_, _, _, _, _| {});
    }
    let mut painter = CpuPainter::new(2);
    painter.fill_masks(&mut rt.text.atlas);
    let scene = Scene::new(
        instances,
        &rt.text.atlas,
        &rt.images,
        (px[0], px[1]),
        rt.clear_color(),
    )
    .srgb_blend(rt.srgb_blend())
    .fade_stops(rt.fade_stops())
    .font_smoothing(rt.font_smoothing())
    .native_surfaces(!rt.surfaces().is_empty());
    let mut pixels = vec![0; px[0] as usize * px[1] as usize * 4];
    painter.paint(&scene, &mut Target::new(&mut pixels, px[0], px[1]))?;
    Ok(pixels)
}

pub(super) fn compare_pixels(a: &[u8], b: &[u8], px: [u32; 2]) -> (usize, u8, Option<[usize; 4]>) {
    assert_eq!(a.len(), px[0] as usize * px[1] as usize * 4);
    assert_eq!(a.len(), b.len());
    let mut count = 0;
    let mut max = 0;
    let mut bounds = None::<[usize; 4]>;
    for (i, (a, b)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
    {
        let delta = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        if delta > 0 {
            count += 1;
            max = max.max(delta);
            let x = i % px[0] as usize;
            let y = i / px[0] as usize;
            bounds = Some(match bounds {
                None => [x, y, x, y],
                Some([l, t, r, b]) => [l.min(x), t.min(y), r.max(x), b.max(y)],
            });
        }
    }
    (count, max, bounds)
}

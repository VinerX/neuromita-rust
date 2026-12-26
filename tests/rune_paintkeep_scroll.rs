#![cfg(all(feature = "rune-ui", debug_assertions))]

//! Headless Rune scroll-copy regression; compare actual copies to fresh paint before rasterization.
use rune::{
    Color, Cx, El, Env, GrowthSpec, LineCap, Path, Runtime, ScrollFade, ScrollSpec, Shape,
    Transition, col, el, render::KIND_TRIANGLE, row, text,
};

#[derive(Clone, Copy, Debug)]
struct Probe {
    kind: u8,
    virtual_rows: bool,
    fade: bool,
    transition: bool,
    text: bool,
    count: usize,
}
const BG: Color = Color {
    r: 0.18,
    g: 0.09,
    b: 0.21,
    a: 0.95,
};
const BORDER: Color = Color {
    r: 1.0,
    g: 0.5,
    b: 0.75,
    a: 0.27,
};
fn bubble([w, h]: [f32; 2], stroke: bool) -> Shape {
    let x = 8.5;
    let end = w - 0.5;
    let y = 0.5;
    let bottom = h - 0.5;
    let r = 12.0f32
        .min(((end - x) / 2.0).max(0.0))
        .min(((bottom - y) / 2.0).max(0.0));
    if end <= x || bottom <= y {
        return Shape::new();
    }
    let path = Path::new()
        .move_to([x + r, y])
        .line_to([end - r, y])
        .quad_to([end, y], [end, y + r])
        .line_to([end, bottom - r])
        .quad_to([end, bottom], [end - r, bottom])
        .line_to([x, bottom])
        .line_to([0.5, bottom])
        .line_to([x, bottom - 12.0])
        .line_to([x, y + r])
        .quad_to([x, y], [x + r, y])
        .close();
    let shape = Shape::new().fill_path(&path, BG);
    if stroke {
        shape.stroke_path(&path, 1.0, LineCap::Butt, BORDER)
    } else {
        shape
    }
}
fn item(p: &Probe, i: usize) -> El {
    let mut card = col()
        .w(180.0)
        .h(44.0 + ((i % 3) as f32) * 0.375)
        .padding(10.0);
    card = match p.kind {
        0 => card.fill(BG).radius(12.0).border(1.0, BORDER),
        1 => card.shape_with(|_, _| {
            #[expect(
                clippy::approx_constant,
                reason = "Preserve the exact subpixel coordinate of the scroll regression fixture"
            )]
            const VERTEX_Y: f32 = 3.14159;
            Shape::new().triangles(
                vec![[8.125, VERTEX_Y], [172.2, 5.13], [50.81, 33.71]],
                vec![BG],
            )
        }),
        2 => card.shape_with(|size, _| bubble(size, false)),
        3 => card.shape_with(|size, _| bubble(size, true)),
        4 => card.shape_with(|_, _| {
            Shape::new().stroke_path(
                &Path::new().move_to([10.0, 5.0]).line_to([140.0, 37.0]),
                1.0,
                LineCap::Butt,
                BORDER,
            )
        }),
        5 => card.shape_with(|_, _| {
            Shape::new().stroke_path(
                &Path::new().move_to([10.0, 5.0]).line_to([140.0, 5.0]),
                1.0,
                LineCap::Butt,
                BORDER,
            )
        }),
        6 => card.shape_with(|_, _| {
            Shape::new().stroke_path(
                &Path::new()
                    .move_to([10.0, 5.0])
                    .line_to([140.0, 37.0])
                    .line_to([150.0, 8.0]),
                1.0,
                LineCap::Butt,
                BORDER,
            )
        }),
        7 => card.shape_with(|_, _| {
            Shape::new().stroke_path(
                &Path::new()
                    .move_to([10.0, 5.0])
                    .line_to([140.0, 37.0])
                    .line_to([150.0, 8.0]),
                1.0,
                LineCap::Butt,
                Color { a: 1.0, ..BORDER },
            )
        }),
        _ => unreachable!(),
    };
    if p.text {
        card = card.child(text(format!("UI history fixture {i}")).selectable(true));
    }
    let mut line = row()
        .key(format!("r{i}"))
        .w_full()
        .py(4.0)
        .gap(8.0)
        .items_end()
        .child(el().size(36.0, 36.0))
        .child(card);
    if p.transition {
        line = line.transition(Transition::offset(0.0, 6.0).combined(Transition::opacity()));
    }
    line
}
fn view(p: &Probe, _: &mut Cx<Probe>) -> El {
    let mut rows = col()
        .key("rows")
        .w_full()
        .gap(10.0)
        .growth(GrowthSpec::default());
    if p.virtual_rows {
        rows = rows
            .virtual_rows(p.count, 72.0, |_: &Probe, i| format!("r{i}").into(), item)
            .virtual_rows_append_only();
    } else {
        rows = rows.children((0..p.count).map(|i| item(p, i)));
    }
    let mut scroll = col()
        .key("scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor();
    if p.fade {
        scroll =
            scroll.scroll_fade(ScrollFade::strength(28.0).with_end(ScrollFade::strength(12.0)));
    }
    col()
        .w_full()
        .h_full()
        .child(scroll.child(col().w_full().py(12.0).px(2.0).child(rows)))
}
#[derive(Default)]
struct Comparison {
    max_delta: f64,
    geometry_differences: usize,
    other_differences: usize,
    out_of_tolerance: usize,
    length_differences: usize,
    moved_frames: usize,
    phase_max: [f64; 4],
}

fn compare(fresh: &Runtime<Probe>, copied: &Runtime<Probe>, result: &mut Comparison, phase: usize) {
    let a = fresh.instances();
    let b = copied.instances();
    if a.len() != b.len() {
        result.length_differences += 1;
        return;
    }
    for (x, y) in a.iter().zip(b) {
        let triangle = x.params[1] == KIND_TRIANGLE && y.params[1] == KIND_TRIANGLE;
        for (field, av, bv) in [
            (0, x.rect, y.rect),
            (1, x.radii, y.radii),
            (2, x.fill, y.fill),
            (3, x.border, y.border),
            (4, x.params, y.params),
            (5, x.uv, y.uv),
            (6, x.clip, y.clip),
        ] {
            for i in 0..4 {
                if av[i].to_bits() == bv[i].to_bits() {
                    continue;
                }
                let geometry = triangle
                    && match field {
                        0 | 1 => i == 1 || i == 3,
                        5 => i == 1,
                        _ => false,
                    };
                if geometry && av[i].is_finite() && bv[i].is_finite() {
                    let delta = (f64::from(av[i]) - f64::from(bv[i])).abs();
                    result.geometry_differences += 1;
                    result.max_delta = result.max_delta.max(delta);
                    result.phase_max[phase] = result.phase_max[phase].max(delta);
                    if delta > 0.00005 {
                        result.out_of_tolerance += 1;
                    }
                } else {
                    result.other_differences += 1;
                }
            }
        }
        if x.fade != y.fade {
            result.other_differences += 1;
        }
    }
}

fn pair(p: Probe, scale: f32) -> (Runtime<Probe>, Runtime<Probe>) {
    let mut fresh = Runtime::new(p, view, (600.0, 400.0), Env::new(true, scale));
    let mut copied = Runtime::new(p, view, (600.0, 400.0), Env::new(true, scale));
    fresh.set_paint_keep_strict(true);
    copied.set_paint_keep_copies(true);
    for rt in [&mut fresh, &mut copied] {
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update_if(|s, tx| {
            tx.scroll_center_in_instant("scroll", format!("r{}", s.count / 2));
            true
        });
        for _ in 0..8 {
            rt.frame(0.016);
        }
    }
    (fresh, copied)
}

fn record(
    fresh: &Runtime<Probe>,
    copied: &Runtime<Probe>,
    result: &mut Comparison,
    previous: &mut f64,
    phase: usize,
) {
    let y = fresh.scroll_offset_f64("scroll").unwrap().1;
    assert_eq!(
        y,
        copied.scroll_offset_f64("scroll").unwrap().1,
        "scroll offsets diverged"
    );
    result.moved_frames += usize::from(y != *previous);
    *previous = y;
    compare(fresh, copied, result, phase);
}

fn assert_comparison(result: &Comparison, scale: f32, kind: u8, name: &str) {
    println!(
        "PAINTKEEP {name} scale={scale} kind={kind} moved={} differing_geometry={} max={:.12} phases={:?} other={} over_limit={} count_diff={}",
        result.moved_frames,
        result.geometry_differences,
        result.max_delta,
        result.phase_max,
        result.other_differences,
        result.out_of_tolerance,
        result.length_differences
    );
    assert!(result.moved_frames > 0, "probe must actually scroll");
    assert_eq!(result.length_differences, 0, "instance count changed");
    assert_eq!(result.other_differences, 0, "non-admitted fields changed");
    assert_eq!(
        result.out_of_tolerance, 0,
        "actual copies exceeded absolute geometry bound"
    );
}

#[test]
fn paintkeep_original_stroke_reproduction() {
    let base = Probe {
        kind: 3,
        virtual_rows: false,
        fade: false,
        transition: false,
        text: false,
        count: 100,
    };
    for scale in [1.0, 1.25] {
        for kind in [0, 2, 3, 6, 7] {
            let (mut fresh, mut copied) = pair(Probe { kind, ..base }, scale);
            let mut result = Comparison::default();
            let mut previous = fresh.scroll_offset_f64("scroll").unwrap().1;
            for step in 0..40 {
                for rt in [&mut fresh, &mut copied] {
                    if step < 24 {
                        rt.wheel(250.0, 200.0, if step < 16 { -23.0 } else { 23.0 });
                    }
                    if step == 24 {
                        rt.set_viewport((500.0, 340.0), scale);
                    }
                    rt.frame(0.016);
                }
                record(&fresh, &copied, &mut result, &mut previous, step / 10);
            }
            assert_eq!(fresh.paint_keep_mismatches(), 0);
            assert_comparison(&result, scale, kind, "original");
        }
    }
}

#[test]
fn paintkeep_repeated_scroll_copy_drift() {
    let base = Probe {
        kind: 3,
        virtual_rows: false,
        fade: false,
        transition: false,
        text: false,
        count: 100,
    };
    for scale in [1.0, 1.25] {
        for kind in [3, 6] {
            let (mut fresh, mut copied) = pair(Probe { kind, ..base }, scale);
            let mut result = Comparison::default();
            let mut previous = fresh.scroll_offset_f64("scroll").unwrap().1;
            for step in 0..1024 {
                for rt in [&mut fresh, &mut copied] {
                    rt.wheel(250.0, 200.0, if step % 32 < 16 { -23.0 } else { 23.0 });
                    rt.frame(0.016);
                }
                record(&fresh, &copied, &mut result, &mut previous, step / 256);
            }
            assert_eq!(fresh.paint_keep_mismatches(), 0);
            assert_comparison(&result, scale, kind, "repeated-wheel");
        }
    }
}

#[test]
fn paintkeep_repeated_exact_offset_roundtrips() {
    let base = Probe {
        kind: 6,
        virtual_rows: false,
        fade: false,
        transition: false,
        text: false,
        count: 100,
    };
    for scale in [1.0, 1.25] {
        let (mut fresh, mut copied) = pair(base, scale);
        let center = fresh.scroll_offset_f64("scroll").unwrap().1;
        let mut previous = center;
        let mut result = Comparison::default();
        for step in 0..1024 {
            let t = step % 128;
            let offset = center + (if t < 64 { t } else { 128 - t }) as f64 / f64::from(scale);
            for rt in [&mut fresh, &mut copied] {
                rt.update_if(|_, tx| {
                    tx.scroll_to_instant_f64("scroll", 0.0, offset);
                    false
                });
                rt.frame(0.016);
            }
            record(&fresh, &copied, &mut result, &mut previous, step / 256);
        }
        assert_eq!(fresh.paint_keep_mismatches(), 0);
        assert_comparison(&result, scale, base.kind, "exact-offset-roundtrips");
    }
}

use super::super::strings;
use super::super::{
    components::{button, header},
    state::{Page, State},
    theme::*,
};
use super::super::{features::releases::Surface, release_state::ReleaseIntent};
use neuromita::presentation::ReleaseLoadState;
use rune::{El, ScrollSpec, col, row};
pub fn view(s: &State) -> El {
    view_impl(s, true)
}

const RELEASE_LAYER: rune::present::RetainedLayerId = rune::present::RetainedLayerId(0x4e4d_0001);

fn view_impl(s: &State, retained: bool) -> El {
    let Some(feed) = s.release_read(Surface::Full) else {
        return rune::el();
    };
    let binding = feed.binding;
    let mut list = col().w_full().gap(12.0);
    if feed.records.is_empty()
        || matches!(
            feed.state,
            ReleaseLoadState::Loading | ReleaseLoadState::Failed(_)
        )
    {
        list = list.child(
            panel().padding(22.0).child(
                body(match feed.state {
                    ReleaseLoadState::Loading => s.t(strings::releases_loading()),
                    ReleaseLoadState::Failed(error) => error.to_string(),
                    _ => s.t(strings::releases_empty()),
                })
                .wrap(),
            ),
        );
    }
    for record in feed.records.iter() {
        let open_id = record.id.clone();
        let id = record.id.clone();
        let expanded = feed.expanded == Some(id.as_str());
        let local = |ru: &str, en: &str| {
            if s.locale.as_str() == "ru" {
                ru.to_owned()
            } else {
                en.to_owned()
            }
        };
        list = list.child(
            panel()
                .key(&record.id)
                .padding(18.0)
                .gap(10.0)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(heading(&record.title).grow(1.0).wrap())
                        .child(label(&record.date, 12.0, 500.0, MUTED))
                        .children(
                            record
                                .prerelease
                                .then(|| eyebrow(local("Предрелиз", "Prerelease"))),
                        ),
                )
                .child(
                    body(if expanded {
                        &record.details
                    } else {
                        &record.summary
                    })
                    .wrap_anywhere()
                    .selectable(true),
                )
                .child(
                    row()
                        .justify_end()
                        .gap(8.0)
                        .child(
                            button(
                                &format!("release-details-{id}"),
                                if expanded {
                                    local("Свернуть", "Collapse")
                                } else {
                                    local("Подробнее", "Details")
                                },
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                                s.release_intent(binding, ReleaseIntent::Toggle(&id), tx)
                            })
                            .build(),
                        )
                        .child(
                            button(
                                &format!("release-open-{}", record.id),
                                s.t(strings::releases_open()),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                                s.release_intent(binding, ReleaseIntent::Open(&open_id), tx)
                            })
                            .build(),
                        ),
                ),
        );
    }
    let viewport = col()
        .key("release-scroll")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list);
    let viewport = if retained {
        viewport.retained_layer(
            rune::present::RetainedLayerSpec::new(RELEASE_LAYER).with_scroll(
                rune::present::ScrollConfig::vertical(
                    rune::present::PopulatedRange::default(),
                    0.0,
                ),
            ),
        )
    } else {
        viewport
    };
    col()
        .key("page-releases")
        .w_full()
        .h_full()
        .padding(PAGE_PAD)
        .gap(20.0)
        .fill(c(BACKGROUND))
        .child(
            row()
                .items_center()
                .child(header(s, Page::Releases, s.t(strings::releases_subtitle())).grow(1.0))
                .child(
                    button(
                        "refresh-releases",
                        s.t(strings::refresh()),
                        std::convert::identity,
                    )
                    .disabled(!feed.can_refresh)
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.release_intent(binding, ReleaseIntent::Refresh, tx);
                    })
                    .build(),
                ),
        )
        .child(viewport)
}

#[cfg(test)]
mod retained_tests {
    use super::*;
    use neuromita::{presentation::ReleasesSnapshot, releases::ReleaseRecord};
    use rune::{Cx, Env, Runtime};
    use std::sync::Arc;

    fn fixture(count: usize) -> State {
        let mut s = State::fixture();
        s.navigate(Page::Releases);
        s.release_ui.observe(Arc::new(ReleasesSnapshot {
            closed: false,
            state: ReleaseLoadState::Ready,
            records: (0..count)
                .map(|i| ReleaseRecord {
                    id: format!("release-{i}"),
                    title: format!("Release {i}"),
                    date: "2026-12-10".into(),
                    summary: format!("Changes in release {i}\nMore information."),
                    details: "Expanded release details. ".repeat(80),
                    url: "https://example.invalid/release".into(),
                    prerelease: i % 3 == 0,
                })
                .collect::<Vec<_>>()
                .into(),
        }));
        s
    }
    fn full(s: &State, cx: &mut Cx<State>) -> El {
        if s.page == Page::Releases {
            rune_kit::root(
                super::super::super::shell(s, view_impl(s, false)),
                std::iter::empty(),
            )
        } else {
            super::super::super::view(s, cx)
        }
    }
    fn settle(rt: &mut Runtime<State>) {
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }
    fn raster(
        rt: &mut Runtime<State>,
        instances: &[rune::render::Instance],
        px: [u32; 2],
    ) -> Vec<u8> {
        use rune::render::cpu_boot::{CpuPainter, Scene, Target};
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
        let mut out = vec![0; px[0] as usize * px[1] as usize * 4];
        painter
            .paint(&scene, &mut Target::new(&mut out, px[0], px[1]))
            .unwrap();
        out
    }
    fn compare_pixels(a: &[u8], b: &[u8], px: [u32; 2]) -> (usize, u8, Option<[usize; 4]>) {
        let mut count = 0;
        let mut max = 0;
        let mut bounds = None::<[usize; 4]>;
        for (i, (a, b)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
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
    fn release_control_runtime(count: usize, retained: bool) -> Runtime<State> {
        let view: fn(&State, &mut Cx<State>) -> El = if retained {
            super::super::super::view
        } else {
            full
        };
        let mut rt = Runtime::new(fixture(count), view, (1120., 680.), Env::new(true, 1.25));
        rt.set_paint_keep_strict(true);
        rt.add_font(
            include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        settle(&mut rt);
        rt.frame(0.016);
        assert!(!rt.settled());
        for i in 0..rt.images.pages.len() {
            rt.images.drain_page_uploads(i, false, |_, _, _, _, _| {});
        }
        assert!(rt.images.dirty_images().is_none());
        rt
    }

    fn assert_release_control_pixels(
        a: &mut Runtime<State>,
        b: &mut Runtime<State>,
        px: [u32; 2],
        phase: &str,
    ) {
        let ai = a.instances().to_vec();
        let bi = b.instances().to_vec();
        let diff = compare_pixels(&raster(a, &ai, px), &raster(b, &bi, px), px);
        println!(
            "{phase}: pixels={diff:?}, clocks={:?}, scroll={:?}",
            (a.clock(), b.clock()),
            (
                a.scroll_offset_f64("release-scroll"),
                b.scroll_offset_f64("release-scroll")
            )
        );
        assert_eq!(
            a.scroll_offset_f64("release-scroll"),
            b.scroll_offset_f64("release-scroll"),
            "{phase}"
        );
        assert_eq!(diff, (0, 0, None), "{phase}");
        assert_eq!(a.paint_keep_mismatches(), 0, "{phase}");
        assert_eq!(b.paint_keep_mismatches(), 0, "{phase}");
    }

    #[test]
    fn rune_release_ordinary_resize_control() {
        let mut rt = release_control_runtime(30, false);
        assert!(rt.present_layer_content(RELEASE_LAYER).is_none());
        rt.set_viewport((1040., 640.), 1.25);
        settle(&mut rt);
        assert_eq!(rt.paint_keep_mismatches(), 0);
    }

    fn finish_notch(a: &mut Runtime<State>, b: &mut Runtime<State>) {
        for frame in 0..=120 {
            let active = (a.animating(), b.animating());
            if frame == 0 || active == (false, false) {
                println!("notch frame +{frame}: animating={active:?}");
            }
            if active == (false, false) {
                return;
            }
            assert!(
                frame < 120,
                "notch still animating after 120 frames: {active:?}"
            );
            a.frame(1.0 / 120.0);
            b.frame(1.0 / 120.0);
        }
    }

    fn release_notch_control(retained: bool, arm: bool, post_landing: bool) {
        let px = [1400, 850];
        let mut a = release_control_runtime(100, retained);
        let mut b = release_control_runtime(100, false);
        assert_release_control_pixels(&mut a, &mut b, px, "before wheel");
        if arm {
            a.present_arm_pose_headless(px).unwrap();
        }
        let (_, y) = a.find("release-scroll").unwrap();
        for rt in [&mut a, &mut b] {
            assert!(rt.wheel_glide());
            rt.wheel_event(rune::WheelEvent::new(0., -120.).at(650., y).notch(true));
        }
        if arm {
            let plan = a.present_step_pose_headless(px).unwrap();
            assert_eq!(plan.layer_id, RELEASE_LAYER);
        } else {
            a.frame(1.0 / 120.0);
        }
        b.frame(1.0 / 120.0);
        println!(
            "matched first step: clocks={:?} scroll={:?}",
            (a.clock(), b.clock()),
            (
                a.scroll_offset_f64("release-scroll"),
                b.scroll_offset_f64("release-scroll")
            )
        );
        for rt in [&mut a, &mut b] {
            settle(rt);
        }
        assert!(b.scroll_offset_f64("release-scroll").unwrap().1 > 0.);
        if post_landing {
            let ai = a.instances().to_vec();
            let bi = b.instances().to_vec();
            let landing = compare_pixels(&raster(&mut a, &ai, px), &raster(&mut b, &bi, px), px);
            let clocks = (a.clock(), b.clock());
            let offsets = (
                a.scroll_offset_f64("release-scroll"),
                b.scroll_offset_f64("release-scroll"),
            );
            println!(
                "landing diagnostic: pixels={landing:?}, clocks={clocks:?}, scroll={offsets:?}, animating={:?}",
                (a.animating(), b.animating())
            );
            a.frame(0.0);
            b.frame(0.0);
            assert_eq!((a.clock(), b.clock()), clocks);
            assert_eq!(
                (
                    a.scroll_offset_f64("release-scroll"),
                    b.scroll_offset_f64("release-scroll")
                ),
                offsets
            );
            assert_release_control_pixels(&mut a, &mut b, px, "zero-time post-landing control");
        } else {
            finish_notch(&mut a, &mut b);
            assert_release_control_pixels(&mut a, &mut b, px, "after matched notch");
        }
    }

    #[test]
    fn rune_release_ordinary_notch_control() {
        release_notch_control(false, false, false);
    }

    #[test]
    fn rune_release_unarmed_notch_control() {
        release_notch_control(true, false, false);
    }

    #[test]
    fn rune_release_matched_pose_notch_control() {
        release_notch_control(true, true, false);
    }

    #[test]
    fn rune_release_unarmed_notch_post_landing_control() {
        release_notch_control(true, false, true);
    }

    #[test]
    fn rune_release_matched_pose_notch_post_landing_control() {
        release_notch_control(true, true, true);
    }

    #[test]
    fn rune_release_feed_shrink_control() {
        let mut a = release_control_runtime(100, true);
        let mut b = release_control_runtime(100, false);
        let px = [1400, 850];
        let (_, y) = a.find("release-scroll").unwrap();
        for rt in [&mut a, &mut b] {
            rt.set_wheel_glide(false);
            for _ in 0..12 {
                rt.wheel(650., y, -120.);
                rt.frame(0.016);
            }
            settle(rt);
        }
        assert!(b.scroll_offset_f64("release-scroll").unwrap().1 > 0.);
        let fresh = fixture(2).release_ui.snapshot().clone();
        for rt in [&mut a, &mut b] {
            let next = fresh.clone();
            rt.update(|s, _| {
                s.release_ui.observe(next);
            });
            settle(rt);
            assert!(rt.find("release-99").is_none());
        }
        assert_release_control_pixels(&mut a, &mut b, px, "feed shrink without pose");
    }

    #[test]
    fn rune_gallery_independent_raster_control() {
        use crate::desktop::gallery_state::Photo;
        let root = std::env::temp_dir().join(format!("gallery-control-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let photos = (0..16)
            .map(|i| {
                let path = root.join(format!("photo-{i}.png"));
                let data = (0..120 * 80)
                    .flat_map(|x| {
                        [
                            (x % 256) as u8,
                            (i * 15) as u8,
                            ((x / 120) % 256) as u8,
                            255,
                        ]
                    })
                    .collect::<Vec<_>>();
                rune::render::write_png(&path, 120, 80, &data).unwrap();
                Photo {
                    bytes: std::fs::metadata(&path).unwrap().len(),
                    modified: std::time::SystemTime::UNIX_EPOCH,
                    path,
                }
            })
            .collect::<Vec<_>>();
        for (size, dpi) in [((1120., 680.), 1.), ((1120., 680.), 1.25)] {
            let fixture = || {
                let mut s = State::fixture();
                s.navigate(Page::Gallery);
                s.gallery_ui.set_scale(dpi);
                s.gallery_ui.replace(Ok(photos.clone()), true);
                for (_, i) in &s.gallery_ui.thumbs {
                    i.wait().unwrap();
                }
                s
            };
            let mut a = Runtime::new(
                fixture(),
                super::super::super::view,
                size,
                Env::new(true, dpi),
            );
            let mut b = Runtime::new(
                fixture(),
                super::super::super::view,
                size,
                Env::new(true, dpi),
            );
            for rt in [&mut a, &mut b] {
                rt.set_paint_keep_strict(true);
                rt.add_font(
                    include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf")
                        .as_slice(),
                );
                settle(rt);
                rt.set_wheel_glide(false);
                for index in 0..rt.images.pages.len() {
                    rt.images
                        .drain_page_uploads(index, false, |_, _, _, _, _| {});
                }
                assert!(rt.images.dirty_images().is_none());
            }
            let px = [(size.0 * dpi) as u32, (size.1 * dpi) as u32];
            let ai = a.instances().to_vec();
            let bi = b.instances().to_vec();
            let diff = compare_pixels(&raster(&mut a, &ai, px), &raster(&mut b, &bi, px), px);
            println!("ordinary gallery control dpi={dpi} initial diff={diff:?}");
            // Diagnostic control: record whether independent ordinary runtimes are an exact oracle.
            // The result is not a retained-layer acceptance test.
            assert_eq!(
                a.scroll_offset_f64("gallery-scroll"),
                b.scroll_offset_f64("gallery-scroll")
            );
        }
    }

    #[test]
    #[ignore = "diagnostic only: Gallery retained layer is not enabled in production"]
    fn rune_gallery_retained_edge_diagnostic() {
        use super::super::gallery::{GALLERY_TEST_LAYER, view_impl as gallery_view};
        use crate::desktop::gallery_state::Photo;
        let root = std::env::temp_dir().join(format!("gallery-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let photos = (0..16)
            .map(|i| {
                let path = root.join(format!("photo-{i}.png"));
                let data = (0..120 * 80)
                    .flat_map(|x| {
                        [
                            (x % 256) as u8,
                            (i * 15) as u8,
                            ((x / 120) % 256) as u8,
                            255,
                        ]
                    })
                    .collect::<Vec<_>>();
                rune::render::write_png(&path, 120, 80, &data).unwrap();
                Photo {
                    bytes: std::fs::metadata(&path).unwrap().len(),
                    modified: std::time::SystemTime::UNIX_EPOCH,
                    path,
                }
            })
            .collect::<Vec<_>>();
        fn retained_view(s: &State, _: &mut Cx<State>) -> El {
            rune_kit::root(
                super::super::super::shell(s, gallery_view(s, true)),
                std::iter::empty(),
            )
        }
        for (size, dpi) in [((1120., 680.), 1.), ((1120., 680.), 1.25)] {
            let fixture = || {
                let mut s = State::fixture();
                s.navigate(Page::Gallery);
                s.gallery_ui.set_scale(dpi);
                s.gallery_ui.replace(Ok(photos.clone()), true);
                for (_, i) in &s.gallery_ui.thumbs {
                    i.wait().unwrap();
                }
                s
            };
            let mut retained = Runtime::new(fixture(), retained_view, size, Env::new(true, dpi));
            let mut reference = Runtime::new(
                fixture(),
                super::super::super::view,
                size,
                Env::new(true, dpi),
            );
            for rt in [&mut retained, &mut reference] {
                rt.set_paint_keep_strict(true);
                rt.add_font(
                    include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf")
                        .as_slice(),
                );
                settle(rt);
                rt.set_wheel_glide(false);
                for index in 0..rt.images.pages.len() {
                    rt.images
                        .drain_page_uploads(index, false, |_, _, _, _, _| {});
                }
            }
            let px = [(size.0 * dpi) as u32, (size.1 * dpi) as u32];
            let initial = retained.instances().to_vec();
            let base = reference.instances().to_vec();
            let expected = raster(&mut reference, &base, px);
            let diff = compare_pixels(&raster(&mut retained, &initial, px), &expected, px);
            println!(
                "gallery dpi={dpi} viewport={:?} retained={} ordinary={} raw diff={diff:?}",
                retained.presented("gallery-scroll"),
                initial.len(),
                base.len()
            );
            if let Some([l, t, r, b]) = diff.2 {
                for (name, instances) in [("retained", &initial), ("ordinary", &base)] {
                    for (i, v) in instances.iter().enumerate().filter(|(_, v)| {
                        v.rect[0] <= (r + 1) as f32
                            && v.rect[1] <= (b + 1) as f32
                            && v.rect[0] + v.rect[2] >= l as f32
                            && v.rect[1] + v.rect[3] >= t as f32
                    }) {
                        if v.rect[3] < 100. {
                            println!(
                                "edge {name} [{i}] kind={} rect={:?} clip={:?} radii={:?} fade={:?}",
                                v.params[1], v.rect, v.clip, v.radii, v.fade
                            );
                        }
                    }
                }
            }
            match retained.present_arm_pose_headless(px) {
                Ok(arm) => {
                    let frame = retained.present_latest_frame().unwrap();
                    let content = retained.present_layer_content(GALLERY_TEST_LAYER).unwrap();
                    let mut composed = initial[..arm.retained_start as usize].to_vec();
                    rune::present::append_sampled_layer_instances(
                        frame.layer(GALLERY_TEST_LAYER).unwrap(),
                        content,
                        frame.viewport,
                        frame.dpi_scale,
                        &mut composed,
                        None,
                    );
                    composed.extend_from_slice(&initial[arm.retained_end as usize..]);
                    println!(
                        "gallery dpi={dpi} composed diff={:?} scissor={:?}",
                        compare_pixels(&raster(&mut retained, &composed, px), &expected, px),
                        arm.scissor_px
                    );
                }
                Err(reason) => println!("gallery dpi={dpi} cannot arm: {reason:?}"),
            }
        }
    }

    #[test]
    fn rune_retained_release_pose_pixel_and_interaction_parity() {
        for (size, dpi) in [((1440., 900.), 1.), ((1120., 680.), 1.25)] {
            let mut retained = Runtime::new(
                fixture(30),
                super::super::super::view,
                size,
                Env::new(true, dpi),
            );
            let mut reference = Runtime::new(fixture(30), full, size, Env::new(true, dpi));
            for rt in [&mut retained, &mut reference] {
                rt.set_paint_keep_strict(true);
                rt.add_font(
                    include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf")
                        .as_slice(),
                );
                settle(rt);
                rt.set_wheel_glide(false);
                for index in 0..rt.images.pages.len() {
                    rt.images
                        .drain_page_uploads(index, false, |_, _, _, _, _| {});
                }
                assert!(rt.images.dirty_images().is_none());
            }
            let px = [(size.0 * dpi) as u32, (size.1 * dpi) as u32];
            let initial = retained.instances().to_vec();
            let base = reference.instances().to_vec();
            let diff = compare_pixels(
                &raster(&mut retained, &initial, px),
                &raster(&mut reference, &base, px),
                px,
            );
            println!("scale={dpi} initial pixel diff={diff:?}");
            assert_eq!(diff, (0, 0, None));
            let arm = retained.present_arm_pose_headless(px).unwrap();
            assert_eq!(initial.len(), arm.total_instances as usize);
            println!(
                "scale={dpi} retained={} initial={} total={} scissor={:?} captured_heap_bytes={}",
                arm.retained_end - arm.retained_start,
                initial.len(),
                arm.total_instances,
                arm.scissor_px,
                retained
                    .present_layer_content(RELEASE_LAYER)
                    .unwrap()
                    .approx_heap_bytes()
            );
            let (_, y) = retained.find("release-scroll").unwrap();
            let commits = retained.present_view_commits();
            for delta in [-32., -32., -32., -32., -32., 32., 32., 32., 32., 32.] {
                for rt in [&mut retained, &mut reference] {
                    rt.wheel(650., y, delta);
                }
                let step = retained.present_step_pose_headless(px).unwrap();
                reference.frame(0.016);
                assert_eq!(
                    retained.scroll_offset_f64("release-scroll"),
                    reference.scroll_offset_f64("release-scroll")
                );
                for i in 0..30 {
                    for key in [
                        format!("release-{i}"),
                        format!("release-details-release-{i}"),
                        format!("release-open-release-{i}"),
                    ] {
                        if let Some((_, y)) = reference.find(&key) {
                            if (160.0..size.1 - 40.).contains(&y) {
                                assert_eq!(
                                    retained.presented(&key),
                                    reference.presented(&key),
                                    "{key}"
                                );
                            }
                        }
                    }
                }
                let frame = retained.present_latest_frame().unwrap();
                let content = retained.present_layer_content(RELEASE_LAYER).unwrap();
                let mut composed = initial[..step.retained_start as usize].to_vec();
                rune::present::append_sampled_layer_instances(
                    frame.layer(RELEASE_LAYER).unwrap(),
                    content,
                    frame.viewport,
                    frame.dpi_scale,
                    &mut composed,
                    None,
                );
                composed.extend_from_slice(&initial[step.retained_end as usize..]);
                let base = reference.instances().to_vec();
                let diff = compare_pixels(
                    &raster(&mut retained, &composed, px),
                    &raster(&mut reference, &base, px),
                    px,
                );
                println!(
                    "offset={:?} delta={delta} pixel diff={diff:?}",
                    retained.scroll_offset_f64("release-scroll")
                );
                assert_eq!(diff, (0, 0, None));
            }
            assert_eq!(retained.present_view_commits(), commits);
            println!("telemetry={:?}", retained.present_pose_telemetry());
            for rt in [&mut retained, &mut reference] {
                rt.wheel(650., y, -32.);
            }
            retained.present_step_pose_headless(px).unwrap();
            reference.frame(0.016);
            let key = "release-details-release-1";
            for rt in [&mut retained, &mut reference] {
                let (x, y) = rt.find(key).unwrap();
                rt.pointer_move(x, y);
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                if rt.present_layer_content(RELEASE_LAYER).is_some() {
                    let rejection = rt.present_step_pose_headless(px).unwrap_err();
                    println!("interactive fallback: {rejection:?}");
                }
                rt.frame(0.016);
                settle(rt);
                assert_eq!(rt.state.release_ui.expanded(), Some("release-1"));
            }
            assert_eq!(
                retained.presented("release-1"),
                reference.presented("release-1")
            );
            assert_eq!(
                retained.scroll_offset_f64("release-scroll"),
                reference.scroll_offset_f64("release-scroll")
            );
            let a = retained.instances().to_vec();
            let b = reference.instances().to_vec();
            let diff = compare_pixels(
                &raster(&mut retained, &a, px),
                &raster(&mut reference, &b, px),
                px,
            );
            println!("expanded pixel diff={diff:?}");
            assert_eq!(diff, (0, 0, None));
            let resized = (size.0 - 80., size.1 - 40.);
            for rt in [&mut retained, &mut reference] {
                rt.set_viewport(resized, dpi);
                settle(rt);
            }
            assert_eq!(
                retained.presented("release-1"),
                reference.presented("release-1")
            );
            assert_eq!(
                retained.scroll_offset_f64("release-scroll"),
                reference.scroll_offset_f64("release-scroll")
            );
            let px = [(resized.0 * dpi) as u32, (resized.1 * dpi) as u32];
            let a = retained.instances().to_vec();
            let b = reference.instances().to_vec();
            let diff = compare_pixels(
                &raster(&mut retained, &a, px),
                &raster(&mut reference, &b, px),
                px,
            );
            println!("resized pixel diff={diff:?}");
            assert_eq!(diff, (0, 0, None));
            retained.update(|s, _| s.navigate(Page::Home));
            settle(&mut retained);
            assert!(
                retained
                    .present_latest_frame()
                    .is_none_or(|f| f.layer(RELEASE_LAYER).is_none())
            );
            retained.update(|s, _| s.navigate(Page::Releases));
            settle(&mut retained);
            assert!(retained.present_layer_content(RELEASE_LAYER).is_some());
        }
    }
    #[test]
    fn rune_retained_release_default_notch_and_feed_replacement() {
        let size = (1120., 680.);
        let dpi = 1.25;
        let px = [1400, 850];
        let mut retained = Runtime::new(
            fixture(100),
            super::super::super::view,
            size,
            Env::new(true, dpi),
        );
        let mut reference = Runtime::new(fixture(100), full, size, Env::new(true, dpi));
        for rt in [&mut retained, &mut reference] {
            rt.set_paint_keep_strict(true);
            rt.add_font(
                include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
            );
            settle(rt);
            rt.frame(0.016);
            assert!(!rt.settled());
            assert!(rt.wheel_glide());
            for i in 0..rt.images.pages.len() {
                rt.images.drain_page_uploads(i, false, |_, _, _, _, _| {});
            }
        }
        let content = retained.present_layer_content(RELEASE_LAYER).unwrap();
        println!(
            "100-record capture: instances={} estimated_heap_bytes={}",
            content.instances.len(),
            content.approx_heap_bytes()
        );
        retained.present_arm_pose_headless(px).unwrap();
        let (_, y) = retained.find("release-scroll").unwrap();
        for rt in [&mut retained, &mut reference] {
            rt.wheel_event(rune::WheelEvent::new(0., -120.).at(650., y).notch(true));
        }
        let plan = retained
            .present_step_pose_headless(px)
            .expect("pinned Rune admits a notched WheelEase pose");
        assert_eq!(plan.layer_id, RELEASE_LAYER);
        assert_eq!(
            retained
                .present_latest_frame()
                .unwrap()
                .layer(RELEASE_LAYER)
                .unwrap()
                .scroll_offset
                .y as f64,
            retained.scroll_offset_f64("release-scroll").unwrap().1
        );
        println!("default wheel notch admitted pose; compare settled scroll and pixels");
        for rt in [&mut retained, &mut reference] {
            settle(rt);
        }
        finish_notch(&mut retained, &mut reference);
        assert_eq!(
            retained.scroll_offset_f64("release-scroll"),
            reference.scroll_offset_f64("release-scroll")
        );
        assert!(reference.scroll_offset_f64("release-scroll").unwrap().1 > 0.);
        let a = retained.instances().to_vec();
        let b = reference.instances().to_vec();
        let diff = compare_pixels(
            &raster(&mut retained, &a, px),
            &raster(&mut reference, &b, px),
            px,
        );
        println!("notch settled pixel diff={diff:?}");
        assert_eq!(diff, (0, 0, None));
        let fresh = fixture(2).release_ui.snapshot().clone();
        for rt in [&mut retained, &mut reference] {
            let next = fresh.clone();
            rt.update(|s, _| {
                s.release_ui.observe(next);
            });
            settle(rt);
        }
        assert!(retained.find("release-99").is_none());
        assert_eq!(
            retained.scroll_offset_f64("release-scroll"),
            reference.scroll_offset_f64("release-scroll")
        );
        let a = retained.instances().to_vec();
        let b = reference.instances().to_vec();
        let diff = compare_pixels(
            &raster(&mut retained, &a, px),
            &raster(&mut reference, &b, px),
            px,
        );
        println!("feed shrink pixel diff={diff:?}");
        assert_eq!(diff, (0, 0, None));
    }
}

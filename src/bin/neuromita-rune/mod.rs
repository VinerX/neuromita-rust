mod api_models;
mod api_parameters;
mod api_resilience;
mod api_routing;
mod api_state;
mod assets;
mod character_data;
mod character_history_actions;
mod character_inspector;
mod character_memory;
mod character_memory_graph;
mod characters_state;
mod components;
mod engine_state;
mod features;
mod file_work;
mod gallery_state;
mod game_folder;
mod game_generation;
mod game_windows;
mod guide_window;
mod hub_fixture;
mod hub_state;
mod image_policy;
mod log_document;
mod log_reader;
mod log_state;
mod message_time;
mod model_catalog;
mod numeric_policy;
mod options;
mod page_registry;
mod pages;
#[cfg(test)]
mod paint_probe;
mod ptt_hold;
mod release_state;
mod resource_state;
mod sandbox_diagnostics;
mod sandbox_messages;
mod sandbox_state;
mod sandbox_thumbnails;
mod settings_kit;
mod settings_state;
mod shell_route;
mod standard_state;
mod state;
mod strings;
mod theme;
mod timeline_record;
mod translations;
mod voice_state;
mod wiki_state;

use neuromita::{
    diagnostics::{Boundary, Outcome},
    localization::LocaleId,
};
use rune::{App, AppSpec, Cx, El, el, row};
use state::{Page, State};
use theme::*;

fn preview_journal(s: &mut State) {
    assert!(s.preview && s.log_ui.model().path().is_none());
    s.navigate(Page::Logs);
    s.sandbox_ui.message_timezone = Some(chrono_tz::Europe::Moscow);
    s.sync_log_language();
    let rows = [
        "2026-12-29T21:59:49Z INFO neuromita::diagnostics::desktop: elapsed_ms=12",
        "2026-12-29T21:59:50Z WARN neuromita::diagnostics::generation: text generation failed stage=ProviderResponseMalformed http_status=200 finish_reason=MAX_TOKENS",
        "2026-12-29T21:59:51Z WARN neuromita::diagnostics::generation: text generation failed stage=ProviderTimeout http_status=503",
        "2026-12-29T21:59:52Z WARN neuromita::diagnostics::generation: text generation failed request_id=11111111-2222-4333-8444-555555555555 stage=ProviderHttp http_status=400 rejection_category=unsupported_parameter rejection_field=response_format rejection_code=invalid_request_error complete=true body=QA_HIDDEN",
    ];
    s.log_ui.observe(Ok(features::logs::LogDelta {
        reset: true,
        lines: rows.into_iter().map(str::to_owned).collect(),
    }));
}

fn poll(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let home = pages::home::PlayMenu::tick(s, now, tx);
    let portraits = s.cloud_voice_ui.tick_portraits(now, tx);
    let update = s.poll_startup_update(tx);
    s.poll_resources(now, tx) || home || portraits || update
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    use shell_route::Mount;
    let mounted = match s.mount() {
        Mount::Consent => return pages::onboarding::consent(s),
        Mount::Guide => return pages::onboarding::guide(s),
        mount => mount.page().expect("main shell mount"),
    };
    let (page, standalone) = page_registry::render(mounted, s, !cx.is_reduced_motion());
    if standalone {
        page
    } else {
        rune_kit::root(shell(s, page), std::iter::empty())
    }
}

fn shell(s: &State, page: El) -> El {
    shell_with_footer(s, page, game_generation::status(s))
}

fn shell_with_footer(s: &State, page: El, footer: Option<El>) -> El {
    row()
        .key("app-shell")
        .w_full()
        .h_full()
        .fill(c(BACKGROUND))
        .child(rune::memo(
            "sidebar",
            (s.page.key(), s.locale.as_str()),
            || components::sidebar(s, page_registry::navigation()),
        ))
        .child(el().w(1.0).h_full().fill(c(BORDER)))
        .child(
            rune::col()
                .key("page-host")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .clip_rounded(0.0)
                .dissolve()
                .child(
                    navigation_content(format!("active-page-{}", s.page.key()), page)
                        .grow(1.0)
                        .fill(c(BACKGROUND)),
                )
                .children(footer),
        )
}

fn navigation_content(key: String, content: El) -> El {
    let fade = rune::Curve::tween(0.22, rune::Easing::EASE_IN_OUT);
    el().key(key)
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .transition(rune::Transition::opacity())
        .transition_motion(fade, fade)
        .child(content)
}
fn desktop_spec() -> AppSpec<State> {
    let mut spec = AppSpec::new("NeuroMita", (1560.0, 920.0), State::fixture, view);
    spec.fonts = &[
        include_bytes!("../../../vendor-rune/rune/assets/Inter-Regular.ttf"),
        include_bytes!("../../../vendor-rune/rune/assets/Inter-Medium.ttf"),
        include_bytes!("../../../vendor-rune/rune/assets/Inter-SemiBold.ttf"),
        include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf"),
    ];
    spec.min_size = Some((1120.0, 680.0));
    spec.poll = Some(poll);
    spec.families = (
        "Segoe UI Variable, Segoe UI, Arial, Arimo, Liberation Sans, Inter",
        "ui-monospace",
    );
    spec
}

#[cfg(windows)]
mod window_work_area {
    use std::mem::size_of;
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GWL_STYLE, GetWindowLongW, GetWindowRect, IsIconic, IsZoomed, MINMAXINFO,
                SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, SPI_SETWORKAREA, SWP_NOACTIVATE,
                SWP_NOZORDER, SetWindowPos, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_EXITSIZEMOVE,
                WM_GETMINMAXINFO, WM_SETTINGCHANGE, WM_SIZE, WS_THICKFRAME,
            },
        },
    };

    fn work_area(hwnd: HWND) -> Option<RECT> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: hwnd belongs to the current native window and info is an initialized out buffer.
        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            (!monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork)
        }
    }

    fn fit_frame(frame: RECT, area: RECT, reposition: bool) -> Option<RECT> {
        let width = frame.right.saturating_sub(frame.left);
        let height = frame.bottom.saturating_sub(frame.top);
        let fit_width = width.min(area.right.saturating_sub(area.left));
        let fit_height = height.min(area.bottom.saturating_sub(area.top));
        if fit_width <= 0 || fit_height <= 0 {
            return None;
        }
        if !reposition && fit_width == width && fit_height == height {
            return None;
        }
        let left = frame.left.clamp(area.left, area.right - fit_width);
        let top = frame.top.clamp(area.top, area.bottom - fit_height);
        let right = left + fit_width;
        let bottom = top + fit_height;
        (left != frame.left || top != frame.top || right != frame.right || bottom != frame.bottom)
            .then_some(RECT {
                left,
                top,
                right,
                bottom,
            })
    }

    fn fit_window(hwnd: HWND, reposition: bool) {
        let mut frame = RECT::default();
        // SAFETY: synchronous UI-thread calls on the live window; frame is stack-owned.
        unsafe {
            if IsIconic(hwnd) != 0
                || IsZoomed(hwnd) != 0
                || (GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME == 0)
                || GetWindowRect(hwnd, &mut frame) == 0
            {
                return;
            }
            if let Some(target) =
                work_area(hwnd).and_then(|area| fit_frame(frame, area, reposition))
            {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    target.left,
                    target.top,
                    target.right - target.left,
                    target.bottom - target.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    unsafe extern "system" fn placement_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        was_minimized_or_maximized: usize,
    ) -> LRESULT {
        let size_reason = wparam as u32;
        if message == WM_SIZE {
            match size_reason {
                SIZE_MINIMIZED | SIZE_MAXIMIZED => {
                    // SAFETY: update this callback's reference data on its owning UI thread.
                    unsafe { SetWindowSubclass(hwnd, Some(placement_proc), id, 1) };
                }
                SIZE_RESTORED if was_minimized_or_maximized != 0 => {
                    // Clear before fitting, since SetWindowPos can deliver a nested WM_SIZE.
                    unsafe { SetWindowSubclass(hwnd, Some(placement_proc), id, 0) };
                }
                _ => {}
            }
        }
        // SAFETY: forward the original message along the subclass chain exactly once.
        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        match message {
            WM_GETMINMAXINFO if lparam != 0 => {
                if let Some(area) = work_area(hwnd) {
                    // SAFETY: the message supplies a writable MINMAXINFO for this call.
                    let limits = unsafe { &mut *(lparam as *mut MINMAXINFO) };
                    let width = area.right.saturating_sub(area.left);
                    let height = area.bottom.saturating_sub(area.top);
                    if width > 0 && height > 0 {
                        limits.ptMinTrackSize.x = limits.ptMinTrackSize.x.min(width);
                        limits.ptMinTrackSize.y = limits.ptMinTrackSize.y.min(height);
                    }
                }
            }
            WM_SIZE if size_reason == SIZE_RESTORED && was_minimized_or_maximized != 0 => {
                fit_window(hwnd, true);
            }
            WM_DISPLAYCHANGE => fit_window(hwnd, true),
            WM_SETTINGCHANGE if size_reason == SPI_SETWORKAREA => fit_window(hwnd, true),
            WM_DPICHANGED | WM_EXITSIZEMOVE => fit_window(hwnd, false),
            _ => {}
        }
        result
    }

    pub(super) fn attach(hwnd: HWND) {
        // SAFETY: Rune invokes the hook on the window's owning thread before its first draw.
        unsafe {
            let special_state = usize::from(IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0);
            SetWindowSubclass(hwnd, Some(placement_proc), 0, special_state);
        }
        fit_window(hwnd, true);
    }

    pub(super) fn detach(hwnd: HWND) {
        // SAFETY: Rune releases the hook on the owning thread before destroying the window.
        unsafe { RemoveWindowSubclass(hwnd, Some(placement_proc), 0) };
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SWP_NOSIZE, SendMessageW, WS_OVERLAPPEDWINDOW,
        };

        fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
            RECT {
                left,
                top,
                right,
                bottom,
            }
        }

        fn edges(frame: Option<RECT>) -> Option<(i32, i32, i32, i32)> {
            frame.map(|r| (r.left, r.top, r.right, r.bottom))
        }

        #[test]
        fn clips_the_outer_frame_to_the_work_area_at_high_dpi() {
            let area = rect(0, 40, 1920, 1080);
            let frame = rect(140, 80, 2504, 1508);
            assert_eq!(
                edges(fit_frame(frame, area, true)),
                Some((0, 40, 1920, 1080))
            );
        }

        #[test]
        fn restores_position_on_a_display_with_negative_coordinates() {
            let area = rect(-1280, -120, 0, 560);
            let frame = rect(-400, 40, 600, 640);
            assert_eq!(
                edges(fit_frame(frame, area, true)),
                Some((-1000, -40, 0, 560))
            );
            assert!(fit_frame(frame, area, false).is_none());
        }

        #[test]
        fn preserves_a_fitting_window_and_ignores_invalid_geometry() {
            let area = rect(0, 0, 1920, 1040);
            let frame = rect(100, 50, 1650, 970);
            assert!(fit_frame(frame, area, true).is_none());
            assert!(fit_frame(frame, rect(0, 0, 0, 0), true).is_none());
            assert!(fit_frame(rect(0, 0, 0, 10), area, true).is_none());
        }

        #[test]
        fn native_hidden_window_fits_on_creation_and_restore_message() {
            struct TestWindow(HWND);
            impl Drop for TestWindow {
                fn drop(&mut self) {
                    // SAFETY: the test owns this window on the current thread.
                    unsafe { DestroyWindow(self.0) };
                }
            }

            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: the class string is terminated and the test creates a hidden window.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    320,
                    320,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            assert!(!hwnd.is_null());
            let window = TestWindow(hwnd);
            let area = work_area(window.0).expect("available Windows monitor");
            let mut frame = RECT::default();
            // SAFETY: these synchronous calls only touch the test-owned hidden window.
            unsafe {
                assert_ne!(
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        area.left,
                        area.top,
                        area.right - area.left + 100,
                        area.bottom - area.top + 100,
                        SWP_NOZORDER | SWP_NOACTIVATE
                    ),
                    0
                );
                attach(hwnd);
                assert_ne!(GetWindowRect(hwnd, &mut frame), 0);
                assert!(fit_frame(frame, area, true).is_none());
                assert_ne!(
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        area.left - 20,
                        area.top - 20,
                        0,
                        0,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE
                    ),
                    0
                );
                assert_ne!(GetWindowRect(hwnd, &mut frame), 0);
                assert!(fit_frame(frame, area, true).is_some());
                SendMessageW(hwnd, WM_SIZE, SIZE_MAXIMIZED as WPARAM, 0);
                SendMessageW(hwnd, WM_SIZE, SIZE_RESTORED as WPARAM, 0);
                assert_ne!(GetWindowRect(hwnd, &mut frame), 0);
                assert!(fit_frame(frame, area, true).is_none());
                detach(hwnd);
            }
        }
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    page_registry::validate_builtin().map_err(std::io::Error::other)?;
    let options = options::Options::parse(std::env::args().skip(1).collect())?;
    let logging = neuromita::diagnostics::init().map_err(std::io::Error::other)?;
    let log_file = options
        .data
        .as_ref()
        .map(|root| logging.attach(root))
        .transpose()?;
    neuromita::diagnostics::boundary(Boundary::GuiStart, Outcome::Started);
    let onboarding = options.onboarding;
    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    rune::set_app_icon_resource(1);
    #[cfg(not(all(target_os = "windows", target_env = "msvc")))]
    rune::set_app_icon(include_bytes!("../../../assets/launcher_ui/NM_Logo.png").to_vec())
        .map_err(std::io::Error::other)?;
    let mut spec = desktop_spec();
    // Scenes are only enabled in explicit preview mode, never in the real profile.
    if options.preview {
        spec.scenes = &[
            ("logs-synthetic", preview_journal),
            ("home", |s| s.navigate(Page::Home)),
            ("about", |s| s.navigate(Page::About)),
            ("settings", |s| s.navigate(Page::Settings)),
            ("api-delete", |s| {
                s.navigate_settings(settings_state::Tab::Section(
                    neuromita::settings::SettingsArea::Api,
                ));
                s.api_ui.preview_active_deletion();
            }),
            ("api-models", |s| {
                s.navigate_settings(settings_state::Tab::Section(
                    neuromita::settings::SettingsArea::Api,
                ));
                s.api_ui.show_probe(Ok(api_models::preview_models()));
            }),
            ("english", |s| s.change_language(LocaleId::english())),
            ("sandbox", |s| s.navigate(Page::Sandbox)),
            ("asr-streaming", |s| s.preview_asr_streaming(false)),
            ("sandbox-asr-streaming", |s| s.preview_asr_streaming(true)),
            ("hub", |s| s.navigate(Page::AiHub)),
            ("consent", |s| s.onboarding.requires_consent = true),
            ("guide", |s| s.onboarding.requires_guide = true),
        ];
    }
    let fonts = spec.fonts;
    let mut app = App::new(spec).wheel_line(36.0);
    #[cfg(windows)]
    {
        use rune::raw_window_handle::RawWindowHandle;
        app = app
            .on_window(|window| {
                let _ = window.with_raw_handle(|handle| {
                    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                        window_work_area::attach(handle.hwnd.get() as _);
                    }
                });
            })
            .on_window_released(|window| {
                let _ = window.with_raw_handle(|handle| {
                    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                        window_work_area::detach(handle.hwnd.get() as _);
                    }
                });
            });
    }
    let handle = app.handle();
    #[cfg(target_os = "windows")]
    handle.set_color_scheme(rune::ColorScheme::Dark);
    let windows = game_windows::Windows::register(&mut app, handle.clone(), fonts);
    let guide_window = guide_window::GuideWindow::register(&mut app, handle.clone(), fonts);
    let args = options.rune_args.clone();
    let ready = handle.clone();
    let mut readiness_attempted = false;
    let result = app
        .args(args)
        .init(move || {
            let mut state = State::from_options(options, onboarding, handle);
            state.game_windows = Some(windows);
            state.bind_guide_window(guide_window);
            state.sync_game_windows();
            if let Some(log) = log_file {
                state.bind_resources(log);
            }
            // Queue the core's initial snapshots while Rune prepares the first native frame.
            state.start_core();
            state
        })
        .on_ready(move |_| {
            let acknowledge = ready.is_visible() && !readiness_attempted;
            readiness_attempted |= acknowledge;
            ready.update(move |state, _| {
                state.start_launcher();
                if acknowledge
                    && !state.preview
                    && let Err(error) = neuromita::updater::handoff::acknowledge_gui_ready()
                {
                    state.error = Some(format!("Update startup confirmation failed: {error}"));
                }
            });
        })
        .try_run();
    neuromita::diagnostics::boundary(
        Boundary::GuiFinish,
        if result.is_ok() {
            Outcome::Completed
        } else {
            Outcome::Failed
        },
    );
    result.map_err(|e| std::io::Error::other(e).into())
}

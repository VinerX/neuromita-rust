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

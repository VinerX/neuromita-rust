use super::super::strings;
use super::super::{
    components::{action, button},
    state::{Page, State},
    theme::*,
};
use neuromita::{launcher::LauncherCommand, presentation::ReleaseLoadState};
use rune::{Align, El, Spring, SurfaceFit, col, el, row};

const QT_HOME_LEFT_EDGE: f32 = 230.0 + 44.0;
const HOME_LEFT_PAD: f32 = QT_HOME_LEFT_EDGE - (SIDEBAR_WIDTH + 1.0);
const MENU_HEIGHT: f32 = 3.0 * 40.0 + 2.0 * 5.0 + 2.0 * 8.0;
const MENU_GAP: f32 = 10.0;
const MENU_DURATION: f64 = 0.22;
const RELEASE_HEADER_HEIGHT: f32 = 15.0;
const RELEASE_LINK_HEIGHT: f32 = 26.0;

#[derive(Debug, Default)]
pub(in crate::desktop) struct PlayMenu {
    open: bool,
    progress: f32,
    motion: Option<(f64, f32)>,
}

impl PlayMenu {
    fn is_interactive(&self) -> bool {
        self.open && self.motion.is_none()
    }

    fn set(&mut self, open: bool, animate: bool, tx: &mut rune::Tx) {
        self.open = open;
        let target = if open { 1.0 } else { 0.0 };
        if animate && self.progress != target {
            self.motion = Some((tx.clock(), self.progress));
            tx.wake_after(std::time::Duration::ZERO);
        } else {
            self.progress = target;
            self.motion = None;
        }
    }

    fn focus_first(s: &State, tx: &mut rune::Tx) {
        tx.focus(
            if s.launcher.is_some() || s.preview {
                "menu-open-folder"
            } else {
                "menu-settings"
            },
            true,
        );
    }

    pub(in crate::desktop) fn tick(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
        let Some((start, from)) = s.play_menu.motion else {
            return false;
        };
        let menu = &mut s.play_menu;
        let to: f32 = if menu.open { 1.0 } else { 0.0 };
        let duration = MENU_DURATION * f64::from((to - from).abs()).max(0.27);
        let t = ((now - start) / duration).clamp(0.0, 1.0) as f32;
        let previous = menu.progress;
        if t < 1.0 {
            let eased = t * t * (3.0 - 2.0 * t);
            menu.progress = from + (to - from) * eased;
            tx.wake_after(std::time::Duration::ZERO);
            menu.progress != previous
        } else {
            menu.progress = to;
            menu.motion = None;
            if menu.open && tx.focused() == Some("play-more") {
                Self::focus_first(s, tx);
            }
            true
        }
    }
}

fn status(
    s: &State,
    key: &str,
    name: &str,
    version: &str,
    installed: bool,
    icon_color: &str,
) -> El {
    row()
        .key(format!("status-{key}"))
        .grow(1.0)
        .min_w(0.0)
        .h(HOME_CARD_HEIGHT)
        .radius(RADIUS)
        .fill(c(PANEL_DARK))
        .border(1.0, c(ACCENT_BORDER))
        .items_center()
        .gap(10.0)
        .padding(10.0)
        .child(
            el().size(38.0, 38.0)
                .radius(10.0)
                .fill(c(CONTROL))
                .center()
                .child(s.assets.icon(key, 25.0, icon_color)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(label(name, 10.0, 700.0, ACCENT_HOVER))
                .child(label(version, 14.0, 650.0, TEXT).truncate())
                .child(
                    row()
                        .gap(5.0)
                        .items_center()
                        .child(el().size(5.0, 5.0).radius(3.0).fill(c(if installed {
                            SUCCESS
                        } else {
                            SUBTLE
                        })))
                        .child(label(
                            if installed {
                                s.t(strings::launcher_install_installed())
                            } else {
                                s.t(strings::home_not_installed())
                            },
                            10.0,
                            500.0,
                            MUTED,
                        )),
                ),
        )
}
fn releases(s: &State) -> El {
    use super::super::{features::releases::Surface, release_state::ReleaseIntent};
    let Some(feed) = s.release_read(Surface::Home) else {
        return el();
    };
    let binding = feed.binding;
    let mut contents = col().gap(8.0).w_full();
    for rec in feed.records.iter() {
        let id = rec.id.clone();
        contents = contents.child(
            rune_kit::headless::Button::new(
                row()
                    .key(format!("home-release-{}", rec.id))
                    .h(17.0)
                    .items_center()
                    .gap(8.0)
                    .focus_ring(2.0, 1.0, c(ACCENT_HOVER))
                    .child(label(&rec.title, 12.0, 600.0, TEXT).grow(1.0).truncate())
                    .child(label(&rec.date, 11.0, 450.0, SUBTLE)),
            )
            .label(&rec.title)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.release_intent(binding, ReleaseIntent::Open(&id), tx);
            })
            .build(),
        );
    }
    if feed.records.is_empty() {
        let message = match feed.state {
            ReleaseLoadState::Loading => s.t(strings::releases_loading()),
            ReleaseLoadState::Failed(_) => s.t(strings::releases_failed()),
            _ => s.t(strings::releases_empty()),
        };
        contents = contents.child(body(message).wrap());
    }
    let body = col()
        .w_full()
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .child(
            row()
                .key("releases-header")
                .h(RELEASE_HEADER_HEIGHT)
                .items_center()
                .child(eyebrow(s.t(strings::home_releases())))
                .child(
                    action(
                        "open-releases",
                        &s.t(strings::home_all_releases()),
                        |visual| {
                            visual
                                .pin(
                                    None,
                                    Some((RELEASE_HEADER_HEIGHT - RELEASE_LINK_HEIGHT) / 2.0),
                                    Some(0.0),
                                    None,
                                )
                                .h(RELEASE_LINK_HEIGHT)
                                .px(7.0)
                                .focus_ring(1.0, 1.0, c(ACCENT_HOVER))
                                .child(label(s.t(strings::home_all()), 12.0, 650.0, ACCENT_HOVER))
                                .child(s.assets.icon("external", 10.0, ACCENT_HOVER))
                        },
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.release_intent(binding, ReleaseIntent::BrowseAll, tx);
                    })
                    .build(),
                ),
        )
        .child(divider())
        .child(contents);
    col()
        .key("releases-card")
        .w_frac(2.0 / 7.0)
        .min_w(280.0)
        .mb(8.0)
        .radius(RADIUS)
        .fill(c(PANEL_DARK))
        .border(1.0, c(ACCENT_BORDER))
        .child(body)
}
fn launcher(s: &State, animate_menu: bool) -> El {
    let caption = if s.running() {
        s.t(strings::home_stop())
    } else {
        s.t(strings::home_play())
    };
    let more = s.t(strings::home_more());
    let unity = s
        .launcher
        .as_ref()
        .and_then(|l| l.installed_version.as_deref())
        .unwrap_or("—");
    let cards = row()
        .key("home-status-cards")
        .gap(12.0)
        .w_full()
        .child(status(
            s,
            "rust",
            &s.t(strings::home_app_status()),
            &format!("v{}", neuromita::version::VERSION),
            true,
            RUST,
        ))
        .child(status(
            s,
            "unity",
            &s.t(strings::home_game_status()),
            unity,
            s.launcher.as_ref().is_some_and(|l| l.installed),
            TEXT,
        ));
    let progress = s.play_menu.progress;
    let mut reveal = col()
        .key("play-menu-reveal")
        .w_full()
        .h((MENU_HEIGHT + MENU_GAP) * progress)
        .clip_rounded(0.0);
    if s.play_menu.open || progress > 0.0 {
        let panel = col()
            .key("play-menu")
            .pin(Some(0.0), Some(MENU_GAP * progress), Some(0.0), None)
            .h(MENU_HEIGHT)
            .radius(12.0)
            .padding(8.0)
            .gap(5.0)
            .fill(c(PANEL_DARK))
            .border(1.0, c(BORDER))
            .child(
                button(
                    "menu-open-folder",
                    s.t(strings::launcher_actions_open_folder()),
                    std::convert::identity,
                )
                .disabled(s.launcher.is_none() && !s.preview)
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if s.page == Page::Home
                        && s.play_menu.is_interactive()
                        && (s.launcher.is_some() || s.preview)
                    {
                        s.play_menu.set(false, animate_menu, tx);
                        tx.focus("play-more", true);
                        s.launcher_command(LauncherCommand::OpenLocation);
                    }
                })
                .build(),
            )
            .child(
                button(
                    "menu-settings",
                    s.t(strings::home_launch_settings()),
                    std::convert::identity,
                )
                .on_press(|s: &mut State| {
                    if s.page == Page::Home && s.play_menu.is_interactive() {
                        s.navigate(Page::Settings);
                    }
                })
                .build(),
            )
            .child(
                button(
                    "menu-releases",
                    s.t(Page::Releases.title()),
                    std::convert::identity,
                )
                .on_press(|s: &mut State| {
                    if s.page == Page::Home && s.play_menu.is_interactive() {
                        s.navigate(Page::Releases);
                    }
                })
                .build(),
            );
        reveal = reveal.child(if s.play_menu.is_interactive() {
            panel
        } else {
            panel.inert()
        });
    }
    col()
        .key("launcher-controls")
        .grow(1.0)
        .min_w(0.0)
        .child(cards)
        .child(reveal)
        .child(el().h(MENU_GAP))
        // A single clipped outer surface, two independent hit targets and a one-point divider.
        .child(
            row()
                .key("play-controls")
                .w_full()
                .h(PLAY_HEIGHT)
                .radius(RADIUS)
                .clip_rounded(RADIUS)
                .gradient(c(ACCENT), c(ACCENT_END))
                .child(
                    rune_kit::headless::Button::new(
                        row()
                            .key("play")
                            .grow(1.0)
                            .min_w(0.0)
                            .h_full()
                            .center()
                            .gap(9.0)
                            .focus_ring(2.0, 2.0, c(ICON))
                            .fill(c(TRANSPARENT))
                            .hover_fill(c(ACCENT_HOVER))
                            .press_fill(c(ACCENT_PRESSED))
                            .motion(Spring::new(0.26, 0.12))
                            .child(s.assets.icon(
                                if s.running() { "check" } else { "play" },
                                15.0,
                                TEXT,
                            ))
                            .child(label(&caption, 21.0, 750.0, TEXT)),
                    )
                    .label(caption)
                    .disabled(!s.play_enabled())
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.page == Page::Home && s.play_enabled() {
                            s.play_menu.set(false, animate_menu, tx);
                            s.launcher_command(LauncherCommand::Toggle);
                        }
                    })
                    .build(),
                )
                .child(el().w(1.0).h_full().fill(c(ACCENT_BORDER)))
                .child(
                    rune_kit::headless::Button::new(
                        row()
                            .key("play-more")
                            .w(66.0)
                            .h_full()
                            .center()
                            .focus_ring(2.0, 2.0, c(ICON))
                            .fill(c(TRANSPARENT))
                            .hover_fill(c(ACCENT_HOVER))
                            .press_fill(c(ACCENT_PRESSED))
                            .child(s.assets.icon("down", 16.0, ICON)),
                    )
                    .label(more)
                    .expanded(s.play_menu.open)
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.page != Page::Home {
                            return;
                        }
                        let open = !s.play_menu.open;
                        s.play_menu.set(open, animate_menu, tx);
                        if s.play_menu.is_interactive() {
                            PlayMenu::focus_first(s, tx);
                        }
                    })
                    .build(),
                ),
        )
}
pub fn view(s: &State, animate_menu: bool) -> El {
    let message = s
        .notice
        .as_ref()
        .map(|n| s.t(n.clone()))
        .or_else(|| s.launcher.as_ref().and_then(|l| l.error.clone()))
        .or_else(|| {
            if s.preview {
                Some(s.t(strings::preview_no_action()))
            } else if s.launcher.as_ref().is_some_and(|l| l.external_running) {
                Some(s.t(strings::home_external()))
            } else if s.launcher.as_ref().is_some_and(|l| l.busy) {
                Some(s.t(strings::home_busy()))
            } else {
                None
            }
        });
    col()
        .key("page-home")
        .on_key(move |s: &mut State, e, tx| {
            if s.play_menu.open && e.key == rune::Key::Escape {
                s.play_menu.set(false, animate_menu, tx);
                tx.focus("play-more", true);
                true
            } else {
                false
            }
        })
        .w_full()
        .h_full()
        .fill(c(BACKGROUND))
        .clip_rounded(0.0)
        .child(
            el().key("hero-art")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_fit(s.assets.background.pixels(), SurfaceFit::Fill)
                .surface_anchor(Align::End, Align::Center),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .linear_gradient(
                    std::f32::consts::PI,
                    &[
                        (0.0, c(SCRIM_TOP)),
                        (0.26, c(TRANSPARENT)),
                        (0.55, c(TRANSPARENT)),
                        (1.0, c(SCRIM_BOTTOM)),
                    ],
                ),
        )
        .child(
            col()
                .key("home-content")
                .grow(1.0)
                .min_h(0.0)
                .padding(PAGE_PAD)
                .pl(HOME_LEFT_PAD)
                .pr(36.0)
                .gap(12.0)
                .child(
                    row()
                        .key("home-badge")
                        .self_start()
                        .items_center()
                        .gap(7.0)
                        .radius(20.0)
                        .fill(c(PANEL_DARK))
                        .border(1.0, c(ACCENT_BORDER))
                        .px(12.0)
                        .h(27.0)
                        .child(el().size(6.0, 6.0).radius(3.0).fill(c(SUCCESS)))
                        .child(label(s.t(strings::home_badge()), 10.0, 700.0, ICON)),
                )
                .child(label(s.t(strings::home_welcome()), 38.0, 750.0, TEXT).wrap())
                .child(label(s.t(strings::home_subtitle()), 16.0, 450.0, MUTED).wrap())
                .children(s.updater().available_version().map(|version| {
                    use super::super::{settings_state::Tab, shell_route::Mount};
                    let tab = Tab::Section(neuromita::settings::SettingsArea::Updates);
                    let lease = s.mount_lease(Mount::Page(Page::Home));
                    let version = version.to_owned();
                    let title =
                        s.t(strings::home_update_available().arg("version", version.clone()));
                    button("home-update-available", title, |visual| visual.self_start())
                        .disabled(
                            !tab.visible(s.settings.as_ref().map(|settings| &settings.values)),
                        )
                        .on_press(move |s: &mut State| {
                            if lease.is_some_and(|lease| s.admits_mount(lease))
                                && s.updater().available_version() == Some(version.as_str())
                            {
                                s.navigate_settings(tab);
                            }
                        })
                        .build()
                }))
                .child(spacer())
                .child(
                    row()
                        .key("home-bottom")
                        .instant_changes()
                        .items_end()
                        .gap(24.0)
                        .w_full()
                        .child(launcher(s, animate_menu))
                        .child(releases(s)),
                )
                .children(message.map(|message| {
                    label(message, 11.0, 450.0, MUTED)
                        .key("home-launcher-status")
                        .wrap()
                })),
        )
}

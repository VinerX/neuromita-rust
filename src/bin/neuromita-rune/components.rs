pub(in crate::desktop) mod control_visuals;
pub(in crate::desktop) mod ptt_control;
pub(in crate::desktop) mod scoped_combobox;
pub(in crate::desktop) mod scoped_scroll;
pub(in crate::desktop) mod scoped_slot;
pub(in crate::desktop) mod speech_model_picker;
pub(in crate::desktop) mod speech_surface;
pub(in crate::desktop) mod worker_diagnostics;
use super::strings;
use super::{
    state::{Connection, Page, State},
    theme::*,
};
use rune::{Align, Current, El, ScrollSpec, Spring, col, el, row};

pub fn action(
    key: &str,
    caption: &str,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    rune_kit::headless::Button::new(decorate(action_visual(key).label(caption)))
}
pub fn action_visual(key: &str) -> El {
    row()
        .key(key)
        .focus_ring(2.0, 2.0, c(ACCENT_HOVER))
        .radius(10.0)
        .center()
        .gap(8.0)
        .px(12.0)
        .h(40.0)
        .fill(c(CONTROL))
        .border(1.0, c(BORDER))
        .hover_fill(c(ACCENT_SOFT))
        .press_scale(0.98)
        .motion(Spring::new(0.24, 0.1))
}
pub fn button_visual(key: &str, caption: String) -> El {
    action_visual(key).label(&caption).child(
        label(caption, 14.0, 600.0, TEXT)
            .align(Align::Center)
            .align_y(Align::Center),
    )
}
pub fn button(
    key: &str,
    caption: String,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    rune_kit::headless::Button::new(decorate(button_visual(key, caption)))
}
pub fn primary(
    key: &str,
    caption: String,
    decorate: impl FnOnce(El) -> El,
) -> rune_kit::headless::Button {
    button(key, caption, |visual| {
        decorate(
            visual
                .fill(c(ACCENT))
                .border(1.0, c(ACCENT))
                .hover_fill(c(ACCENT_HOVER)),
        )
    })
}
pub fn header(s: &State, page: Page, subtitle: String) -> El {
    col()
        .gap(7.0)
        .child(eyebrow("NEUROMITA"))
        .child(label(s.t(page.title()), 32.0, 750.0, TEXT).wrap())
        .child(body(subtitle).wrap())
}
fn nav_item(s: &State, page: Page) -> El {
    let selected = s.page == page;
    let title = s.t(page.nav_title());
    let visual = row()
        .key(format!("nav-{}", page.key()))
        .focus_ring(2.0, 1.0, c(ACCENT_HOVER))
        .h(34.0)
        .w_full()
        .radius(10.0)
        .items_center()
        .gap(11.0)
        .px(12.0)
        .fill(c(if selected { ACCENT_SOFT } else { TRANSPARENT }))
        .hover_fill(c(ACCENT_SOFT))
        .press_scale(0.985)
        .motion(Spring::new(0.22, 0.0))
        .child(
            el().key("selection-marker")
                .pin(Some(0.0), Some(9.0), None, Some(9.0))
                .w(3.0)
                .radius(2.0)
                .fill(c(if selected { ACCENT_HOVER } else { TRANSPARENT })),
        )
        .child(
            s.assets
                .icon(page.icon(), 16.0, if selected { ICON } else { SUBTLE }),
        )
        .child(
            label(
                title.clone(),
                14.0,
                if selected { 650.0 } else { 500.0 },
                if selected { TEXT } else { MUTED },
            )
            .truncate(),
        );
    let item = rune_kit::headless::Button::new(visual)
        .label(title)
        .on_press(move |s: &mut State| s.navigate(page))
        .build();
    if selected {
        item.current(Current::Page)
    } else {
        item
    }
}
pub(super) fn sidebar(
    s: &State,
    navigation: impl IntoIterator<Item = (Page, super::shell_route::NavigationGroup)>,
) -> El {
    use super::shell_route::NavigationGroup;
    let mut nav = col().key("nav").w_full().gap(2.0);
    let mut previous = None;
    for (page, group) in navigation {
        if previous != Some(group) {
            nav = nav.child(match group {
                NavigationGroup::Application => {
                    eyebrow(s.t(strings::sidebar_app())).pl(12.0).pb(4.0)
                }
                NavigationGroup::Resources => eyebrow(s.t(strings::sidebar_resources()))
                    .pl(12.0)
                    .pt(10.0)
                    .pb(4.0),
            });
            previous = Some(group);
        }
        nav = nav.child(nav_item(s, page));
    }
    col()
        .key("sidebar")
        .w(SIDEBAR_WIDTH)
        .h_full()
        .padding(15.0)
        .gap(16.0)
        .fill(c(SIDEBAR))
        .child(
            row()
                .key("brand")
                .items_center()
                .gap(12.0)
                .h(54.0)
                .px(4.0)
                .child(s.assets.logo(44.0))
                .child(
                    col()
                        .gap(3.0)
                        .child(label("NeuroMita", 17.0, 750.0, TEXT))
                        .child(label(s.t(strings::sidebar_launcher()), 12.0, 450.0, MUTED)),
                ),
        )
        .child(divider())
        .child(
            col()
                .key("nav-scroll")
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll(ScrollSpec::default())
                .child(nav),
        )
        .child(
            col()
                .key("sidebar-footer")
                .w_full()
                .gap(10.0)
                .child(
                    col()
                        .key("sidebar-community")
                        .w_full()
                        .gap(8.0)
                        .child(eyebrow(s.t(strings::sidebar_community())))
                        .child(
                            row().key("community-links").w_full().gap(7.0).children(
                                [
                                    ("discord", "Discord", "https://discord.gg/Tu5MPFxM4P"),
                                    ("github", "GitHub", "https://github.com/VinerX/NeuroMita"),
                                    ("youtube", "YouTube", "https://www.youtube.com/@NeuroMita"),
                                    ("boosty", "Boosty", "https://boosty.to/vinerx"),
                                ]
                                .into_iter()
                                .map(|(key, title, url)| {
                                    rune_kit::headless::Button::new(
                                        action_visual(&format!("community-{key}"))
                                            .size(40.0, 38.0)
                                            .px(0.0)
                                            .child(s.assets.icon(key, 17.0, ICON)),
                                    )
                                    .label(title)
                                    .on_press(move |_: &mut State, tx: &mut rune::Tx| {
                                        let _ = tx.open_url(url);
                                    })
                                    .build()
                                }),
                            ),
                        ),
                )
                .child(divider().key("sidebar-footer-divider"))
                .child(
                    row()
                        .key("sidebar-footer-bottom")
                        .w_full()
                        .h(26.0)
                        .items_center()
                        .gap(8.0)
                        .child(
                            rune_kit::headless::Button::new(
                                row()
                                    .key("language-shortcut")
                                    .focus_ring(2.0, 2.0, c(ACCENT_HOVER))
                                    .cursor(rune::Cursor::Pointer)
                                    .items_center()
                                    .h(26.0)
                                    .gap(7.0)
                                    .child(s.assets.icon("globe", 14.0, SUBTLE))
                                    .child(label(
                                        s.locale.as_str().to_uppercase(),
                                        11.0,
                                        650.0,
                                        MUTED,
                                    )),
                            )
                            .label(format!(
                                "{}: {}",
                                s.t(strings::settings_language()),
                                s.locale.as_str().to_uppercase()
                            ))
                            .on_press(|s: &mut State| {
                                s.navigate_settings(super::settings_state::Tab::Section(
                                    neuromita::settings::SettingsArea::Language,
                                ));
                            })
                            .build(),
                        )
                        .child(spacer())
                        .child(
                            label(
                                format!("v{}", neuromita::version::VERSION),
                                11.0,
                                500.0,
                                SUBTLE,
                            )
                            .key("sidebar-version"),
                        ),
                ),
        )
}
pub fn language_options(s: &State) -> El {
    let lease = s.mount_lease(super::shell_route::Mount::Consent);
    col().key("language-options").gap(7.0).w_full().children(
        s.catalog
            .languages()
            .into_iter()
            .filter(|l| !s.onboarding.requires_consent || matches!(l.locale.as_str(), "ru" | "en"))
            .map(|l| {
                let selected = l.locale == s.locale;
                let key = format!("locale-{}", l.locale.as_str());
                let enabled = s.pending_language.is_none() && s.settings_ui.pending.is_none();
                let title = l.name.clone();
                rune_kit::headless::Button::new(
                    action_visual(&key)
                        .justify_start()
                        .w_full()
                        .fill(c(if selected { ACCENT_SOFT } else { CONTROL }))
                        .border(1.0, c(if selected { ACCENT_BORDER } else { BORDER }))
                        .child(label(l.name, 14.0, 600.0, TEXT))
                        .child(spacer())
                        .child(label(l.locale.as_str().to_uppercase(), 11.0, 500.0, MUTED))
                        .child(if selected {
                            s.assets.icon("check", 14.0, SUCCESS)
                        } else {
                            el().size(14.0, 14.0)
                        }),
                )
                .label(title)
                .disabled(!enabled)
                .on_press(move |s: &mut State| {
                    if lease.is_some_and(|lease| s.admits_mount(lease))
                        && s.pending_language.is_none()
                        && s.settings_ui.pending.is_none()
                    {
                        s.change_language(l.locale.clone())
                    }
                })
                .build()
            }),
    )
}
pub fn error_message(s: &State) -> Option<&str> {
    s.error.as_deref().or_else(|| match &s.connection {
        Connection::Failed(error) => Some(error.as_str()),
        _ => None,
    })
}

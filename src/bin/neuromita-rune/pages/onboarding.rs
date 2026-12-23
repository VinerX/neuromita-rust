use super::super::strings;
use super::super::{
    components::{button, error_message, language_options, primary},
    features::guide::GuideBinding,
    state::State,
    theme::*,
};
use neuromita::{onboarding, settings::GuideLevel};
use rune::{El, ScrollSpec, col, row};
const CONSENT_LAYER: rune::present::RetainedLayerId = rune::present::RetainedLayerId(0x4e4d_0030);
const GUIDE_CONTENTS_LAYER: rune::present::RetainedLayerId =
    rune::present::RetainedLayerId(0x4e4d_0031);
const GUIDE_DETAIL_LAYER: rune::present::RetainedLayerId =
    rune::present::RetainedLayerId(0x4e4d_0032);

fn scroll_candidate(
    viewport: El,
    layer: rune::present::RetainedLayerId,
    candidate: Option<rune::present::RetainedLayerId>,
) -> El {
    if candidate == Some(layer) {
        viewport.retained_layer(rune::present::RetainedLayerSpec::new(layer).with_scroll(
            rune::present::ScrollConfig::vertical(rune::present::PopulatedRange::default(), 0.0),
        ))
    } else {
        viewport
    }
}

pub fn consent(s: &State) -> El {
    consent_impl(s, None)
}

fn consent_impl(s: &State, candidate: Option<rune::present::RetainedLayerId>) -> El {
    let lease = s.mount_lease(super::super::shell_route::Mount::Consent);
    let consent_locale = s.locale.clone();
    let code = if s.locale.as_str() == "ru" {
        "ru"
    } else {
        "en"
    };
    let content = col()
        .w_full()
        .h_full()
        .padding(PAGE_PAD)
        .gap(15.0)
        .fill(c(BACKGROUND))
        .child(
            row()
                .items_center()
                .gap(16.0)
                .child(s.assets.logo(60.0))
                .child(label(s.t(strings::onboarding_eula()), 30.0, 750.0, TEXT).wrap()),
        )
        .child(
            row()
                .gap(20.0)
                .grow(1.0)
                .min_h(0.0)
                .child(
                    panel()
                        .grow(1.0)
                        .min_w(0.0)
                        .padding(18.0)
                        .child(scroll_candidate(
                            col()
                                .key("consent-scroll")
                                .grow(1.0)
                                .min_h(0.0)
                                .scroll(ScrollSpec::default())
                                .child(body(onboarding::eula_text(code)).wrap()),
                            CONSENT_LAYER,
                            candidate,
                        )),
                )
                .child(
                    panel()
                        .w(250.0)
                        .padding(16.0)
                        .gap(10.0)
                        .child(heading(s.t(strings::settings_language())))
                        .child(language_options(s)),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(body(s.t(strings::onboarding_required())).grow(1.0).wrap())
                .child(
                    button(
                        "decline-eula",
                        s.t(strings::onboarding_decline()),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if lease.is_some_and(|lease| s.admits_mount(lease)) {
                            tx.quit();
                        }
                    })
                    .build(),
                )
                .child(
                    primary(
                        "accept-eula",
                        s.t(strings::onboarding_accept()),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if lease.is_some_and(|lease| s.admits_mount(lease))
                            && s.locale == consent_locale
                        {
                            s.accept_consent();
                        }
                    })
                    .build(),
                ),
        );
    content.child(super::super::settings_kit::operation_feedback(
        "onboarding-operation-feedback",
        error_message(s).map(|error| (error.to_owned(), DANGER)),
    ))
}
mod guide_content;

use super::super::{components::action_visual, settings_state::Tab, state::Page};
use neuromita::settings::SettingsArea;
use rune::{SurfaceFit, el};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) enum GuideTarget {
    Api,
    Voice,
    Asr,
    Models,
    Characters,
    Images,
    Hub,
    Sandbox,
    Home,
    Logs,
}
impl GuideTarget {
    const ALL: [Self; 10] = [
        Self::Api,
        Self::Voice,
        Self::Asr,
        Self::Models,
        Self::Characters,
        Self::Images,
        Self::Hub,
        Self::Sandbox,
        Self::Home,
        Self::Logs,
    ];
    fn title(self, ru: bool) -> &'static str {
        let (r, e) = match self {
            Self::Api => ("API", "API"),
            Self::Voice => ("Озвучка", "Voice"),
            Self::Asr => ("ASR", "ASR"),
            Self::Models => ("Модели", "Models"),
            Self::Characters => ("Персонажи", "Characters"),
            Self::Images => ("Изображения", "Images"),
            Self::Hub => ("AI Hub", "AI Hub"),
            Self::Sandbox => ("Песочница", "Sandbox"),
            Self::Home => ("Главная", "Home"),
            Self::Logs => ("Логи", "Logs"),
        };
        if ru { r } else { e }
    }
    fn icon(self) -> char {
        match self {
            Self::Voice => '\u{f028}',
            Self::Asr => '\u{f130}',
            Self::Characters => '\u{f007}',
            Self::Images => '\u{f030}',
            Self::Hub => '\u{f2db}',
            Self::Sandbox => '\u{f0c3}',
            Self::Home => '\u{f015}',
            Self::Logs => '\u{f03a}',
            _ => '\u{f013}',
        }
    }
    pub(in crate::desktop) fn destination(self) -> (Page, Option<Tab>) {
        let area = match self {
            Self::Api => SettingsArea::Api,
            Self::Voice => SettingsArea::Voice,
            Self::Asr => SettingsArea::Asr,
            Self::Models => SettingsArea::Models,
            Self::Characters => SettingsArea::Characters,
            Self::Images => SettingsArea::Images,
            Self::Hub => return (Page::AiHub, None),
            Self::Sandbox => return (Page::Sandbox, None),
            Self::Home => return (Page::Home, None),
            Self::Logs => return (Page::Logs, None),
        };
        (Page::Settings, Some(Tab::Section(area)))
    }
    pub(in crate::desktop) fn available(self, s: &State) -> bool {
        self.destination()
            .1
            .is_none_or(|tab| tab.visible(s.settings.as_ref().map(|v| &v.values)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) enum GuideAction {
    Page(usize),
    Level(GuideLevel),
    Language(bool),
    Open(GuideTarget),
    Retry,
    Close,
    WindowClosed,
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::desktop) struct GuideSnapshot {
    pub binding: Option<GuideBinding>,
    level: GuideLevel,
    index: usize,
    russian: bool,
    pending: bool,
    retry_required: bool,
    available: Vec<GuideTarget>,
    error: Option<String>,
}
impl GuideSnapshot {
    pub(in crate::desktop) fn from_state(s: &State, links: bool) -> Self {
        Self {
            binding: s.guide_binding(links),
            level: s.onboarding.guide_level,
            index: s.guide_index(),
            russian: s.guide_code() == "ru",
            pending: s.guide_pending(),
            retry_required: s.guide_retry_required(),
            available: if links {
                GuideTarget::ALL
                    .into_iter()
                    .filter(|t| t.available(s))
                    .collect()
            } else {
                Vec::new()
            },
            error: s.error.clone(),
        }
    }
    fn local(&self, ru: &str, en: &str) -> String {
        if self.russian { ru.into() } else { en.into() }
    }
    fn code(&self) -> &'static str {
        if self.russian { "ru" } else { "en" }
    }
}

fn page_title(page: &onboarding::guide::GuidePage, code: &str) -> String {
    if page.id == "cameradependencies" {
        if code == "ru" {
            "Камера — нативный захват".into()
        } else {
            "Camera — native capture".into()
        }
    } else {
        page.title(code).into()
    }
}

pub(in crate::desktop) fn guide_view<S: 'static>(
    model: &GuideSnapshot,
    logo: El,
    send: fn(&mut S, Option<GuideBinding>, GuideAction),
) -> El {
    guide_view_impl(
        model,
        logo,
        send,
        (model.level == GuideLevel::Full).then_some(GUIDE_CONTENTS_LAYER),
    )
}
fn guide_view_impl<S: 'static>(
    model: &GuideSnapshot,
    logo: El,
    send: fn(&mut S, Option<GuideBinding>, GuideAction),
    candidate: Option<rune::present::RetainedLayerId>,
) -> El {
    let binding = model.binding;
    let send = move |s: &mut S, action| send(s, binding, action);
    let level = model.level;
    let count = onboarding::guide::count(level);
    let index = model.index.min(count.saturating_sub(1));
    let code = model.code();
    let page = onboarding::guide::page(level, index);
    let available = &model.available;
    let blocked = model.pending || model.retry_required;
    let mut contents = col().w_full().gap(5.0);
    let mut current_section = None;
    for (i, item) in onboarding::guide::pages(level).enumerate() {
        let section = item.section();
        if current_section != Some(section) {
            contents = contents.child(eyebrow(section.title(code)));
            current_section = Some(section);
        }
        let title = page_title(item, code);
        let selected = i == index;
        contents = contents.child(
            rune_kit::headless::Button::new(
                action_visual(&format!("guide-content-{}", item.id))
                    .w_full()
                    .h(48.0)
                    .justify_start()
                    .fill(c(if selected { ACCENT_SOFT } else { CONTROL }))
                    .border(1.0, c(if selected { ACCENT_BORDER } else { BORDER }))
                    .child(label(&title, 13.0, 600.0, TEXT).grow(1.0).min_w(0.0).wrap()),
            )
            .label(title)
            .disabled(blocked)
            .on_press(move |s: &mut S| send(s, GuideAction::Page(i)))
            .build(),
        );
    }
    let mut detail = col().w_full().gap(12.0);
    if let Some(page) = page {
        detail = detail
            .child(eyebrow(page.section().title(code)))
            .child(label(page_title(page, code), 24.0, 700.0, TEXT).wrap());
        for (i, step) in guide_content::steps(page.id).iter().enumerate() {
            let target = step.target;
            let title = target.title(model.russian);
            let card = panel().w_full().padding(13.0).gap(10.0).child(
                row()
                    .w_full()
                    .items_center()
                    .gap(12.0)
                    .child(
                        el().size(42.0, 42.0)
                            .radius(9.0)
                            .fill(c(ACCENT_SOFT))
                            .center()
                            .child(super::super::settings_kit::glyph(target.icon(), 20.0, ICON)),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(5.0)
                            .child(heading(format!("{}. {}", i + 1, title)).wrap())
                            .child(body(if model.russian { step.ru } else { step.en }).wrap()),
                    ),
            );
            detail = detail.child(if available.contains(&target) {
                card.child(
                    button(&format!("guide-open-{i}"), title.into(), |visual| {
                        visual.w_full()
                    })
                    .disabled(blocked)
                    .on_press(move |s: &mut S| send(s, GuideAction::Open(target)))
                    .build(),
                )
            } else {
                card
            });
        }
    }
    let mut content = col()
        .key("guide-page")
        .w_full()
        .h_full()
        .padding(PAGE_PAD)
        .gap(12.0)
        .fill(c(BACKGROUND))
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(logo)
                .child(label(
                    model.local("Руководство", "Guide"),
                    30.0,
                    750.0,
                    TEXT,
                ))
                .child(spacer())
                .child(
                    button("guide-language-ru", "RU".into(), |visual| {
                        visual.fill(c(if model.russian { ACCENT_SOFT } else { CONTROL }))
                    })
                    .on_press(move |s: &mut S| send(s, GuideAction::Language(true)))
                    .build(),
                )
                .child(
                    button("guide-language-en", "EN".into(), |visual| {
                        visual.fill(c(if !model.russian { ACCENT_SOFT } else { CONTROL }))
                    })
                    .on_press(move |s: &mut S| send(s, GuideAction::Language(false)))
                    .build(),
                )
                .child(label(
                    format!("{} / {}", index + 1, count),
                    15.0,
                    600.0,
                    MUTED,
                ))
                .child(
                    button(
                        "guide-close",
                        model.local("Завершить", "Finish"),
                        std::convert::identity,
                    )
                    .disabled(
                        model.pending
                            || (model.retry_required
                                && model
                                    .binding
                                    .and_then(GuideBinding::manual_generation)
                                    .is_none()),
                    )
                    .on_press(move |s: &mut S| send(s, GuideAction::Close))
                    .build(),
                ),
        )
        .child(
            row().gap(8.0).children(
                [
                    (
                        GuideLevel::Basic,
                        model.local("Быстрый старт", "Quick start"),
                    ),
                    (
                        GuideLevel::Advanced,
                        model.local("Голос и ввод", "Voice & input"),
                    ),
                    (
                        GuideLevel::Full,
                        model.local("Все возможности", "Everything"),
                    ),
                ]
                .into_iter()
                .map(|(l, title)| {
                    button(&format!("guide-level-{}", l.index()), title, |visual| {
                        visual.fill(c(if l == level { ACCENT_SOFT } else { CONTROL }))
                    })
                    .disabled(blocked || l == level)
                    .on_press(move |s: &mut S| send(s, GuideAction::Level(l)))
                    .build()
                }),
            ),
        )
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(12.0)
                .child(
                    panel()
                        .w(250.0)
                        .min_h(0.0)
                        .padding(10.0)
                        .child(scroll_candidate(
                            col()
                                .key("guide-contents")
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .scroll(ScrollSpec::default())
                                .child(contents),
                            GUIDE_CONTENTS_LAYER,
                            candidate,
                        )),
                )
                .child(
                    panel()
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .padding(16.0)
                        .child(scroll_candidate(
                            col()
                                .key(format!("guide-detail-{index}"))
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .scroll(ScrollSpec::default())
                                .child(detail),
                            GUIDE_DETAIL_LAYER,
                            candidate,
                        )),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(8.0)
                .child(
                    button(
                        "guide-prev",
                        model.local("Назад", "Back"),
                        std::convert::identity,
                    )
                    .disabled(index == 0 || blocked)
                    .on_press(move |s: &mut S| send(s, GuideAction::Page(index.saturating_sub(1))))
                    .build(),
                )
                .child(spacer())
                .child(
                    primary(
                        "guide-next",
                        if index + 1 >= count {
                            model.local("Завершить", "Finish")
                        } else {
                            model.local("Далее", "Next")
                        },
                        std::convert::identity,
                    )
                    .disabled(blocked)
                    .on_press(move |s: &mut S| {
                        send(
                            s,
                            if index + 1 >= count {
                                GuideAction::Close
                            } else {
                                GuideAction::Page(index + 1)
                            },
                        )
                    })
                    .build(),
                ),
        );
    if model.retry_required {
        content = content.child(
            button(
                "guide-retry-save",
                model.local("Повторить сохранение", "Retry save"),
                std::convert::identity,
            )
            .disabled(model.pending)
            .on_press(move |s: &mut S| send(s, GuideAction::Retry))
            .build(),
        );
    }
    if let Some(error) = &model.error {
        content = content.child(body(error).color(c(DANGER)).wrap());
    }
    content
}

pub fn guide(s: &State) -> El {
    guide_view(
        &GuideSnapshot::from_state(s, false),
        s.assets.logo(46.0),
        State::guide_action_at,
    )
}

pub(in crate::desktop) fn guide_logo(image: Option<&rune::Image>) -> El {
    let logo = el().size(46.0, 46.0);
    if let Some(i) = image {
        logo.pixels_fit(i.pixels(), SurfaceFit::Fit)
    } else {
        logo
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_instructions_cover_each_registered_page() {
        for page in neuromita::onboarding::guide::PAGES {
            let steps = super::guide_content::steps(page.id);
            assert!(!steps.is_empty(), "{}", page.id);
            assert!(
                steps
                    .iter()
                    .all(|step| !step.ru.is_empty() && !step.en.is_empty())
            );
        }
    }
}

#[cfg(test)]
mod retained_probe {
    use super::*;
    use crate::desktop::paint_probe::{compare_pixels, raster};
    use neuromita::localization::LocaleId;
    use rune::{Cx, Env, Runtime};

    fn consent_ordinary(s: &State, _: &mut Cx<State>) -> El {
        consent_impl(s, None)
    }
    fn consent_candidate(s: &State, _: &mut Cx<State>) -> El {
        consent_impl(s, Some(CONSENT_LAYER))
    }

    struct GuideFixture {
        model: GuideSnapshot,
        logo: rune::Image,
    }
    fn apply_action(s: &mut GuideFixture, _: Option<GuideBinding>, action: GuideAction) {
        match action {
            GuideAction::Page(i) => s.model.index = i,
            GuideAction::Language(ru) => s.model.russian = ru,
            GuideAction::Level(level) => {
                s.model.level = level;
                s.model.index = 0;
            }
            _ => {}
        }
    }
    fn guide_ordinary(s: &GuideFixture, _: &mut Cx<GuideFixture>) -> El {
        guide_view_impl(&s.model, guide_logo(Some(&s.logo)), apply_action, None)
    }
    fn contents_candidate(s: &GuideFixture, _: &mut Cx<GuideFixture>) -> El {
        guide_view_impl(
            &s.model,
            guide_logo(Some(&s.logo)),
            apply_action,
            Some(GUIDE_CONTENTS_LAYER),
        )
    }
    fn guide_production(s: &GuideFixture, _: &mut Cx<GuideFixture>) -> El {
        guide_view(&s.model, guide_logo(Some(&s.logo)), apply_action)
    }
    fn detail_candidate(s: &GuideFixture, _: &mut Cx<GuideFixture>) -> El {
        guide_view_impl(
            &s.model,
            guide_logo(Some(&s.logo)),
            apply_action,
            Some(GUIDE_DETAIL_LAYER),
        )
    }

    fn probe<S: 'static>(
        name: &str,
        key: &str,
        id: rune::present::RetainedLayerId,
        size: (f32, f32),
        dpi: f32,
        fixture: impl Fn() -> S,
        ordinary: fn(&S, &mut Cx<S>) -> El,
        candidate: fn(&S, &mut Cx<S>) -> El,
        strict: bool,
    ) -> bool {
        let mut a = Runtime::new(fixture(), ordinary, size, Env::new(true, dpi));
        let mut b = Runtime::new(fixture(), ordinary, size, Env::new(true, dpi));
        let mut c = Runtime::new(fixture(), candidate, size, Env::new(true, dpi));
        for rt in [&mut a, &mut b, &mut c] {
            rt.set_paint_keep_strict(strict);
            rt.add_font(
                include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
            );
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            rt.set_wheel_glide(false);
        }
        let range = a.scroll_max_f64(key).expect("ordinary scrollport");
        if b.scroll_max_f64(key) != Some(range) || c.scroll_max_f64(key) != Some(range) {
            println!(
                "RETAINED_CANDIDATE {name} dpi={dpi} range divergence ordinary={range:?} control={:?} candidate={:?}",
                b.scroll_max_f64(key),
                c.scroll_max_f64(key)
            );
            return false;
        }
        if range.1 <= 0.0 {
            println!("RETAINED_CANDIDATE {name} dpi={dpi} range={range:?} no vertical overflow");
            return true;
        }
        let px = [(size.0 * dpi) as u32, (size.1 * dpi) as u32];
        let ai = a.instances().to_vec();
        let bi = b.instances().to_vec();
        let ci = c.instances().to_vec();
        let (Ok(ar), Ok(br), Ok(cr)) = (
            raster(&mut a, &ai, px),
            raster(&mut b, &bi, px),
            raster(&mut c, &ci, px),
        ) else {
            println!("RETAINED_CANDIDATE {name} dpi={dpi} range={range:?} CPU raster unavailable");
            return false;
        };
        let control = compare_pixels(&ar, &br, px);
        let initial = compare_pixels(&ar, &cr, px);
        println!(
            "RETAINED_CANDIDATE {name} dpi={dpi} range={range:?} control={control:?} initial={initial:?}"
        );
        if control.0 != 0 || initial.0 != 0 {
            return false;
        }
        match c.present_arm_pose_headless(px) {
            Ok(_) => {}
            Err(reason) => {
                println!("RETAINED_CANDIDATE {name} dpi={dpi} arm rejected: {reason:?}");
                return false;
            }
        }
        let (x, y) = a.find(key).expect("scrollport center");
        let commits = c.present_view_commits();
        let start = a.scroll_offset_f64(key);
        let mut moved = 0;
        for delta in [-32., -32., -32., -32., 32., 32., 32., 32.] {
            for rt in [&mut a, &mut b, &mut c] {
                rt.wheel(x, y, delta);
            }
            a.frame(0.016);
            b.frame(0.016);
            let step = match c.present_step_pose_headless(px) {
                Ok(step) => step,
                Err(reason) => {
                    println!("RETAINED_CANDIDATE {name} dpi={dpi} step rejected: {reason:?}");
                    return false;
                }
            };
            if a.scroll_offset_f64(key) != b.scroll_offset_f64(key)
                || a.scroll_offset_f64(key) != c.scroll_offset_f64(key)
            {
                println!("RETAINED_CANDIDATE {name} dpi={dpi} offset divergence");
                return false;
            }
            moved += usize::from(a.scroll_offset_f64(key) != start);
            let frame = c.present_latest_frame().unwrap();
            let content = c.present_layer_content(id).unwrap();
            let mut composed = ci[..step.retained_start as usize].to_vec();
            rune::present::append_sampled_layer_instances(
                frame.layer(id).unwrap(),
                content,
                frame.viewport,
                frame.dpi_scale,
                &mut composed,
                None,
            );
            composed.extend_from_slice(&ci[step.retained_end as usize..]);
            let ai = a.instances().to_vec();
            let bi = b.instances().to_vec();
            let (Ok(ar), Ok(br), Ok(cr)) = (
                raster(&mut a, &ai, px),
                raster(&mut b, &bi, px),
                raster(&mut c, &composed, px),
            ) else {
                println!("RETAINED_CANDIDATE {name} dpi={dpi} scrolling raster unavailable");
                return false;
            };
            let control = compare_pixels(&ar, &br, px);
            let diff = compare_pixels(&ar, &cr, px);
            println!(
                "RETAINED_CANDIDATE {name} dpi={dpi} delta={delta} control={control:?} pose={diff:?}"
            );
            if control.0 != 0 || diff.0 != 0 {
                return false;
            }
        }
        println!(
            "RETAINED_CANDIDATE {name} dpi={dpi} exact CPU pose steps=8 moved={moved} view_commits={} verifier={:?}",
            c.present_view_commits() - commits,
            [
                a.paint_keep_mismatches(),
                b.paint_keep_mismatches(),
                c.paint_keep_mismatches()
            ]
        );
        c.present_view_commits() == commits && moved > 0
    }

    #[test]
    #[ignore = "diagnostic only: diagnostic: consent and detail candidates not enabled"]
    fn onboarding_retained_candidate_matrix() {
        for (size, dpi) in [((1440., 900.), 1.), ((1120., 680.), 1.25)] {
            for russian in [false, true] {
                let fixture = || {
                    let mut s = State::fixture();
                    s.locale = if russian {
                        LocaleId::russian()
                    } else {
                        LocaleId::english()
                    };
                    s
                };
                probe(
                    &format!("consent/{russian}"),
                    "consent-scroll",
                    CONSENT_LAYER,
                    size,
                    dpi,
                    fixture,
                    consent_ordinary,
                    consent_candidate,
                    false,
                );
            }
        }
        let logo = State::fixture().assets.logo.clone();
        for (size, dpi) in [((1180., 820.), 1.), ((820., 560.), 1.25)] {
            for russian in [false, true] {
                let index = onboarding::guide::pages(GuideLevel::Full)
                    .enumerate()
                    .max_by_key(|(_, p)| {
                        guide_content::steps(p.id)
                            .iter()
                            .map(|s| if russian { s.ru.len() } else { s.en.len() })
                            .sum::<usize>()
                    })
                    .unwrap()
                    .0;
                let fixture = || GuideFixture {
                    model: GuideSnapshot {
                        binding: None,
                        level: GuideLevel::Full,
                        index,
                        russian,
                        pending: false,
                        retry_required: false,
                        available: GuideTarget::ALL.to_vec(),
                        error: None,
                    },
                    logo: logo.clone(),
                };
                probe(
                    &format!("guide-contents/{russian}"),
                    "guide-contents",
                    GUIDE_CONTENTS_LAYER,
                    size,
                    dpi,
                    fixture,
                    guide_ordinary,
                    contents_candidate,
                    false,
                );
                probe(
                    &format!("guide-detail/{russian}"),
                    &format!("guide-detail-{index}"),
                    GUIDE_DETAIL_LAYER,
                    size,
                    dpi,
                    fixture,
                    guide_ordinary,
                    detail_candidate,
                    false,
                );
            }
        }
    }

    #[test]
    fn guide_contents_retained_production_parity() {
        let logo = State::fixture().assets.logo.clone();
        for (size, dpi, links) in [
            ((1180., 820.), 1., true),
            ((820., 560.), 1.25, true),
            ((1440., 900.), 1., false),
            ((1120., 680.), 1.25, false),
        ] {
            for russian in [false, true] {
                let fixture = || GuideFixture {
                    model: GuideSnapshot {
                        binding: None,
                        level: GuideLevel::Full,
                        index: 0,
                        russian,
                        pending: false,
                        retry_required: false,
                        available: if links {
                            GuideTarget::ALL.to_vec()
                        } else {
                            Vec::new()
                        },
                        error: None,
                    },
                    logo: logo.clone(),
                };
                assert!(probe(
                    &format!("production/links={links}/ru={russian}"),
                    "guide-contents",
                    GUIDE_CONTENTS_LAYER,
                    size,
                    dpi,
                    fixture,
                    guide_ordinary,
                    guide_production,
                    true
                ));
                let mut a = Runtime::new(fixture(), guide_ordinary, size, Env::new(true, dpi));
                let mut c = Runtime::new(fixture(), guide_production, size, Env::new(true, dpi));
                let px = [(size.0 * dpi) as u32, (size.1 * dpi) as u32];
                for rt in [&mut a, &mut c] {
                    rt.set_paint_keep_strict(true);
                    rt.add_font(
                        include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf")
                            .as_slice(),
                    );
                    rt.frame(0.016);
                    rt.settle_all();
                    rt.frame(0.016);
                    rt.set_wheel_glide(false);
                }
                let ai = a.instances().to_vec();
                let ci = c.instances().to_vec();
                assert_eq!(
                    compare_pixels(
                        &raster(&mut a, &ai, px).unwrap(),
                        &raster(&mut c, &ci, px).unwrap(),
                        px
                    ),
                    (0, 0, None)
                );
                if a.scroll_max_f64("guide-contents").unwrap().1 > 32.0 {
                    c.present_arm_pose_headless(px).unwrap();
                    let (x, y) = a.find("guide-contents").unwrap();
                    for rt in [&mut a, &mut c] {
                        rt.wheel(x, y, -32.);
                    }
                    c.present_step_pose_headless(px).unwrap();
                    a.frame(0.016);
                }
                for key in [
                    "guide-content-preset",
                    if russian {
                        "guide-language-en"
                    } else {
                        "guide-language-ru"
                    },
                    "guide-level-0",
                ] {
                    for rt in [&mut a, &mut c] {
                        let (x, y) = rt.find(key).expect(key);
                        rt.pointer_move(x, y);
                        rt.pointer_down(x, y);
                        rt.pointer_up(x, y);
                        rt.frame(0.016);
                        rt.settle_all();
                        rt.frame(0.016);
                    }
                    assert!(a.state.model == c.state.model, "{key}");
                    let ai = a.instances().to_vec();
                    let ci = c.instances().to_vec();
                    assert_eq!(
                        compare_pixels(
                            &raster(&mut a, &ai, px).unwrap(),
                            &raster(&mut c, &ci, px).unwrap(),
                            px
                        ),
                        (0, 0, None),
                        "{key}"
                    );
                }
                assert_eq!(c.state.model.level, GuideLevel::Basic);
                assert!(
                    c.present_latest_frame()
                        .is_none_or(|f| f.layer(GUIDE_CONTENTS_LAYER).is_none())
                );
                let resized = (size.0 - 40., size.1 - 20.);
                for rt in [&mut a, &mut c] {
                    rt.set_viewport(resized, dpi);
                    rt.frame(0.016);
                    rt.settle_all();
                    rt.frame(0.016);
                }
                let px = [(resized.0 * dpi) as u32, (resized.1 * dpi) as u32];
                let ai = a.instances().to_vec();
                let ci = c.instances().to_vec();
                assert_eq!(
                    compare_pixels(
                        &raster(&mut a, &ai, px).unwrap(),
                        &raster(&mut c, &ci, px).unwrap(),
                        px
                    ),
                    (0, 0, None)
                );
            }
        }
    }
}

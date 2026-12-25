//! Shell composition: one transition between actual mounted surfaces, not two intermediate page/tab actions.
use super::{Connection, Page, State, strings};
use crate::desktop::{
    settings_state::Tab,
    shell_route::{Mount, MountLease},
};
use crate::desktop_common::contracts::Command;
use neuromita::settings::SettingsArea;

pub(in crate::desktop) struct SettingsNavigation {
    pub active: Tab,
    pub lease: MountLease,
    pub visible_mask: u16,
    pub scroll: crate::desktop::components::scoped_scroll::ScrollLease<rune::ScrollPos>,
}

impl SettingsNavigation {
    pub fn visible_tabs(&self) -> impl Iterator<Item = Tab> + '_ {
        Tab::all()
            .enumerate()
            .filter(|(i, _)| self.visible_mask & (1 << i) != 0)
            .map(|(_, tab)| tab)
    }
}

impl State {
    pub(in crate::desktop) fn mount(&self) -> Mount {
        let tab = if self.page == Page::Settings && !self.tab_available(self.settings_ui.tab) {
            Tab::General
        } else {
            self.settings_ui.tab
        };
        Mount::project(
            self.page,
            tab,
            self.onboarding.requires_consent,
            self.onboarding.requires_guide,
        )
    }

    pub(in crate::desktop) fn mount_lease(&self, expected: Mount) -> Option<MountLease> {
        MountLease::capture(self.mount(), expected, self.navigation_epoch())
    }

    pub(in crate::desktop) fn admits_mount(&self, lease: MountLease) -> bool {
        lease.admits(self.mount(), self.navigation_epoch())
    }

    pub(in crate::desktop) fn settings_navigation(&self) -> Option<SettingsNavigation> {
        let active = self.mount().settings()?;
        let lease = self.mount_lease(Mount::Settings(active))?;
        let visible_mask = Tab::all().enumerate().fold(0u16, |mask, (i, tab)| {
            mask | (u16::from(self.tab_available(tab)) << i)
        });
        Some(SettingsNavigation {
            active,
            lease,
            visible_mask,
            scroll: self.settings_ui.tab_scroll.lease(),
        })
    }

    pub(in crate::desktop) fn settings_tab_intent(&mut self, lease: MountLease, tab: Tab) {
        if self.admits_mount(lease) && self.mount().settings().is_some_and(|active| active != tab) {
            self.select_settings_tab(tab);
        }
    }

    pub fn select_settings_tab(&mut self, tab: Tab) {
        if self.mount().settings().is_none() || !self.tab_available(tab) {
            return;
        }
        if self.settings_ui.tab == tab {
            self.navigation_changed();
            self.close_settings_popups();
            self.settings_ui.navigate(tab);
            self.enter_settings(tab);
        } else {
            self.navigate_settings(tab);
        }
    }

    fn tab_available(&self, tab: Tab) -> bool {
        tab.visible(self.settings.as_ref().map(|settings| &settings.values))
    }

    pub(in crate::desktop) fn navigate_settings(&mut self, tab: Tab) -> bool {
        if !self.tab_available(tab) || self.mount().page().is_none() {
            return false;
        }
        self.navigate_to(Page::Settings, tab);
        true
    }

    pub(in crate::desktop) fn open_wiki_settings(
        &mut self,
        tab: Tab,
        rag: bool,
        tx: &mut rune::Tx,
    ) -> bool {
        if !self.navigate_settings(tab) {
            return false;
        }
        if rag {
            self.set_settings_section_open("models-rag", true);
            tx.scroll_into_view_in("settings-scroll-models", "settings-section-models-rag");
        }
        true
    }

    pub fn navigate(&mut self, page: Page) {
        if self.mount().page().is_none() {
            return;
        }
        let tab = self.settings_ui.tab;
        let tab = if page == Page::Settings && !self.tab_available(tab) {
            Tab::General
        } else {
            tab
        };
        self.navigate_to(page, tab);
    }

    fn navigate_to(&mut self, page: Page, tab: Tab) {
        let previous = self.mount();
        self.page = page;
        if self.settings_ui.tab != tab {
            self.settings_ui.navigate(tab);
        }
        self.play_menu = Default::default();
        if previous == self.mount() {
            self.refresh_resource(page);
        } else {
            self.reconcile_mount(previous);
        }
    }

    pub(in crate::desktop) fn reconcile_mount(&mut self, previous: Mount) {
        let Some(transition) = previous.transition(self.mount()) else {
            return;
        };
        self.navigation_changed();
        match transition.leaving {
            Mount::Settings(_) => {
                self.close_settings_popups();
                self.settings_ui.navigate(self.settings_ui.tab);
            }
            Mount::Page(Page::Gallery) => self.gallery_ui.leave(),
            Mount::Page(Page::AiHub) => {
                self.hub.dismiss_surface();
                self.hub_finish_recipe_models();
            }
            Mount::Page(Page::Sandbox) => {
                self.sandbox_ui.leave_surface();
                self.sandbox_decide_change(false);
            }
            _ => {}
        }
        match transition.entering {
            Mount::Consent | Mount::Guide => self.retire_manual_guide(),
            Mount::Settings(tab) => self.enter_settings(tab),
            Mount::Page(Page::Gallery) => self.gallery_ui.enter(),
            Mount::Page(Page::Sandbox) if self.personal.active => self.refresh_personal(),
            Mount::Page(Page::Sandbox) => self.sandbox_ui.enter_media(self.capture_ui.view()),
            Mount::Page(Page::AiHub) if !self.preview => {
                if let Some(runtime) = &self.runtime
                    && let Err(error) = runtime.commands.try_send(Command::CheckWorkerUpdates(None))
                {
                    tracing::warn!(%error, "could not queue worker release check");
                }
            }
            _ => {}
        }
        if let Some(page) = transition.entering.page() {
            self.refresh_resource(page);
        }
    }

    pub(super) fn rebind_connection(&mut self) {
        self.local_control = None;
        if matches!(self.connection, Connection::Connected(_)) {
            let error = self.t(strings::core_stopped());
            self.interrupt_connection(&error);
        } else {
            self.navigation_changed();
            self.retire_guide_publication();
            self.update_ui.close_review();
            self.retire_beat_surface();
            self.dataset_ui.close_popups();
            self.dataset_rating_combo.retire();
            self.retire_camera_surface();
            self.retire_standard_surfaces();
            self.retire_voice_surface();
            self.settings_ui.language_combo.retire();
            self.speech.close_popups();
            self.api_ui.close_popups();
            self.characters_ui.close_popups();
            self.cloud_voice_ui.close_popups();
            self.telegram_ui.close_secret_fields();
        }
    }

    pub(super) fn interrupt_connection(&mut self, error: &str) {
        self.local_control = None;
        self.personal.disconnect();
        self.generation_error = None;
        self.navigation_changed();
        self.retire_guide_publication();
        self.interrupt_standard();
        self.telegram_ui.interrupted(error);
        self.cloud_voice_ui.interrupted(error);
        self.retire_voice_surface();
        self.dataset_ui.interrupted(error);
        self.dataset_rating_combo.retire();
        self.update_ui.interrupted(error);
        self.games_ui.interrupted(error);
        self.settings_ui.interrupted();
        self.settings_ui.language_combo.retire();
        self.pending_language = None;
        self.speech.close_popups();
        self.speech.observe_session(Default::default());
        self.speech.selection_changed();
        self.hub.interrupted(error);
        self.engine_ui.interrupted(error);
        self.api_ui.interrupted();
        self.characters_ui.interrupted();
        self.sandbox_ui.interrupted();
        self.chat.selection_changed();
        self.capture_ui.interrupted();
    }

    pub(in crate::desktop) fn open_sandbox_diagnostics(&mut self) {
        self.navigate(Page::Sandbox);
        if self.mount() == Mount::Page(Page::Sandbox) {
            self.sandbox_ui.dismiss_menus();
            self.sandbox_ui
                .set_inspector_tab(crate::desktop::sandbox_state::InspectorTab::Debug);
            self.sandbox_ui.set_inspector_open(true);
        }
    }

    fn enter_settings(&mut self, tab: Tab) {
        match tab {
            Tab::Section(SettingsArea::Characters) => self.characters_enter(),
            Tab::Section(SettingsArea::Datasets) => self.refresh_dataset(),
            Tab::Section(SettingsArea::Games) => self.beat_cache(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::ptt_hold::Source;
    use crate::desktop_common::contracts::Update;
    use neuromita::audio::controller::{SpeechSessionPhase, SpeechSessionSnapshot};

    #[test]
    fn character_debug_navigation_requests_only_visible_selection() {
        use neuromita::character::CharacterId::{Cappie, Crazy, Kind};
        let (mut state, mut rx) = State::fixture_with_command_channel();
        state.connection = Connection::Connected("fixture".into());
        state.settings = Some(crate::desktop::settings_state::fixture());
        state.api_ui.observe(crate::desktop::api_state::fixture());
        state.selection = Some(neuromita::presentation::ChatSelection {
            character: Kind,
            revision: 1,
        });
        let tab = Tab::Section(SettingsArea::Characters);
        assert!(state.navigate_settings(tab));
        assert_eq!(state.character_profile_read().selected(), Kind);
        state.character_select(Cappie);
        assert!(rx.try_recv().is_err());

        let open = state
            .settings_section_read("characters-debug", false)
            .binding
            .unwrap();
        state.settings_section_intent(open);
        state.settings_section_intent(open);
        assert!(matches!(rx.try_recv(), Ok(Command::DebugSelect(Cappie))));
        assert!(rx.try_recv().is_err());
        state.character_select(Crazy);
        assert!(matches!(rx.try_recv(), Ok(Command::DebugSelect(Crazy))));
        state.navigate(Page::Home);
        assert!(state.navigate_settings(tab));
        assert!(matches!(rx.try_recv(), Ok(Command::DebugSelect(Crazy))));
        state.set_settings_section_open("characters-debug", false);
        state.navigate(Page::Home);
        assert!(state.navigate_settings(tab));
        state.settings_section_intent(open);
        assert!(!state.character_debug_mounted());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    #[ignore = "headless Rune navigation timings, run alone with --nocapture"]
    fn rune_navigation_first_and_repeat_frames() {
        use crate::desktop::{api_state, desktop_spec, hub_fixture, settings_state};
        use std::time::Instant;

        let mut rt = rune::App::new(desktop_spec())
            .init(|| {
                let mut state = State::fixture();
                let settings = settings_state::fixture();
                state.observe_standard(&settings.values);
                state.settings = Some(settings);
                state.hub = hub_fixture::fixture();
                let catalog = api_state::fixture();
                state.characters_ui.observe(&catalog, vec![]);
                state.api_ui.observe(catalog);
                state
            })
            .headless_runtime((1440.0, 900.0), rune::Env::new(true, 1.0));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);

        let pages = Page::ALL
            .into_iter()
            .filter(|p| *p != Page::Home)
            .map(|page| {
                let key = if page == Page::Sandbox {
                    "page-sandbox".to_owned()
                } else {
                    format!("active-page-{}", page.key())
                };
                (Page::Home, None, page, key)
            });
        let tabs = Tab::all().filter(|t| *t != Tab::General).map(|tab| {
            (
                Page::Settings,
                Some(tab),
                Page::Settings,
                format!("settings-section-{}", tab.key()),
            )
        });
        for (source, tab, page, key) in pages.chain(tabs) {
            for visit in 1..=2 {
                rt.update(|s, _| {
                    if source == Page::Settings {
                        assert!(s.navigate_settings(Tab::General));
                    } else {
                        s.navigate(source);
                    }
                });
                rt.frame(0.016);
                rt.settle_all();
                rt.frame(0.016);
                let before = rt.stats.rebuilds;
                let start = Instant::now();
                rt.update(|s, _| match tab {
                    Some(tab) => s.settings_tab_intent(s.settings_navigation().unwrap().lease, tab),
                    None => s.navigate(page),
                });
                let update = start.elapsed();
                rt.frame(0.016);
                let first = start.elapsed();
                let rebuilds = rt.stats.rebuilds - before;
                rt.settle_all();
                rt.frame(0.016);
                assert_eq!(rt.state.mount().page(), Some(page));
                assert!(rt.presented(&key).is_some(), "{key}");
                eprintln!(
                    "{key} visit={visit} update_us={} frame_us={} rebuilds={rebuilds}",
                    update.as_micros(),
                    (first - update).as_micros()
                );
            }
        }
    }

    #[test]
    fn settings_deep_link_enters_only_target_surface() {
        let (mut state, mut rx) = State::fixture_with_command_channel();
        state.connection = Connection::Connected("fixture".into());
        state.settings = Some(crate::desktop::settings_state::fixture());
        assert!(state.navigate_settings(Tab::Section(SettingsArea::Datasets)));
        while rx.try_recv().is_ok() {}
        state.navigate(Page::Home);
        assert!(state.navigate_settings(Tab::General));
        assert_eq!(state.mount(), Mount::Settings(Tab::General));
        assert!(
            rx.try_recv().is_err(),
            "deep link must not enter the previous dataset tab"
        );
        let old = state.mount();
        state.onboarding.requires_guide = true;
        state.reconcile_mount(old);
        assert!(!state.navigate_settings(Tab::Section(SettingsArea::Datasets)));
        assert_eq!(state.mount(), Mount::Guide);
    }

    #[test]
    fn actual_connection_transition_retires_dataset_binding() {
        use crate::desktop_common::contracts::dataset::{Action, DatasetView};
        let (mut state, mut rx) = State::fixture_with_command_channel();
        state.connection = Connection::Connected("fixture".into());
        state.settings = Some(crate::desktop::settings_state::fixture());
        assert!(state.navigate_settings(Tab::Section(SettingsArea::Datasets)));
        let Command::Dataset(ticket, Action::Refresh, _) = rx.try_recv().unwrap() else {
            panic!("expected initial refresh")
        };
        assert!(!state.dataset_admits(state.dataset_scope()));
        state.apply(Update::Dataset(
            ticket,
            Ok(Box::new(DatasetView {
                config: None,
                default_directory: "fixture".into(),
                active: None,
            })),
        ));
        let old = state.dataset_scope();
        assert!(state.dataset_admits(old));
        assert!(!state.apply(Update::Connected("fixture".into())));
        assert_eq!(state.dataset_scope(), old);
        state.apply(Update::Connected("other".into()));
        assert!(!state.dataset_admits(old));
        assert!(state.dataset_admits(state.dataset_scope()));
    }

    #[test]
    fn asr_mount_retirement_releases_and_rejects_old_ptt_binding() {
        let (mut state, mut rx) = State::fixture_with_command_channel();
        state.connection = Connection::Connected("fixture".into());
        let mut settings = crate::desktop::settings_state::fixture();
        let values = &mut std::sync::Arc::make_mut(&mut settings).values;
        values.speech.asr.enabled = true;
        values.speech.asr.input_mode = "push_to_talk".into();
        state.settings = Some(settings);
        state
            .speech
            .observe_session(neuromita::audio::controller::SpeechSessionObservation {
                manual_hold: true,
                snapshot: SpeechSessionSnapshot {
                    phase: SpeechSessionPhase::Listening,
                    last_error: None,
                },
                ..Default::default()
            });
        state.selection = Some(neuromita::presentation::ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        });
        assert!(state.navigate_settings(Tab::Section(SettingsArea::Asr)));
        let old = state.ptt_scope();
        state.ptt_press(old, Source::Pointer);
        let Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::Begin {
            hold,
            ..
        })) = rx.try_recv()
        else {
            panic!("begin hold")
        };
        state.navigate(Page::Home);
        assert!(
            matches!(rx.try_recv(), Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::End { hold: ended })) if ended == hold)
        );
        assert!(state.navigate_settings(Tab::Section(SettingsArea::Asr)));
        state.ptt_press(old, Source::Pointer);
        assert!(rx.try_recv().is_err());
        let next = state.ptt_scope();
        state.ptt_press(next, Source::Pointer);
        let Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::Begin {
            hold,
            ..
        })) = rx.try_recv()
        else {
            panic!("begin hold")
        };
        state.ptt_release(old, Some(Source::Pointer));
        assert!(rx.try_recv().is_err());
        state.ptt_release(next, Some(Source::Pointer));
        assert!(
            matches!(rx.try_recv(), Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::End { hold: ended })) if ended == hold)
        );
    }
    #[test]
    fn same_phase_capture_replacement_retires_manual_hold() {
        use neuromita::audio::controller::SpeechSessionObservation;
        let (mut state, mut rx) = State::fixture_with_command_channel();
        state.connection = Connection::Connected("fixture".into());
        let mut settings = crate::desktop::settings_state::fixture();
        let asr = &mut std::sync::Arc::make_mut(&mut settings).values.speech.asr;
        asr.enabled = true;
        asr.input_mode = "push_to_talk".into();
        state.settings = Some(settings);
        state.selection = Some(neuromita::presentation::ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        });
        let listening = || SpeechSessionObservation {
            generation: uuid::Uuid::new_v4(),
            manual_hold: true,
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                ..Default::default()
            },
        };
        state.apply(Update::SpeechSessionStatus(listening()));
        assert!(state.navigate_settings(Tab::Section(SettingsArea::Asr)));
        let first = state.ptt_scope();
        state.ptt_press(first, Source::Pointer);
        let Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::Begin {
            hold,
            ..
        })) = rx.try_recv()
        else {
            panic!("first hold")
        };
        let replacement = listening();
        state.apply(Update::SpeechSessionStatus(replacement.clone()));
        assert!(
            matches!(rx.try_recv(), Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::End { hold: ended })) if ended == hold)
        );
        state.ptt_press(first, Source::Pointer);
        assert!(rx.try_recv().is_err());
        let second = state.ptt_scope();
        state.ptt_press(second, Source::Pointer);
        let Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::Begin {
            hold,
            session,
            ..
        })) = rx.try_recv()
        else {
            panic!("replacement hold")
        };
        assert_eq!(session, replacement.stamp());
        state.ptt_release(first, Some(Source::Pointer));
        assert!(rx.try_recv().is_err());
        state.ptt_release(second, Some(Source::Pointer));
        assert!(
            matches!(rx.try_recv(), Ok(Command::SpeechPushToTalk(crate::desktop_common::contracts::SpeechHold::End { hold: ended })) if ended == hold)
        );
    }
}

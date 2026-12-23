use super::super::{
    guide_window::GuideWindow,
    pages::onboarding::{GuideAction, GuideSnapshot},
};
#[cfg(test)]
use super::Page;
use super::State;
use crate::desktop_common::contracts::Command;
use neuromita::onboarding::{self, GuideChange};
use rune::AppHandle;

use super::super::{
    features::guide::{GuideBinding, GuideModel},
    shell_route::Mount,
};

#[derive(Default)]
pub(super) struct GuideUi {
    window: Option<AppHandle<GuideWindow>>,
    model: GuideModel,
}
impl GuideUi {
    fn close(&mut self) -> bool {
        if !self.model.close() {
            return false;
        }
        if let Some(window) = &self.window {
            window.hide();
        }
        true
    }
}

impl State {
    pub(in crate::desktop) fn bind_guide_window(&mut self, window: AppHandle<GuideWindow>) {
        self.guide.window = Some(window);
    }
    pub(in crate::desktop) fn guide_pending(&self) -> bool {
        self.guide.model.pending()
    }
    pub(in crate::desktop) fn guide_retry_required(&self) -> bool {
        self.guide.model.retry_required()
    }
    #[cfg(test)]
    pub(super) fn manual_guide_page(&self) -> Option<u8> {
        self.guide.model.manual_page()
    }
    #[cfg(test)]
    pub(super) fn manual_guide_generation(&self) -> u64 {
        self.guide
            .model
            .manual_generation()
            .expect("open manual guide")
    }

    pub(in crate::desktop) fn guide_index(&self) -> usize {
        usize::from(
            self.guide
                .model
                .manual_page()
                .unwrap_or(self.onboarding.guide_page),
        )
    }
    pub(in crate::desktop) fn guide_code(&self) -> &'static str {
        if self
            .guide
            .model
            .language()
            .unwrap_or(self.locale.as_str() == "ru")
        {
            "ru"
        } else {
            "en"
        }
    }
    pub(in crate::desktop) fn open_guide(&mut self) {
        if self.onboarding.requires_consent
            || self.onboarding.requires_guide
            || self.guide_pending()
        {
            return;
        }
        let Some(window) = &self.guide.window else {
            return;
        };
        if self.guide.model.manual_generation().is_some() && window.is_visible() {
            window.focus();
            return;
        }
        if let Some(settings) = &self.settings {
            self.onboarding.guide_level = settings.values.onboarding.guide_level;
        }
        self.guide.model.open();
        self.sync_guide_window();
        if let Some(window) = &self.guide.window {
            window.open();
        }
    }
    fn guide_select_page(&mut self, page: usize) {
        if self.guide_pending() || page >= onboarding::guide::count(self.onboarding.guide_level) {
            return;
        }
        if self.guide.model.manual_generation().is_some() {
            self.guide.model.select_manual_page(page as u8);
        } else {
            self.guide_change(GuideChange::Page(page as u8));
        }
    }
    fn guide_close(&mut self) {
        if !self.guide.close() && self.onboarding.requires_guide && !self.guide_pending() {
            self.guide_change(GuideChange::Complete);
        }
    }
    pub(in crate::desktop) fn guide_binding(&self, manual: bool) -> Option<GuideBinding> {
        if manual {
            self.mount().page()?;
            self.guide.model.manual_binding()
        } else if self.mount() == Mount::Guide {
            self.guide.model.onboarding_binding(self.navigation_epoch())
        } else {
            None
        }
    }
    pub(super) fn retire_guide_publication(&mut self) {
        self.guide.model.invalidate();
    }
    pub(super) fn retire_manual_guide(&mut self) {
        self.guide.close();
    }
    pub(in crate::desktop) fn guide_action_at(
        &mut self,
        binding: Option<GuideBinding>,
        action: GuideAction,
    ) {
        if binding.is_none()
            || binding != self.guide_binding(false)
            || action == GuideAction::WindowClosed
        {
            return;
        }
        self.guide_action(action);
    }
    fn guide_action(&mut self, action: GuideAction) {
        if self.guide_pending()
            && !matches!(action, GuideAction::Language(_) | GuideAction::WindowClosed)
        {
            return;
        }
        if self.guide_retry_required()
            && !matches!(
                action,
                GuideAction::Retry | GuideAction::Language(_) | GuideAction::WindowClosed
            )
            && !(action == GuideAction::Close && self.guide.model.manual_generation().is_some())
        {
            return;
        }
        match action {
            GuideAction::Retry => self.guide_retry(),
            GuideAction::Page(page) => self.guide_select_page(page),
            GuideAction::Level(level) if level != self.onboarding.guide_level => {
                self.guide_change(GuideChange::Level(level))
            }
            GuideAction::Level(_) => {}
            GuideAction::Language(russian) => self.guide.model.set_language(Some(russian)),
            GuideAction::Close | GuideAction::WindowClosed => self.guide_close(),
            GuideAction::Open(target) => {
                if self.guide.model.manual_generation().is_some()
                    && !self.guide_pending()
                    && target.available(self)
                {
                    let (page, tab) = target.destination();
                    let opened = if let Some(tab) = tab {
                        self.navigate_settings(tab)
                    } else {
                        self.navigate(page);
                        self.mount().page() == Some(page)
                    };
                    if opened && let Some(main) = &self.handle {
                        main.focus();
                    }
                }
            }
        }
        self.sync_guide_window();
    }
    pub(in crate::desktop) fn guide_window_action(
        &mut self,
        binding: GuideBinding,
        action: GuideAction,
    ) -> bool {
        let Some(current) = self.guide_binding(true) else {
            return false;
        };
        // A native close applies to the window session, even while a durable receipt is pending.
        if binding != current
            && (action != GuideAction::WindowClosed
                || binding.manual_generation() != current.manual_generation())
        {
            return false;
        }
        let before = (
            self.page,
            self.settings_ui.tab,
            self.guide_pending(),
            self.error.clone(),
        );
        self.guide_action(action);
        matches!(action, GuideAction::Open(_))
            || before.0 != self.page
            || before.1 != self.settings_ui.tab
            || (self.sandbox_guide_mounted() && before.2 != self.guide_pending())
            || before.3 != self.error
    }
    pub(super) fn sync_guide_window(&self) {
        let Some(window) = &self.guide.window else {
            return;
        };
        if self.guide_binding(true).is_none() {
            return;
        }
        let snapshot = GuideSnapshot::from_state(self, true);
        let logo = self.assets.logo.clone();
        window.update_if(move |window, _| window.project(snapshot, logo));
    }
    fn guide_change(&mut self, change: GuideChange) {
        let Some(request_id) = self.guide.model.begin(change.clone()) else {
            return;
        };
        if !self.dispatch(Command::ChangeGuide { request_id, change }) {
            self.guide.model.cancel_send(request_id);
        }
    }
    fn guide_retry(&mut self) {
        let Some(request_id) = self.guide.model.begin_retry() else {
            return;
        };
        if !self.dispatch(Command::RetryGuideChange { request_id }) {
            self.guide.model.cancel_send(request_id);
        }
    }
    pub(super) fn observe_guide_saved(&mut self, id: u64, change: GuideChange) -> bool {
        if !self.guide.model.finish_saved(id, &change) {
            return false;
        }
        let previous_mount = self.mount();
        match change {
            GuideChange::Page(p) => self.onboarding.guide_page = p,
            GuideChange::Level(l) => {
                self.guide.model.remap_level(self.onboarding.guide_level, l);
                self.onboarding.guide_level = l;
                self.onboarding.guide_page = 0;
            }
            GuideChange::Complete => {
                self.onboarding.requires_guide = false;
                self.guide.model.set_language(None);
                self.reconcile_mount(previous_mount);
            }
            GuideChange::MarkIncomplete => {
                self.guide.close();
                self.onboarding.requires_guide = true;
                self.reconcile_mount(previous_mount);
            }
            GuideChange::Language(l) => self.locale = l.locale(),
        }
        true
    }
    pub(super) fn observe_guide_error(
        &mut self,
        id: u64,
        error: String,
        retry_required: bool,
    ) -> bool {
        if !self.guide.model.finish_failure(id, retry_required) {
            return false;
        }
        self.error = Some(error);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::Update;
    use super::*;
    use neuromita::settings::GuideLevel;
    use rune::{Env, Runtime};

    #[test]
    fn guide_receipts_are_exact_and_consumed_once() {
        let mut s = State::fixture();
        s.onboarding.requires_guide = true;
        let request = s.guide.model.begin(GuideChange::Complete).unwrap();
        assert!(s.guide.model.begin(GuideChange::Page(1)).is_none());
        assert!(!s.apply(Update::GuidePersisted {
            request_id: request,
            change: GuideChange::MarkIncomplete
        }));
        assert!(!s.apply(Update::GuideFailed {
            request_id: request.wrapping_add(1),
            error: "foreign".into()
        }));
        assert!(s.guide_pending());
        assert!(s.apply(Update::GuidePersisted {
            request_id: request,
            change: GuideChange::Complete
        }));
        assert!(!s.onboarding.requires_guide);
        assert!(!s.apply(Update::GuidePersisted {
            request_id: request,
            change: GuideChange::MarkIncomplete
        }));
        assert!(!s.apply(Update::GuideFailed {
            request_id: request,
            error: "late".into()
        }));
        assert!(s.error.is_none());
        let next = s
            .guide
            .model
            .begin(GuideChange::Level(GuideLevel::Full))
            .unwrap();
        assert!(!s.apply(Update::GuidePersisted {
            request_id: request,
            change: GuideChange::Complete
        }));
        assert!(s.apply(Update::GuideFailed {
            request_id: next,
            error: "failed".into()
        }));
        assert!(!s.guide_pending());
        assert!(!s.apply(Update::GuidePersisted {
            request_id: next,
            change: GuideChange::Level(GuideLevel::Full)
        }));
        assert_eq!(s.error.as_deref(), Some("failed"));
    }

    #[test]
    fn guide_failed_save_requires_presenter_retry_with_exact_receipt() {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.onboarding.requires_guide = true;
        let binding = s.guide_binding(false);
        s.guide_action_at(binding, GuideAction::Close);
        let Command::ChangeGuide {
            request_id,
            change: GuideChange::Complete,
        } = commands.try_recv().unwrap()
        else {
            panic!("expected completion")
        };
        assert!(s.apply(Update::GuideFailed {
            request_id,
            error: "disk unavailable".into()
        }));
        assert!(s.guide_retry_required());
        assert!(s.onboarding.requires_guide);
        let binding = s.guide_binding(false);
        s.guide_action_at(binding, GuideAction::Close);
        assert!(commands.try_recv().is_err());
        s.guide_action_at(binding, GuideAction::Retry);
        let Command::RetryGuideChange { request_id: retry } = commands.try_recv().unwrap() else {
            panic!("expected retry")
        };
        assert_ne!(retry, request_id);
        s.guide_action_at(binding, GuideAction::Retry);
        assert!(commands.try_recv().is_err());
        assert!(!s.apply(Update::GuidePersisted {
            request_id,
            change: GuideChange::Complete
        }));
        assert!(s.guide_pending());
        assert!(s.apply(Update::GuideFailed {
            request_id: retry,
            error: "still unavailable".into()
        }));
        assert!(s.guide_retry_required());
        s.guide_action_at(s.guide_binding(false), GuideAction::Retry);
        let Command::RetryGuideChange { request_id: retry } = commands.try_recv().unwrap() else {
            panic!("expected second retry")
        };
        assert!(s.apply(Update::GuidePersisted {
            request_id: retry,
            change: GuideChange::Complete
        }));
        assert!(!s.onboarding.requires_guide);
        assert!(!s.guide_retry_required());
        assert!(!s.guide_pending());
        assert!(!s.apply(Update::GuideFailed {
            request_id: retry,
            error: "late".into()
        }));
    }

    #[test]
    fn guide_retry_can_reconcile_a_shared_presenter_failure_and_rejection() {
        let mut model = GuideModel::default();
        let initial = model.begin(GuideChange::Page(1)).unwrap();
        assert!(model.finish_failure(initial, true));
        assert!(model.begin(GuideChange::Complete).is_none());
        let retry = model.begin_retry().unwrap();
        assert!(model.cancel_send(retry));
        assert!(model.retry_required());
        let retry = model.begin_retry().unwrap();
        assert!(model.finish_saved(retry, &GuideChange::Level(GuideLevel::Full)));
        assert!(!model.retry_required());
        let next = model.begin(GuideChange::Page(2)).unwrap();
        assert!(model.finish_failure(next, false));
        assert!(model.begin_retry().is_none());
        assert!(model.begin(GuideChange::Complete).is_some());
    }

    #[test]
    fn manual_guide_navigation_is_local_and_old_sessions_are_rejected() {
        let mut s = State::fixture();
        s.onboarding.requires_guide = false;
        s.onboarding.guide_page = 0;
        s.guide.model.open();
        let binding = s.guide_binding(true).unwrap();
        let mut rt = Runtime::new(
            s,
            super::super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let rebuilds = rt.stats.rebuilds;
        rt.update_if(|s, _| s.guide_window_action(binding, GuideAction::Page(1)));
        assert!(!rt.state.guide_window_action(binding, GuideAction::Page(2)));
        let current = rt.state.guide_binding(true).unwrap();
        rt.update_if(|s, _| s.guide_window_action(current, GuideAction::Language(true)));
        rt.frame(0.016);
        assert_eq!(rt.state.manual_guide_page(), Some(1));
        assert_eq!(rt.state.onboarding.guide_page, 0);
        assert_eq!(rt.stats.rebuilds, rebuilds);
        let ticket = rt
            .state
            .guide
            .model
            .begin(GuideChange::Level(GuideLevel::Full))
            .unwrap();
        assert!(
            !rt.state
                .guide_window_action(binding, GuideAction::WindowClosed)
        );
        assert!(rt.state.manual_guide_page().is_none());
        assert!(
            rt.state
                .observe_guide_saved(ticket, GuideChange::Level(GuideLevel::Full))
        );
        rt.state.guide.model.open();
        assert!(
            !rt.state
                .guide_window_action(binding, GuideAction::WindowClosed)
        );
        assert!(
            !rt.state
                .observe_guide_error(ticket, "old receipt".into(), true)
        );
        assert_eq!(rt.state.manual_guide_page(), Some(0));
        assert!(!rt.state.onboarding.requires_guide);
    }

    #[test]
    fn rune_reactivity_guide_receipts_follow_mounted_consumer_and_global_error() {
        use super::super::super::sandbox_state::InspectorTab;
        let mut s = State::fixture();
        s.preview = false;
        s.connection = super::super::Connection::Connected("fixture".into());
        s.selection = Some(neuromita::presentation::ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        });
        s.settings = Some(super::super::super::settings_state::fixture());
        let mut rt = Runtime::new(
            s,
            super::super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        settle(&mut rt);
        let publish = |rt: &mut Runtime<State>, event| {
            rt.update_if(|s, tx| s.apply_rendered(event, tx));
            rt.frame(0.016);
        };
        for (page, open, inspector, visible) in [
            (Page::Home, false, InspectorTab::Actions, false),
            (Page::Sandbox, false, InspectorTab::Actions, false),
            (Page::Sandbox, true, InspectorTab::Session, false),
            (Page::Sandbox, true, InspectorTab::Actions, true),
        ] {
            let change = GuideChange::Page(rt.state.onboarding.guide_page + 1);
            let ticket = rt.state.guide.model.begin(change.clone()).unwrap();
            rt.update(|s, _| {
                s.page = page;
                s.sandbox_ui.set_inspector_open(open);
                s.sandbox_ui.set_inspector_tab(inspector);
            });
            settle(&mut rt);
            assert_eq!(rt.state.sandbox_guide_mounted(), visible);
            if visible {
                assert!(
                    !rt.elements()
                        .iter()
                        .find(|e| e.key.as_deref() == Some("sandbox-header-guide") && !e.exiting)
                        .unwrap()
                        .focusable
                );
            }
            let before = rt.stats.rebuilds;
            publish(
                &mut rt,
                Update::GuidePersisted {
                    request_id: ticket.wrapping_add(1),
                    change: change.clone(),
                },
            );
            assert!(rt.state.guide_pending());
            assert_eq!(rt.stats.rebuilds, before);
            publish(
                &mut rt,
                Update::GuidePersisted {
                    request_id: ticket,
                    change: change.clone(),
                },
            );
            assert!(!rt.state.guide_pending());
            assert_eq!(rt.stats.rebuilds > before, visible);
            if visible {
                assert!(
                    rt.elements()
                        .iter()
                        .find(|e| e.key.as_deref() == Some("sandbox-header-guide") && !e.exiting)
                        .unwrap()
                        .focusable
                );
            }
            let before = rt.stats.rebuilds;
            publish(
                &mut rt,
                Update::GuidePersisted {
                    request_id: ticket,
                    change,
                },
            );
            assert_eq!(rt.stats.rebuilds, before);
        }
        rt.update(|s, _| {
            s.page = Page::Home;
            s.sandbox_ui.set_inspector_open(false);
        });
        settle(&mut rt);
        let ticket = rt
            .state
            .guide
            .model
            .begin(GuideChange::Level(GuideLevel::Full))
            .unwrap();
        let before = rt.stats.rebuilds;
        publish(
            &mut rt,
            Update::GuideFailed {
                request_id: ticket,
                error: "guide global error".into(),
            },
        );
        assert_eq!(rt.state.error.as_deref(), Some("guide global error"));
        assert!(rt.stats.rebuilds > before);
        assert!(!rt.state.guide_pending());
    }
}

use super::State;
use crate::desktop::{
    features::beat_cache::{Action, BeatCacheUi, ProgressChange},
    settings_state::Tab,
    shell_route::SectionLease,
};
use crate::desktop_common::contracts::Command;
use neuromita::{
    game_link::BeatCacheView,
    music::batch::BatchSummary,
    presentation::StandardSettingsEdit,
    settings::{BeatSettings, SettingsArea},
};
use uuid::Uuid;

pub(in crate::desktop) struct BeatRead<'a> {
    pub scope: (u64, u64),
    pub folder_scope: (u64, u64),
    pub section: Option<SectionLease>,
    pub busy: bool,
    pub editable: bool,
    pub live: bool,
    pub folder_pending: bool,
    pub cache_folder_pending: bool,
    pub view: Option<&'a Result<BeatCacheView, String>>,
    pub cancel_ticket: Option<Uuid>,
    pub cancelling: bool,
    pub progress: Option<&'a rune::LiveText>,
    pub result: Option<&'a Result<BatchSummary, String>>,
}

impl State {
    pub(in crate::desktop) fn beat_read(&self) -> BeatRead<'_> {
        let owner = &self.beat_ui;
        BeatRead {
            scope: self.beat_scope(),
            folder_scope: self.beat_folder_scope(),
            section: self.settings_section_read("game-beat", false).binding,
            busy: owner.ticket().is_some(),
            editable: self.standard_editable(),
            live: self.engine_live(),
            folder_pending: owner.folder_pending(),
            cache_folder_pending: self.beat_cache_folder_work.pending(),
            view: owner.view(),
            cancel_ticket: owner.ticket().filter(|_| owner.indexing()),
            cancelling: owner.cancelling(),
            progress: owner.summary().map(|_| &self.beat_text),
            result: owner.result(),
        }
    }
    pub(in crate::desktop) fn beat_open_hub(&mut self, binding: Option<SectionLease>) {
        if self.beat_settings_open() && binding.is_some_and(|binding| self.admits_section(binding))
        {
            self.navigate(super::Page::AiHub);
        }
    }
    pub(in crate::desktop) fn retire_beat_cache_actions(&mut self) {
        self.beat_ui.retire_actions();
    }
    pub fn beats(&self) -> &BeatCacheUi {
        &self.beat_ui
    }
    pub fn beat_scope(&self) -> (u64, u64) {
        (self.navigation_epoch(), self.beat_ui.epoch())
    }
    pub fn beat_folder_scope(&self) -> (u64, u64) {
        (self.navigation_epoch(), self.beat_ui.folder_epoch())
    }
    fn beat_settings_mounted(&self) -> bool {
        self.mount().settings() == Some(Tab::Section(SettingsArea::Games))
    }
    fn beat_settings_open(&self) -> bool {
        self.beat_settings_mounted() && self.settings_section_open("game-beat", false)
    }
    pub(in crate::desktop) fn beat_cache_mounted(&self) -> bool {
        self.beat_settings_open() && self.settings_section_open("beats-cache", true)
    }
    pub(in crate::desktop) fn retire_beat_surface(&mut self) {
        self.beat_ui.retire_surface();
    }
    pub(in crate::desktop) fn interrupt_beat(&mut self) {
        self.beat_ui.interrupt();
        self.beat_cache_folder_work = Default::default();
        self.beat_text.set_instant("");
    }
    pub(super) fn observe_beat_progress(&mut self, ticket: Uuid, summary: BatchSummary) -> bool {
        match self.beat_ui.observe_progress(ticket, summary) {
            ProgressChange::Unchanged => false,
            change => {
                self.publish_beat_text(summary);
                change == ProgressChange::Structural && self.beat_cache_mounted()
            }
        }
    }
    fn publish_beat_text(&self, summary: BatchSummary) {
        self.beat_text.set_instant(format!(
            "{} / {} / {} / {}",
            summary.scanned, summary.cache_hits, summary.generated, summary.failed
        ));
    }
    pub(super) fn finish_beat(
        &mut self,
        ticket: Uuid,
        result: Option<Result<BatchSummary, String>>,
        view: Result<BeatCacheView, String>,
    ) -> bool {
        let before = self.beat_ui.summary();
        if !self.beat_ui.finish(ticket, result, view) {
            return false;
        }
        if let Some(summary) = self
            .beat_ui
            .summary()
            .filter(|summary| Some(*summary) != before)
        {
            self.publish_beat_text(summary);
        }
        true
    }
    pub(in crate::desktop) fn beat_action(&mut self, scope: (u64, u64), action: Action) {
        if !self.beat_settings_open() || self.beat_scope() != scope {
            return;
        }
        if matches!(action, Action::Refresh | Action::Index | Action::Cancel(_))
            && !self.beat_cache_mounted()
        {
            return;
        }
        match action {
            Action::Refresh => self.beat_cache(false),
            Action::Index => {
                if self.standard_editable()
                    && self
                        .settings
                        .as_ref()
                        .is_some_and(|s| s.values.beats.enabled)
                {
                    self.beat_cache(true);
                }
            }
            Action::Cancel(ticket) => {
                if self.engine_live()
                    && self.beat_ui.can_cancel(ticket)
                    && self.dispatch(Command::CancelBeatIndex(ticket))
                {
                    self.beat_ui.cancellation_requested(ticket);
                }
            }
            Action::Toggle | Action::Clear => {
                if !self.standard_editable() {
                    return;
                }
                let Some(mut next) = self.settings.as_ref().map(|s| s.values.beats.clone()) else {
                    return;
                };
                if next.media_root.is_none() {
                    return;
                }
                if action == Action::Toggle {
                    next.enabled = !next.enabled;
                } else {
                    next = BeatSettings::default();
                }
                self.retire_beat_surface();
                self.save_standard(StandardSettingsEdit::Beats(next));
            }
        }
    }
    pub(in crate::desktop) fn choose_beat_folder(
        &mut self,
        scope: (u64, u64),
        expected: BeatSettings,
        tx: &mut rune::Tx,
    ) {
        if !self.beat_settings_open()
            || self.beat_folder_scope() != scope
            || !self.standard_editable()
            || !self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.beats == expected)
        {
            tx.live_only();
            return;
        }
        let ticket = Uuid::new_v4();
        if !self.beat_ui.begin_folder(ticket, expected) {
            tx.live_only();
            return;
        }
        tx.open_folder(
            rune::FileDialogOptions::default(),
            move |s: &mut State, result, tx| {
                let Some(mut expected) = s.beat_ui.finish_folder(ticket) else {
                    tx.live_only();
                    return;
                };
                if !s.beat_settings_open()
                    || s.beat_folder_scope() != scope
                    || !s.standard_editable()
                    || !s
                        .settings
                        .as_ref()
                        .is_some_and(|v| v.values.beats == expected)
                {
                    if !s.beat_settings_open() {
                        tx.live_only();
                    }
                    return;
                }
                match result {
                    Ok(Some(path)) => {
                        expected.media_root = Some(path);
                        s.retire_beat_surface();
                        s.save_standard(StandardSettingsEdit::Beats(expected));
                    }
                    Ok(None) => {}
                    Err(e) => s.error = Some(e.to_string()),
                }
            },
        );
    }
    pub(in crate::desktop) fn open_beat_cache_folder_at(
        &mut self,
        scope: (u64, u64),
        tx: &mut rune::Tx,
    ) {
        if !self.beat_cache_mounted() || self.beat_scope() != scope {
            tx.live_only();
            return;
        }
        self.open_beat_cache_folder(tx);
    }
    pub(super) fn beat_cache(&mut self, index: bool) {
        if !self.engine_live() || self.beat_ui.ticket().is_some() {
            return;
        }
        let ticket = Uuid::new_v4();
        if self.dispatch(Command::BeatCache(ticket, index)) {
            self.beat_ui.begin(ticket, index);
        }
    }
    #[cfg(test)]
    pub(in crate::desktop) fn seed_beat_cache_view(&mut self, view: BeatCacheView) {
        let ticket = Uuid::new_v4();
        assert!(self.beat_ui.begin(ticket, false));
        assert!(self.finish_beat(ticket, None, Ok(view)));
    }
}

use super::State;
use crate::desktop::features::native_update::{Action, NativeUpdateUi, Operation};
use crate::desktop::settings_state::Tab;
use crate::desktop_common::contracts::Command;
use neuromita::settings::SettingsArea;
use neuromita::updater::check::{NativeDownloadResult as Download, NativeUpdateResult as Check};
use uuid::Uuid;

pub(in crate::desktop) struct UpdaterRead<'a> {
    pub scope: (u64, u64),
    pub pending: Option<Operation>,
    pub checked: Option<&'a Result<Check, String>>,
    pub download: Option<&'a Result<Download, String>>,
    pub review: Option<&'a Download>,
    pub error: Option<&'a str>,
    pub can_check: bool,
    pub can_download: bool,
    pub can_install: bool,
}

impl State {
    pub(in crate::desktop) fn updater_read(&self) -> UpdaterRead<'_> {
        let owner = &self.update_ui;
        let live = self.engine_live();
        UpdaterRead {
            scope: self.updater_scope(),
            pending: owner.pending(),
            checked: owner.checked(),
            download: owner.download(),
            review: owner.review(),
            error: owner.error(),
            can_check: live && !owner.busy(),
            can_download: live && owner.can_download(),
            can_install: live && owner.can_install(),
        }
    }
    pub(in crate::desktop) fn retire_updater_surface(&mut self) {
        self.update_ui.close_review();
    }
    pub fn updater(&self) -> &NativeUpdateUi {
        &self.update_ui
    }
    pub fn updater_scope(&self) -> (u64, u64) {
        (self.navigation_epoch(), self.update_ui.epoch())
    }
    pub fn updater_action(&mut self, scope: (u64, u64), action: Action) {
        if !self.engine_live()
            || self.mount().settings() != Some(Tab::Section(SettingsArea::Updates))
            || !self.settings_section_open("updates-native", true)
            || self.navigation_epoch() != scope.0
            || !self.update_ui.admits(scope.1)
        {
            return;
        }
        match action {
            Action::Check => self.check_update(),
            Action::Download => self.download_update(),
            Action::Review => self.review_update(),
            Action::Confirm => self.prepare_update(),
            Action::Cancel => self.update_ui.close_review(),
        }
    }

    pub(in crate::desktop) fn poll_startup_update(&mut self, tx: &mut rune::Tx) -> bool {
        if self.config.is_none()
            || self.onboarding.requires_consent
            || !self.engine_live()
            || !self.update_ui.startup_due()
        {
            return false;
        }
        let Some(runtime) = &self.runtime else {
            return false;
        };
        let ticket = Uuid::new_v4();
        match runtime
            .commands
            .try_send(Command::CheckNativeUpdate(ticket))
        {
            Ok(()) => {
                self.update_ui.begin_check(ticket);
                self.settings_observe(&[SettingsArea::Updates])
                    && self.settings_section_open("updates-native", true)
            }
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                tx.wake_after(std::time::Duration::from_millis(100));
                false
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    #[cfg(test)]
    pub fn update_busy(&self) -> bool {
        self.update_ui.busy()
    }
    pub fn can_install_update(&self) -> bool {
        self.engine_live() && self.update_ui.can_install()
    }
    pub(super) fn check_update(&mut self) {
        let ticket = Uuid::new_v4();
        if self.engine_live()
            && !self.update_ui.busy()
            && self.dispatch(Command::CheckNativeUpdate(ticket))
        {
            self.update_ui.begin_check(ticket);
        }
    }
    pub(super) fn download_update(&mut self) {
        let ticket = Uuid::new_v4();
        if self.engine_live()
            && self.update_ui.can_download()
            && self.dispatch(Command::DownloadNativeUpdate(ticket))
        {
            self.update_ui.begin_download(ticket);
        }
    }
    pub(super) fn review_update(&mut self) {
        if self.engine_live() {
            self.update_ui.open_review();
        }
    }
    pub(super) fn prepare_update(&mut self) {
        if !self.can_install_update() {
            return;
        }
        let Some(review) = self.update_ui.reviewed().cloned() else {
            self.update_ui.close_review();
            return;
        };
        let ticket = Uuid::new_v4();
        if self.dispatch(Command::PrepareNativeUpdate(ticket, review)) {
            self.update_ui.begin_prepare(ticket);
        }
    }
}

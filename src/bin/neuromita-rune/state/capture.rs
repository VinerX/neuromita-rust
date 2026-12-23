use super::{Page, State};
use crate::desktop::{
    components::{scoped_combobox::ScopedComboboxState, scoped_slot::SlotEpoch},
    features::capture::Observation,
};
use crate::desktop_common::contracts::{
    ChatOrigin, Command,
    capture::{Action, View},
};
use neuromita::settings::SettingsArea;
use uuid::Uuid;

impl State {
    pub(in crate::desktop) fn capture_view(&self) -> Option<&View> {
        self.capture_ui.view()
    }
    pub(in crate::desktop) fn capture_busy(&self) -> bool {
        self.capture_ui.busy()
    }
    pub(in crate::desktop) fn has_capture_preview(&self) -> bool {
        self.capture_ui.has_preview()
    }
    pub(in crate::desktop) fn media_idle(&self) -> bool {
        self.chat.operations().change().is_none()
            && !self.chat.operations().message_pending()
            && !self.capture_busy()
            && !self.has_capture_preview()
    }

    pub(in crate::desktop) fn observe_capture(&mut self, view: View) -> bool {
        match self.capture_ui.observe(view, self.origin()) {
            Observation::Unchanged => false,
            Observation::Changed { preview_changed } => {
                if preview_changed {
                    self.sandbox_ui.capture_preview_changed(
                        self.capture_ui.view(),
                        self.mount().page() == Some(Page::Sandbox),
                    );
                }
                true
            }
        }
    }

    pub(in crate::desktop) fn capture_action_revision(&self) -> u64 {
        self.capture_ui.action_revision()
    }

    pub(in crate::desktop) fn discard_capture_at(&mut self, revision: u64) {
        if revision == self.capture_action_revision() {
            self.capture_action(Action::Discard);
        }
    }

    pub(in crate::desktop) fn record_capture_dispatch(&mut self, ticket: Uuid, origin: ChatOrigin) {
        self.capture_ui.record_dispatch(ticket, origin);
        self.reconcile_camera_picker_scope();
    }

    pub(in crate::desktop) fn set_sandbox_media_scale(&mut self, scale: f32) -> bool {
        self.sandbox_ui
            .set_media_scale(scale, self.capture_ui.view())
    }

    pub(in crate::desktop) fn camera_controls_ready(&self) -> bool {
        self.sandbox_live()
            && self.capture_view().is_some_and(|view| view.available)
            && self.media_idle()
            && self.sandbox_ui.file.is_none()
    }

    fn camera_surface_current(&self, epoch: u64) -> bool {
        self.navigation_epoch() == epoch
            && self.settings_observe(&[SettingsArea::Images])
            && !self.onboarding.requires_consent
            && !self.onboarding.requires_guide
            && self.settings.is_some()
            && self
                .settings_ui
                .expanded
                .get("images-camera")
                .copied()
                .unwrap_or(true)
    }

    pub(in crate::desktop) fn camera_picker_enabled(&self, epoch: u64) -> bool {
        self.camera_surface_current(epoch)
            && self.camera_controls_ready()
            && self.standard_editable()
    }

    pub(in crate::desktop) fn camera_picker_binding(&self) -> &ScopedComboboxState {
        self.capture_settings.picker()
    }

    pub(in crate::desktop) fn camera_picker_open(&self) -> bool {
        self.camera_picker_binding().state().is_open()
    }

    pub(in crate::desktop) fn camera_surface_epoch(&self) -> SlotEpoch {
        self.capture_settings.epoch()
    }

    pub(in crate::desktop) fn retire_camera_surface(&mut self) {
        self.capture_settings.retire();
    }

    pub(in crate::desktop) fn reconcile_camera_picker_scope(&mut self) {
        if !self.settings_observe(&[SettingsArea::Images]) {
            return;
        }
        let epoch = self.navigation_epoch();
        if !self.camera_surface_current(epoch) {
            self.retire_camera_surface();
        } else if !self.camera_picker_enabled(epoch) {
            self.capture_settings.retire_picker();
        }
    }

    pub(in crate::desktop) fn camera_picker_at(
        &mut self,
        epoch: u64,
        mount: SlotEpoch,
        inventory: Uuid,
    ) -> Option<&mut ScopedComboboxState> {
        if !self.camera_picker_enabled(epoch)
            || !self
                .capture_view()
                .is_some_and(|view| view.camera_inventory == inventory)
        {
            return None;
        }
        self.capture_settings.picker_at(mount)
    }

    pub(in crate::desktop) fn choose_camera_at(
        &mut self,
        epoch: u64,
        mount: SlotEpoch,
        inventory: Uuid,
        index: Option<usize>,
    ) {
        if mount == self.camera_surface_epoch() {
            self.choose_camera(epoch, inventory, index);
        }
    }

    pub(in crate::desktop) fn refresh_cameras_at(&mut self, epoch: u64, mount: SlotEpoch) {
        if !self.camera_surface_current(epoch)
            || mount != self.camera_surface_epoch()
            || !self.camera_controls_ready()
        {
            return;
        }
        self.capture_settings.retire_picker();
        self.capture_action(Action::ListCameras);
    }

    pub fn capture_action(&mut self, action: Action) {
        if self.group_busy()
            || !self.sandbox_live()
            || self.chat.operations().message_pending()
            || self.chat.operations().change().is_some()
        {
            return;
        }
        let origin = self.origin().expect("live sandbox");
        let Some(view) = self.capture_view() else {
            return;
        };
        let allowed = match &action {
            Action::Discard => self.capture_busy() || self.has_capture_preview(),
            Action::Commit(..) => false,
            Action::Screen(_)
                if !self
                    .settings
                    .as_ref()
                    .is_some_and(|v| v.values.capture.screen_allowed) =>
            {
                false
            }
            Action::SelectedCamera
                if !self
                    .settings
                    .as_ref()
                    .is_some_and(|v| v.values.capture.webcam_allowed) =>
            {
                false
            }
            _ => view.available && self.media_idle() && self.sandbox_ui.file.is_none(),
        };
        let ticket = Uuid::new_v4();
        if allowed && self.dispatch(Command::CaptureAt(ticket, origin, action)) {
            self.sandbox_ui.set_attach_menu_open(false);
            self.record_capture_dispatch(ticket, origin);
        }
    }
}

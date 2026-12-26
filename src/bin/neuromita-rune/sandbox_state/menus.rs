//! Composition of semantic popup publications with the current chat surface and transport.
use super::{InspectorTab, SandboxUi};
use crate::desktop::{
    features::chat::{
        ChangeKind,
        disclosure::{InspectorView, Publication},
    },
    settings_state::Tab,
    state::{ChatSurfaceStamp, Page, State},
};
use crate::desktop_common::contracts::{Command, capture::Action};
use neuromita::{
    ai_runtime::{AiService, runtime_status::RuntimePhase},
    audio::controller::SpeechSessionPhase,
    character::CharacterId,
    settings::{AppSettings, HistoryGenerationMode, SettingsArea},
};

pub(in crate::desktop) struct SessionRead<'a> {
    pub values: Option<&'a AppSettings>,
    pub controls: bool,
    pub standard: bool,
    pub game_links: Option<usize>,
    pub voice_phase: RuntimePhase,
    pub telegram_ready: bool,
    pub api_voice: Option<neuromita::remote_voice::RemoteVoiceReadiness>,
    pub speech_phase: SpeechSessionPhase,
    pub rag_restore: HistoryGenerationMode,
    pub capture_available: bool,
    pub selected_camera_missing: bool,
}

#[derive(Clone, Copy)]
pub(in crate::desktop) struct InspectorBinding {
    surface: InspectorSurface,
    publication: Publication<InspectorView>,
}
#[derive(Clone, Copy)]
enum InspectorSurface {
    Live(ChatSurfaceStamp),
    History(u64),
}
#[derive(Clone, Copy)]
pub(in crate::desktop) struct AttachmentBinding {
    surface: ChatSurfaceStamp,
    publication: Publication<bool>,
}
#[derive(Clone, Copy)]
pub(in crate::desktop) struct RosterBinding {
    surface: ChatSurfaceStamp,
    publication: Publication<bool>,
}

#[derive(Clone, Copy)]
pub(in crate::desktop) enum InspectorIntent {
    Toggle,
    Close,
    Select(InspectorTab),
    HistoryMode(bool),
    CharacterSettings,
    History,
    Refresh,
    ClearDisplay,
    Diagnostics,
    Guide,
    Change(ChangeKind),
    OpenMemory,
    OpenApi,
}

pub(in crate::desktop) enum AttachmentIntent {
    File(String),
    Screen,
    Camera(Option<String>),
}

#[derive(Clone, Copy)]
pub(in crate::desktop) enum RosterIntent {
    Toggle,
    Finish,
    Select(CharacterId),
    AllHistory,
    Member(CharacterId, bool),
    Group(bool),
}

impl SandboxUi {
    pub(in crate::desktop) fn inspector_open(&self) -> bool {
        self.inspector.view().open
    }
    pub(in crate::desktop) fn inspector_tab(&self) -> InspectorTab {
        self.inspector.view().tab
    }
    pub(in crate::desktop) fn set_inspector_open(&mut self, open: bool) {
        self.inspector.set(InspectorView {
            open,
            ..self.inspector.view()
        });
    }
    pub(in crate::desktop) fn set_inspector_tab(&mut self, tab: InspectorTab) {
        self.inspector.set(InspectorView {
            tab,
            ..self.inspector.view()
        });
    }
    pub(in crate::desktop) fn attach_menu_open(&self) -> bool {
        self.attach_menu.view()
    }
    pub(in crate::desktop) fn set_attach_menu_open(&mut self, open: bool) {
        self.attach_menu.set(open);
    }
    pub(in crate::desktop) fn character_menu_open(&self) -> bool {
        self.roster_menu.open()
    }
    pub(in crate::desktop) fn close_roster(&mut self) {
        self.roster_menu.dismiss();
    }
    #[cfg(test)]
    pub(in crate::desktop) fn roster_draft(&self) -> Option<&[CharacterId]> {
        self.roster_menu.draft()
    }
    pub(in crate::desktop) fn dismiss_menus(&mut self) {
        self.set_inspector_open(false);
        self.set_attach_menu_open(false);
        self.close_roster();
        self.file_dialog = None;
    }
}

impl State {
    pub(in crate::desktop) fn session_read(&self) -> SessionRead<'_> {
        let values = self.settings.as_ref().map(|snapshot| &snapshot.values);
        let controls = self.sandbox_live() && !self.settings_locked();
        let capture = self.capture_view();
        SessionRead {
            values,
            controls,
            standard: controls && self.standard_editable(),
            game_links: self.games_ui.link_sessions,
            voice_phase: self.engine_ui.service(AiService::Tts).phase,
            telegram_ready: self.telegram().phase() == 3,
            api_voice: self.cloud_voice_ui.readiness(self.inspector_character()),
            speech_phase: self.speech.session().phase,
            rag_restore: self.knowledge_restore(),
            capture_available: capture.is_some_and(|view| view.available),
            selected_camera_missing: values
                .and_then(|v| v.capture.camera.device_id.as_deref())
                .is_some_and(|id| {
                    capture.is_some_and(|view| {
                        !view.camera_ids.is_empty() && view.camera_index(id).is_none()
                    })
                }),
        }
    }
    pub(in crate::desktop) fn sandbox_composer_accent(&self) -> bool {
        self.speech.microphone_active() || self.speech.review().is_some()
    }
    pub(in crate::desktop) fn inspector_snapshot(
        &self,
    ) -> Option<&neuromita::presentation::ConversationSnapshot> {
        if self.personal.active {
            self.personal.current()?.1.history.as_deref()
        } else {
            self.chat().conversation().snapshot()
        }
    }
    pub(in crate::desktop) fn inspector_character(&self) -> Option<CharacterId> {
        if self.personal.active {
            self.personal.current()?.0.members().next()
        } else {
            self.selection.map(|s| s.character)
        }
    }
    pub(in crate::desktop) fn inspector_read(&self) -> InspectorView {
        self.sandbox_ui.inspector.view()
    }
    pub(in crate::desktop) fn inspector_binding(&self) -> InspectorBinding {
        InspectorBinding {
            surface: if self.personal.active {
                InspectorSurface::History(self.navigation_epoch())
            } else {
                InspectorSurface::Live(self.chat_surface_stamp())
            },
            publication: self.sandbox_ui.inspector.publication(),
        }
    }
    fn inspector_binding_current(&self, binding: InspectorBinding) -> bool {
        self.sandbox_ui.inspector.admits(binding.publication)
            && match binding.surface {
                InspectorSurface::Live(stamp) => self.chat_surface_current(stamp),
                InspectorSurface::History(epoch) => self.personal_current(epoch),
            }
    }
    pub(in crate::desktop) fn inspector_current(
        &self,
        binding: InspectorBinding,
        tab: InspectorTab,
    ) -> bool {
        self.inspector_binding_current(binding)
            && binding.publication.value() == (InspectorView { open: true, tab })
    }
    pub(in crate::desktop) fn inspector_intent(
        &mut self,
        binding: InspectorBinding,
        intent: InspectorIntent,
    ) {
        if !self.inspector_binding_current(binding) {
            return;
        }
        let view = binding.publication.value();
        match intent {
            InspectorIntent::Toggle => {
                self.personal.roster_menu.dismiss();
                self.personal.picker = false;
                self.sandbox_ui.close_roster();
                self.sandbox_ui.set_attach_menu_open(false);
                self.sandbox_ui.set_inspector_open(!view.open);
            }
            InspectorIntent::Close if view.open => self.sandbox_ui.set_inspector_open(false),
            InspectorIntent::Select(tab) if view.open => self.sandbox_ui.set_inspector_tab(tab),
            InspectorIntent::HistoryMode(hardcore)
                if view.open && view.tab == InspectorTab::Session =>
            {
                self.choose_history(self.navigation_epoch(), hardcore);
            }
            InspectorIntent::CharacterSettings
                if view.open
                    && view.tab == InspectorTab::Session
                    && self.inspector_character().is_some() =>
            {
                self.sandbox_open_character_settings(false)
            }
            InspectorIntent::Refresh
                if self.personal.active && view.open && view.tab == InspectorTab::Actions =>
            {
                self.sandbox_ui.set_inspector_open(false);
                self.personal_reload(self.navigation_epoch());
            }
            InspectorIntent::Diagnostics
                if self.personal.active
                    && view.open
                    && matches!(view.tab, InspectorTab::Actions | InspectorTab::Debug) =>
            {
                self.sandbox_ui.set_inspector_open(false);
                self.personal_diagnostics(self.navigation_epoch());
            }
            InspectorIntent::OpenMemory if view.open && view.tab == InspectorTab::State => {
                self.navigate_settings(Tab::Section(SettingsArea::Models));
            }
            InspectorIntent::OpenApi if view.open && view.tab == InspectorTab::Debug => {
                self.navigate_settings(Tab::Section(SettingsArea::Api));
            }
            _ if self.personal.active => {}
            InspectorIntent::History
                if view.open
                    && view.tab == InspectorTab::Actions
                    && self.sandbox_connected()
                    && !self.group_mode() =>
            {
                self.sandbox_open_character_settings(true)
            }
            InspectorIntent::Refresh
                if view.open && view.tab == InspectorTab::Actions && self.sandbox_connected() =>
            {
                if self.dispatch(Command::Refresh) {
                    self.set_hidden_chat_through(None);
                    self.sandbox_ui.set_inspector_open(false);
                }
            }
            InspectorIntent::ClearDisplay if view.open && view.tab == InspectorTab::Actions => {
                if let Some(snapshot) = self.chat().conversation().snapshot() {
                    self.set_hidden_chat_through(Some(snapshot.at.through));
                    self.sandbox_ui.set_inspector_open(false);
                }
            }
            InspectorIntent::Diagnostics
                if view.open && matches!(view.tab, InspectorTab::Actions | InspectorTab::Debug) =>
            {
                self.sandbox_diagnostics()
            }
            InspectorIntent::Guide
                if view.open
                    && view.tab == InspectorTab::Actions
                    && self.sandbox_live()
                    && !self.guide_pending() =>
            {
                self.sandbox_ui.set_inspector_open(false);
                self.open_guide();
            }
            InspectorIntent::Change(kind)
                if view.open
                    && view.tab == InspectorTab::Actions
                    && matches!(kind, ChangeKind::Reset) =>
            {
                self.sandbox_change(kind)
            }
            _ => {}
        }
    }

    pub(in crate::desktop) fn attachment_open(&self) -> bool {
        self.sandbox_ui.attach_menu_open()
    }
    pub(in crate::desktop) fn attachment_binding(&self) -> AttachmentBinding {
        AttachmentBinding {
            surface: self.chat_surface_stamp(),
            publication: self.sandbox_ui.attach_menu.publication(),
        }
    }
    pub(in crate::desktop) fn attachment_intent(
        &mut self,
        binding: AttachmentBinding,
        intent: AttachmentIntent,
        tx: &mut rune::Tx,
    ) {
        if !self.chat_surface_current(binding.surface)
            || !self.sandbox_ui.attach_menu.admits(binding.publication)
        {
            tx.live_only();
            return;
        }
        let open = binding.publication.value();
        match intent {
            AttachmentIntent::File(title) if open && self.can_attach() => {
                self.choose_sandbox_file(title, tx)
            }
            AttachmentIntent::Screen if open && self.can_attach() => {
                self.capture_action(Action::Screen(1))
            }
            AttachmentIntent::Camera(selected)
                if open
                    && self.can_attach()
                    && self.capture_view().is_some_and(|v| v.available)
                    && self.settings.as_ref().is_some_and(|v| {
                        v.values.capture.webcam_allowed
                            && v.values.capture.camera.device_id == selected
                    }) =>
            {
                if selected.is_some() {
                    self.capture_action(Action::SelectedCamera);
                } else {
                    self.sandbox_ui.set_attach_menu_open(false);
                    self.navigate_settings(Tab::Section(SettingsArea::Images));
                }
            }
            _ => tx.live_only(),
        }
    }
    pub(in crate::desktop) fn attachment_toggle(&mut self, binding: AttachmentBinding) {
        if !self.chat_surface_current(binding.surface)
            || !self.sandbox_ui.attach_menu.admits(binding.publication)
            || !self.can_attach()
        {
            return;
        }
        self.sandbox_ui.set_inspector_open(false);
        self.sandbox_ui.close_roster();
        self.sandbox_ui
            .set_attach_menu_open(!binding.publication.value());
    }
    pub(in crate::desktop) fn attachment_close(&mut self, binding: AttachmentBinding) {
        if self.chat_surface_current(binding.surface)
            && binding.publication.value()
            && self.sandbox_ui.attach_menu.admits(binding.publication)
        {
            self.sandbox_ui.set_attach_menu_open(false);
        }
    }

    pub(in crate::desktop) fn roster_read(&self) -> (bool, Option<&[CharacterId]>) {
        (
            self.sandbox_ui.character_menu_open(),
            self.sandbox_ui.roster_menu.draft(),
        )
    }
    pub(in crate::desktop) fn roster_binding(&self) -> RosterBinding {
        RosterBinding {
            surface: self.chat_surface_stamp(),
            publication: self.sandbox_ui.roster_menu.publication(),
        }
    }
    pub(in crate::desktop) fn roster_editable(&self) -> bool {
        self.mount().page() == Some(Page::Sandbox)
            && self.sandbox_connected()
            && self.media_idle()
            && self.sandbox_ui.file.is_none()
            && self.sandbox_ui.file_dialog.is_none()
            && self.chat().conversation().snapshot().is_some()
    }
    pub(in crate::desktop) fn group_roster_editable(&self) -> bool {
        self.roster_editable() && !self.all_mitas_history() && !self.game_history_read_only()
    }
    pub(in crate::desktop) fn roster_intent(
        &mut self,
        binding: RosterBinding,
        intent: RosterIntent,
    ) {
        if !self.chat_surface_current(binding.surface)
            || !self.sandbox_ui.roster_menu.admits(binding.publication)
        {
            return;
        }
        let open = binding.publication.value();
        if open && matches!(intent, RosterIntent::Finish | RosterIntent::Toggle) {
            if !self.group_roster_editable() {
                self.sandbox_ui.close_roster();
                return;
            }
            let Some(selection) = self.selection else {
                self.sandbox_ui.close_roster();
                return;
            };
            if let Some(roster) = self
                .sandbox_ui
                .roster_menu
                .finish(binding.publication, selection.character)
            {
                self.sandbox_select_roster(roster);
            }
            return;
        }
        if !self.roster_editable() {
            return;
        }
        match intent {
            RosterIntent::Toggle if !open => {
                let roster = if !self.group_roster_editable() {
                    self.selection.map(|selection| {
                        neuromita::presentation::ChatRoster::single(selection.character)
                    })
                } else {
                    self.chat_roster()
                };
                if let Some(roster) = roster {
                    self.sandbox_ui.set_inspector_open(false);
                    self.sandbox_ui.set_attach_menu_open(false);
                    self.sandbox_ui
                        .roster_menu
                        .begin(binding.publication, roster);
                }
            }
            RosterIntent::Select(id) => {
                if let Some(roster) = self.sandbox_ui.roster_menu.select(binding.publication, id) {
                    self.sandbox_select_roster(roster);
                }
            }
            RosterIntent::AllHistory if open => {
                if self.speech.session().phase == SpeechSessionPhase::Starting {
                    return;
                }
                if self.speech.microphone_active() {
                    let microphone = self.chat_microphone_read().binding;
                    if !self.chat_microphone_intent(microphone) {
                        return;
                    }
                }
                self.sandbox_ui.close_roster();
                self.choose_history_filter(None);
            }
            RosterIntent::Member(id, expected) if self.group_roster_editable() => {
                self.sandbox_ui
                    .roster_menu
                    .toggle_member(binding.publication, id, expected);
            }
            RosterIntent::Group(expected) if self.group_roster_editable() => {
                if let Some(roster) = self.chat_roster() {
                    self.sandbox_ui
                        .roster_menu
                        .toggle_group(binding.publication, expected, roster);
                }
            }
            _ => {}
        }
    }
}

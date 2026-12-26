//! Composition boundary for Chat, capture, the Sandbox surface and the existing desktop transport.
use super::{Connection, Page, State};
use crate::desktop::{
    features::{
        capture::CaptureFeature,
        chat::{
            ChangeFlow, ChangeKind, ChatFeature, ConversationObservation, SubmissionKind,
            SubmissionReceiptKind,
        },
    },
    sandbox_state::SandboxUi,
};
use crate::desktop_common::contracts::{ChatOrigin, ChatSubmission, Command, capture::Action};
use neuromita::localization::i18n;
use neuromita::{
    presentation::ConversationChange,
    request::{RequestId, TimelineFence},
    timeline::{EventId, selection::TimelineSelection},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) struct ChatSurfaceStamp {
    navigation: u64,
    origin: Option<ChatOrigin>,
    timeline: Option<TimelineSelection>,
    history: crate::desktop::features::chat::disclosure::Publication<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) struct DraftRetryBinding {
    surface: ChatSurfaceStamp,
    generation: u64,
}

pub(in crate::desktop) struct ChatComposerRead<'a> {
    pub stamp: ChatSurfaceStamp,
    pub editor: &'a rune::TextEdit,
    pub preview: Option<rune::TextEdit>,
    pub live: bool,
    pub pending: bool,
    pub retry: Option<DraftRetryBinding>,
    pub retry_enabled: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) struct ChatChangeRead {
    surface: ChatSurfaceStamp,
    pub flow: ChangeFlow,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitTarget {
    Text,
    File(Uuid),
    Capture(Uuid),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) struct SubmitBinding {
    surface: ChatSurfaceStamp,
    draft: u64,
    capture_revision: u64,
    target: SubmitTarget,
}

#[derive(Clone, Copy)]
pub(in crate::desktop) enum RequestIntent {
    Cancel(RequestId),
    Retry(RequestId),
    CancelGroup(neuromita::presentation::GroupAttemptId),
    RetryGroup(neuromita::presentation::GroupAttemptId),
}

fn finish_submission(
    surface: &mut SandboxUi,
    chat: &mut ChatFeature,
    ticket: Uuid,
    origin: ChatOrigin,
    receipt: SubmissionReceiptKind,
    result: Result<(), String>,
) -> Option<Result<(), String>> {
    let result = chat.finish_submission(ticket, origin, receipt, result)?;
    Some(result.map(|sent| {
        if let SubmissionKind::File { id, .. } = sent.kind {
            surface.clear_sent_file(id);
        }
    }))
}

fn finish_capture(
    surface: &mut SandboxUi,
    chat: &mut ChatFeature,
    capture: &mut CaptureFeature,
    ticket: Uuid,
    origin: ChatOrigin,
    result: Result<(), String>,
) -> Option<Result<(), String>> {
    if !capture.finish(ticket, origin) {
        return None;
    }
    Some(
        if chat.matches_submission(ticket, origin, SubmissionReceiptKind::Capture) {
            finish_submission(
                surface,
                chat,
                ticket,
                origin,
                SubmissionReceiptKind::Capture,
                result,
            )
            .expect("matching capture submission")
        } else {
            result
        },
    )
}

impl State {
    pub(in crate::desktop) fn chat(&self) -> &ChatFeature {
        &self.chat
    }
    pub(in crate::desktop) fn observe_system_message_visibility(&mut self, show: bool) {
        let conversation = self.chat.conversation();
        let is_system = |id| {
            conversation
                .snapshot()
                .and_then(|snapshot| conversation.history().message(snapshot, id))
                .is_some_and(|message| {
                    message.role == neuromita::timeline::domain::MessageRole::System
                })
        };
        self.sandbox_ui
            .messages
            .observe_system_visibility(show, is_system);
    }
    pub(in crate::desktop) fn chat_surface_stamp(&self) -> ChatSurfaceStamp {
        ChatSurfaceStamp {
            navigation: self.navigation_epoch(),
            origin: self.origin(),
            timeline: self.chat.conversation().snapshot().map(|v| v.selection),
            history: self.sandbox_ui.history_publication(),
        }
    }
    pub(in crate::desktop) fn chat_surface_current(&self, stamp: ChatSurfaceStamp) -> bool {
        !self.personal.active
            && self.mount().page() == Some(Page::Sandbox)
            && self.chat_surface_stamp() == stamp
    }
    pub(in crate::desktop) fn chat_editor_current(&self, stamp: ChatSurfaceStamp) -> bool {
        self.chat_surface_current(stamp)
            && self.sandbox_live()
            && !self.chat.operations().message_pending()
            && self.inline_speech_partial().is_none()
    }
    pub(in crate::desktop) fn chat_editor_at(
        &mut self,
        stamp: ChatSurfaceStamp,
    ) -> Option<&mut rune::TextEdit> {
        self.chat_editor_current(stamp)
            .then(|| self.chat.composer_mut().editor_mut())
    }
    fn draft_retry_binding(&self) -> Option<DraftRetryBinding> {
        Some(DraftRetryBinding {
            surface: self.chat_surface_stamp(),
            generation: self.chat.composer().rejected_generation()?,
        })
    }
    pub(in crate::desktop) fn chat_composer_read(&self) -> ChatComposerRead<'_> {
        let stamp = self.chat_surface_stamp();
        let editor = self.chat.composer().editor();
        let preview = self
            .inline_speech_partial()
            .zip(self.settings.as_ref())
            .map(|(partial, settings)| {
                rune::TextEdit::new(
                    neuromita::presentation::SpeechChatPresenter::compose_transcript(
                        &editor.text,
                        partial,
                        settings.values.speech.asr.merge_chat,
                    ),
                )
            });
        ChatComposerRead {
            stamp,
            editor,
            preview,
            live: self.sandbox_live(),
            pending: self.chat.operations().message_pending(),
            retry: self.draft_retry_binding(),
            retry_enabled: self.chat_editor_current(stamp),
        }
    }
    pub(in crate::desktop) fn chat_retry_draft_at(&mut self, binding: DraftRetryBinding) {
        if self.chat_editor_current(binding.surface) && self.draft_retry_binding() == Some(binding)
        {
            self.draft_changed();
        }
    }
    pub(in crate::desktop) fn chat_change_read(&self) -> Option<ChatChangeRead> {
        Some(ChatChangeRead {
            surface: self.chat_surface_stamp(),
            flow: self.chat.operations().change()?,
        })
    }
    pub(in crate::desktop) fn chat_decide_change_at(
        &mut self,
        binding: ChatChangeRead,
        confirm: bool,
    ) {
        if self.chat_surface_current(binding.surface) && self.chat_change_read() == Some(binding) {
            self.sandbox_decide_change(confirm);
        }
    }
    pub(in crate::desktop) fn sandbox_requires_preset_setup(&self) -> bool {
        self.chat
            .conversation()
            .snapshot()
            .is_some_and(|snapshot| snapshot.preset_setup_required)
    }

    pub(in crate::desktop) fn sandbox_open_preset_setup(&mut self, stamp: ChatSurfaceStamp) {
        if self.chat_surface_current(stamp)
            && self.sandbox_requires_preset_setup()
            && !self.navigate_settings(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Api,
            ))
        {
            let message = self.t(i18n(
                "rune.chat-panel.api-settings-are-hidden-enable",
                "Раздел API скрыт. Включите его в общих настройках.",
            ));
            self.error = Some(message);
        }
    }

    pub(in crate::desktop) fn submit_binding(&self) -> Option<SubmitBinding> {
        let surface = self.chat_surface_stamp();
        if !self.chat_surface_current(surface)
            || !self.sandbox_live()
            || self.sandbox_requires_preset_setup()
            || self.group_busy()
            || self.chat.conversation().active_request().is_some()
            || self.inline_speech_partial().is_some()
            || self.chat.composer().rejected()
            || self.chat.operations().message_pending()
            || self.chat.operations().change().is_some()
        {
            return None;
        }
        let target = if let Some(id) = self.capture_view().and_then(|view| view.preview_id) {
            if self.capture_busy()
                || !self.sandbox_ui.decoded()
                || self.capture_view().and_then(|v| v.preview_origin) != self.origin()
            {
                return None;
            }
            SubmitTarget::Capture(id)
        } else if let Some(file) = self.staged_file() {
            if !self.media_idle() {
                return None;
            }
            SubmitTarget::File(file.id)
        } else if self.can_send_draft() {
            SubmitTarget::Text
        } else {
            return None;
        };
        Some(SubmitBinding {
            surface,
            draft: self.chat.draft_generation(),
            capture_revision: self.capture_action_revision(),
            target,
        })
    }
    pub(in crate::desktop) fn submit_at(&mut self, binding: Option<SubmitBinding>) {
        let Some(binding) = binding else {
            return;
        };
        if self.submit_binding() != Some(binding) {
            return;
        }
        match binding.target {
            SubmitTarget::Text => self.submit_message(),
            SubmitTarget::File(_) => self.commit_file(),
            SubmitTarget::Capture(id) => self.commit_capture(id),
        }
    }
    pub(in crate::desktop) fn submit_current(&mut self) {
        self.submit_at(self.submit_binding());
    }
    pub(in crate::desktop) fn request_intent(
        &mut self,
        scope: ChatSurfaceStamp,
        intent: RequestIntent,
    ) {
        if !self.chat_surface_current(scope) || !self.sandbox_live() {
            return;
        }
        let Some(origin) = self.origin() else {
            return;
        };
        let turn = self.chat.conversation().group_turn();
        let command = match intent {
            RequestIntent::Cancel(id)
                if self
                    .chat
                    .conversation()
                    .active_request()
                    .is_some_and(|r| r.metadata.id == id && r.snapshot.can_cancel()) =>
            {
                Command::Cancel(origin, id)
            }
            RequestIntent::Retry(id)
                if self
                    .chat
                    .conversation()
                    .request_visual()
                    .is_some_and(|r| r.id == id && r.retry) =>
            {
                Command::Retry(origin, id)
            }
            RequestIntent::CancelGroup(attempt)
                if turn.is_some_and(|t| t.attempt == attempt && t.busy()) =>
            {
                Command::CancelGroup(origin, attempt)
            }
            RequestIntent::RetryGroup(attempt)
                if turn.is_some_and(|t| t.attempt == attempt && t.retryable && !t.busy()) =>
            {
                Command::RetryGroup(origin, attempt)
            }
            _ => return,
        };
        self.dispatch(command);
    }
    fn dispatch_submission(
        &mut self,
        origin: ChatOrigin,
        text: String,
        kind: SubmissionKind,
    ) -> bool {
        if self.origin() != Some(origin) || self.chat.operations().message_pending() {
            return false;
        }
        let ticket = Uuid::new_v4();
        let command = match &kind {
            SubmissionKind::Text => {
                Command::SubmitChat(ticket, origin, ChatSubmission::Text(text.clone()))
            }
            SubmissionKind::File { path, .. } => Command::SubmitChat(
                ticket,
                origin,
                ChatSubmission::File(text.clone(), path.clone()),
            ),
            SubmissionKind::Capture(preview) => {
                Command::CaptureAt(ticket, origin, Action::Commit(*preview, text.clone()))
            }
        };
        if !self.dispatch(command) {
            return false;
        }
        let capture = matches!(kind, SubmissionKind::Capture(_));
        self.chat.record_submission(ticket, origin, text, kind);
        if capture {
            self.record_capture_dispatch(ticket, origin);
        }
        true
    }
    pub(super) fn finish_chat_submission(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        result: Result<(), String>,
    ) -> Option<Result<(), String>> {
        finish_submission(
            &mut self.sandbox_ui,
            &mut self.chat,
            ticket,
            origin,
            SubmissionReceiptKind::Chat,
            result,
        )
    }
    pub(super) fn finish_capture_command(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        result: Result<(), String>,
    ) -> Option<Result<(), String>> {
        finish_capture(
            &mut self.sandbox_ui,
            &mut self.chat,
            &mut self.capture_ui,
            ticket,
            origin,
            result,
        )
    }
    pub fn draft_changed(&mut self) {
        if self.personal.active {
            return;
        }
        if let Some(o) = self.origin() {
            let (ticket, text) = self.chat.composer_mut().begin();
            if !self.dispatch(Command::EditDraft(o, ticket, text)) {
                self.chat.composer_mut().reject(ticket);
            }
        }
    }
    /// One ingress for conversation observations. Domain identity remains in Presenter.
    pub(in crate::desktop) fn observe_conversation(
        &mut self,
        origin: ChatOrigin,
        next: Box<neuromita::presentation::ConversationSnapshot>,
    ) -> Option<ConversationObservation> {
        if self.origin() != Some(origin) {
            return None;
        }
        if self.global_access() != Some((next.selection, next.read_only)) {
            self.characters_ui.global.dismiss();
        }
        let scope_changed = self.chat.conversation().snapshot().is_some_and(|old| {
            old.selection != next.selection
                || old.character != next.character
                || old.group.as_ref().map(|g| g.roster) != next.group.as_ref().map(|g| g.roster)
        });
        self.restore_history_filter(next.hardcore);
        let ui = &mut self.sandbox_ui;
        if scope_changed {
            ui.dismiss_menus();
            ui.diagnostics = Default::default();
        }
        let observation = self.chat.observe(next);
        if observation.reset {
            ui.chat_at_bottom = true;
            ui.thumbnail_retry.reset();
        }
        if observation.reset || observation.timeline_changed {
            let next = self
                .chat
                .conversation()
                .snapshot()
                .expect("admitted snapshot");
            let fence = TimelineFence {
                at: next.at,
                selection: next.selection,
            };
            ui.messages.observe(
                next,
                self.chat.conversation().history(),
                observation.reset,
                fence,
            );
        }
        let hardcore = self
            .chat
            .conversation()
            .snapshot()
            .expect("admitted snapshot")
            .hardcore;
        self.follow_history_mode(hardcore);
        if !self.personal.active && (observation.reset || observation.timeline_changed) {
            self.reconcile_diagnostic_reply();
        }
        Some(observation)
    }

    pub fn sandbox_live(&self) -> bool {
        self.sandbox_connected() && !self.all_mitas_history() && !self.game_history_read_only()
    }

    pub(in crate::desktop) fn active_chat_mode(&self) -> String {
        match self.chat.conversation().snapshot() {
            Some(snapshot) if snapshot.hardcore => "Hardcore".to_owned(),
            Some(snapshot) if !snapshot.read_only => self.t(crate::desktop::strings::nav_sandbox()),
            _ => "…".to_owned(),
        }
    }

    pub(in crate::desktop) fn game_history_read_only(&self) -> bool {
        self.chat
            .conversation()
            .snapshot()
            .is_some_and(|snapshot| snapshot.read_only)
    }

    pub(in crate::desktop) fn all_mitas_history(&self) -> bool {
        self.sandbox_ui.history_publication().value()
    }

    pub(in crate::desktop) fn sandbox_connected(&self) -> bool {
        !(self.personal.active && self.mount().page() == Some(Page::Sandbox))
            && !self.preview
            && self.origin().is_some()
            && self.chat.operations().selection_ready()
            && matches!(self.connection, Connection::Connected(_))
    }

    pub(in crate::desktop) fn group_attempt(
        &self,
    ) -> Option<neuromita::presentation::GroupAttemptId> {
        let turn = self.chat.conversation().group_turn()?;
        (self.origin()? == ChatOrigin::from(turn.scope.selection)).then_some(turn.attempt)
    }
    pub(in crate::desktop) fn group_action_error(&self) -> Option<&str> {
        self.group_attempt()?;
        self.chat.conversation().group_error()
    }
    pub(super) fn observe_group_action_error(
        &mut self,
        origin: ChatOrigin,
        attempt: neuromita::presentation::GroupAttemptId,
        error: String,
    ) -> bool {
        self.accepts(origin)
            && self.group_attempt() == Some(attempt)
            && self.chat.observe_group_error(attempt, error)
    }
    pub fn group_busy(&self) -> bool {
        self.chat
            .conversation()
            .group_turn()
            .is_some_and(|t| t.busy())
    }
    pub fn group_mode(&self) -> bool {
        self.chat
            .conversation()
            .snapshot()
            .is_some_and(|snapshot| snapshot.group.is_some())
    }
    pub fn chat_roster(&self) -> Option<neuromita::presentation::ChatRoster> {
        self.chat.conversation().snapshot().map(|snapshot| {
            snapshot.group.as_ref().map_or_else(
                || neuromita::presentation::ChatRoster::single(snapshot.character),
                |group| group.roster,
            )
        })
    }
    pub(super) fn restore_history_filter(&mut self, hardcore: bool) {
        let ui = &mut self.sandbox_ui;
        if ui.history_filter_mode != Some(hardcore)
            && let Some(settings) = &self.settings
        {
            let prefs = settings.values.interface.chat_presentation;
            ui.set_all_mitas_history(if hardcore {
                prefs.hardcore_all_characters
            } else {
                prefs.sandbox_all_characters
            });
            ui.history_filter_mode = Some(hardcore);
            if hardcore
                && !prefs.hardcore_all_characters
                && let Some(character) = prefs.hardcore_history_character
                && self.selection.is_some_and(|s| s.character != character)
                && !self.speech.microphone_active()
            {
                self.request_chat_roster(neuromita::presentation::ChatRoster::single(character));
            }
        }
    }

    pub(in crate::desktop) fn choose_history_filter(
        &mut self,
        roster: Option<neuromita::presentation::ChatRoster>,
    ) {
        let all = roster.is_none();
        self.sandbox_ui.set_all_mitas_history(all);
        self.reconcile_diagnostic_reply();
        let Some(settings) = &self.settings else {
            return;
        };
        let Some(snapshot) = self.chat.conversation().snapshot() else {
            return;
        };
        let mut prefs = settings.values.interface.chat_presentation;
        if snapshot.hardcore {
            prefs.hardcore_all_characters = all;
            prefs.hardcore_history_character = roster.and_then(|r| r.members().next());
        } else {
            prefs.sandbox_all_characters = all;
        }
        if prefs != settings.values.interface.chat_presentation {
            self.save_standard(
                neuromita::presentation::StandardSettingsEdit::ChatPresentation(prefs),
            );
        }
    }

    pub fn sandbox_select_roster(&mut self, roster: neuromita::presentation::ChatRoster) {
        if !self.sandbox_connected()
            || !self.media_idle()
            || self.sandbox_ui.file.is_some()
            || (roster.is_group() && self.game_history_read_only())
        {
            return;
        }
        if self.chat_roster() == Some(roster) || self.request_chat_roster(roster) {
            self.choose_history_filter(Some(roster));
        }
    }

    fn request_chat_roster(&mut self, roster: neuromita::presentation::ChatRoster) -> bool {
        let ticket = Uuid::new_v4();
        if let Some(origin) = self.origin()
            && self.dispatch(Command::SelectRoster(ticket, origin, roster))
        {
            self.chat.operations_mut().record_roster(ticket, origin);
            return true;
        }
        false
    }

    pub fn sandbox_change(&mut self, kind: ChangeKind) {
        if (self.group_mode() && matches!(kind, ChangeKind::Reset))
            || self.group_busy()
            || !self.sandbox_live()
            || !self.media_idle()
            || self.sandbox_ui.file.is_some()
            || self.chat.conversation().snapshot().is_none()
        {
            return;
        }
        let origin = self.origin().expect("live sandbox");
        let Some(operation) = kind.command() else {
            return;
        };
        let snapshot = self
            .chat
            .conversation()
            .snapshot()
            .expect("live conversation");
        let fence = TimelineFence {
            at: snapshot.at,
            selection: snapshot.selection,
        };
        let ticket = Uuid::new_v4();
        if self.dispatch(Command::PreviewAt(ticket, origin, fence, operation)) {
            self.sandbox_ui.set_inspector_open(false);
            self.chat
                .operations_mut()
                .begin_change(ticket, origin, fence, kind);
        }
    }

    pub fn sandbox_hide_message(&mut self, id: EventId, fence: TimelineFence) {
        self.sandbox_message_change(
            ChangeKind::Hide(id),
            fence,
            ConversationChange::HideMessage(id),
        );
    }

    pub(in crate::desktop) fn sandbox_message_change(
        &mut self,
        kind: ChangeKind,
        fence: TimelineFence,
        operation: ConversationChange,
    ) -> bool {
        if self.group_busy()
            || !self.sandbox_live()
            || !self.media_idle()
            || self.sandbox_ui.file.is_some()
        {
            return false;
        }
        let Some(snapshot) = self.chat.conversation().snapshot() else {
            return false;
        };
        if snapshot.at != fence.at || snapshot.selection != fence.selection {
            self.error = Some("Conversation changed; review the message again".into());
            return false;
        }
        if matches!(kind, ChangeKind::Hide(id) | ChangeKind::Revise(id) if !snapshot.actionable_messages.contains(&id))
        {
            return false;
        }
        let origin = self.origin().expect("live sandbox");
        let ticket = Uuid::new_v4();
        if self.dispatch(Command::PreviewAt(ticket, origin, fence, operation)) {
            self.sandbox_ui.set_inspector_open(false);
            self.chat
                .operations_mut()
                .begin_change(ticket, origin, fence, kind);
            true
        } else {
            false
        }
    }

    pub(in crate::desktop) fn can_confirm_change(&self, flow: ChangeFlow) -> bool {
        self.sandbox_live()
            && self.origin() == Some(flow.origin)
            && self.chat.operations().can_decide(flow, true)
            && self.chat.conversation().snapshot().is_some_and(|snapshot| {
                snapshot.at == flow.fence.at && snapshot.selection == flow.fence.selection
            })
    }

    pub fn sandbox_decide_change(&mut self, confirm: bool) {
        let Some(flow) = self.chat.operations().change() else {
            return;
        };
        if confirm && !self.can_confirm_change(flow) {
            return;
        }
        if self.origin() != Some(flow.origin) || !self.chat.operations().can_decide(flow, confirm) {
            return;
        }
        let cmd = Command::DecideChangeAt(flow.ticket, flow.origin, confirm);
        if self.dispatch(cmd) {
            self.chat.operations_mut().record_decision(flow, confirm);
        }
    }

    pub fn can_send_draft(&self) -> bool {
        self.sandbox_live()
            && !self.sandbox_requires_preset_setup()
            && self.inline_speech_partial().is_none()
            && !self.group_busy()
            && self.media_idle()
            && self.sandbox_ui.file.is_none()
            && !self.chat.composer().rejected()
            && !self.chat.composer().editor().text.trim().is_empty()
    }

    pub fn submit_message(&mut self) {
        if !self.can_send_draft() {
            return;
        }
        let origin = self.origin().expect("live sandbox");
        let text = self.chat.composer().editor().text.clone();
        if self.dispatch_submission(origin, text, SubmissionKind::Text) {
            self.sandbox_ui.set_attach_menu_open(false);
        }
    }

    pub fn commit_file(&mut self) {
        if self.group_busy()
            || !self.sandbox_live()
            || self.sandbox_requires_preset_setup()
            || !self.media_idle()
            || self.chat.composer().rejected()
        {
            return;
        }
        let Some((id, path)) = self
            .sandbox_ui
            .file
            .as_ref()
            .map(|file| (file.id, file.path.clone()))
        else {
            return;
        };
        let origin = self.origin().expect("live sandbox");
        let text = self.chat.composer().editor().text.clone();
        self.dispatch_submission(origin, text, SubmissionKind::File { id, path });
    }

    pub fn commit_capture(&mut self, expected: Uuid) {
        if self.group_busy()
            || !self.sandbox_live()
            || self.chat.operations().message_pending()
            || self.chat.operations().change().is_some()
            || self.sandbox_requires_preset_setup()
            || self.capture_busy()
            || !self.sandbox_ui.decoded()
            || self.chat.composer().rejected()
        {
            return;
        }
        let origin = self.origin().expect("live sandbox");
        if !self
            .capture_view()
            .is_some_and(|v| v.preview_id == Some(expected) && v.preview_origin == Some(origin))
        {
            return;
        }
        let text = self.chat.composer().editor().text.clone();
        self.dispatch_submission(origin, text, SubmissionKind::Capture(expected));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desktop::features::capture::Observation, desktop::sandbox_state::StagedFile,
        desktop_common::contracts::capture::View,
    };
    use neuromita::character::CharacterId;
    use std::sync::Arc;
    fn origin(revision: u64) -> ChatOrigin {
        ChatOrigin {
            character: CharacterId::Crazy,
            selection_revision: revision,
        }
    }
    #[test]
    fn stale_retry_cannot_submit_a_new_rejected_draft() {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.page = Page::Sandbox;
        state.connection = Connection::Connected("fixture".into());
        state.selection = Some(neuromita::presentation::ChatSelection {
            character: CharacterId::Crazy,
            revision: 1,
        });
        state.chat.fixture_observe_selection();
        let fail = |state: &mut State, text: &str| {
            state.chat.composer_mut().editor_mut().replace_text(text);
            let (ticket, _) = state.chat.composer_mut().begin();
            state.chat.composer_mut().reject(ticket);
            state.draft_retry_binding().unwrap()
        };
        let old = fail(&mut state, "same");
        fail(&mut state, "other");
        let next = fail(&mut state, "same");
        assert!(state.chat_editor_current(next.surface));
        state.chat_retry_draft_at(old);
        assert!(commands.try_recv().is_err());
        state.chat_retry_draft_at(next);
        assert!(
            matches!(commands.try_recv(), Ok(Command::EditDraft(_, _, text)) if text == "same")
        );
        state.chat_retry_draft_at(next);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn attachment_receipts_are_bound_to_ticket_and_origin_and_failure_preserves_file() {
        let mut ui = SandboxUi::default();
        let mut chat = ChatFeature::default();
        ui.file = Some(StagedFile::new("one.jpg".into(), None));
        let first = Uuid::new_v4();
        chat.record_submission(
            first,
            origin(7),
            "draft".into(),
            SubmissionKind::File {
                id: ui.file.as_ref().unwrap().id,
                path: "one.jpg".into(),
            },
        );
        assert!(
            finish_submission(
                &mut ui,
                &mut chat,
                first,
                origin(9),
                SubmissionReceiptKind::Chat,
                Ok(())
            )
            .is_none()
        );
        assert!(
            finish_submission(
                &mut ui,
                &mut chat,
                Uuid::new_v4(),
                origin(7),
                SubmissionReceiptKind::Chat,
                Ok(())
            )
            .is_none()
        );
        assert!(
            finish_submission(
                &mut ui,
                &mut chat,
                first,
                origin(7),
                SubmissionReceiptKind::Capture,
                Ok(())
            )
            .is_none()
        );
        assert!(chat.operations().message_pending());
        assert_eq!(
            finish_submission(
                &mut ui,
                &mut chat,
                first,
                origin(7),
                SubmissionReceiptKind::Chat,
                Err("failed".into())
            ),
            Some(Err("failed".into()))
        );
        assert_eq!(ui.file.as_ref().map(|f| f.path.as_str()), Some("one.jpg"));
        assert!(!chat.operations().message_pending());
        let second = Uuid::new_v4();
        chat.record_submission(
            second,
            origin(7),
            "draft".into(),
            SubmissionKind::File {
                id: ui.file.as_ref().unwrap().id,
                path: "one.jpg".into(),
            },
        );
        assert!(
            finish_submission(
                &mut ui,
                &mut chat,
                first,
                origin(7),
                SubmissionReceiptKind::Chat,
                Ok(())
            )
            .is_none()
        );
        assert!(
            finish_submission(
                &mut ui,
                &mut chat,
                first,
                origin(7),
                SubmissionReceiptKind::Chat,
                Err("old failure".into())
            )
            .is_none()
        );
        assert_eq!(
            finish_submission(
                &mut ui,
                &mut chat,
                second,
                origin(7),
                SubmissionReceiptKind::Chat,
                Ok(())
            ),
            Some(Ok(()))
        );
        assert!(ui.file.is_none());
    }

    #[test]
    fn same_path_new_attachment_survives_old_submission_receipt() {
        let mut ui = SandboxUi::default();
        let mut chat = ChatFeature::default();
        ui.file = Some(StagedFile::new("same.jpg".into(), None));
        let ticket = Uuid::new_v4();
        let old = ui.file.as_ref().unwrap().id;
        chat.record_submission(
            ticket,
            origin(7),
            "draft".into(),
            SubmissionKind::File {
                id: old,
                path: "same.jpg".into(),
            },
        );
        ui.file = Some(StagedFile::new("same.jpg".into(), None));
        let newer = ui.file.as_ref().unwrap().id;
        assert_ne!(old, newer);
        assert_eq!(
            finish_submission(
                &mut ui,
                &mut chat,
                ticket,
                origin(7),
                SubmissionReceiptKind::Chat,
                Ok(())
            ),
            Some(Ok(()))
        );
        assert_eq!(ui.file.as_ref().unwrap().id, newer);
    }

    #[test]
    fn selection_change_invalidates_pending_attachments() {
        let mut ui = SandboxUi::default();
        let mut chat = ChatFeature::default();
        let mut capture = CaptureFeature::default();
        let ticket = Uuid::new_v4();
        chat.record_submission(
            ticket,
            origin(1),
            "same".into(),
            SubmissionKind::Capture(Uuid::new_v4()),
        );
        capture.record_dispatch(ticket, origin(1));
        ui.file = Some(StagedFile::new("file.jpg".into(), None));
        ui.selection_changed();
        chat.selection_changed();
        capture.selection_changed();
        assert!(
            finish_capture(&mut ui, &mut chat, &mut capture, ticket, origin(1), Ok(())).is_none()
        );
        assert!(ui.file.is_none());
        assert!(!chat.operations().message_pending());
    }

    #[test]
    fn capture_observation_cannot_finish_a_command_or_reused_draft() {
        let mut ui = SandboxUi::default();
        let mut chat = ChatFeature::default();
        let mut capture = CaptureFeature::default();
        let ticket = Uuid::new_v4();
        let owner = origin(1);
        capture.record_dispatch(ticket, owner);
        let view = |status: &str| View {
            available: true,
            cameras: vec![],
            camera_ids: vec![],
            camera_inventory: Uuid::nil(),
            busy: false,
            frames: Arc::from([]),
            preview_id: None,
            preview_origin: None,
            status: status.into(),
        };
        assert!(matches!(
            capture.observe(view("initial"), Some(owner)),
            Observation::Changed { .. }
        ));
        assert!(matches!(
            capture.observe(view("later observation"), Some(owner)),
            Observation::Changed { .. }
        ));
        assert!(capture.busy());
        assert!(
            finish_capture(&mut ui, &mut chat, &mut capture, ticket, origin(2), Ok(())).is_none()
        );
        assert!(
            finish_capture(
                &mut ui,
                &mut chat,
                &mut capture,
                Uuid::new_v4(),
                owner,
                Ok(())
            )
            .is_none()
        );
        assert_eq!(
            finish_capture(&mut ui, &mut chat, &mut capture, ticket, owner, Ok(())),
            Some(Ok(()))
        );
        assert!(!capture.busy());
        let second = Uuid::new_v4();
        capture.record_dispatch(second, owner);
        assert!(
            finish_capture(
                &mut ui,
                &mut chat,
                &mut capture,
                ticket,
                owner,
                Err("old".into())
            )
            .is_none()
        );
        assert!(capture.busy());
        assert_eq!(
            finish_capture(
                &mut ui,
                &mut chat,
                &mut capture,
                second,
                owner,
                Err("failed".into())
            ),
            Some(Err("failed".into()))
        );
        assert!(!capture.busy());
    }
}

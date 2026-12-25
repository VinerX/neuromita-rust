use super::contracts::*;
use neuromita::{
    character::CharacterId,
    presentation::{ChatScope, ConversationChange, ConversationChangePreview, GuiPresenter},
    request::{CancelResult, RequestId, TimelineFence},
    timeline::{ContextAnchor, selection::TimelineSelection},
};
use std::{path::Path, sync::Arc};
use uuid::Uuid;

struct PendingChange {
    ticket: Option<Uuid>,
    origin: ChatOrigin,
    preview: ConversationChangePreview,
}

/// Desktop conversation lifecycle. The scope is an observed cursor, not the selection owner.
/// A pending confirmation carries the original preview (including its Timeline fence).
pub(super) struct ConversationTasks<'a> {
    api: &'a GuiPresenter,
    scope: ChatScope,
    pending: Option<PendingChange>,
}

impl<'a> ConversationTasks<'a> {
    pub(super) fn new(api: &'a GuiPresenter, scope: ChatScope) -> Self {
        Self {
            api,
            scope,
            pending: None,
        }
    }

    pub(super) fn scope(&self) -> ChatScope {
        self.scope
    }

    pub(super) fn selection_changed(&mut self, scope: ChatScope) {
        self.scope = scope;
        self.pending = None;
    }

    fn accepts(&self, origin: ChatOrigin) -> bool {
        origin.selection() == self.scope.selection
    }

    fn group_busy(&self) -> bool {
        self.api
            .speech_chat
            .group_snapshot()
            .is_some_and(|turn| turn.scope == self.api.selection.scope() && turn.busy())
    }

    fn take_pending(
        &mut self,
        ticket: Option<Uuid>,
        origin: ChatOrigin,
    ) -> Option<ConversationChangePreview> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.ticket == ticket && pending.origin == origin)
        {
            self.pending.take().map(|pending| pending.preview)
        } else {
            None
        }
    }

    pub(super) async fn preview(
        &mut self,
        origin: ChatOrigin,
        operation: ConversationChange,
        publish: &impl Fn(Update),
    ) {
        if self.group_busy() {
            publish(Update::Confirmation(origin, None));
            publish(Update::ConversationError(
                origin,
                "Wait for the group turn to finish".into(),
            ));
            return;
        }
        if !self.accepts(origin) {
            return;
        }
        self.pending = None;
        let scope = self.api.selection.scope();
        let result = if scope.roster.is_group() {
            match self.api.conversation.current_fence() {
                Ok(fence) => {
                    self.api
                        .conversation
                        .preview_scope_change(scope, fence, operation)
                        .await
                }
                Err(_) => Err(neuromita::presentation::ConversationError::TimelineUnavailable),
            }
        } else {
            self.api
                .conversation
                .preview_change(origin.character, operation)
                .await
        };
        match result {
            Ok(preview) => {
                publish(Update::Confirmation(
                    origin,
                    Some((preview.operation(), preview.message_count())),
                ));
                self.pending = Some(PendingChange {
                    ticket: None,
                    origin,
                    preview,
                });
            }
            Err(error) => {
                publish(Update::Confirmation(origin, None));
                publish(Update::ConversationError(origin, error.to_string()));
            }
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn preview_at(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        fence: TimelineFence,
        operation: ConversationChange,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        let scope = self.api.selection.scope();
        let result = if scope.selection != expected {
            Err("Chat selection changed before message action".into())
        } else if self.group_busy() {
            Err("Wait for the group turn to finish".into())
        } else if self.pending.is_some() {
            Err("A conversation preview is already pending".into())
        } else {
            match self
                .api
                .conversation
                .preview_scope_change(scope, fence, operation)
                .await
            {
                Ok(preview) if self.api.selection.snapshot() == expected => {
                    let summary = (preview.operation(), preview.message_count());
                    self.pending = Some(PendingChange {
                        ticket: Some(ticket),
                        origin,
                        preview,
                    });
                    Ok(summary)
                }
                Ok(_) => Err("Chat selection changed during message action".into()),
                Err(error) => Err(error.to_string()),
            }
        };
        publish(Update::ChangePreviewReceipt(ticket, origin, result));
    }

    #[cfg(feature = "rune-ui")]
    pub(super) fn decide_change_at(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        confirm: bool,
        publish: &impl Fn(Update),
    ) {
        let result = match self.take_pending(Some(ticket), origin) {
            Some(_) if !confirm => Ok(()),
            Some(_) if self.api.selection.snapshot() != origin.selection() => {
                Err("Chat selection changed before confirmation".into())
            }
            Some(preview) => self
                .api
                .conversation
                .apply_change(preview)
                .map_err(|error| error.to_string())
                .map(|_| ()),
            None if !confirm => Ok(()),
            None => Err("Conversation preview is no longer available".into()),
        };
        publish(Update::ChangeDecisionReceipt(ticket, origin, result));
    }

    pub(super) fn confirm(&mut self, origin: ChatOrigin, publish: &impl Fn(Update)) {
        if self.accepts(origin)
            && self.api.selection.snapshot() == origin.selection()
            && let Some(preview) = self.take_pending(None, origin)
        {
            if let Err(error) = self.api.conversation.apply_change(preview) {
                publish(Update::ConversationError(origin, error.to_string()));
            }
            publish(Update::Confirmation(origin, None));
        }
    }

    pub(super) fn abort(&mut self, origin: ChatOrigin, publish: &impl Fn(Update)) {
        if self.take_pending(None, origin).is_some() {
            publish(Update::Confirmation(origin, None));
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn read_message_image(
        &mut self,
        origin: ChatOrigin,
        fence: TimelineFence,
        event: neuromita::timeline::EventId,
        part: usize,
        ticket: Uuid,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        let result = if self.api.selection.snapshot() == expected {
            self.api
                .conversation
                .read_launcher_message_image(fence, event, part)
                .await
        } else {
            Err("Chat selection changed before image preview".into())
        };
        let result = if self.api.selection.snapshot() == expected {
            result
        } else {
            Err("Chat selection changed during image preview".into())
        };
        publish(Update::MessageImage(origin, ticket, result));
    }

    pub(super) fn diagnostic_view(
        &mut self,
        origin: ChatOrigin,
        ticket: Uuid,
        request: Option<DiagnosticReply>,
        publish: &impl Fn(Update),
    ) {
        if !self.accepts(origin) {
            return;
        }
        let current = || {
            self.api.selection.snapshot() == origin.selection()
                && request
                    .and_then(|r| r.live_selection)
                    .is_none_or(|selection| {
                        self.api
                            .conversation
                            .current_fence()
                            .is_ok_and(|f| f.selection == selection)
                    })
        };
        let view = if current() {
            match request {
                Some(reply) => self.api.chat.diagnostic_view(reply.request).filter(|v| {
                    v.request.id == reply.request.0 && v.request.character == reply.author
                }),
                None => self
                    .api
                    .conversation
                    .current_diagnostic_view(origin.character),
            }
        } else {
            None
        };
        publish(Update::DiagnosticView(
            origin,
            ticket,
            view.filter(|_| current()).map(Arc::new),
        ));
    }

    pub(super) fn diagnostics(&mut self, origin: ChatOrigin, publish: &impl Fn(Update)) {
        if self.accepts(origin) && self.api.selection.snapshot() == origin.selection() {
            let text = match self
                .api
                .conversation
                .current_diagnostic_view(origin.character)
                .map(|view| serde_json::to_string_pretty(&view))
                .transpose()
            {
                Ok(Some(text)) => text,
                Ok(None) => "No retained request trace".into(),
                Err(error) => format!("Cannot export request diagnostics: {error}"),
            };
            if self.api.selection.snapshot() == origin.selection() {
                publish(Update::Diagnostics(origin, text));
            }
        }
    }

    pub(super) async fn select(
        &mut self,
        origin: ChatOrigin,
        new_character: CharacterId,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        if let Err(error) = self.api.selection.select(expected, new_character).await {
            publish(Update::AdminError(error));
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn select_roster(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        roster: neuromita::presentation::ChatRoster,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        let result = self
            .api
            .selection
            .select_roster(expected, roster)
            .await
            .map(|scope| scope.selection);
        publish(Update::RosterReceipt(ticket, origin, result));
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn cancel_group(
        &mut self,
        origin: ChatOrigin,
        attempt: neuromita::presentation::GroupAttemptId,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        if let Err(error) = self.api.speech_chat.cancel_group(expected, attempt).await {
            publish(Update::GroupActionError(origin, attempt, error));
        }
    }

    pub(super) async fn load_older(
        &mut self,
        origin: ChatOrigin,
        ticket: u64,
        at: ContextAnchor,
        expected: TimelineSelection,
        offset: usize,
        publish: &impl Fn(Update),
    ) {
        if !self.accepts(origin) {
            return;
        }
        let page = self
            .api
            .conversation
            .history_page(origin.character, at, expected, offset)
            .await
            .map_err(|error| error.to_string());
        publish(Update::OlderPage(origin, ticket, page));
    }

    pub(super) async fn draft_changed(
        &mut self,
        origin: ChatOrigin,
        text: String,
        publish: &impl Fn(Update),
    ) {
        if let Err(error) = self
            .api
            .speech_chat
            .set_draft(origin.selection(), text)
            .await
        {
            publish(Update::ChatError(origin, error));
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn edit_draft(
        &mut self,
        origin: ChatOrigin,
        ticket: u64,
        text: String,
        publish: &impl Fn(Update),
    ) {
        let result = self
            .api
            .speech_chat
            .set_draft(origin.selection(), text)
            .await;
        publish(Update::DraftEdited(origin, ticket, result));
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn resolve_speech_review(
        &mut self,
        origin: ChatOrigin,
        revision: u64,
        text: Option<String>,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        let result = self
            .api
            .speech_chat
            .resolve_review(expected, revision, text)
            .await;
        publish(Update::SpeechReviewResolved(origin, revision, result));
    }

    pub(super) fn cancel(&mut self, origin: ChatOrigin, id: RequestId, publish: &impl Fn(Update)) {
        if !self.accepts(origin) {
            return;
        }
        if !self.api.chat.snapshot().requests.iter().any(|request| {
            request.metadata.id == id && request.metadata.character_id == origin.character
        }) {
            publish(Update::ChatError(
                origin,
                "Request is not owned by the selected character".into(),
            ));
            return;
        }
        match self.api.conversation.cancel(id) {
            Ok(CancelResult::Cancelled | CancelResult::Requested) => {}
            Ok(CancelResult::TooLate | CancelResult::AlreadyFinished) => {
                publish(Update::ChatError(
                    origin,
                    "The result has already been accepted; cancellation is too late".into(),
                ))
            }
            Err(error) => publish(Update::ChatError(origin, error.to_string())),
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn retry_group(
        &mut self,
        origin: ChatOrigin,
        attempt: neuromita::presentation::GroupAttemptId,
        publish: &impl Fn(Update),
    ) {
        let expected = origin.selection();
        if let Err(error) = self.api.speech_chat.retry_group(expected, attempt).await {
            publish(Update::GroupActionError(origin, attempt, error));
        }
    }

    pub(super) async fn retry(
        &mut self,
        origin: ChatOrigin,
        id: RequestId,
        publish: &impl Fn(Update),
    ) {
        if self.api.selection.scope().roster.is_group() {
            publish(Update::ChatError(
                origin,
                "Group retry is not yet available; send a new turn".into(),
            ));
            return;
        }
        if !self.accepts(origin) {
            return;
        }
        match self
            .api
            .conversation
            .retry_failed(origin.character, id)
            .await
        {
            Ok(handle) => self
                .api
                .speech_chat
                .play_admitted_reply(origin.selection(), &handle),
            Err(error) => publish(Update::ChatError(origin, error.to_string())),
        }
    }

    async fn submit(
        &self,
        origin: ChatOrigin,
        text: String,
        file: Option<&Path>,
        stale: &str,
    ) -> Result<(), String> {
        if !self.accepts(origin) {
            return Err(stale.into());
        }
        match file {
            Some(path) => self
                .api
                .speech_chat
                .attach_file(origin.selection(), text, path)
                .await
                .map(|_| ()),
            None => self.api.speech_chat.send(origin.selection(), text).await,
        }
    }

    #[cfg(feature = "rune-ui")]
    pub(super) async fn submit_chat(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        submission: ChatSubmission,
        publish: &impl Fn(Update),
    ) {
        let result = match submission {
            ChatSubmission::Text(text) => {
                self.submit(
                    origin,
                    text,
                    None,
                    "Chat selection changed before submission",
                )
                .await
            }
            ChatSubmission::File(text, source) => {
                self.submit(
                    origin,
                    text,
                    Some(Path::new(&source)),
                    "Chat selection changed before submission",
                )
                .await
            }
        };
        publish(Update::ChatReceipt(ticket, origin, result));
    }

    pub(super) async fn send(
        &mut self,
        origin: ChatOrigin,
        text: String,
        publish: &impl Fn(Update),
    ) {
        match self
            .submit(
                origin,
                text.clone(),
                None,
                "Chat selection changed before send",
            )
            .await
        {
            Ok(()) => publish(Update::Sent(origin, text)),
            Err(error) => publish(Update::ChatError(origin, error)),
        }
    }

    pub(super) async fn attach_file(
        &mut self,
        origin: ChatOrigin,
        text: String,
        source: String,
        publish: &impl Fn(Update),
    ) {
        match self
            .submit(
                origin,
                text.clone(),
                Some(Path::new(&source)),
                "Chat selection changed before attachment",
            )
            .await
        {
            Ok(()) => publish(Update::FileAttached(origin, text, source)),
            Err(error) => publish(Update::ChatError(origin, error)),
        }
    }
}

#[cfg(all(test, feature = "rune-ui"))]
mod tests {
    use super::*;
    use neuromita::{
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        generation::{
            GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
            gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
        },
    };
    use std::{cell::RefCell, num::NonZeroUsize, time::Duration};

    #[tokio::test]
    async fn pending_change_requires_exact_ticket_origin_and_fence() {
        let _serial = crate::CORE_TEST_MUTEX.lock().await;
        let count = NonZeroUsize::new(32).unwrap();
        let preset = GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::new(
                "http://127.0.0.1:1",
                "fixture",
                "fixture",
                GenerationSettings::new(0.7, 512, Duration::from_secs(10)).unwrap(),
            )
            .unwrap(),
        ));
        let generator = ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap();
        let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
            preset,
            generator,
            RuntimeLimits {
                request_queue: count,
                discovery_buffer: count,
                character_commands: count,
                presenter_updates: count,
                retained_finished: count,
            },
            "127.0.0.1:0".parse().unwrap(),
        ))
        .await
        .unwrap();
        let api = app.presenter();
        let scope = api.selection.scope();
        let origin = ChatOrigin::from(scope.selection);
        let mut tasks = ConversationTasks::new(api, scope);
        let updates = RefCell::new(Vec::new());
        let publish = |update| updates.borrow_mut().push(update);
        let fence = api.conversation.current_fence().unwrap();
        let ticket = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        tasks
            .preview_at(
                ticket,
                origin,
                fence,
                ConversationChange::ResetContext,
                &publish,
            )
            .await;
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangePreviewReceipt(id, owner, Ok(_))) if id == ticket && owner == origin)
        );
        tasks
            .preview_at(
                foreign,
                origin,
                fence,
                ConversationChange::ResetContext,
                &publish,
            )
            .await;
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangePreviewReceipt(id, _, Err(_))) if id == foreign)
        );
        tasks.decide_change_at(foreign, origin, true, &publish);
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangeDecisionReceipt(id, _, Err(_))) if id == foreign)
        );
        let stale = ChatOrigin {
            selection_revision: origin.selection_revision + 1,
            ..origin
        };
        tasks.decide_change_at(ticket, stale, true, &publish);
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangeDecisionReceipt(id, owner, Err(_))) if id == ticket && owner == stale)
        );
        assert_eq!(api.conversation.current_fence().unwrap(), fence);
        tasks.decide_change_at(ticket, origin, true, &publish);
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangeDecisionReceipt(id, _, Ok(()))) if id == ticket)
        );
        let next_fence = api.conversation.current_fence().unwrap();
        assert!(next_fence.at.through > fence.at.through);
        tasks.decide_change_at(ticket, origin, true, &publish);
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangeDecisionReceipt(id, _, Err(_))) if id == ticket)
        );
        assert_eq!(api.conversation.current_fence().unwrap(), next_fence);
        let ticket = Uuid::new_v4();
        tasks
            .preview_at(
                ticket,
                origin,
                next_fence,
                ConversationChange::ResetContext,
                &publish,
            )
            .await;
        assert!(matches!(
            updates.borrow_mut().pop(),
            Some(Update::ChangePreviewReceipt(_, _, Ok(_)))
        ));
        let independent = api
            .conversation
            .preview_change(origin.character, ConversationChange::ResetContext)
            .await
            .unwrap();
        api.conversation.apply_change(independent).unwrap();
        let after_independent = api.conversation.current_fence().unwrap();
        tasks.decide_change_at(ticket, origin, true, &publish);
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangeDecisionReceipt(id, _, Err(_))) if id == ticket)
        );
        assert_eq!(api.conversation.current_fence().unwrap(), after_independent);
        let ticket = Uuid::new_v4();
        tasks
            .preview_at(
                ticket,
                origin,
                after_independent,
                ConversationChange::ResetContext,
                &publish,
            )
            .await;
        assert!(matches!(
            updates.borrow_mut().pop(),
            Some(Update::ChangePreviewReceipt(_, _, Ok(_)))
        ));
        let other = api
            .selection
            .select(scope.selection, CharacterId::Kind)
            .await
            .unwrap();
        tasks.selection_changed(api.selection.scope());
        api.selection.select(other, origin.character).await.unwrap();
        tasks.selection_changed(api.selection.scope());
        assert_eq!(tasks.scope().selection.character, origin.character);
        assert_ne!(tasks.scope().selection.revision, origin.selection_revision);
        tasks.decide_change_at(ticket, origin, true, &publish);
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChangeDecisionReceipt(id, _, Err(_))) if id == ticket)
        );
        assert_eq!(api.conversation.current_fence().unwrap(), after_independent);
        tasks
            .submit_chat(
                ticket,
                origin,
                ChatSubmission::Text("stale submission".into()),
                &publish,
            )
            .await;
        assert!(
            matches!(updates.borrow_mut().pop(), Some(Update::ChatReceipt(id, owner, Err(_))) if id == ticket && owner == origin)
        );
        assert_eq!(api.conversation.current_fence().unwrap(), after_independent);
        drop(tasks);
        app.shutdown().await.unwrap();
    }
}

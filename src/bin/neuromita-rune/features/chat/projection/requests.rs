//! Disposable request selection and visual projection of the accepted Presenter snapshot.
use super::HistoryRows;
use neuromita::{
    character::CharacterId,
    presentation::{ConversationSnapshot, GroupPhase, RequestView},
    request::{
        CancelReason, ProcessingStage, RequestId, RequestOutcome, RequestSource, RequestState,
        TurnIntent,
    },
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) enum RequestPhase {
    Waiting,
    Thinking,
    Typing,
    TextReady,
    Voice,
    Accepting,
    Retrieving(neuromita::knowledge::history_selection::RetrievalStage),
    VoiceFailed,
    TextFailed,
    InternalError,
    Stopped,
}

/// The exact view dependency of the request card. Arc strings are shared with
/// the immutable request observation; unvalidated JSON/args never enter this model.
#[derive(PartialEq, Eq)]
pub(in crate::desktop) struct RequestVisual {
    pub id: RequestId,
    pub character: CharacterId,
    pub phase: RequestPhase,
    pub busy: bool,
    pub retry: bool,
    pub tool: Option<(Arc<str>, bool)>,
    pub partial: Option<Arc<str>>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct RequestProjection {
    latest: Option<usize>,
    pub visual: Option<RequestVisual>,
    active: Option<(RequestId, bool)>,
    game: Vec<RequestVisual>,
}

impl RequestProjection {
    pub fn from_snapshot(snapshot: &ConversationSnapshot, history: &HistoryRows) -> Self {
        let latest = latest_index(snapshot, history);
        let view = latest.map(|i| &snapshot.requests.requests[i]);
        let visual = view
            .filter(|r| request_visible(snapshot, r))
            .map(|r| RequestVisual::new(snapshot, r, reply_in_history(history, r)));
        let active = view
            .filter(|r| !r.snapshot.is_resolved())
            .map(|r| (r.metadata.id, r.snapshot.can_cancel()));
        // Unity turns belong to the game history independently of the composer's roster.
        let game = snapshot
            .requests
            .requests
            .iter()
            .filter(|r| game_request_visible(history, r))
            .map(|r| RequestVisual::new(snapshot, r, false))
            .collect();
        Self {
            latest,
            visual,
            active,
            game,
        }
    }

    pub fn latest<'a>(&self, snapshot: &'a ConversationSnapshot) -> Option<&'a RequestView> {
        self.latest.map(|i| &snapshot.requests.requests[i])
    }

    pub fn active<'a>(&self, snapshot: &'a ConversationSnapshot) -> Option<&'a RequestView> {
        self.active.and_then(|_| self.latest(snapshot))
    }

    pub fn game_requests(&self) -> &[RequestVisual] {
        &self.game
    }

    pub fn streaming_content(&self) -> Option<(RequestId, &str)> {
        let visual = self.visual.as_ref()?;
        Some((visual.id, visual.partial.as_deref()?))
    }

    fn same_game_view(&self, other: &Self) -> bool {
        fn visible(r: &RequestVisual) -> (RequestId, CharacterId, RequestPhase, Option<&str>) {
            (r.id, r.character, r.phase, r.game_text())
        }
        self.game
            .iter()
            .map(visible)
            .eq(other.game.iter().map(visible))
    }

    pub fn text_only_change(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (&self.visual, &other.visual) else {
            return false;
        };
        self.same_game_view(other)
            && self.active == other.active
            && a.id == b.id
            && a.character == b.character
            && a.phase == b.phase
            && a.busy == b.busy
            && a.retry == b.retry
            && a.tool == b.tool
            && a.error == b.error
            && a.partial.is_some()
            && b.partial.is_some()
            && a.partial != b.partial
    }

    pub fn same_view(&self, other: &Self) -> bool {
        self.visual == other.visual && self.active == other.active && self.same_game_view(other)
    }
}

fn latest_index(snapshot: &ConversationSnapshot, history: &HistoryRows) -> Option<usize> {
    if let Some(group) = &snapshot.group {
        let id = group.turn.as_ref()?.request?;
        return snapshot
            .requests
            .requests
            .iter()
            .position(|r| r.metadata.id == id);
    }
    snapshot.requests.requests.iter().rposition(|r| r.metadata.character_id == snapshot.character
        && !matches!(r.metadata.intent, TurnIntent::Reply(event) if history.message(snapshot, event)
            .is_some_and(|m| m.fields.get("participants").and_then(serde_json::Value::as_array).is_some_and(|p| p.len() > 2))))
}

fn reply_in_history(history: &HistoryRows, request: &RequestView) -> bool {
    history.accepted(request.metadata.id)
        || matches!(
            request.snapshot.state,
            RequestState::Processing(ProcessingStage::GeneratingVoice { event_id, .. })
                if history.message_index(event_id).is_some()
        )
}

fn game_request_visible(history: &HistoryRows, request: &RequestView) -> bool {
    let r = &request.snapshot;
    if !matches!(
        request.metadata.source,
        RequestSource::Game(_) | RequestSource::GameFollowUp
    ) || r.is_resolved()
        || reply_in_history(history, request)
    {
        return false;
    }
    // A user stop during synthesis only cancels audio. Keep the text until history arrives.
    match r.cancel_reason {
        None => true,
        Some(CancelReason::User) => matches!(
            r.state,
            RequestState::Processing(ProcessingStage::GeneratingVoice { .. })
        ),
        Some(_) => false,
    }
}

fn request_visible(snapshot: &ConversationSnapshot, r: &RequestView) -> bool {
    if r.snapshot.durable_resolution.is_some() {
        return false;
    }
    if matches!(
        r.snapshot.state,
        RequestState::Finished(RequestOutcome::Success(_))
    ) {
        return false;
    }
    if !r.snapshot.is_resolved() {
        return true;
    }
    if let Some(group) = &snapshot.group {
        return group.turn.as_ref().is_some_and(|turn| {
            matches!(turn.phase, GroupPhase::Failed(_) | GroupPhase::Cancelled)
        });
    }
    // A terminal presentation belongs to the last turn, not to the entire history.
    snapshot.messages.last().is_some_and(|last| {
        matches!(r.metadata.intent, TurnIntent::Reply(event) if last.event_id == event)
            || (matches!(
                r.snapshot.state,
                RequestState::Finished(RequestOutcome::VoiceGenerationFailed { .. })
            ) && last.request_id == Some(r.metadata.id))
    })
}

impl RequestVisual {
    pub fn game_text(&self) -> Option<&str> {
        if !matches!(
            self.phase,
            RequestPhase::TextReady | RequestPhase::Voice | RequestPhase::Accepting
        ) {
            return None;
        }
        self.partial
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn new(snapshot: &ConversationSnapshot, request: &RequestView, accepted: bool) -> Self {
        let r = &request.snapshot;
        let id = request.metadata.id;
        let busy = !r.is_resolved();
        let partial = if accepted {
            None
        } else {
            match &r.state {
                RequestState::Processing(stage) => match stage {
                    ProcessingStage::GeneratingText => r.streamed_text.as_ref(),
                    ProcessingStage::TextReady { text }
                    | ProcessingStage::GeneratingVoice { text, .. }
                    | ProcessingStage::Accepting { text } => Some(text),
                }
                .filter(|text| !text.is_empty())
                .cloned(),
                _ => None,
            }
        };
        let (phase, error) = match &r.state {
            RequestState::Pending => (RequestPhase::Waiting, None),
            RequestState::Processing(stage) => (
                match stage {
                    ProcessingStage::GeneratingText if partial.is_some() => RequestPhase::Typing,
                    ProcessingStage::GeneratingText => r
                        .retrieval_stage
                        .map(RequestPhase::Retrieving)
                        .unwrap_or(RequestPhase::Thinking),
                    ProcessingStage::TextReady { .. } => RequestPhase::TextReady,
                    ProcessingStage::GeneratingVoice { .. } => RequestPhase::Voice,
                    ProcessingStage::Accepting { .. } => RequestPhase::Accepting,
                },
                None,
            ),
            RequestState::Finished(RequestOutcome::VoiceGenerationFailed { error, .. }) => {
                (RequestPhase::VoiceFailed, Some(error.to_string()))
            }
            RequestState::Finished(RequestOutcome::TextGenerationFailed(error)) => {
                (RequestPhase::TextFailed, Some(error.to_string()))
            }
            RequestState::Finished(RequestOutcome::InternalError(error)) => {
                (RequestPhase::InternalError, Some(error.to_string()))
            }
            RequestState::Finished(RequestOutcome::Success(_)) => {
                unreachable!("accepted success is never visible")
            }
            RequestState::Cancelled => (RequestPhase::Stopped, None),
        };
        let retry = snapshot.group.is_none()
            && !accepted
            && request.metadata.source == RequestSource::Presenter
            && matches!(request.metadata.intent, TurnIntent::Reply(event) if snapshot.messages.last().is_some_and(|m| m.event_id == event))
            && matches!(
                r.state,
                RequestState::Cancelled
                    | RequestState::Finished(
                        RequestOutcome::TextGenerationFailed(_) | RequestOutcome::InternalError(_)
                    )
            );
        let tool = r
            .tool_activity
            .as_ref()
            .filter(|_| busy)
            .map(|tool| (tool.name.clone(), tool.executing));
        Self {
            id,
            character: request.metadata.character_id,
            phase,
            busy,
            retry,
            tool,
            partial,
            error,
        }
    }
}

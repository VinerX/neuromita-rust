use std::sync::{Arc, Mutex};

use thiserror::Error;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{BoundProperty, CharactersPresenter, ChatModel, ChatPresenter, PresenterError};
use crate::{
    character::{CharacterError, CharacterId, CharacterState},
    generation::{PresetCatalog, PresetCatalogError, PresetCatalogSnapshot, PresetId},
    request::{CancelResult, RequestHandle, RequestId, TimelineFence},
    settings::{SettingsError, SettingsOwner, SettingsSnapshot, Volume},
    timeline::{
        ContextAnchor, EventSet, SessionTimeline,
        domain::{MessageRole, ProjectedMessage},
        selection::TimelineSelection,
    },
    video_capture::{CameraDevice, CaptureError, CapturedJpeg, VideoCapture, VideoSource},
};

struct AttachmentReadJob {
    thread: Option<std::thread::JoinHandle<()>>,
    stop: CancellationToken,
}

impl Drop for AttachmentReadJob {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.stop.cancel();
        #[cfg(windows)]
        {
            // Keep ownership of the dedicated native handle through all cancellation requests.
            // A short retry window catches a read that started just as the deadline fired.
            fn cancel(thread: &std::thread::JoinHandle<()>) {
                use std::os::windows::io::AsRawHandle;
                #[link(name = "kernel32")]
                unsafe extern "system" {
                    fn CancelSynchronousIo(thread: std::os::windows::io::RawHandle) -> i32;
                }
                // SAFETY: the JoinHandle owns this real thread handle, and that
                // thread is dedicated exclusively to this attachment operation.
                unsafe {
                    CancelSynchronousIo(thread.as_raw_handle());
                }
            }
            if !thread.is_finished() {
                cancel(&thread);
                let _ = std::thread::Builder::new()
                    .name("attachment-cancel".into())
                    .spawn(move || {
                        for _ in 0..20 {
                            if thread.is_finished() {
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            if !thread.is_finished() {
                                cancel(&thread);
                            }
                        }
                    });
            }
        }
        #[cfg(not(windows))]
        drop(thread);
    }
}

async fn run_attachment_preparation<T: Send + 'static>(
    slot: Arc<tokio::sync::Semaphore>,
    deadline: impl std::future::Future<Output = ()>,
    prepare: impl FnOnce(&CancellationToken) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = slot
        .try_acquire_owned()
        .map_err(|_| "An attachment is already being prepared")?;
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let stop = CancellationToken::new();
    let operation_stop = stop.clone();
    // A stuck filesystem driver cannot hold Tokio shutdown open. The owned
    // slot still bounds this work until the operating-system thread settles.
    let thread = std::thread::Builder::new()
        .name("attachment-read".into())
        .spawn(move || {
            let prepared = if operation_stop.is_cancelled() {
                return;
            } else {
                prepare(&operation_stop)
            };
            drop(permit);
            let _ = result_tx.send(prepared);
        })
        .map_err(|error| format!("Attachment preparation task could not start: {error}"))?;
    let mut job = AttachmentReadJob {
        thread: Some(thread),
        stop,
    };
    tokio::select! {
        biased;
        _ = deadline => Err("Attachment preparation timed out; no message was sent".into()),
        result = result_rx => {
            job.thread.take();
            result.map_err(|_| "Attachment preparation task failed".to_owned())?
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn timed_out_attachment_ignores_late_preparation_and_keeps_slot_until_worker_stops() {
    let slot = Arc::new(tokio::sync::Semaphore::new(1));
    let (start_tx, start_rx) = tokio::sync::oneshot::channel();
    let (expire_tx, expire_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let task = tokio::spawn(run_attachment_preparation(
        slot.clone(),
        async {
            expire_rx.await.unwrap();
        },
        move |_| {
            start_tx.send(()).unwrap();
            release_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Ok("late result")
        },
    ));
    start_rx.await.unwrap();
    expire_tx.send(()).unwrap();
    assert_eq!(
        task.await.unwrap().unwrap_err(),
        "Attachment preparation timed out; no message was sent"
    );
    assert_eq!(
        run_attachment_preparation(slot.clone(), std::future::pending(), |_| Ok(()))
            .await
            .unwrap_err(),
        "An attachment is already being prepared"
    );
    release_tx.send(()).unwrap();
    let slot_after_completion =
        tokio::time::timeout(std::time::Duration::from_secs(5), slot.acquire())
            .await
            .unwrap()
            .unwrap();
    drop(slot_after_completion);
    assert_eq!(
        run_attachment_preparation(slot.clone(), std::future::pending(), |_| Ok("fresh result"))
            .await
            .unwrap(),
        "fresh result"
    );
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn windows_attachment_timeout_cancels_a_pending_synchronous_read() {
    use std::io::Read;
    let (mut read, _keep_writer_open) = std::io::pipe().unwrap();
    let slot = Arc::new(tokio::sync::Semaphore::new(1));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (expire_tx, expire_rx) = tokio::sync::oneshot::channel();
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(run_attachment_preparation(
        slot.clone(),
        async {
            expire_rx.await.unwrap();
        },
        move |_| {
            started_tx.send(()).unwrap();
            let error = read.read(&mut [0]).unwrap_err();
            let _ = result_tx.send(error.raw_os_error());
            Ok(())
        },
    ));
    started_rx.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    expire_tx.send(()).unwrap();
    assert!(task.await.unwrap().unwrap_err().contains("timed out"));
    let code = tokio::time::timeout(std::time::Duration::from_secs(2), result_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, Some(995)); // ERROR_OPERATION_ABORTED
    let _permit = tokio::time::timeout(std::time::Duration::from_secs(2), slot.acquire())
        .await
        .unwrap()
        .unwrap();
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn windows_attachment_shutdown_drop_cancels_blocked_read_and_releases_slot() {
    use std::io::Read;
    let (mut read, _keep_writer_open) = std::io::pipe().unwrap();
    let slot = Arc::new(tokio::sync::Semaphore::new(1));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    // Dropping this pending future exercises the same shutdown arm that
    // competes with attachment preparation in SpeechChatPresenter.
    let task = tokio::spawn(run_attachment_preparation(
        slot.clone(),
        std::future::pending(),
        move |_| {
            started_tx.send(()).unwrap();
            let error = read.read(&mut [0]).unwrap_err();
            let _ = result_tx.send(error.raw_os_error());
            Ok(())
        },
    ));
    started_rx.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let code = tokio::time::timeout(std::time::Duration::from_secs(2), result_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, Some(995)); // ERROR_OPERATION_ABORTED
    let _permit = tokio::time::timeout(std::time::Duration::from_secs(2), slot.acquire())
        .await
        .unwrap()
        .unwrap();
}

#[derive(Debug, Error)]
pub enum ConversationError {
    #[error(transparent)]
    Character(#[from] CharacterError),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Preset(#[from] PresetCatalogError),
    #[error("timeline is unavailable")]
    TimelineUnavailable,
    #[error(transparent)]
    Timeline(#[from] crate::timeline::domain::TimelineError),
    #[error("conversation changed after confirmation was prepared; review the action again")]
    StalePreview,
    #[error("visible history export exceeds its 10000 message or 8 MiB limit")]
    HistoryExportLimit,
    #[error("unable to serialize visible history: {0}")]
    HistoryExportSerialization(#[from] serde_json::Error),
    #[error("message is not visible to the selected character at this timeline position")]
    MessageNotVisible,
    #[error("only non-empty text-only visible messages can be revised")]
    InvalidMessageEdit,
    #[error("failed input is no longer the last visible player message")]
    RetrySuperseded,
    #[error(
        "regenerate target is not the latest visible canonically accepted reply to a player event"
    )]
    RegenerateUnavailable,
    #[error(transparent)]
    Presenter(#[from] PresenterError),
}

#[derive(Debug, Clone)]
pub enum ConversationChange {
    ClearMessages,
    ResetContext,
    HideMessage(crate::identity::EventId),
    ReviseMessage(crate::identity::EventId, String),
}

pub struct ConversationChangePreview {
    character: CharacterId,
    at: ContextAnchor,
    selection: TimelineSelection,
    operation: ConversationChange,
    targets: Vec<crate::identity::EventId>,
    observers: super::ChatRoster,
}

impl ConversationChangePreview {
    pub fn character(&self) -> CharacterId {
        self.character
    }

    pub fn timeline_fence(&self) -> TimelineFence {
        TimelineFence {
            at: self.at,
            selection: self.selection,
        }
    }
    pub fn operation(&self) -> ConversationChange {
        self.operation.clone()
    }
    pub fn message_count(&self) -> usize {
        self.targets.len()
    }
}

/// Read-only accepted-reply provenance bound to one exact Timeline snapshot.
/// It does not mutate, enqueue, or promise that destructive regeneration is safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegeneratePreview {
    character: CharacterId,
    accepted_message: crate::identity::EventId,
    accepted_request: RequestId,
    original_input: crate::identity::EventId,
    at: ContextAnchor,
    selection: TimelineSelection,
    visible_downstream: usize,
}

impl RegeneratePreview {
    pub fn character(&self) -> CharacterId {
        self.character
    }

    pub fn accepted_message(&self) -> crate::identity::EventId {
        self.accepted_message
    }

    pub fn accepted_request(&self) -> RequestId {
        self.accepted_request
    }

    pub fn original_input(&self) -> crate::identity::EventId {
        self.original_input
    }

    pub fn timeline_fence(&self) -> TimelineFence {
        TimelineFence {
            at: self.at,
            selection: self.selection,
        }
    }

    pub fn visible_downstream(&self) -> usize {
        self.visible_downstream
    }
}

pub struct ConversationHistoryPage {
    pub character: CharacterId,
    pub at: ContextAnchor,
    pub selection: TimelineSelection,
    pub offset: usize,
    pub total: usize,
    pub messages: Vec<ProjectedMessage>,
}

pub struct GroupConversation {
    pub roster: super::ChatRoster,
    pub turn: Option<super::GroupTurn>,
}

/// Independent request and settings observations over an immutable Timeline projection.
/// The launcher path shares all history payloads across ticks at one exact fence.
pub struct ConversationSnapshot {
    pub group: Option<GroupConversation>,
    pub read_only: bool,
    pub hardcore: bool,
    pub character: CharacterId,
    pub at: ContextAnchor,
    pub selection: TimelineSelection,
    pub state: CharacterState,
    pub messages: Arc<crate::timeline::MessageHistory>,
    /// Message actions remain scoped to the selected character even in the launcher view.
    pub actionable_messages: Arc<EventSet>,
    pub participants: Arc<super::ParticipantHistory>,
    /// Committed effects of visible accepted replies, not the raw model output.
    pub accepted_replies: Arc<super::AcceptedReplyHistory>,
    pub latest_usage: Option<crate::request::UsageTrace>,
    pub requests: Arc<ChatModel>,
    pub settings: Arc<SettingsSnapshot>,
    pub preset: Option<PresetId>,
    pub preset_name: Option<String>,
    pub model: Result<String, PresetCatalogError>,
    pub preset_setup_required: bool,
}

use super::launcher_history::{LauncherHistory, LauncherHistoryCache};

/// One bounded, disposable projection, not another owner of Timeline state.
/// State and actionability are derived from immutable facts at the captured fence.
struct ScopedHistory {
    fence: TimelineFence,
    scope: super::ChatScope,
    history: Arc<LauncherHistory>,
    state: CharacterState,
    actionable_messages: Arc<EventSet>,
    last_group_input: Option<crate::identity::EventId>,
    latest_usage: Option<crate::request::UsageTrace>,
}

#[derive(Default)]
struct ScopedHistoryCache {
    projection: Option<Arc<ScopedHistory>>,
    group: Option<GroupEligibility>,
}

/// The exact intersection of the roster's launcher messages and the current
/// immutable visible sets of its observers. Input changes are set differences,
/// not inferred from a head delta or from mutable character cache provenance.
struct GroupEligibility {
    roster: super::ChatRoster,
    inputs: Vec<EventSet>,
    eligible: EventSet,
}

impl GroupEligibility {
    fn reconcile(
        cache: &mut Option<Self>,
        roster: super::ChatRoster,
        inputs: Vec<EventSet>,
    ) -> EventSet {
        if let Some(prior) = cache
            .as_mut()
            .filter(|prior| prior.roster == roster && prior.inputs.len() == inputs.len())
        {
            let mut changed = Vec::new();
            for (old, new) in prior.inputs.iter().zip(&inputs) {
                old.changed(new, |id| changed.push(id));
            }
            changed.sort_unstable();
            changed.dedup();
            for id in changed {
                if inputs.iter().all(|set| set.contains(&id)) {
                    prior.eligible.insert(id);
                } else {
                    prior.eligible.remove(&id);
                }
            }
            prior.inputs = inputs;
            return prior.eligible.clone();
        }
        let eligible: EventSet = inputs
            .iter()
            .min_by_key(|set| set.len())
            .expect("roster input")
            .iter()
            .copied()
            .filter(|id| inputs.iter().all(|set| set.contains(id)))
            .collect();
        *cache = Some(Self {
            roster,
            inputs,
            eligible: eligible.clone(),
        });
        eligible
    }
}

enum ImageProjection {
    Launcher(Arc<LauncherHistory>),
    Character(Vec<ProjectedMessage>),
}
impl ImageProjection {
    fn message(&self, event: crate::identity::EventId) -> Option<&ProjectedMessage> {
        match self {
            Self::Launcher(history) => history
                .messages
                .iter()
                .find(|message| message.event_id == event)
                .map(Arc::as_ref),
            Self::Character(messages) => messages.iter().find(|message| message.event_id == event),
        }
    }
}

pub(crate) enum AttachmentSource {
    File(std::path::PathBuf),
    Capture(CapturePreview),
}

pub(crate) struct PreparedAttachment {
    message: crate::timeline::conversation::ConversationMessage,
    fence: TimelineFence,
    visual: bool,
    capture_kind: Option<crate::video_capture::CaptureKind>,
}

#[derive(Clone)]
pub struct CapturePreview {
    character: CharacterId,
    fence: TimelineFence,
    frames: Arc<[CapturedJpeg]>,
    source: crate::vision::VisualSource,
}

impl CapturePreview {
    pub fn character(&self) -> CharacterId {
        self.character
    }
    pub(crate) fn fence(&self) -> TimelineFence {
        self.fence
    }
    pub fn kind(&self) -> crate::video_capture::CaptureKind {
        if matches!(self.source, crate::vision::VisualSource::Webcam) {
            crate::video_capture::CaptureKind::Webcam
        } else {
            crate::video_capture::CaptureKind::Screen
        }
    }
    pub fn frames(&self) -> Arc<[CapturedJpeg]> {
        Arc::clone(&self.frames)
    }
}

/// The personal chat has no access to the game selection, administrative actions or media.
#[derive(Clone)]
pub struct PersonalSandboxPresenter {
    conversation: ConversationPresenter,
    turn: Arc<tokio::sync::Semaphore>,
}

impl PersonalSandboxPresenter {
    pub(crate) fn new(conversation: ConversationPresenter) -> Self {
        Self {
            conversation,
            turn: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    pub fn characters(&self) -> &'static [CharacterId] {
        self.conversation.characters()
    }

    pub fn current_fence(&self) -> Result<TimelineFence, String> {
        self.conversation.current_fence()
    }

    pub async fn snapshot(
        &self,
        roster: super::ChatRoster,
    ) -> Result<ConversationSnapshot, ConversationError> {
        #[cfg(feature = "sqlite-system")]
        self.conversation
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?
            .refresh_persistent_timeline(None)?;
        let character = roster.members().next().expect("nonempty roster");
        if !roster.is_group() {
            return self.conversation.snapshot(character).await;
        }
        let scope = super::ChatScope {
            selection: super::ChatSelection {
                character,
                revision: 0,
            },
            roster,
        };
        let mut snapshot = self.conversation.snapshot_scope(scope, None).await?;
        snapshot.messages = Arc::new(
            snapshot
                .messages
                .iter()
                .filter(|message| roster.matches_message(message))
                .cloned()
                .collect(),
        );
        snapshot.latest_usage = self
            .conversation
            .latest_visible_usage(snapshot.messages.iter().map(Arc::as_ref));
        Ok(snapshot)
    }

    /// The first admission commits the only player event for the whole turn.
    /// The queue continues in roster order while the returned future observes completion.
    pub fn start_reply<F: Fn(&RequestHandle) + Send + 'static>(
        &self,
        roster: super::ChatRoster,
        text: String,
        on_request: F,
    ) -> Result<impl Future<Output = Result<(), String>> + use<F>, String> {
        use crate::request::{RequestOutcome, RequestState, UserInput};
        use crate::timeline::conversation::{ConversationMessage, ConversationSpeaker};

        let permit = self
            .turn
            .clone()
            .try_acquire_owned()
            .map_err(|_| "Previous sandbox turn is still finishing")?;
        let input = UserInput::new(text).map_err(|error| error.to_string())?;
        let mut members = roster.members();
        let first = members.next().expect("nonempty roster");
        let mut message = ConversationMessage::new(
            input.event_id().0.to_string(),
            ConversationSpeaker::Player,
            serde_json::json!(input.text().as_ref()),
            roster.members(),
        );
        message.id = input.event_id();
        message.audience = roster.audience(ConversationSpeaker::Player);
        let fence = self.current_fence()?;
        let handle = self
            .conversation
            .chat
            .reply_with_group_message(first, message, roster, fence)
            .map_err(|error| error.to_string())?;
        let conversation = self.conversation.clone();
        let turn = tokio::spawn(async move {
            let _permit = permit;
            let mut handle = handle;
            loop {
                on_request(&handle);
                let snapshot = handle.wait().await.map_err(|error| error.to_string())?;
                match &snapshot.state {
                    _ if snapshot.durable_resolution.is_some() => {}
                    RequestState::Finished(
                        RequestOutcome::Success(_) | RequestOutcome::VoiceGenerationFailed { .. },
                    ) => {}
                    RequestState::Finished(RequestOutcome::TextGenerationFailed(error)) => {
                        return Err(error.to_string());
                    }
                    RequestState::Finished(RequestOutcome::InternalError(error)) => {
                        return Err(error.to_string());
                    }
                    _ => return Err("Request cancelled".into()),
                }
                let Some(speaker) = members.next() else {
                    return Ok(());
                };
                handle = conversation.reply_to_group_input(
                    speaker,
                    input.event_id(),
                    roster,
                    fence.selection,
                )?;
            }
        });
        Ok(async move { turn.await.map_err(|error| error.to_string())? })
    }
}

struct SnapshotMetadata {
    settings: Arc<SettingsSnapshot>,
    preset: Option<PresetId>,
    preset_name: Option<String>,
    model: Result<String, PresetCatalogError>,
}

#[derive(Clone)]
pub struct ConversationPresenter {
    chat: ChatPresenter,
    characters: CharactersPresenter,
    timeline: Arc<Mutex<SessionTimeline>>,
    settings: Arc<SettingsOwner>,
    presets: Arc<PresetCatalog>,
    volume: BoundProperty<Volume>,
    knowledge: std::sync::Weak<crate::knowledge::runtime::KnowledgeRuntime>,
    assets: Option<Arc<crate::timeline::storage::assets::TimelineAssetStore>>,
    video_capture: Option<VideoCapture>,
    launcher_history: Arc<Mutex<LauncherHistoryCache>>,
    scoped_history: Arc<tokio::sync::Mutex<ScopedHistoryCache>>,
    attachment_slot: Arc<tokio::sync::Semaphore>,
}

impl ConversationPresenter {
    pub fn review_global(
        &self,
        action: crate::timeline::GlobalAction,
    ) -> Result<crate::timeline::GlobalReview, String> {
        self.timeline
            .lock()
            .map_err(|_| "Timeline unavailable")?
            .review_global(action)
            .map_err(|e| e.to_string())
    }

    pub fn confirm_global(
        &self,
        review: crate::timeline::GlobalReview,
        data_root: &std::path::Path,
    ) -> Result<Option<std::path::PathBuf>, String> {
        if self
            .chat
            .snapshot()
            .requests
            .iter()
            .any(|r| !r.snapshot.is_resolved())
        {
            return Err("Wait for active requests to finish".into());
        }
        let batch = self
            .timeline
            .lock()
            .map_err(|_| "Timeline unavailable")?
            .prepare_global(review)
            .map_err(|e| e.to_string())?;
        batch.apply(&self.timeline, data_root)
    }

    pub async fn preview_change(
        &self,
        character: CharacterId,
        operation: ConversationChange,
    ) -> Result<ConversationChangePreview, ConversationError> {
        let (at, selection) = {
            let timeline = self
                .timeline
                .lock()
                .map_err(|_| ConversationError::TimelineUnavailable)?;
            timeline.assert_sandbox_write()?;
            (timeline.anchor(), timeline.selection())
        };
        let view = self.characters.context(character, at).await?;
        let visible = view.view.messages();
        let targets = match &operation {
            ConversationChange::HideMessage(id) => {
                if !visible.iter().any(|message| message.event_id == *id) {
                    return Err(ConversationError::MessageNotVisible);
                }
                vec![*id]
            }
            ConversationChange::ReviseMessage(id, content) => {
                let message = visible
                    .iter()
                    .find(|message| message.event_id == *id)
                    .ok_or(ConversationError::MessageNotVisible)?;
                if content.trim().is_empty()
                    || !message
                        .fields
                        .get("content")
                        .is_some_and(serde_json::Value::is_string)
                {
                    return Err(ConversationError::InvalidMessageEdit);
                }
                vec![*id]
            }
            _ => visible
                .into_iter()
                .map(|message| message.event_id)
                .collect(),
        };
        Ok(ConversationChangePreview {
            character,
            at,
            selection,
            operation,
            targets,
            observers: super::ChatRoster::single(character),
        })
    }

    pub fn apply_change(
        &self,
        preview: ConversationChangePreview,
    ) -> Result<(), ConversationError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        if timeline.anchor() != preview.at || timeline.selection() != preview.selection {
            return Err(ConversationError::StalePreview);
        }
        let id = crate::identity::EventId(uuid::Uuid::new_v4());
        match preview.operation {
            ConversationChange::ClearMessages if !preview.targets.is_empty() => {
                timeline.change_message_for(
                    preview.selection,
                    preview.observers.members(),
                    id,
                    crate::timeline::message_actions::MessageAction::Hide {
                        targets: preview.targets,
                    },
                )?;
            }
            ConversationChange::ClearMessages => {}
            ConversationChange::HideMessage(_) => {
                timeline.change_message_for(
                    preview.selection,
                    preview.observers.members(),
                    id,
                    crate::timeline::message_actions::MessageAction::Hide {
                        targets: preview.targets,
                    },
                )?;
            }
            ConversationChange::ResetContext => {
                timeline.reset_character_context(preview.selection, preview.character, id)?;
            }
            ConversationChange::ReviseMessage(target, content) => {
                let mut changes = serde_json::Map::new();
                changes.insert("content".into(), serde_json::Value::String(content));
                timeline.change_message_for(
                    preview.selection,
                    preview.observers.members(),
                    id,
                    crate::timeline::message_actions::MessageAction::Revise { target, changes },
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn new(
        chat: ChatPresenter,
        characters: CharactersPresenter,
        timeline: Arc<Mutex<SessionTimeline>>,
        settings: Arc<SettingsOwner>,
        presets: Arc<PresetCatalog>,
        volume: super::BoundProperty<Volume>,
        knowledge: std::sync::Weak<crate::knowledge::runtime::KnowledgeRuntime>,
    ) -> Self {
        Self {
            chat,
            characters,
            timeline,
            settings,
            presets,
            volume,
            knowledge,
            assets: None,
            video_capture: None,
            launcher_history: Arc::new(Mutex::new(LauncherHistoryCache::default())),
            scoped_history: Arc::new(tokio::sync::Mutex::new(ScopedHistoryCache::default())),
            attachment_slot: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    pub(crate) fn with_attachment_store(
        mut self,
        assets: Option<Arc<crate::timeline::storage::assets::TimelineAssetStore>>,
    ) -> Self {
        self.assets = assets;
        self
    }

    pub(crate) fn with_video_capture(mut self, capture: Option<VideoCapture>) -> Self {
        self.video_capture = capture;
        self
    }

    pub fn can_capture_video(&self) -> bool {
        self.video_capture.is_some() && self.assets.is_some()
    }

    pub async fn list_cameras(
        &self,
        cancelled: &CancellationToken,
    ) -> Result<Vec<CameraDevice>, CaptureError> {
        self.video_capture
            .as_ref()
            .ok_or(CaptureError::Unavailable)?
            .cameras(cancelled)
            .await
    }

    fn check_capture_allowed(&self, kind: crate::video_capture::CaptureKind) -> Result<(), String> {
        let settings = self
            .settings
            .snapshot::<crate::settings::CaptureSettings>()
            .map_err(|error| error.to_string())?;
        kind.check(&settings.value)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn screen_on_send_revision(&self) -> Result<Option<u64>, String> {
        let settings = self
            .settings
            .snapshot::<crate::settings::CaptureSettings>()
            .map_err(|error| error.to_string())?;
        Ok(
            (settings.value.screen_allowed && settings.value.screen_on_send)
                .then_some(settings.revision),
        )
    }

    pub(crate) fn check_screen_on_send(&self, revision: u64) -> Result<(), String> {
        if self.screen_on_send_revision()? == Some(revision) {
            Ok(())
        } else {
            Err("Screen capture settings changed before sending".into())
        }
    }

    pub(crate) async fn prepare_screen_on_send(
        &self,
        character: CharacterId,
        fence: TimelineFence,
        revision: u64,
        cancelled: &CancellationToken,
    ) -> Result<CapturePreview, String> {
        self.check_screen_on_send(revision)?;
        self.check_attachment_fence(fence)?;
        let preview = self
            .prepare_capture(character, VideoSource::Screen, 1, cancelled)
            .await?;
        if preview.fence != fence {
            return Err("Timeline selection changed before sending".into());
        }
        self.check_screen_on_send(revision)?;
        Ok(preview)
    }

    pub async fn prepare_selected_camera(
        &self,
        character: CharacterId,
        cancelled: &CancellationToken,
    ) -> Result<CapturePreview, String> {
        let settings = self
            .settings
            .snapshot::<crate::settings::CaptureSettings>()
            .map_err(|error| error.to_string())?;
        crate::video_capture::CaptureKind::Webcam
            .check(&settings.value)
            .map_err(|error| error.to_string())?;
        let id = settings
            .value
            .camera
            .device_id
            .as_deref()
            .ok_or("Select a webcam in settings")?;
        let fence = self.current_fence()?;
        let source = self
            .list_cameras(cancelled)
            .await
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|camera| camera.id() == id)
            .ok_or("Selected webcam is unavailable")?;
        self.check_attachment_fence(fence)?;
        let preview = self
            .prepare_capture(character, VideoSource::Camera(source), 1, cancelled)
            .await?;
        if self
            .settings
            .snapshot::<crate::settings::CaptureSettings>()
            .map_err(|error| error.to_string())?
            .revision
            != settings.revision
        {
            return Err("Webcam settings changed; take the snapshot again".into());
        }
        self.check_attachment_fence(fence)?;
        Ok(preview)
    }

    pub async fn prepare_capture(
        &self,
        character: CharacterId,
        source: VideoSource,
        count: u8,
        cancelled: &CancellationToken,
    ) -> Result<CapturePreview, String> {
        let capture = self
            .video_capture
            .as_ref()
            .filter(|_| self.assets.is_some())
            .ok_or_else(|| CaptureError::Unavailable.to_string())?;
        let settings = self
            .settings
            .snapshot::<crate::settings::CaptureSettings>()
            .map_err(|error| error.to_string())?;
        let fence = self.current_fence()?;
        let frames = capture
            .capture(&source, count, &settings.value, cancelled)
            .await
            .map_err(|error| error.to_string())?;
        self.check_attachment_fence(fence)?;
        self.check_capture_allowed(source.kind())?;
        Ok(CapturePreview {
            character,
            fence,
            frames: frames.into(),
            source: match source {
                VideoSource::Screen => crate::vision::VisualSource::Screen,
                VideoSource::Camera(_) => crate::vision::VisualSource::Webcam,
                #[cfg(test)]
                VideoSource::Fixture => crate::vision::VisualSource::Screen,
            },
        })
    }

    pub fn commit_capture(
        &self,
        preview: &CapturePreview,
        text: String,
    ) -> Result<crate::identity::EventId, String> {
        let prepared = self.prepare_attachment(
            super::ChatRoster::single(preview.character),
            text,
            AttachmentSource::Capture(preview.clone()),
            preview.fence,
        )?;
        self.commit_attachment(prepared).map(|(id, _)| id)
    }

    pub(crate) fn prepare_attachment(
        &self,
        roster: super::ChatRoster,
        text: String,
        source: AttachmentSource,
        fence: TimelineFence,
    ) -> Result<PreparedAttachment, String> {
        self.prepare_attachment_cancellable(roster, text, source, fence, &CancellationToken::new())
    }

    fn prepare_attachment_cancellable(
        &self,
        roster: super::ChatRoster,
        text: String,
        source: AttachmentSource,
        fence: TimelineFence,
        stop: &CancellationToken,
    ) -> Result<PreparedAttachment, String> {
        use crate::timeline::{
            conversation::ConversationSpeaker,
            domain::TimelineMessagePart,
            file_attachments::{compose_attachment_message, prepare_local_file_cancellable},
        };
        if text.len() > 64 * 1024 {
            return Err("attachment text exceeds 64 KiB".into());
        }
        let assets = self
            .assets
            .as_ref()
            .ok_or("Timeline asset owner is unavailable")?;
        self.check_attachment_fence(fence)?;
        let (character, parts, provenance, capture_kind) = match source {
            AttachmentSource::File(path) => {
                let (part, provenance) = prepare_local_file_cancellable(assets, &path, stop)
                    .map_err(|error| error.to_string())?;
                (
                    roster.members().next().expect("nonempty roster"),
                    vec![part],
                    provenance,
                    None,
                )
            }
            AttachmentSource::Capture(preview) => {
                self.check_capture_allowed(preview.kind())?;
                if !roster.contains(preview.character) || preview.fence != fence {
                    return Err("Capture belongs to another audience or is stale".into());
                }
                use crate::{
                    timeline::visual_assets,
                    vision::{ImageInput, Perspective, Trigger},
                };
                let frames = preview
                    .frames
                    .iter()
                    .map(|frame| ImageInput {
                        media_type: "image/jpeg",
                        bytes: frame.bytes(),
                    })
                    .collect::<Vec<_>>();
                let prepared = visual_assets::prepare(
                    assets,
                    preview.source,
                    Perspective::Player,
                    Trigger::ExplicitSend,
                    &frames,
                )
                .map_err(|error| error.to_string())?;
                let parts = prepared
                    .assets
                    .into_iter()
                    .map(|asset| TimelineMessagePart::Image { asset })
                    .collect();
                (
                    preview.character,
                    parts,
                    Some(prepared.provenance),
                    Some(preview.kind()),
                )
            }
        };
        let visual = parts
            .iter()
            .any(|part| matches!(part, TimelineMessagePart::Image { .. }));
        let mut message = compose_attachment_message(character, text, parts, provenance)
            .map_err(|error| error.to_string())?;
        message.audience = roster.audience(ConversationSpeaker::Player);
        Ok(PreparedAttachment {
            message,
            fence,
            visual,
            capture_kind,
        })
    }

    pub(crate) async fn prepare_attachment_async(
        &self,
        roster: super::ChatRoster,
        text: String,
        source: AttachmentSource,
        fence: TimelineFence,
    ) -> Result<PreparedAttachment, String> {
        let owner = self.clone();
        run_attachment_preparation(
            self.attachment_slot.clone(),
            tokio::time::sleep(std::time::Duration::from_secs(30)),
            move |stop| owner.prepare_attachment_cancellable(roster, text, source, fence, stop),
        )
        .await
    }

    pub(crate) async fn attach_file_async(
        &self,
        character: CharacterId,
        text: String,
        source: std::path::PathBuf,
        fence: TimelineFence,
    ) -> Result<crate::identity::EventId, String> {
        let prepared = self
            .prepare_attachment_async(
                super::ChatRoster::single(character),
                text,
                AttachmentSource::File(source),
                fence,
            )
            .await?;
        self.commit_attachment(prepared).map(|(id, _)| id)
    }

    fn check_attachment_fence(&self, fence: TimelineFence) -> Result<(), String> {
        if self.current_fence()? != fence {
            return Err("Timeline selection changed before attachment commit".into());
        }
        Ok(())
    }

    /// Capture the current Timeline anchor and selection atomically for GUI commands.
    /// Remote clients can instead pass their previously observed version directly.
    pub fn current_fence(&self) -> Result<TimelineFence, String> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| "Timeline mutex poisoned")?;
        Ok(TimelineFence {
            at: timeline.anchor(),
            selection: timeline.selection(),
        })
    }

    /// One selected Timeline event with verified binary references, shared by GUI/MCP.
    pub fn attach_file(
        &self,
        character: CharacterId,
        text: String,
        source: &std::path::Path,
        fence: TimelineFence,
    ) -> Result<crate::identity::EventId, String> {
        let prepared = self.prepare_attachment(
            super::ChatRoster::single(character),
            text,
            AttachmentSource::File(source.to_owned()),
            fence,
        )?;
        self.commit_attachment(prepared).map(|(id, _)| id)
    }

    pub(crate) fn submit_single_attachment(
        &self,
        character: CharacterId,
        prepared: PreparedAttachment,
    ) -> Result<(crate::identity::EventId, Option<RequestHandle>), String> {
        if let Some(kind) = prepared.capture_kind {
            self.check_capture_allowed(kind)?;
        }
        if !prepared.visual {
            return self
                .commit_attachment(prepared)
                .map(|(event, _)| (event, None));
        }
        let event = prepared.message.id;
        let reply = self
            .chat
            .reply_with_message(character, prepared.message, prepared.fence)
            .map_err(|error| error.to_string())?;
        Ok((event, Some(reply)))
    }

    pub(crate) fn commit_attachment(
        &self,
        prepared: PreparedAttachment,
    ) -> Result<(crate::identity::EventId, TimelineFence), String> {
        if let Some(kind) = prepared.capture_kind {
            self.check_capture_allowed(kind)?;
        }
        let PreparedAttachment { message, fence, .. } = prepared;
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| "Timeline mutex poisoned")?;
        if timeline.anchor() != fence.at || timeline.selection() != fence.selection {
            return Err("Timeline selection changed before attachment commit".into());
        }
        let fact = timeline
            .publish_conversation_message(fence.selection, message)
            .map_err(|e| e.to_string())?;
        Ok((
            fact.draft.id,
            TimelineFence {
                at: timeline.anchor(),
                selection: timeline.selection(),
            },
        ))
    }

    pub(crate) fn publish_group_input(
        &self,
        roster: super::ChatRoster,
        text: String,
    ) -> Result<(crate::identity::EventId, TimelineFence), String> {
        use crate::{
            request::UserInput,
            timeline::conversation::{ConversationMessage, ConversationSpeaker},
        };
        let input = UserInput::new(text).map_err(|e| e.to_string())?;
        let mut message = ConversationMessage::new(
            input.event_id().0.to_string(),
            ConversationSpeaker::Player,
            serde_json::json!(input.text().as_ref()),
            roster.members(),
        );
        message.id = input.event_id();
        message.audience = roster.audience(ConversationSpeaker::Player);
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| "Timeline mutex poisoned")?;
        let selection = timeline.selection();
        let fact = timeline
            .publish_conversation_message(selection, message)
            .map_err(|e| e.to_string())?;
        Ok((
            fact.draft.id,
            TimelineFence {
                at: timeline.anchor(),
                selection,
            },
        ))
    }

    pub(super) fn reply_to_group_input(
        &self,
        speaker: CharacterId,
        input: crate::identity::EventId,
        roster: super::ChatRoster,
        timeline: TimelineSelection,
    ) -> Result<RequestHandle, String> {
        let fence = self.current_fence()?;
        if fence.selection != timeline {
            return Err("Timeline selection changed during group turn".into());
        }
        self.chat
            .reply_in_group(speaker, input, roster, fence)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn group_retry_plan(
        &self,
        turn: &super::GroupTurn,
    ) -> Result<(TimelineFence, Vec<CharacterId>), String> {
        use crate::timeline::domain::{CausalRelation, EventKind};
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| "Timeline mutex poisoned")?;
        let fence = TimelineFence {
            at: timeline.anchor(),
            selection: timeline.selection(),
        };
        if fence.selection != turn.timeline {
            return Err("Timeline selection changed before group retry".into());
        }
        let facts = timeline.read_prefix(fence.at).map_err(|e| e.to_string())?;
        let messages = crate::timeline::domain::launcher_messages(&facts);
        if !messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::User && m.speaker.as_deref() == Some("player"))
            .is_some_and(|m| m.event_id == turn.input && turn.scope.roster.matches_message(m))
        {
            return Err("Group input is no longer the latest player message".into());
        }
        let answered: std::collections::BTreeSet<_> = facts
            .iter()
            .filter(|fact| {
                fact.draft.kind == EventKind::CharacterMessage
                    && fact.draft.payload.get("request_id").is_some()
                    && fact.draft.links.iter().any(|link| {
                        link.relation == CausalRelation::ReplyTo && link.event_id == turn.input
                    })
            })
            .filter_map(|fact| fact.draft.actor.as_deref().and_then(CharacterId::parse))
            .collect();
        let remaining: Vec<_> = turn
            .scope
            .roster
            .members()
            .filter(|id| !answered.contains(id))
            .collect();
        if remaining.is_empty() {
            return Err("All participants already answered".into());
        }
        Ok((fence, remaining))
    }

    fn launcher_history_at(
        &self,
        at: ContextAnchor,
    ) -> Result<Arc<LauncherHistory>, ConversationError> {
        let mut cache = self
            .launcher_history
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        if let Some(history) = cache.cached(at) {
            return Ok(history);
        }
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        Ok(cache.read(&timeline, at)?)
    }

    fn capture_fence(&self) -> Result<TimelineFence, ConversationError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        Ok(TimelineFence {
            at: timeline.anchor(),
            selection: timeline.selection(),
        })
    }

    async fn scoped_history_at(
        &self,
        scope: super::ChatScope,
        fence: TimelineFence,
    ) -> Result<Arc<ScopedHistory>, ConversationError> {
        // Serialize misses; never hold the synchronous Timeline lock across a character RPC.
        let mut cache = self.scoped_history.lock().await;
        if let Some(history) = cache
            .projection
            .as_ref()
            .filter(|h| h.fence == fence && h.scope == scope)
        {
            return Ok(Arc::clone(history));
        }
        let view = self
            .characters
            .conversation_view(scope.selection.character, fence.at)
            .await?;
        let history = self.launcher_history_at(fence.at)?;
        let (actionable_messages, last_group_input) = if scope.roster.is_group() {
            if let Some(roster_history) = history.roster(scope.roster) {
                let mut inputs = Vec::with_capacity(scope.roster.len() + 1);
                inputs.push(roster_history.events.clone());
                for member in scope.roster.members() {
                    inputs.push(if member == scope.selection.character {
                        view.visible_messages.clone()
                    } else {
                        self.characters
                            .conversation_view(member, fence.at)
                            .await?
                            .visible_messages
                    });
                }
                (
                    GroupEligibility::reconcile(&mut cache.group, scope.roster, inputs),
                    roster_history.last_input,
                )
            } else {
                cache.group = None;
                (EventSet::new(), None)
            }
        } else {
            cache.group = None;
            (view.visible_messages, None)
        };
        let latest_usage = self.latest_visible_usage(history.messages.iter().map(Arc::as_ref));
        let projection = Arc::new(ScopedHistory {
            fence,
            scope,
            history,
            state: view.state,
            actionable_messages: Arc::new(actionable_messages),
            last_group_input,
            latest_usage,
        });
        cache.projection = Some(Arc::clone(&projection));
        Ok(projection)
    }

    /// Launcher chronology is independent of the selected model's subjective context.
    /// Request ticks do not acquire a CharacterView or clone history at the same fence/scope.
    pub async fn snapshot_scope(
        &self,
        scope: super::ChatScope,
        turn: Option<super::GroupTurn>,
    ) -> Result<ConversationSnapshot, ConversationError> {
        let requests = self.chat.snapshot();
        let fence = self.capture_fence()?;
        let projection = self.scoped_history_at(scope, fence).await?;
        let character = scope.selection.character;
        let SnapshotMetadata {
            settings,
            preset,
            preset_name,
            model,
        } = self.snapshot_metadata(character)?;
        let group = scope.roster.is_group().then(|| GroupConversation {
            roster: scope.roster,
            turn: turn.filter(|turn| {
                turn.scope == scope
                    && turn.timeline == fence.selection
                    && Some(turn.input) == projection.last_group_input
            }),
        });
        let (read_only, hardcore) = self.history_access_at(fence)?;
        Ok(ConversationSnapshot {
            group,
            read_only,
            hardcore,
            character,
            at: fence.at,
            selection: fence.selection,
            state: projection.state.clone(),
            messages: Arc::clone(&projection.history.messages),
            actionable_messages: Arc::clone(&projection.actionable_messages),
            participants: Arc::clone(&projection.history.participants),
            accepted_replies: Arc::clone(&projection.history.accepted_replies),
            latest_usage: projection.latest_usage.clone(),
            requests,
            settings,
            preset,
            preset_name,
            preset_setup_required: preset.is_none()
                || (model.is_err() && !self.presets.has_configured()),
            model,
        })
    }

    pub async fn reply_text_when_ready(
        self,
        selection: TimelineSelection,
        event: crate::timeline::EventId,
        request: RequestId,
        compact: bool,
    ) -> Option<String> {
        // The message can be visible during speech synthesis, before the trace is complete.
        self.chat.wait_for_reply_trace(request).await;
        tokio::task::spawn_blocking(move || {
            self.archived_reply_text(selection, event, request, compact)
        })
        .await
        .ok()
        .flatten()
    }

    pub fn archived_reply_text(
        &self,
        selection: TimelineSelection,
        event: crate::timeline::EventId,
        request: RequestId,
        compact: bool,
    ) -> Option<String> {
        let fence = self.capture_fence().ok()?;
        if fence.selection != selection {
            return None;
        }
        let history = self.launcher_history_at(fence.at).ok()?;
        let message = history
            .messages
            .iter()
            .rev()
            .find(|m| m.event_id == event)?;
        if message.role != MessageRole::Assistant || message.diagnostic_request() != Some(request) {
            return None;
        }
        let owner = CharacterId::parse(message.speaker.as_deref()?)?;
        let text = self.chat.archived_reply_text(request, owner, compact)?;
        self.require_history_fence(fence).ok()?;
        Some(text)
    }

    /// One completed failure retained in memory. An absent trace is never resolved via history or archive.
    pub fn failed_request_diagnostic_view(
        &self,
        character: CharacterId,
        fence: TimelineFence,
        request: RequestId,
        http_status: u16,
        link: Option<&crate::game_link::GameLinkHandle>,
    ) -> Option<crate::request::DiagnosticView> {
        use crate::request::{RequestSource, TurnIntent};

        let trace = self.chat.trace(request)?;
        if !trace.matches_http_failure(request, http_status)
            || trace.metadata.character_id != character
        {
            return None;
        }
        let current = self
            .timeline
            .lock()
            .ok()?
            .current_primary_turn(character)
            .ok()?;
        if current.selection != fence.selection
            || current.context_head != fence.at.through
            || current.selection.branch_id.0 != fence.at.branch_id
            || !trace.belongs_to_turn(current)
        {
            return None;
        }
        let context = trace.context_summary.as_ref()?;
        let allowed = match trace.metadata.source {
            RequestSource::Presenter => {
                context.hardcore.is_none() && !self.read_only_at(fence).ok()?
            }
            RequestSource::Game(session) if !session.is_nil() => {
                let hardcore = match context.hardcore.as_ref() {
                    Some(scope) if scope.actor_instance_id.truncated => return None,
                    Some(scope) => Some((scope.actor_instance_id.text.as_str(), scope.epoch)),
                    None => None,
                };
                link?.owns_failed_unity_request(session, request, current, hardcore)
            }
            _ => false,
        };
        if !allowed {
            return None;
        }
        if let TurnIntent::Reply(event) = trace.metadata.intent
            && !self
                .launcher_history_at(fence.at)
                .ok()?
                .messages
                .iter()
                .any(|m| m.event_id == event)
        {
            return None;
        }
        self.require_history_fence(fence).ok()?;
        trace.journal_failure_view(request, http_status, fence)
    }

    pub fn current_diagnostic_view(
        &self,
        character: CharacterId,
    ) -> Option<crate::request::DiagnosticView> {
        let fence = self.capture_fence().ok()?;
        let view = self.chat.latest_diagnostic_view(character)?;
        let context = view.context.as_ref()?;
        let current = self
            .timeline
            .lock()
            .ok()?
            .current_primary_turn(character)
            .ok()?;
        if view.request.character != character
            || current.selection != fence.selection
            || current.context_head != fence.at.through
            || context.owner != Some(current.owner)
            || context.through < current.context_epoch
            || context.branch_id != fence.at.branch_id
            || context.through > fence.at.through
        {
            return None;
        }
        // Hiding messages changes the visible projection without advancing the context epoch.
        use crate::request::{DiagnosticOutcome, TurnIntent};
        let input = match view.request.intent {
            TurnIntent::Reply(event) => Some(event),
            TurnIntent::React(_) | TurnIntent::Initiate => None,
        };
        let (accepted, event_id) = match &view.outcome {
            Some(DiagnosticOutcome::Success { event_id }) => (true, Some(*event_id)),
            Some(DiagnosticOutcome::PartialError { .. }) => (true, None),
            Some(DiagnosticOutcome::AcceptedElsewhere { .. }) => return None,
            _ => (false, None),
        };
        if input.is_some() || accepted {
            let history = self.launcher_history_at(fence.at).ok()?;
            if let Some(event) = input
                && !history
                    .messages
                    .iter()
                    .rev()
                    .any(|message| message.event_id == event)
            {
                return None;
            }
            if accepted
                && !history.messages.iter().rev().any(|message| {
                    message.role == MessageRole::Assistant
                        && event_id.is_none_or(|id| id == message.event_id.0)
                        && message.speaker.as_deref() == Some(character.as_str())
                        && message.diagnostic_request() == Some(RequestId(view.request.id))
                })
            {
                return None;
            }
            self.require_history_fence(fence).ok()?;
        }
        Some(view)
    }

    fn latest_visible_usage<'a>(
        &self,
        messages: impl DoubleEndedIterator<Item = &'a ProjectedMessage>,
    ) -> Option<crate::request::UsageTrace> {
        let id = messages
            .rev()
            .filter(|message| message.role == MessageRole::Assistant)
            .find_map(ProjectedMessage::diagnostic_request)?;
        self.chat.diagnostic_view(id).map(|view| view.usage)
    }

    pub fn characters(&self) -> &'static [CharacterId] {
        self.characters.available()
    }

    pub fn reply(
        &self,
        character: CharacterId,
        text: String,
    ) -> Result<RequestHandle, PresenterError> {
        self.chat.reply(character, text)
    }

    /// Re-admits the original player EventId without appending another user message.
    /// The immutable view is checked before admission and the same exact branch,
    /// generation, and head are asserted again inside the admission lock.
    pub async fn retry_failed(
        &self,
        character: CharacterId,
        source: RequestId,
    ) -> Result<RequestHandle, ConversationError> {
        let event = self.chat.retry_target(character, source)?;
        let (at, selection) = {
            let timeline = self
                .timeline
                .lock()
                .map_err(|_| ConversationError::TimelineUnavailable)?;
            (timeline.anchor(), timeline.selection())
        };
        let context = self.characters.context(character, at).await?;
        if !context.view.messages().last().is_some_and(|message| {
            message.event_id == event
                && message.role == MessageRole::User
                && message.speaker.as_deref() == Some("player")
        }) {
            return Err(ConversationError::RetrySuperseded);
        }
        Ok(self
            .chat
            .retry_failed_at(character, source, TimelineFence { at, selection })?)
    }

    /// Resolve the original Reply(EventId) from an accepted Timeline receipt.
    /// Regenerate is deliberately not admitted here: downstream effects and
    /// cross-observer branch semantics require a separate atomic owner operation.
    pub async fn preview_regenerate(
        &self,
        character: CharacterId,
        accepted: crate::identity::EventId,
        expected: TimelineFence,
    ) -> Result<RegeneratePreview, ConversationError> {
        {
            let timeline = self
                .timeline
                .lock()
                .map_err(|_| ConversationError::TimelineUnavailable)?;
            if timeline.anchor() != expected.at || timeline.selection() != expected.selection {
                return Err(ConversationError::StalePreview);
            }
        }

        let captured = self.characters.context(character, expected.at).await?;
        let visible = captured.view.messages();
        let latest = visible
            .iter()
            .rev()
            .find(|message| {
                message.role == MessageRole::Assistant
                    && message.speaker.as_deref() == Some(character.as_str())
            })
            .ok_or(ConversationError::RegenerateUnavailable)?;
        if latest.event_id != accepted {
            return Err(ConversationError::RegenerateUnavailable);
        }
        let request = latest
            .request_id
            .ok_or(ConversationError::RegenerateUnavailable)?;

        let timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        if timeline.anchor() != expected.at || timeline.selection() != expected.selection {
            return Err(ConversationError::StalePreview);
        }
        let receipt = timeline
            .accepted_reply_at(character, request, expected.at)?
            .filter(|fact| fact.draft.id == accepted)
            .ok_or(ConversationError::RegenerateUnavailable)?;
        let causes = receipt
            .draft
            .links
            .iter()
            .filter(|link| link.relation == crate::timeline::domain::CausalRelation::ReplyTo)
            .map(|link| link.event_id)
            .collect::<Vec<_>>();
        let [original_input] = causes.as_slice() else {
            return Err(ConversationError::RegenerateUnavailable);
        };
        let original_input = *original_input;
        let canonical_reply_to = original_input.0.to_string();
        if receipt
            .draft
            .payload
            .get("reply_to")
            .and_then(serde_json::Value::as_str)
            != Some(canonical_reply_to.as_str())
        {
            return Err(ConversationError::RegenerateUnavailable);
        }
        let cause = timeline.reaction_cause_at(
            character,
            crate::request::TurnIntent::Reply(original_input),
            expected.at,
        )?;
        if !cause.is_some_and(|fact| {
            fact.draft.kind == crate::timeline::domain::EventKind::PlayerMessage
                && fact.draft.actor.as_deref() == Some("player")
        }) {
            return Err(ConversationError::RegenerateUnavailable);
        }
        if !visible.iter().any(|message| {
            message.event_id == original_input
                && message.role == MessageRole::User
                && message.speaker.as_deref() == Some("player")
                && message.sequence < receipt.sequence
        }) {
            return Err(ConversationError::RegenerateUnavailable);
        }
        Ok(RegeneratePreview {
            character,
            accepted_message: accepted,
            accepted_request: request,
            original_input,
            at: expected.at,
            selection: expected.selection,
            visible_downstream: visible
                .iter()
                .filter(|message| message.sequence > receipt.sequence)
                .count(),
        })
    }

    pub fn cancel(&self, request: RequestId) -> Result<CancelResult, PresenterError> {
        self.chat.cancel(request)
    }

    pub fn set_volume(&self, value: Volume) -> Result<(), SettingsError> {
        self.volume.set(value)
    }

    pub fn observe_requests(&self) -> watch::Receiver<Arc<ChatModel>> {
        self.chat.observe()
    }

    pub fn observe_settings(
        &self,
    ) -> Result<watch::Receiver<Arc<SettingsSnapshot>>, SettingsError> {
        self.settings.observe()
    }

    pub fn observe_presets(&self) -> watch::Receiver<Arc<PresetCatalogSnapshot>> {
        self.presets.observe()
    }

    pub fn observe_timeline_commits(&self) -> Result<watch::Receiver<()>, ConversationError> {
        Ok(self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?
            .observe_commits())
    }

    pub fn observe_selection(
        &self,
    ) -> Result<watch::Receiver<TimelineSelection>, ConversationError> {
        Ok(self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?
            .observe_selection())
    }

    /// Group mutations change the presentation for all current participants in one guarded fact.
    /// A context reset is a personal memory operation, not a group message action.
    pub async fn preview_scope_change(
        &self,
        scope: super::ChatScope,
        fence: TimelineFence,
        operation: ConversationChange,
    ) -> Result<ConversationChangePreview, ConversationError> {
        if !scope.roster.is_group() {
            return self
                .preview_history_change(scope.selection.character, fence, operation)
                .await;
        }
        self.require_history_fence(fence)?;
        if self.read_only_at(fence)? {
            return Err(crate::timeline::domain::TimelineError::Invalid(
                "game history is read-only",
            )
            .into());
        }
        let projection = self.scoped_history_at(scope, fence).await?;
        let history = &projection.history;
        let eligible = &projection.actionable_messages;
        let targets = match &operation {
            ConversationChange::HideMessage(id) if eligible.contains(id) => vec![*id],
            ConversationChange::ReviseMessage(id, text) if eligible.contains(id) => {
                let valid = history.messages.iter().any(|m| {
                    m.event_id == *id
                        && m.role == MessageRole::User
                        && m.speaker.as_deref() == Some("player")
                        && m.fields
                            .get("content")
                            .is_some_and(serde_json::Value::is_string)
                });
                if text.trim().is_empty() || !valid {
                    return Err(ConversationError::InvalidMessageEdit);
                }
                vec![*id]
            }
            ConversationChange::ClearMessages => history
                .messages
                .iter()
                .filter(|m| eligible.contains(&m.event_id))
                .map(|m| m.event_id)
                .collect(),
            _ => return Err(ConversationError::MessageNotVisible),
        };
        self.require_history_fence(fence)?;
        Ok(ConversationChangePreview {
            character: scope.selection.character,
            at: fence.at,
            selection: fence.selection,
            operation,
            targets,
            observers: scope.roster,
        })
    }

    /// Settings mutations must be reviewed against the displayed page, not a newer head.
    pub async fn preview_history_change(
        &self,
        character: CharacterId,
        fence: TimelineFence,
        operation: ConversationChange,
    ) -> Result<ConversationChangePreview, ConversationError> {
        let preview = self.preview_change(character, operation).await?;
        if preview.timeline_fence() != fence {
            return Err(ConversationError::StalePreview);
        }
        self.require_history_fence(fence)?;
        Ok(preview)
    }

    pub async fn inspect_character_events(
        &self,
        character: CharacterId,
        requested: Option<crate::timeline::domain::inspection::EventTarget>,
    ) -> Result<super::character_inspector::InspectorSnapshot, ConversationError> {
        let timeline = Arc::clone(&self.timeline);
        let fence = self
            .current_fence()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        let result = tokio::task::spawn_blocking(move || {
            let inspection = {
                let timeline = timeline
                    .lock()
                    .map_err(|_| ConversationError::TimelineUnavailable)?;
                if timeline.selection() != fence.selection {
                    return Err(ConversationError::StalePreview);
                }
                timeline.inspect_events(character, requested)?
            };
            Ok(super::character_inspector::InspectorSnapshot::event_log(
                inspection, fence,
            ))
        })
        .await
        .map_err(|_| ConversationError::TimelineUnavailable)??;
        self.require_history_fence(fence)?;
        Ok(result)
    }

    /// One character-scoped inspection snapshot, independent of the selected chat.
    pub async fn inspect_character_data(
        &self,
        character: CharacterId,
    ) -> Result<super::character_inspector::InspectorSnapshot, ConversationError> {
        let fence = {
            let timeline = self
                .timeline
                .lock()
                .map_err(|_| ConversationError::TimelineUnavailable)?;
            TimelineFence {
                at: timeline.anchor(),
                selection: timeline.selection(),
            }
        };
        let variables = self.characters.get(character)?.user_variables().await?;
        if variables.anchor() != fence.at {
            return Err(ConversationError::StalePreview);
        }
        let captured = self.characters.context(character, fence.at).await?;
        let messages = captured.view.messages();
        let cache = self
            .knowledge
            .upgrade()
            .ok_or_else(|| "application is unavailable".to_owned())
            .and_then(|knowledge| {
                knowledge
                    .preview_cache()
                    .ok_or_else(|| "semantic embedding cache is not configured".to_owned())
            });
        let mut result =
            super::character_inspector::InspectorSnapshot::new(variables, fence, &messages, cache);
        result.can_edit_captions = !self.history_access_at(fence)?.0;
        self.require_history_fence(fence)?;
        Ok(result)
    }

    pub async fn set_character_image_caption(
        &self,
        character: CharacterId,
        fence: TimelineFence,
        image: super::character_inspector::ImageId,
        manual: Option<&str>,
    ) -> Result<(), String> {
        self.require_history_fence(fence)
            .map_err(|e| e.to_string())?;
        let captured = self
            .characters
            .context(character, fence.at)
            .await
            .map_err(|e| e.to_string())?;
        let message = captured
            .view
            .message_by_event(image.event)
            .ok_or("Image no longer visible")?;
        let action = super::character_inspector::caption_revision(message, image, manual)?;
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable.to_string())?;
        if timeline.anchor() != fence.at || timeline.selection() != fence.selection {
            return Err(ConversationError::StalePreview.to_string());
        }
        timeline
            .change_message_for(
                fence.selection,
                [character],
                crate::identity::EventId(uuid::Uuid::new_v4()),
                action,
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Only read an image visible to the inspected character at the displayed prefix.
    pub async fn read_character_image(
        &self,
        character: CharacterId,
        fence: TimelineFence,
        image: super::character_inspector::ImageId,
    ) -> Result<Vec<u8>, String> {
        self.require_history_fence(fence)
            .map_err(|e| e.to_string())?;
        let captured = self
            .characters
            .context(character, fence.at)
            .await
            .map_err(|e| e.to_string())?;
        self.read_inspected_image(
            fence,
            ImageProjection::Character(captured.view.messages()),
            image.event,
            image.part,
        )
        .await
    }

    /// Read a specific attachment in the launcher projection, at the exact displayed prefix.
    /// This privileged presenter API is not the character-visible asset read used by generation.
    pub async fn read_launcher_message_image(
        &self,
        fence: TimelineFence,
        event: crate::identity::EventId,
        part: usize,
    ) -> Result<Vec<u8>, String> {
        self.require_history_fence(fence)
            .map_err(|e| e.to_string())?;
        let history = self
            .launcher_history_at(fence.at)
            .map_err(|e| e.to_string())?;
        self.read_inspected_image(fence, ImageProjection::Launcher(history), event, part)
            .await
    }

    async fn read_inspected_image(
        &self,
        fence: TimelineFence,
        messages: ImageProjection,
        event: crate::identity::EventId,
        part: usize,
    ) -> Result<Vec<u8>, String> {
        use crate::timeline::domain::{TimelineMessagePart, parse_message_content};
        let reference = messages
            .message(event)
            .and_then(|message| {
                message
                    .fields
                    .get("content")
                    .and_then(|content| parse_message_content(content).ok())
            })
            .and_then(|parts| parts.into_iter().nth(part))
            .and_then(|part| match part {
                TimelineMessagePart::Image { asset } => Some(asset),
                _ => None,
            })
            .ok_or("Image is not visible in the selected history")?;
        if reference.size > 16 * 1024 * 1024
            || !matches!(
                reference.media_type.as_str(),
                "image/jpeg" | "image/png" | "image/webp" | "image/gif"
            )
        {
            return Err("Unsupported image preview type or image exceeds 16 MiB".into());
        }
        let assets = self
            .assets
            .clone()
            .ok_or("Timeline asset owner is unavailable")?;
        let bytes = tokio::task::spawn_blocking(move || {
            let message = messages
                .message(event)
                .ok_or(crate::timeline::storage::assets::TimelineAssetError::NotVisible)?;
            assets.read_projected(std::slice::from_ref(message), event, &reference)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        self.require_history_fence(fence)
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    fn require_history_fence(&self, fence: TimelineFence) -> Result<(), ConversationError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        if timeline.anchor() != fence.at || timeline.selection() != fence.selection {
            return Err(ConversationError::StalePreview);
        }
        Ok(())
    }

    /// A bounded, read-only text projection, deliberately not a restorable SessionArchive.
    pub async fn export_visible_history(
        &self,
        character: CharacterId,
        fence: TimelineFence,
    ) -> Result<Vec<u8>, ConversationError> {
        self.require_history_fence(fence)?;
        let captured = self.characters.context(character, fence.at).await?;
        if captured.view.count() > 10_000 {
            return Err(ConversationError::HistoryExportLimit);
        }
        let mut bytes = serde_json::to_vec(&serde_json::json!({
            "format":"neuromita-visible-history-text", "version":1, "character":character,
            "anchor":fence.at, "selection_generation":fence.selection.generation,
        }))?;
        bytes.pop();
        bytes.extend_from_slice(b",\"messages\":[");
        for (index, m) in captured.view.messages().iter().enumerate() {
            let role = match m.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::System => "system",
            };
            if m.content.len() > 8 * 1024 * 1024 {
                return Err(ConversationError::HistoryExportLimit);
            }
            let record = serde_json::to_vec(
                &serde_json::json!({"event_id":m.event_id,"sequence":m.sequence,"learned_at":m.learned_at,"role":role,"speaker":m.speaker,"content":m.content}),
            )?;
            if bytes.len().saturating_add(record.len()).saturating_add(5) > 8 * 1024 * 1024 {
                return Err(ConversationError::HistoryExportLimit);
            }
            if index > 0 {
                bytes.push(b',');
            }
            bytes.extend(record);
        }
        bytes.extend_from_slice(b"]}\n");
        self.require_history_fence(fence)?;
        Ok(bytes)
    }

    /// Settings history is independent of the selected chat character. A first
    /// page captures the current Timeline fence; subsequent pages retain it.
    pub async fn character_history_page(
        &self,
        character: CharacterId,
        fence: Option<(ContextAnchor, TimelineSelection)>,
        offset: usize,
    ) -> Result<ConversationHistoryPage, ConversationError> {
        let (at, selection) = match fence {
            Some(fence) => fence,
            None => {
                let timeline = self
                    .timeline
                    .lock()
                    .map_err(|_| ConversationError::TimelineUnavailable)?;
                (timeline.anchor(), timeline.selection())
            }
        };
        self.history_page(character, at, selection, offset).await
    }

    /// Reads at most 200 older visible messages from one immutable Timeline prefix.
    /// Both the branch head and its selection generation must match at both ends
    /// of the asynchronous capture; a stale page is never silently rebased.
    pub async fn history_page(
        &self,
        character: CharacterId,
        at: ContextAnchor,
        expected: TimelineSelection,
        offset: usize,
    ) -> Result<ConversationHistoryPage, ConversationError> {
        {
            let timeline = self
                .timeline
                .lock()
                .map_err(|_| ConversationError::TimelineUnavailable)?;
            if timeline.anchor() != at || timeline.selection() != expected {
                return Err(ConversationError::StalePreview);
            }
        }
        let captured = self.characters.context(character, at).await?;
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        if timeline.anchor() != at || timeline.selection() != expected {
            return Err(ConversationError::StalePreview);
        }
        let total = captured.view.count();
        Ok(ConversationHistoryPage {
            character,
            at,
            selection: expected,
            offset,
            total,
            messages: captured.view.message_page(200, offset),
        })
    }

    pub(crate) fn require_configured_preset(&self) -> Result<(), String> {
        self.presets
            .has_configured()
            .then_some(())
            .ok_or_else(|| crate::request::SubmitError::PresetUnavailable.to_string())
    }

    fn snapshot_metadata(
        &self,
        character: CharacterId,
    ) -> Result<SnapshotMetadata, ConversationError> {
        let settings = self.settings.snapshot_all()?;
        let (preset, _, resolved) = self.presets.assigned_model(character, None);
        let model = resolved
            .and_then(|model| model.ok_or(PresetCatalogError::NoSelection))
            .map(|resolved| resolved.template().model().to_owned());
        let preset_name = preset.and_then(|id| {
            self.presets
                .observe()
                .borrow()
                .entries
                .get(&id)
                .map(|record| record.name.clone())
        });
        Ok(SnapshotMetadata {
            settings,
            preset,
            preset_name,
            model,
        })
    }

    fn read_only_at(&self, fence: TimelineFence) -> Result<bool, ConversationError> {
        Ok(self.history_access_at(fence)?.0)
    }

    fn history_access_at(&self, fence: TimelineFence) -> Result<(bool, bool), ConversationError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| ConversationError::TimelineUnavailable)?;
        if timeline.selection() != fence.selection {
            return Err(ConversationError::StalePreview);
        }
        let read_only = timeline.assert_sandbox_write().is_err();
        Ok((read_only, read_only && timeline.hardcore_selected()?))
    }

    /// Project the saved game without activating it.
    pub fn saved_hardcore(&self, character: CharacterId) -> Result<ConversationSnapshot, String> {
        let saved = self
            .timeline
            .lock()
            .map_err(|_| "Timeline unavailable")?
            .hardcore_view()
            .map_err(|error| error.to_string())?
            .ok_or("no_hardcore_history")?;
        let at = saved.anchor();
        let selection = saved.selection();
        let state = saved.inspect_context_at(character, at)?.state;
        let history = LauncherHistoryCache::default()
            .read(&saved, at)
            .map_err(|error| error.to_string())?;
        let SnapshotMetadata {
            settings,
            preset,
            preset_name,
            model,
        } = self
            .snapshot_metadata(character)
            .map_err(|error| error.to_string())?;
        Ok(ConversationSnapshot {
            group: None,
            read_only: true,
            hardcore: true,
            character,
            at,
            selection,
            state,
            messages: Arc::clone(&history.messages),
            actionable_messages: Default::default(),
            participants: Arc::clone(&history.participants),
            accepted_replies: Arc::clone(&history.accepted_replies),
            latest_usage: self.latest_visible_usage(history.messages.iter().map(Arc::as_ref)),
            requests: self.chat.snapshot(),
            settings,
            preset,
            preset_name,
            preset_setup_required: false,
            model,
        })
    }

    /// Returns a fixed-prefix character view and independent request observations.
    /// A terminal request alone does not prove membership in the selected branch.
    pub async fn snapshot(
        &self,
        character: CharacterId,
    ) -> Result<ConversationSnapshot, ConversationError> {
        let requests = self.chat.snapshot();
        let fence = self.capture_fence()?;
        let view = self.characters.context(character, fence.at).await?;
        let SnapshotMetadata {
            settings,
            preset,
            preset_name,
            model,
        } = self.snapshot_metadata(character)?;
        let messages = view.view.messages();
        let actionable_messages = messages.iter().map(|m| m.event_id).collect();
        let latest_usage = self.latest_visible_usage(messages.iter());
        let (read_only, hardcore) = self.history_access_at(fence)?;
        Ok(ConversationSnapshot {
            group: None,
            read_only,
            hardcore,
            character,
            at: fence.at,
            selection: fence.selection,
            state: view.state,
            messages: Arc::new(messages.into_iter().map(Arc::new).collect()),
            actionable_messages: Arc::new(actionable_messages),
            participants: Default::default(),
            accepted_replies: Arc::new(view.accepted_replies.into_iter().collect()),
            latest_usage,
            requests,
            settings,
            preset,
            preset_name,
            preset_setup_required: preset.is_none()
                || (model.is_err() && !self.presets.has_configured()),
            model,
        })
    }
}

#[cfg(all(test, feature = "sqlite-system"))]
mod capture_tests {
    use super::*;
    use crate::{
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        generation::{GenerationProvider, ResponseGenerator, gemini::GeminiProvider},
        timeline::domain::parse_message_content,
    };

    #[tokio::test]
    async fn manual_caption_preserves_original_and_rejects_foreign_or_stale_writes() {
        use crate::presentation::character_inspector::InspectorKind;
        use crate::timeline::{domain::ImageDescriptionTarget, message_actions::MessageAction};
        let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
        let directory =
            std::env::temp_dir().join(format!("neuromita-attachment-{}", uuid::Uuid::new_v4()));
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
        let limit = std::num::NonZeroUsize::new(8).unwrap();
        let config = ApplicationConfig::persistent_unconfigured(
            ResponseGenerator::new([provider]).unwrap(),
            RuntimeLimits {
                request_queue: limit,
                discovery_buffer: limit,
                character_commands: limit,
                presenter_updates: limit,
                retained_finished: limit,
            },
            "127.0.0.1:0".parse().unwrap(),
            &directory,
        )
        .unwrap();
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let presenter = &app.presenter().conversation;
        let character = CharacterId::Kind;
        let path = directory.join("fixture.png");
        let bytes = include_bytes!("../../assets/avatars/kind.png");
        std::fs::write(&path, bytes).unwrap();
        let event = presenter
            .attach_file_async(
                character,
                "drawing".into(),
                path,
                presenter.current_fence().unwrap(),
            )
            .await
            .unwrap();
        let fence = presenter.current_fence().unwrap();
        let context = presenter
            .characters
            .context(character, fence.at)
            .await
            .unwrap();
        let target =
            ImageDescriptionTarget::capture(context.view.message_by_event(event).unwrap()).unwrap();
        presenter
            .timeline
            .lock()
            .unwrap()
            .change_message_for(
                fence.selection,
                [character],
                crate::identity::EventId::new(),
                MessageAction::Revise {
                    target: event,
                    changes: target.revision("original".into()),
                },
            )
            .unwrap();
        let before = presenter.inspect_character_data(character).await.unwrap();
        let events = presenter
            .inspect_character_events(character, None)
            .await
            .unwrap();
        let log = events.rows(InspectorKind::Events);
        assert!(
            log.iter()
                .any(|row| row.record["event"] == serde_json::json!(event))
        );
        assert!(
            log.windows(2)
                .all(|pair| pair[0].record["sequence"].as_u64()
                    < pair[1].record["sequence"].as_u64())
        );
        let report = events
            .export(InspectorKind::Events, &Default::default())
            .unwrap();
        let report = String::from_utf8(report).unwrap();
        assert!(
            !report.contains("fixture.png")
                && !report.contains("drawing")
                && !report.contains("original")
        );
        let other = presenter
            .inspect_character_events(CharacterId::Crazy, None)
            .await
            .unwrap();
        assert!(
            !other
                .rows(InspectorKind::Events)
                .iter()
                .any(|row| row.record["event"] == serde_json::json!(event))
        );
        assert_eq!(before.fence, presenter.current_fence().unwrap());
        let row = &before.rows(InspectorKind::Images)[0];
        let image = row.image.unwrap();
        assert_eq!(row.record["image_description"], "original");
        assert!(
            presenter
                .set_character_image_caption(
                    CharacterId::Crazy,
                    before.fence,
                    image,
                    Some("foreign")
                )
                .await
                .is_err()
        );
        assert!(
            presenter
                .set_character_image_caption(character, before.fence, image, Some(" "))
                .await
                .is_err()
        );
        assert!(
            presenter
                .set_character_image_caption(
                    character,
                    before.fence,
                    image,
                    Some(&"x".repeat(2049))
                )
                .await
                .is_err()
        );
        let mut wrong = image;
        wrong.part = usize::MAX;
        assert!(
            presenter
                .set_character_image_caption(character, before.fence, wrong, Some("wrong"))
                .await
                .is_err()
        );
        presenter
            .set_character_image_caption(character, before.fence, image, Some(" corrected "))
            .await
            .unwrap();
        assert!(
            presenter
                .set_character_image_caption(character, before.fence, image, None)
                .await
                .is_err()
        );
        let edited = presenter.inspect_character_data(character).await.unwrap();
        assert_eq!(
            edited.rows(InspectorKind::Images)[0].record["image_description"],
            "corrected"
        );
        let context = presenter
            .characters
            .context(character, edited.fence.at)
            .await
            .unwrap();
        assert_eq!(
            context
                .view
                .message_by_event(event)
                .unwrap()
                .image_description()
                .as_deref(),
            Some("corrected")
        );
        presenter
            .set_character_image_caption(character, edited.fence, image, None)
            .await
            .unwrap();
        let restored = presenter.inspect_character_data(character).await.unwrap();
        assert_eq!(
            restored.rows(InspectorKind::Images)[0].record["image_description"],
            "original"
        );
        assert_eq!(
            presenter
                .read_character_image(character, restored.fence, image)
                .await
                .unwrap()
                .as_slice(),
            bytes
        );
        app.shutdown().await.unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn staged_attachment_is_bounded_and_stale_commit_does_not_publish() {
        let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
        let directory =
            std::env::temp_dir().join(format!("neuromita-attachment-{}", uuid::Uuid::new_v4()));
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
        let limit = std::num::NonZeroUsize::new(8).unwrap();
        let config = ApplicationConfig::persistent_unconfigured(
            ResponseGenerator::new([provider]).unwrap(),
            RuntimeLimits {
                request_queue: limit,
                discovery_buffer: limit,
                character_commands: limit,
                presenter_updates: limit,
                retained_finished: limit,
            },
            "127.0.0.1:0".parse().unwrap(),
            &directory,
        )
        .unwrap();
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let presenter = &app.presenter().conversation;
        let path = directory.join("fixture.txt");
        std::fs::write(&path, "test attachment").unwrap();
        let roster = super::super::ChatRoster::single(CharacterId::Crazy);
        let fence = presenter.current_fence().unwrap();
        let slot = presenter
            .attachment_slot
            .clone()
            .try_acquire_owned()
            .unwrap();
        assert!(
            presenter
                .prepare_attachment_async(
                    roster,
                    "blocked".into(),
                    AttachmentSource::File(path.clone()),
                    fence
                )
                .await
                .is_err()
        );
        drop(slot);
        let staged = presenter
            .prepare_attachment_async(
                roster,
                "stale".into(),
                AttachmentSource::File(path.clone()),
                fence,
            )
            .await
            .unwrap();
        assert_eq!(presenter.current_fence().unwrap(), fence);
        assert!(
            presenter
                .snapshot(CharacterId::Crazy)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        let first = presenter
            .attach_file_async(CharacterId::Crazy, "admitted".into(), path, fence)
            .await
            .unwrap();
        assert!(presenter.commit_attachment(staged).is_err());
        let snapshot = presenter.snapshot(CharacterId::Crazy).await.unwrap();
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.messages[0].event_id, first);
        app.shutdown().await.unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg in PATH"]
    async fn synthetic_capture_stages_frames_then_commits_one_visible_message() {
        let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
        let directory =
            std::env::temp_dir().join(format!("neuromita-capture-{}", uuid::Uuid::new_v4()));
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
        let limit = std::num::NonZeroUsize::new(8).unwrap();
        let mut config = ApplicationConfig::persistent_unconfigured(
            ResponseGenerator::new([provider]).unwrap(),
            RuntimeLimits {
                request_queue: limit,
                discovery_buffer: limit,
                character_commands: limit,
                presenter_updates: limit,
                retained_finished: limit,
            },
            "127.0.0.1:0".parse().unwrap(),
            &directory,
        )
        .unwrap();
        config.video_capture = Some(VideoCapture::test_ffmpeg());
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let presenter = &app.presenter().conversation;
        let stop = CancellationToken::new();
        let before = presenter.current_fence().unwrap();
        let preview = presenter
            .prepare_capture(CharacterId::Crazy, VideoSource::Fixture, 3, &stop)
            .await
            .unwrap();
        assert_eq!(preview.frames().len(), 3);
        assert_eq!(presenter.current_fence().unwrap(), before);
        assert!(!directory.join("TimelineAssets/objects").exists());
        let event = presenter
            .commit_capture(&preview, "test frame".into())
            .unwrap();
        assert!(
            presenter
                .commit_capture(&preview, "stale frame".into())
                .is_err()
        );
        let event = presenter
            .snapshot(CharacterId::Crazy)
            .await
            .unwrap()
            .messages
            .iter()
            .find(|message| message.event_id == event)
            .cloned()
            .unwrap();
        let parts = parse_message_content(&event.fields["content"]).unwrap();
        assert_eq!(
            parts.iter().filter(|part| part.asset().is_some()).count(),
            3
        );
        assert!(
            presenter
                .snapshot(CharacterId::Kind)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        stop.cancel();
        assert!(
            presenter
                .prepare_capture(CharacterId::Crazy, VideoSource::Fixture, 3, &stop)
                .await
                .is_err()
        );
        app.shutdown().await.unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
    }
}

//! Application-owned speech transcript composition and submission.
//! Rune and MCP are views/controllers of the same Presenter, not event owners.

mod replay;
use replay::{Replay, ReplayEngine};

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    audio::{
        device::AudioPlayback,
        monitor::NativePlayback,
        transcript_bridge::{RoutedTranscript, SpeechTranscriptHub},
    },
    request::{
        RequestHandle, RequestId, RequestOutcome, RequestSource, RequestState, TimelineFence,
    },
};

use super::{
    ChatPresenter, ChatRoster, ChatScope, ChatSelection, ChatSelectionPresenter, SettingsPresenter,
    conversation::{AttachmentSource, PreparedAttachment},
    group_dialogue::GroupDialogue,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechDraftSnapshot {
    pub selection: ChatSelection,
    pub draft: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechReview {
    pub selection: ChatSelection,
    pub revision: u64,
    pub text: String,
}

const MAX_PENDING_SPEECH_REVIEWS: usize = 16;

#[derive(Default)]
struct DraftState {
    per_roster: HashMap<ChatRoster, String>,
    reviews: VecDeque<SpeechReview>,
    revision: u64,
}

pub(super) enum PlaybackScope {
    Game(ChatSelection),
    Personal(CancellationToken),
}

pub(super) enum PlaybackJob {
    Reply(PlaybackScope, RequestHandle),
    ApiReply(PlaybackScope, RequestHandle, replay::ApiPlayback),
    Replay(Replay),
}

pub(crate) struct PlaybackSources {
    pub voice: Arc<dyn crate::voice::VoiceProvider>,
    pub catalog: Option<watch::Receiver<crate::remote_voice::RemoteVoiceAdminSnapshot>>,
}

#[derive(Clone)]
pub(super) struct PlaybackQueue {
    sender: mpsc::Sender<PlaybackJob>,
    catalog: Option<watch::Receiver<crate::remote_voice::RemoteVoiceAdminSnapshot>>,
}

impl PlaybackQueue {
    pub(super) fn reply(&self, scope: PlaybackScope, handle: &RequestHandle) {
        let job = match self.catalog.as_ref() {
            Some(catalog)
                if handle.record.admitted_settings().values.speech.tts.backend
                    == crate::settings::TtsBackend::Api =>
            {
                let Some(guard) = replay::ApiPlayback::capture(
                    catalog.clone(),
                    handle.snapshot().metadata.character_id,
                ) else {
                    return;
                };
                PlaybackJob::ApiReply(scope, handle.clone(), guard)
            }
            _ => PlaybackJob::Reply(scope, handle.clone()),
        };
        if let Err(error) = self.sender.try_send(job) {
            tracing::warn!(
                request_id = %handle.id(),
                %error,
                "chat playback queue rejected request"
            );
        }
    }
}

#[derive(Clone)]
pub struct SpeechChatPresenter {
    state: Arc<Mutex<DraftState>>,
    updates: watch::Sender<SpeechDraftSnapshot>,
    reviews: watch::Sender<Option<SpeechReview>>,
    review_slot: Arc<Notify>,
    selection: Arc<ChatSelectionPresenter>,
    chat: ChatPresenter,
    conversation: super::ConversationPresenter,
    settings: Arc<SettingsPresenter>,
    stop: CancellationToken,
    playback: PlaybackQueue,
    group: GroupDialogue,
}

impl SpeechChatPresenter {
    pub(crate) fn new(
        chat: ChatPresenter,
        conversation: super::ConversationPresenter,
        selection: Arc<ChatSelectionPresenter>,
        settings: Arc<SettingsPresenter>,
        transcripts: Arc<SpeechTranscriptHub>,
        sources: PlaybackSources,
        stop: CancellationToken,
    ) -> Self {
        let (updates, _) = watch::channel(SpeechDraftSnapshot {
            selection: selection.snapshot(),
            draft: String::new(),
            revision: 0,
        });
        let (playback, receive_playback) = mpsc::channel(32);
        tokio::spawn(run_chat_playback(
            receive_playback,
            ReplayEngine::new(conversation.clone(), sources.voice),
            selection.observe(),
            stop.clone(),
            NativePlayback,
        ));
        let presenter = Self {
            state: Arc::new(Mutex::new(DraftState::default())),
            updates,
            reviews: watch::channel(None).0,
            review_slot: Arc::new(Notify::new()),
            selection: selection.clone(),
            chat,
            conversation,
            settings,
            stop: stop.clone(),
            playback: PlaybackQueue {
                sender: playback,
                catalog: sources.catalog,
            },
            group: GroupDialogue::new(),
        };
        let mut incoming = transcripts.bind_final_consumer();
        let mut selected = selection.observe();
        let worker = presenter.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    event = incoming.recv() => match event {
                        Some(transcript) => worker.ingest(transcript).await,
                        None => break,
                    },
                    changed = selected.changed() => {
                        if changed.is_err() { break; }
                        selected.borrow_and_update();
                        worker.publish_selected();
                    },
                }
            }
        });
        presenter
    }

    pub fn snapshot(&self) -> SpeechDraftSnapshot {
        self.updates.borrow().clone()
    }

    pub fn observe(&self) -> watch::Receiver<SpeechDraftSnapshot> {
        self.updates.subscribe()
    }

    fn publish_locked(&self, state: &DraftState, selection: ChatSelection) {
        let scope = self.selection.scope();
        if scope.selection != selection {
            return;
        }
        self.updates.send_replace(SpeechDraftSnapshot {
            selection,
            draft: state
                .per_roster
                .get(&scope.roster)
                .cloned()
                .unwrap_or_default(),
            revision: state.revision,
        });
    }

    fn publish_selected(&self) {
        let mut state = self.state.lock().expect("speech draft mutex poisoned");
        let selection = self.selection.snapshot();
        state.reviews.retain(|review| review.selection == selection);
        self.publish_review_locked(&state);
        self.publish_locked(&state, selection);
    }

    pub fn observe_review(&self) -> watch::Receiver<Option<SpeechReview>> {
        self.reviews.subscribe()
    }

    fn publish_review_locked(&self, state: &DraftState) {
        self.reviews.send_if_modified(|out| {
            let next = state.reviews.front();
            if out.as_ref() == next {
                return false;
            }
            *out = next.cloned();
            true
        });
    }

    /// Resolve exactly the visible review and append confirmed text to the draft.
    pub async fn resolve_review(
        &self,
        expected: ChatSelection,
        revision: u64,
        edited: Option<String>,
    ) -> Result<(), String> {
        self.selection
            .run_fenced(expected, || {
                let mut state = self.state.lock().expect("speech draft mutex poisoned");
                if !state
                    .reviews
                    .front()
                    .is_some_and(|r| r.selection == expected && r.revision == revision)
                {
                    return Err("Speech review changed".into());
                }
                if let Some(text) = edited {
                    let text = text.trim().to_owned();
                    if text.is_empty() || text.len() > 65_536 {
                        return Err("Invalid speech review text".into());
                    }
                    let merge = self.settings.asr.preferences.get().merge_chat;
                    self.append_transcript(&mut state, self.selection.scope(), &text, merge)?;
                }
                state.reviews.pop_front();
                self.publish_review_locked(&state);
                self.review_slot.notify_waiters();
                Ok(())
            })
            .await
    }

    pub async fn set_draft(
        &self,
        expected: ChatSelection,
        draft: String,
    ) -> Result<SpeechDraftSnapshot, String> {
        if draft.len() > 65_536 {
            return Err("chat draft is too long".into());
        }
        self.selection
            .run_fenced(expected, || {
                let mut state = self.state.lock().expect("speech draft mutex poisoned");
                if state
                    .per_roster
                    .get(&self.selection.scope().roster)
                    .is_some_and(|old| old == &draft)
                    || (draft.is_empty()
                        && !state
                            .per_roster
                            .contains_key(&self.selection.scope().roster))
                {
                    self.publish_locked(&state, expected);
                    return Ok(self.snapshot());
                }
                state.revision = state
                    .revision
                    .checked_add(1)
                    .ok_or("speech draft revision exhausted")?;
                if draft.is_empty() {
                    state.per_roster.remove(&self.selection.scope().roster);
                } else {
                    state
                        .per_roster
                        .insert(self.selection.scope().roster, draft);
                }
                self.publish_locked(&state, expected);
                Ok(self.snapshot())
            })
            .await
    }

    pub fn compose_transcript(draft: &str, recognized: &str, merge: bool) -> String {
        if draft.trim().is_empty() {
            recognized.to_owned()
        } else {
            format!("{draft}{}{recognized}", if merge { " " } else { "\n" })
        }
    }

    fn append_transcript(
        &self,
        state: &mut DraftState,
        scope: ChatScope,
        text: &str,
        merge: bool,
    ) -> Result<(String, u64), String> {
        let previous = state
            .per_roster
            .get(&scope.roster)
            .map(String::as_str)
            .unwrap_or("");
        let combined = Self::compose_transcript(previous, text, merge);
        if combined.len() > 65_536 {
            return Err("speech draft length exceeded".into());
        }
        state.revision = state
            .revision
            .checked_add(1)
            .ok_or("speech draft revision exhausted")?;
        state.per_roster.insert(scope.roster, combined.clone());
        self.publish_locked(state, scope.selection);
        Ok((combined, state.revision))
    }

    /// One submission contract for typed and ASR-composed text. The caller holds
    /// the selection gate; draft clearing happens only after successful admission.
    fn admit_text(&self, scope: ChatScope, text: String) -> Result<(), String> {
        if scope.roster.is_group() {
            self.start_group(scope, || {
                self.conversation.publish_group_input(scope.roster, text)
            })
            .map(|_| ())
        } else {
            let handle = self
                .chat
                .reply(scope.selection.character, text)
                .map_err(|error| error.to_string())?;
            self.play_admitted_reply(scope.selection, &handle);
            Ok(())
        }
    }

    fn clear_sent_draft(&self, state: &mut DraftState, scope: ChatScope, text: &str) {
        if state
            .per_roster
            .get(&scope.roster)
            .is_some_and(|draft| draft == text)
        {
            state.per_roster.remove(&scope.roster);
            state.revision = state.revision.saturating_add(1);
            self.publish_locked(state, scope.selection);
        }
    }

    pub async fn send(&self, expected: ChatSelection, text: String) -> Result<(), String> {
        let capture = self
            .selection
            .run_fenced(expected, || {
                let scope = self.selection.scope();
                if !text.trim().is_empty()
                    && let Some(revision) = self.conversation.screen_on_send_revision()?
                {
                    if self.stop.is_cancelled() {
                        return Err("Application is stopping".into());
                    }
                    self.conversation.require_configured_preset()?;
                    let fence = self.conversation.current_fence()?;
                    let draft_revision = self
                        .state
                        .lock()
                        .expect("speech draft mutex poisoned")
                        .revision;
                    return Ok(Some((scope, fence, draft_revision, revision)));
                }
                self.admit_text(scope, text.clone())?;
                let mut state = self.state.lock().expect("speech draft mutex poisoned");
                self.clear_sent_draft(&mut state, scope, &text);
                Ok(None)
            })
            .await?;
        let Some((scope, fence, draft_revision, revision)) = capture else {
            return Ok(());
        };
        let preview = self
            .conversation
            .prepare_screen_on_send(expected.character, fence, revision, &self.stop)
            .await?;
        let prepared = self
            .prepare_submission(scope, &text, AttachmentSource::Capture(preview), fence)
            .await?;
        self.selection
            .run_fenced(expected, || {
                self.conversation.check_screen_on_send(revision)?;
                self.commit_submission(scope, prepared, draft_revision, &text)
                    .map(|_| ())
            })
            .await
    }

    fn start_group(
        &self,
        scope: ChatScope,
        publish: impl FnOnce() -> Result<(crate::identity::EventId, TimelineFence), String>,
    ) -> Result<crate::identity::EventId, String> {
        self.conversation.require_configured_preset()?;
        self.group.start(
            scope,
            self.conversation.clone(),
            self.selection.clone(),
            self.stop.clone(),
            self.playback.clone(),
            publish,
        )
    }

    pub fn group_snapshot(&self) -> Option<super::GroupTurn> {
        self.group.snapshot()
    }
    pub fn observe_group(&self) -> watch::Receiver<Option<super::GroupTurn>> {
        self.group.observe()
    }
    pub async fn cancel_group(
        &self,
        expected: ChatSelection,
        attempt: super::GroupAttemptId,
    ) -> Result<(), String> {
        self.selection
            .run_fenced(expected, || {
                self.group.cancel(self.selection.scope(), attempt)
            })
            .await
    }
    pub async fn retry_group(
        &self,
        expected: ChatSelection,
        attempt: super::GroupAttemptId,
    ) -> Result<(), String> {
        self.selection
            .run_fenced(expected, || {
                self.conversation.require_configured_preset()?;
                self.group.retry(
                    self.selection.scope(),
                    attempt,
                    self.conversation.clone(),
                    self.selection.clone(),
                    self.stop.clone(),
                    self.playback.clone(),
                )
            })
            .await
    }

    pub async fn attach_file(
        &self,
        expected: ChatSelection,
        text: String,
        source: &std::path::Path,
    ) -> Result<crate::identity::EventId, String> {
        self.submit_attachment(expected, text, AttachmentSource::File(source.to_owned()))
            .await
    }

    pub async fn commit_capture(
        &self,
        expected: ChatSelection,
        preview: &super::CapturePreview,
        text: String,
    ) -> Result<crate::identity::EventId, String> {
        self.submit_attachment(expected, text, AttachmentSource::Capture(preview.clone()))
            .await
    }

    async fn submit_attachment(
        &self,
        expected: ChatSelection,
        text: String,
        source: AttachmentSource,
    ) -> Result<crate::identity::EventId, String> {
        let (scope, fence, revision) = self
            .selection
            .run_fenced(expected, || {
                if self.stop.is_cancelled() {
                    return Err("Application is stopping".into());
                }
                self.conversation.require_configured_preset()?;
                let scope = self.selection.scope();
                let fence = match &source {
                    AttachmentSource::File(_) => self.conversation.current_fence()?,
                    AttachmentSource::Capture(preview) => {
                        if preview.character() != expected.character {
                            return Err("Capture belongs to another selected character".into());
                        }
                        preview.fence()
                    }
                };
                let revision = self
                    .state
                    .lock()
                    .expect("speech draft mutex poisoned")
                    .revision;
                Ok((scope, fence, revision))
            })
            .await?;
        let prepared = self.prepare_submission(scope, &text, source, fence).await?;
        self.selection
            .run_fenced(expected, || {
                self.commit_submission(scope, prepared, revision, &text)
            })
            .await
    }

    async fn prepare_submission(
        &self,
        scope: ChatScope,
        text: &str,
        source: AttachmentSource,
        fence: TimelineFence,
    ) -> Result<PreparedAttachment, String> {
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => Err("Application is stopping".into()),
            result = self.conversation.prepare_attachment_async(scope.roster, text.to_owned(), source, fence) => result,
        }
    }

    fn commit_submission(
        &self,
        scope: ChatScope,
        prepared: PreparedAttachment,
        revision: u64,
        text: &str,
    ) -> Result<crate::identity::EventId, String> {
        if self.stop.is_cancelled() || self.selection.scope() != scope {
            return Err("Attachment submission is no longer current".into());
        }
        self.conversation.require_configured_preset()?;
        let event = if scope.roster.is_group() {
            self.start_group(scope, || self.conversation.commit_attachment(prepared))?
        } else {
            let (event, reply) = self
                .conversation
                .submit_single_attachment(scope.selection.character, prepared)?;
            if let Some(reply) = reply {
                self.play_admitted_reply(scope.selection, &reply);
            }
            event
        };
        let mut state = self.state.lock().expect("speech draft mutex poisoned");
        if state.revision == revision {
            self.clear_sent_draft(&mut state, scope, text);
        }
        Ok(event)
    }

    /// Only locally submitted chat requests own a desktop playback job.
    /// A snapshot refresh, game reply or direct microphone session never enqueues one.
    pub fn play_admitted_reply(&self, expected: ChatSelection, handle: &RequestHandle) {
        let snapshot = handle.snapshot();
        if snapshot.metadata.source != RequestSource::Presenter {
            return;
        }
        self.enqueue_playback(expected, handle);
    }

    fn enqueue_playback(&self, expected: ChatSelection, handle: &RequestHandle) {
        let snapshot = handle.snapshot();
        if snapshot.metadata.character_id != expected.character
            || self.selection.snapshot() != expected
        {
            return;
        }
        self.playback.reply(PlaybackScope::Game(expected), handle);
    }

    pub fn play_personal_reply(
        &self,
        roster: ChatRoster,
        visible: CancellationToken,
        handle: &RequestHandle,
    ) {
        let snapshot = handle.snapshot();
        if snapshot.metadata.source == RequestSource::Presenter
            && roster.contains(snapshot.metadata.character_id)
            && !visible.is_cancelled()
        {
            self.playback
                .reply(PlaybackScope::Personal(visible), handle);
        }
    }

    pub(crate) async fn ingest(&self, event: RoutedTranscript) {
        let expected = ChatSelection {
            character: event.character,
            revision: event.selection_revision,
        };
        let text = event.transcript.text.trim();
        if text.is_empty() || text.len() > 65_536 || self.stop.is_cancelled() {
            return;
        }
        let (preferences, policy_epoch) = self.settings.asr.policy_stamp();
        if event.streamed && preferences.confirm_streamed_text {
            let mut selected = self.selection.observe();
            loop {
                // Register before checking capacity so a concurrent resolve cannot
                // lose the wakeup. No selection fence or mutex is held while waiting.
                let available = self.review_slot.notified();
                tokio::pin!(available);
                available.as_mut().enable();
                let result = self
                    .selection
                    .run_fenced(expected, || {
                        if self.stop.is_cancelled() {
                            return Ok(true);
                        }
                        let mut state = self.state.lock().expect("speech draft mutex poisoned");
                        state.reviews.retain(|review| review.selection == expected);
                        if state.reviews.len() >= MAX_PENDING_SPEECH_REVIEWS {
                            return Ok(false);
                        }
                        state.reviews.push_back(SpeechReview {
                            selection: expected,
                            revision: event.revision,
                            text: text.to_owned(),
                        });
                        self.publish_review_locked(&state);
                        Ok(true)
                    })
                    .await;
                if !matches!(result, Ok(false)) {
                    break;
                }
                tokio::select! {
                    _ = self.stop.cancelled() => break,
                    changed = selected.changed() => {
                        if changed.is_err() || selected.borrow_and_update().selection != expected { break; }
                    }
                    _ = &mut available => {}
                }
            }
            return;
        }
        let outcome = self
            .selection
            .run_fenced(expected, || {
                let mut state = self.state.lock().expect("speech draft mutex poisoned");
                self.append_transcript(
                    &mut state,
                    self.selection.scope(),
                    text,
                    preferences.merge_chat,
                )
            })
            .await;
        let Ok((combined, revision)) = outcome else {
            return;
        };
        if let Some(delay) = preferences.auto_send_delay() {
            let owner = self.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = owner.stop.cancelled() => {},
                    _ = tokio::time::sleep(delay) => owner.send_if_unchanged(expected, revision, combined, policy_epoch).await,
                }
            });
        }
    }

    async fn send_if_unchanged(
        &self,
        expected: ChatSelection,
        revision: u64,
        text: String,
        policy_epoch: u64,
    ) {
        let outcome = self
            .selection
            .run_fenced(expected, || {
                let mut state = self.state.lock().expect("speech draft mutex poisoned");
                let scope = self.selection.scope();
                let (current, current_epoch) = self.settings.asr.policy_stamp();
                if current.auto_send_delay().is_none()
                    || current_epoch != policy_epoch
                    || state.revision != revision
                    || state.per_roster.get(&scope.roster) != Some(&text)
                    || self.group.snapshot().is_some_and(|turn| turn.busy())
                    || self.chat.snapshot().requests.iter().rev().any(|row| {
                        scope.roster.contains(row.metadata.character_id)
                            && !row.snapshot.state.is_terminal()
                    })
                {
                    return Ok(());
                }
                match self.admit_text(scope, text.clone()) {
                    Ok(()) => self.clear_sent_draft(&mut state, scope, &text),
                    Err(error) => tracing::warn!(%error, "automatic ASR chat submission rejected"),
                }
                Ok(())
            })
            .await;
        if let Err(error) = outcome {
            tracing::debug!(%error, "stale ASR transcript rejected");
        }
    }
}

async fn run_chat_playback(
    mut jobs: mpsc::Receiver<PlaybackJob>,
    replay: ReplayEngine,
    mut selected: watch::Receiver<ChatScope>,
    stop: CancellationToken,
    playback: impl AudioPlayback,
) {
    loop {
        let job = tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            job = jobs.recv() => job,
        };
        let (expected, handle, mut api) = match job {
            None => return,
            Some(PlaybackJob::Reply(scope, handle)) => (scope, handle, None),
            Some(PlaybackJob::ApiReply(scope, handle, guard)) => (scope, handle, Some(guard)),
            Some(PlaybackJob::Replay(job)) => {
                replay.run(job, &mut selected, &stop, &playback).await;
                continue;
            }
        };
        let id = handle.id();
        let game_history = matches!(&expected, PlaybackScope::Game(_));
        let action = async {
            match handle.wait().await {
                Ok(snapshot) => {
                    replay
                        .play_original(&handle, &snapshot, game_history, &stop, &playback)
                        .await;
                }
                Err(error) => {
                    tracing::warn!(request_id = %id, %error, "chat reply observation failed")
                }
            }
        };
        let action = async {
            if let Some(guard) = api.as_mut() {
                tokio::select! {
                    biased;
                    _ = guard.invalidated() => {}
                    _ = action => {}
                }
            } else {
                action.await;
            }
        };
        let completed = match expected {
            PlaybackScope::Game(selection) => {
                while_selected(&mut selected, selection, &stop, action).await
            }
            PlaybackScope::Personal(visible) => tokio::select! {
                biased;
                _ = stop.cancelled() => false,
                _ = visible.cancelled() => false,
                () = action => true,
            },
        };
        if !completed {
            tracing::debug!(request_id = %id, "chat playback cancelled by selection or shutdown");
        }
    }
}

async fn while_selected(
    selected: &mut watch::Receiver<ChatScope>,
    expected: ChatSelection,
    stop: &CancellationToken,
    action: impl std::future::Future<Output = ()>,
) -> bool {
    if selected.borrow_and_update().selection != expected || stop.is_cancelled() {
        return false;
    }
    tokio::select! {
        biased;
        _ = stop.cancelled() => false,
        _ = selected.changed() => false,
        () = action => true,
    }
}

async fn play_chat_result(
    playback: &impl AudioPlayback,
    id: RequestId,
    state: &RequestState,
    enabled: bool,
    stop: CancellationToken,
) {
    if !enabled {
        tracing::debug!(request_id = %id, "chat playback disabled");
        return;
    }
    let audio = match state {
        RequestState::Finished(RequestOutcome::Success(response)) => response.audio.clone(),
        RequestState::Finished(RequestOutcome::VoiceGenerationFailed { .. }) => {
            tracing::warn!(request_id = %id, "chat voice synthesis failed; see request diagnostics");
            return;
        }
        _ => return,
    };
    let Some(audio) = audio else {
        tracing::warn!(request_id = %id, "chat reply has no audio artifact");
        return;
    };
    tracing::info!(request_id = %id, bytes = audio.bytes.len(), "chat playback started");
    match playback.play(audio, stop).await {
        Ok(()) => tracing::info!(request_id = %id, "chat playback completed"),
        Err(error) => tracing::warn!(request_id = %id, %error, "chat playback failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::device::DeviceFuture,
        character::{AcceptedResponse, CharacterId, CharacterState},
        timeline::{ContextAnchor, EventId},
        voice::{AudioArtifact, AudioFormat},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[derive(Default)]
    struct RecordingPlayback(AtomicUsize);

    impl AudioPlayback for RecordingPlayback {
        fn play<'a>(
            &'a self,
            audio: AudioArtifact,
            _stop: CancellationToken,
        ) -> DeviceFuture<'a, ()> {
            Box::pin(async move {
                assert_eq!(audio.bytes.as_ref(), &[1, 2, 3]);
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
        }
    }

    fn finished_reply(audio: Option<AudioArtifact>) -> RequestState {
        RequestState::Finished(RequestOutcome::Success(AcceptedResponse {
            text: Arc::from("reply"),
            segments: Vec::new().into(),
            effects: Vec::new().into(),
            state_after: CharacterState {
                accepted_replies: 1,
                revision: 1,
                attitude: 60.0,
                boredom: 10.0,
                stress: 5.0,
            },
            event_id: EventId::new(),
            context: ContextAnchor {
                branch_id: uuid::Uuid::new_v4(),
                through: 1,
            },
            audio,
            game_invite: None,
            player_access: None,
        }))
    }

    #[tokio::test]
    async fn accepted_chat_audio_reaches_playback_only_when_enabled() {
        let output = RecordingPlayback::default();
        let id = RequestId::new();
        let reply = finished_reply(Some(AudioArtifact {
            format: AudioFormat::Wave,
            bytes: vec![1, 2, 3].into(),
        }));
        for (state, enabled) in [
            (&reply, false),
            (&RequestState::Cancelled, true),
            (&finished_reply(None), true),
        ] {
            play_chat_result(&output, id, state, enabled, CancellationToken::new()).await;
        }
        assert_eq!(output.0.load(Ordering::Relaxed), 0);
        play_chat_result(&output, id, &reply, true, CancellationToken::new()).await;
        assert_eq!(output.0.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn chat_playback_does_not_survive_selection_revision_or_shutdown() {
        let initial = ChatSelection {
            character: CharacterId::Crazy,
            revision: 0,
        };
        let (send, mut selected) = watch::channel(ChatScope {
            selection: initial,
            roster: ChatRoster::single(initial.character),
        });
        let stop = CancellationToken::new();
        let action = while_selected(&mut selected, initial, &stop, std::future::pending());
        let change = async {
            tokio::task::yield_now().await;
            send.send_replace(ChatScope {
                selection: ChatSelection {
                    revision: 1,
                    ..initial
                },
                roster: ChatRoster::single(initial.character),
            });
        };
        let (completed, ()) = tokio::join!(action, change);
        assert!(!completed);
        assert!(
            !while_selected(&mut selected, initial, &stop, async {
                panic!("stale playback must not start");
            })
            .await
        );
        stop.cancel();
        let current = selected.borrow().selection;
        assert!(
            !while_selected(&mut selected, current, &stop, async {
                panic!("shutdown playback must not start");
            })
            .await
        );
    }

    #[cfg(feature = "sqlite-system")]
    #[tokio::test]
    async fn streamed_review_adds_edited_text_to_the_draft_without_sending() {
        let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
        use crate::{
            ai_runtime::speech::Transcript,
            app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
            generation::{GenerationProvider, ResponseGenerator, gemini::GeminiProvider},
        };
        let root = std::env::temp_dir().join(format!("speech-review-{}", uuid::Uuid::new_v4()));
        let limit = std::num::NonZeroUsize::new(8).unwrap();
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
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
            &root,
        )
        .unwrap();
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let gui = app.presenter();
        let solo = gui.selection.snapshot();
        let roster = ChatRoster::new([solo.character, CharacterId::Kind]).unwrap();
        let group = gui
            .selection
            .select_roster(solo, roster)
            .await
            .unwrap()
            .selection;
        let error = gui
            .speech_chat
            .send(group, "no provider".into())
            .await
            .unwrap_err();
        assert!(error.contains("Settings > API"));
        assert!(gui.speech_chat.group_snapshot().is_none());
        assert!(
            gui.conversation
                .snapshot(group.character)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        let mut review = gui.speech_chat.observe_review();
        let mut prefs = gui.settings.asr.preferences.get();
        assert!(!prefs.confirm_streamed_text);
        prefs.instant_send = false;
        gui.settings.asr.preferences.set(prefs.clone()).unwrap();
        let event = |selection: ChatSelection, revision, text: &str, streamed| RoutedTranscript {
            character: selection.character,
            selection_revision: selection.revision,
            revision,
            streamed,
            transcript: Transcript {
                text: text.into(),
                language: None,
            },
        };

        gui.speech_chat
            .ingest(event(group, 1, "default mode", true))
            .await;
        assert!(review.borrow().is_none());
        assert_eq!(gui.speech_chat.snapshot().draft, "default mode");
        prefs.confirm_streamed_text = true;
        gui.settings.asr.preferences.set(prefs.clone()).unwrap();
        gui.speech_chat
            .ingest(event(group, 2, "batch stays unchanged", false))
            .await;
        assert!(review.borrow().is_none());
        assert!(
            gui.speech_chat
                .snapshot()
                .draft
                .ends_with("batch stays unchanged")
        );
        gui.speech_chat
            .set_draft(group, "typed draft".into())
            .await
            .unwrap();
        prefs.instant_send = true;
        prefs.delayed_send = false;
        gui.settings.asr.preferences.set(prefs).unwrap();

        gui.speech_chat.ingest(event(solo, 3, "stale", true)).await;
        assert!(review.borrow().is_none());
        gui.speech_chat
            .ingest(event(group, 4, "recognized first", true))
            .await;
        gui.speech_chat
            .ingest(event(group, 5, "recognized second", true))
            .await;
        assert_eq!(
            review.borrow_and_update().as_ref().unwrap().text,
            "recognized first"
        );
        assert_eq!(gui.speech_chat.snapshot().draft, "typed draft");
        assert!(
            gui.conversation
                .snapshot(group.character)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        assert!(
            gui.speech_chat
                .resolve_review(group, 4, Some(" ".into()))
                .await
                .is_err()
        );
        assert_eq!(review.borrow().as_ref().unwrap().revision, 4);
        gui.speech_chat
            .resolve_review(group, 4, Some("edited first".into()))
            .await
            .unwrap();
        assert!(
            gui.speech_chat
                .resolve_review(group, 4, Some("duplicate".into()))
                .await
                .is_err()
        );
        assert_eq!(review.borrow().as_ref().unwrap().text, "recognized second");
        assert_eq!(gui.speech_chat.snapshot().draft, "typed draft edited first");
        for member in roster.members() {
            assert!(
                gui.conversation
                    .snapshot(member)
                    .await
                    .unwrap()
                    .messages
                    .is_empty()
            );
        }
        gui.speech_chat
            .resolve_review(group, 5, None)
            .await
            .unwrap();
        assert!(review.borrow().is_none());
        gui.speech_chat
            .ingest(event(group, 6, "discard on selection change", true))
            .await;
        let next = gui
            .selection
            .select_roster(group, ChatRoster::single(group.character))
            .await
            .unwrap()
            .selection;
        assert!(
            gui.speech_chat
                .resolve_review(group, 6, None)
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(3), review.wait_for(|r| r.is_none()))
            .await
            .unwrap()
            .unwrap();
        gui.speech_chat
            .ingest(event(next, 7, "solo no configured provider", true))
            .await;
        gui.speech_chat
            .resolve_review(next, 7, Some("ready to edit".into()))
            .await
            .unwrap();
        assert!(review.borrow().is_none());
        assert_eq!(gui.speech_chat.snapshot().draft, "ready to edit");
        assert!(
            gui.conversation
                .snapshot(next.character)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        assert!(gui.chat.snapshot().requests.is_empty());

        {
            for revision in 100..100 + MAX_PENDING_SPEECH_REVIEWS as u64 {
                gui.speech_chat
                    .ingest(event(next, revision, "queued for review", true))
                    .await;
            }
            let overflow_revision = 100 + MAX_PENDING_SPEECH_REVIEWS as u64;
            let overflow =
                gui.speech_chat
                    .ingest(event(next, overflow_revision, "overflow review", true));
            tokio::pin!(overflow);
            assert!(
                tokio::time::timeout(Duration::from_millis(25), &mut overflow)
                    .await
                    .is_err()
            );
            gui.speech_chat
                .resolve_review(next, 100, None)
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(3), &mut overflow)
                .await
                .unwrap();
            for revision in 101..=overflow_revision {
                assert_eq!(review.borrow().as_ref().unwrap().revision, revision);
                gui.speech_chat
                    .resolve_review(next, revision, None)
                    .await
                    .unwrap();
            }
            assert!(review.borrow().is_none());

            for revision in 200..200 + MAX_PENDING_SPEECH_REVIEWS as u64 {
                gui.speech_chat
                    .ingest(event(next, revision, "old selection", true))
                    .await;
            }
            let stale = gui
                .speech_chat
                .ingest(event(next, 999, "must not cross selection", true));
            tokio::pin!(stale);
            assert!(
                tokio::time::timeout(Duration::from_millis(25), &mut stale)
                    .await
                    .is_err()
            );
            let again = gui
                .selection
                .select_roster(next, roster)
                .await
                .unwrap()
                .selection;
            tokio::time::timeout(Duration::from_secs(3), &mut stale)
                .await
                .unwrap();
            gui.speech_chat
                .ingest(event(again, 1000, "new selection", true))
                .await;
            assert_eq!(review.borrow().as_ref().unwrap().revision, 1000);
        }
        app.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(feature = "sqlite-system")]
    #[tokio::test]
    async fn group_transcript_and_history_actions_are_audience_fenced() {
        let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
        use super::super::{ConversationChange, GroupPhase};
        use crate::{
            ai_runtime::speech::Transcript,
            app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
            generation::{
                GenerationPreset, GenerationProvider, PresetCatalog, ProviderTemplate,
                ResponseGenerator,
                gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
            },
        };
        let root = std::env::temp_dir().join(format!("group-transcript-{}", uuid::Uuid::new_v4()));
        let limit = std::num::NonZeroUsize::new(8).unwrap();
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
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
            &root,
        )
        .unwrap();
        let template = GeminiTemplate::new(
            "http://127.0.0.1:1",
            "fixture",
            "fixture",
            GenerationSettings::new(0.7, 64, Duration::from_secs(2)).unwrap(),
        )
        .unwrap()
        .with_options(crate::generation::gemini::GeminiRequestOptions {
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        config.presets =
            PresetCatalog::single(GenerationPreset::new(ProviderTemplate::Gemini(template)));
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let gui = app.presenter();
        let previous = gui.selection.snapshot();
        let roster = ChatRoster::new([previous.character, CharacterId::Kind]).unwrap();
        let scope = gui.selection.select_roster(previous, roster).await.unwrap();
        let mut prefs = gui.settings.asr.preferences.get();
        prefs.instant_send = false;
        prefs.merge_chat = true;
        gui.settings.asr.preferences.set(prefs).unwrap();
        let transcript = |selection: ChatSelection, text: &str| RoutedTranscript {
            revision: 1,
            character: selection.character,
            selection_revision: selection.revision,
            streamed: false,
            transcript: Transcript {
                text: text.into(),
                language: None,
            },
        };
        gui.speech_chat
            .ingest(transcript(previous, "stale private transcript"))
            .await;
        gui.speech_chat
            .ingest(transcript(scope.selection, "group voice"))
            .await;
        let draft = gui.speech_chat.snapshot();
        assert_eq!(draft.draft, "group voice");
        let (inactive, inactive_epoch) = gui.settings.asr.policy_stamp();
        gui.speech_chat
            .send_if_unchanged(
                scope.selection,
                draft.revision,
                draft.draft.clone(),
                inactive_epoch,
            )
            .await;
        assert_eq!(gui.speech_chat.snapshot().draft, "group voice");
        assert!(gui.speech_chat.observe_group().borrow().is_none());
        let mut active = inactive.clone();
        active.instant_send = true;
        gui.settings.asr.preferences.set(active.clone()).unwrap();
        let (_, scheduled_epoch) = gui.settings.asr.policy_stamp();
        gui.settings.asr.preferences.set(inactive).unwrap();
        gui.settings.asr.preferences.set(active.clone()).unwrap();
        gui.speech_chat
            .send_if_unchanged(
                scope.selection,
                draft.revision,
                draft.draft.clone(),
                scheduled_epoch,
            )
            .await;
        assert_eq!(gui.speech_chat.snapshot().draft, "group voice");
        assert!(gui.speech_chat.observe_group().borrow().is_none());
        let (current, current_epoch) = gui.settings.asr.policy_stamp();
        assert_eq!(current, active);
        assert_ne!(scheduled_epoch, current_epoch);
        gui.settings
            .voice
            .volume
            .set(crate::settings::Volume::new(31).unwrap())
            .unwrap();
        assert_eq!(gui.settings.asr.policy_stamp().1, current_epoch);
        gui.speech_chat
            .send_if_unchanged(
                scope.selection,
                draft.revision,
                draft.draft.clone(),
                current_epoch,
            )
            .await;
        let mut watch = gui.speech_chat.observe_group();
        let turn = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(turn) = watch.borrow_and_update().clone()
                    && !turn.busy()
                {
                    break turn;
                }
                watch.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(
            matches!(turn.phase, GroupPhase::Failed(_)),
            "unreachable fixture provider should not generate a reply"
        );
        assert!(gui.speech_chat.snapshot().draft.is_empty());
        for member in roster.members() {
            let messages = gui.conversation.snapshot(member).await.unwrap().messages;
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| m.event_id == turn.input && m.content == "group voice")
                    .count(),
                1
            );
        }
        assert!(
            !gui.conversation
                .snapshot(CharacterId::Cappie)
                .await
                .unwrap()
                .messages
                .iter()
                .any(|m| m.event_id == turn.input)
        );
        assert!(turn.retryable);
        assert!(
            gui.speech_chat
                .retry_group(scope.selection, super::super::GroupAttemptId::fresh())
                .await
                .is_err()
        );
        gui.speech_chat
            .retry_group(scope.selection, turn.attempt)
            .await
            .unwrap();
        let retried = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(next) = watch.borrow_and_update().clone()
                    && next.attempt != turn.attempt
                    && !next.busy()
                {
                    break next;
                }
                watch.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert_eq!(retried.input, turn.input);
        assert_eq!(retried.timeline, turn.timeline);
        assert!(retried.retryable);
        assert!(
            gui.speech_chat
                .retry_group(scope.selection, turn.attempt)
                .await
                .is_err()
        );
        assert_eq!(gui.speech_chat.group_snapshot().unwrap(), retried);
        for member in roster.members() {
            let messages = gui.conversation.snapshot(member).await.unwrap().messages;
            assert_eq!(
                messages.iter().filter(|m| m.event_id == turn.input).count(),
                1
            );
        }
        let turn = retried;
        let fence = gui.conversation.current_fence().unwrap();
        let preview = gui
            .conversation
            .preview_scope_change(
                scope,
                fence,
                ConversationChange::ReviseMessage(turn.input, "edited shared voice".into()),
            )
            .await
            .unwrap();
        gui.conversation.apply_change(preview).unwrap();
        for member in roster.members() {
            assert!(
                gui.conversation
                    .snapshot(member)
                    .await
                    .unwrap()
                    .messages
                    .iter()
                    .any(|m| m.event_id == turn.input && m.content == "edited shared voice")
            );
        }
        let fence = gui.conversation.current_fence().unwrap();
        let preview = gui
            .conversation
            .preview_scope_change(scope, fence, ConversationChange::HideMessage(turn.input))
            .await
            .unwrap();
        gui.conversation.apply_change(preview).unwrap();
        for member in roster.members() {
            assert!(
                !gui.conversation
                    .snapshot(member)
                    .await
                    .unwrap()
                    .messages
                    .iter()
                    .any(|m| m.event_id == turn.input)
            );
        }
        assert!(
            gui.speech_chat
                .retry_group(scope.selection, turn.attempt)
                .await
                .is_err(),
            "hidden input must not be retried"
        );
        app.shutdown().await.unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transcript_composition_is_not_a_gui_decision() {
        assert_eq!(
            SpeechChatPresenter::compose_transcript("draft", "voice", true),
            "draft voice"
        );
        assert_eq!(
            SpeechChatPresenter::compose_transcript("draft", "voice", false),
            "draft\nvoice"
        );
        assert_eq!(
            SpeechChatPresenter::compose_transcript(" ", "voice", true),
            "voice"
        );
    }
}

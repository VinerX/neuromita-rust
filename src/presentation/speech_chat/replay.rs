//! Replay uses the visible committed message, never a new dialogue request or an archived prompt.
use super::{ChatScope, ChatSelection, PlaybackJob, SpeechChatPresenter};
use crate::{
    audio::device::AudioPlayback,
    character::CharacterId,
    presentation::{ConversationPresenter, ConversationSnapshot},
    request::{TimelineFence, VoiceDestination},
    timeline::{
        EventId,
        domain::{EventKind, MessageRole, ProjectedMessage},
    },
    voice::VoiceProvider,
};
use std::sync::Arc;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

use crate::remote_voice::{RemoteVoiceAdminSnapshot, RemoteVoicePresetSummary};

#[derive(PartialEq)]
struct ApiInput(String, String, u16, String);

impl ApiInput {
    fn read(p: &RemoteVoicePresetSummary, actor: CharacterId) -> Option<Self> {
        let voice = p
            .character_voice_ids
            .get(&actor)
            .filter(|v| !v.is_empty())
            .unwrap_or(&p.default_voice_id);
        let voice = crate::remote_voice::normalize_voice_id(voice).ok()?;
        p.credential_present
            .then(|| Self(p.id.clone(), p.model.clone(), p.speed_percent, voice))
    }
}

pub(in crate::presentation) struct ApiPlayback {
    catalog: watch::Receiver<RemoteVoiceAdminSnapshot>,
    actor: CharacterId,
    input: ApiInput,
}

impl ApiPlayback {
    pub(super) fn capture(
        catalog: watch::Receiver<RemoteVoiceAdminSnapshot>,
        actor: CharacterId,
    ) -> Option<Self> {
        let input = ApiInput::read(catalog.borrow().active()?, actor)?;
        Some(Self {
            catalog,
            actor,
            input,
        })
    }

    pub(super) async fn invalidated(&mut self) {
        let _ = self
            .catalog
            .wait_for(|state| {
                state
                    .active()
                    .and_then(|p| ApiInput::read(p, self.actor))
                    .as_ref()
                    != Some(&self.input)
            })
            .await;
    }
}

#[tokio::test]
async fn queued_api_audio_rejects_replaced_preset_but_keeps_other_actor_edits() {
    let actor = CharacterId::Kind;
    let (changes, catalog) = watch::channel(RemoteVoiceAdminSnapshot {
        revision: 1,
        active_id: "one".into(),
        phase: "saved".into(),
        busy: false,
        presets: vec![RemoteVoicePresetSummary {
            id: "one".into(),
            name: "test".into(),
            template_id: "fish_audio".into(),
            model: "s1".into(),
            speed_percent: 100,
            credential_present: true,
            default_voice_id: "a".repeat(32),
            character_voice_ids: Default::default(),
        }],
    });
    let mut guard = ApiPlayback::capture(catalog, actor).unwrap();
    changes.send_modify(|s| {
        s.presets[0]
            .character_voice_ids
            .insert(CharacterId::Crazy, "b".repeat(32));
    });
    tokio::select! {
        biased;
        _ = guard.invalidated() => panic!("unrelated actor"),
        _ = std::future::ready(()) => {}
    }
    changes.send_modify(|s| {
        s.active_id = "two".into();
        s.presets[0].id = "two".into();
    });
    tokio::select! {
        biased;
        _ = guard.invalidated() => {}
        _ = std::future::ready(()) => panic!("stale audio"),
    }
}

pub(in crate::presentation) struct Replay {
    scope: ChatScope,
    fence: TimelineFence,
    event: EventId,
    catalog: Option<watch::Receiver<RemoteVoiceAdminSnapshot>>,
    done: oneshot::Sender<Result<(), String>>,
}

impl ConversationSnapshot {
    fn replay_target(&self, event: EventId) -> Option<(CharacterId, &ProjectedMessage)> {
        if self.read_only || self.hardcore {
            return None;
        }
        let row = self.messages.iter().find(|row| row.event_id == event)?;
        if row.role != MessageRole::Assistant
            || row.kind != EventKind::CharacterMessage
            || row.request_id.is_none()
            || row.content.trim().is_empty()
        {
            return None;
        }
        let actor = CharacterId::parse(row.speaker.as_deref()?)?;
        let visible = self
            .group
            .as_ref()
            .map_or(actor == self.character, |group| {
                group.roster.contains(actor)
            });
        (visible && VoiceDestination::Launcher.enabled(&self.settings, actor))
            .then_some((actor, row))
    }

    pub fn can_replay_voice(&self, event: EventId) -> bool {
        self.replay_target(event).is_some()
    }
}

impl SpeechChatPresenter {
    pub async fn replay_voice(
        &self,
        expected: ChatSelection,
        fence: TimelineFence,
        event: EventId,
    ) -> Result<(), String> {
        let scope = self.selection.scope();
        if scope.selection != expected
            || self.stop.is_cancelled()
            || self.conversation.current_fence()? != fence
        {
            return Err("Chat changed before voice replay".into());
        }
        let (done, result) = oneshot::channel();
        self.playback
            .sender
            .try_send(PlaybackJob::Replay(Replay {
                scope,
                fence,
                event,
                catalog: self.playback.catalog.clone(),
                done,
            }))
            .map_err(|_| "Voice playback queue unavailable")?;
        result.await.map_err(|_| "Voice playback stopped")?
    }
}

pub(super) struct ReplayEngine {
    conversation: ConversationPresenter,
    voice: Arc<dyn VoiceProvider>,
}

impl ReplayEngine {
    pub(super) async fn play_original(
        &self,
        handle: &crate::request::RequestHandle,
        snapshot: &crate::request::RequestSnapshot,
        game_history: bool,
        stop: &CancellationToken,
        playback: &impl AudioPlayback,
    ) {
        let Ok(mut settings) = self.conversation.observe_settings() else {
            return;
        };
        let saved = handle.record.admitted_settings();
        let current = |now: &crate::settings::SettingsSnapshot| {
            VoiceDestination::Launcher.current(snapshot.metadata.character_id, &saved, now)
        };
        if !current(&settings.borrow()) {
            return;
        }
        let changed_branch = async {
            if !game_history {
                return std::future::pending::<()>().await;
            }
            let Ok(mut selected) = self.conversation.observe_selection() else {
                return;
            };
            let original = handle.record.admission().selection;
            let _ = selected.wait_for(|at| *at != original).await;
        };
        let cancel = stop.child_token();
        let _guard = cancel.clone().drop_guard();
        tokio::select! {
            biased;
            _ = changed_branch => {}
            _ = settings.wait_for(|now| !current(now)) => {}
            _ = super::play_chat_result(playback, handle.id(), &snapshot.state, true, cancel) => {}
        }
    }

    pub(super) fn new(conversation: ConversationPresenter, voice: Arc<dyn VoiceProvider>) -> Self {
        Self {
            conversation,
            voice,
        }
    }

    pub(super) async fn run(
        &self,
        job: Replay,
        selected: &mut watch::Receiver<ChatScope>,
        stop: &CancellationToken,
        playback: &impl AudioPlayback,
    ) {
        let Replay {
            scope,
            fence,
            event,
            catalog,
            mut done,
        } = job;
        let cancel = stop.child_token();
        let _guard = cancel.clone().drop_guard();
        let result = if *selected.borrow_and_update() != scope {
            Ok(())
        } else {
            tokio::select! {
                biased;
                _ = done.closed() => return,
                _ = stop.cancelled() => Ok(()),
                _ = selected.changed() => Ok(()),
                result = self.play(scope, fence, event, catalog, cancel, playback) => result,
            }
        };
        let _ = done.send(result);
    }

    async fn play(
        &self,
        scope: ChatScope,
        fence: TimelineFence,
        event: EventId,
        catalog: Option<watch::Receiver<RemoteVoiceAdminSnapshot>>,
        cancel: CancellationToken,
        playback: &impl AudioPlayback,
    ) -> Result<(), String> {
        let mut branch = self
            .conversation
            .observe_selection()
            .map_err(|e| e.to_string())?;
        let mut commits = self
            .conversation
            .observe_timeline_commits()
            .map_err(|e| e.to_string())?;
        let mut settings = self
            .conversation
            .observe_settings()
            .map_err(|e| e.to_string())?;
        if *branch.borrow_and_update() != fence.selection
            || self.conversation.current_fence()? != fence
        {
            return Ok(());
        }
        let snapshot = self
            .conversation
            .snapshot_scope(scope, None)
            .await
            .map_err(|e| e.to_string())?;
        if snapshot.at != fence.at || snapshot.selection != fence.selection {
            return Ok(());
        }
        let (actor, row) = snapshot
            .replay_target(event)
            .ok_or("Voice replay unavailable for this message")?;
        let saved = &snapshot.settings.values;
        let changed_api = async {
            if saved.speech.tts.backend == crate::settings::TtsBackend::Api
                && let Some(catalog) = catalog
            {
                if let Some(mut guard) = ApiPlayback::capture(catalog, actor) {
                    guard.invalidated().await;
                }
                return;
            }
            std::future::pending::<()>().await;
        };
        tokio::pin!(changed_api);
        let mode = saved.dialogue.roleplay_mode.for_speaker(actor);
        let text = mode.speech(Arc::from(row.content.as_str()));
        if text.trim().is_empty() {
            return Err("This reply has no spoken words".into());
        }
        let destination = VoiceDestination::Launcher;
        let options = destination
            .options(&snapshot.settings, actor)
            .ok_or("Voice playback disabled")?;
        let observed = settings.clone();
        let current = || destination.current(actor, &snapshot.settings, &observed.borrow());
        if !current() || self.conversation.current_fence()? != fence {
            return Ok(());
        }
        let play = async {
            let audio = self
                .voice
                .synthesize(text, options)
                .await
                .map_err(|e| e.to_string())?;
            if !current() || self.conversation.current_fence()? != fence {
                return Ok(());
            }
            playback
                .play(audio, cancel)
                .await
                .map_err(|e| e.to_string())
        };
        tokio::pin!(play);
        loop {
            tokio::select! {
                biased;
                _ = branch.changed() => return Ok(()),
                _ = &mut changed_api => return Ok(()),
                changed = commits.changed() => {
                    if changed.is_err() || self.conversation.current_fence()? != fence { return Ok(()); }
                }
                changed = settings.changed() => {
                    if changed.is_err() || !current() { return Ok(()); }
                }
                result = &mut play => return result,
            }
        }
    }
}

//! Application-owned, revision-fenced chat selection. All GUI and MCP clients
//! observe and change this state only through the same Presenter API.
use std::path::PathBuf;

use tokio::sync::{Mutex, watch};

use super::speech_capture::{CaptureTools, SharedSpeechCapture};
use crate::{
    audio::controller::{SpeechSessionPhase, SpeechSessionStamp},
    identity::CharacterId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ChatSelection {
    pub character: CharacterId,
    pub revision: u64,
}

/// Canonical set of selected characters. A roster is never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub struct ChatRoster(u16);

impl ChatRoster {
    pub fn single(character: CharacterId) -> Self {
        Self(1 << character.index())
    }
    pub fn new(characters: impl IntoIterator<Item = CharacterId>) -> Result<Self, String> {
        let bits = characters
            .into_iter()
            .fold(0u16, |bits, id| bits | (1 << id.index()));
        let roster = Self(bits);
        if roster.is_empty() {
            return Err("Select at least one character".into());
        }
        Ok(roster)
    }
    pub fn contains(self, character: CharacterId) -> bool {
        self.0 & (1 << character.index()) != 0
    }
    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn is_group(self) -> bool {
        self.len() > 1
    }
    pub fn members(self) -> impl Iterator<Item = CharacterId> {
        CharacterId::ALL
            .into_iter()
            .filter(move |id| self.contains(*id))
    }
    pub fn audience(
        self,
        speaker: crate::timeline::conversation::ConversationSpeaker,
    ) -> crate::timeline::conversation::ConversationAudience {
        use crate::timeline::conversation::{ConversationAudience, ConversationSpeaker};
        let participants: std::collections::BTreeSet<_> =
            std::iter::once(ConversationSpeaker::Player)
                .chain(self.members().map(ConversationSpeaker::Character))
                .collect();
        ConversationAudience {
            targets: participants
                .iter()
                .copied()
                .filter(|id| *id != speaker)
                .collect(),
            participants,
            seen_by: self.members().collect(),
        }
    }
    pub fn matches_message(self, message: &crate::timeline::domain::ProjectedMessage) -> bool {
        Self::from_message(message) == Some(self)
    }
    pub(super) fn from_message(
        message: &crate::timeline::domain::ProjectedMessage,
    ) -> Option<Self> {
        let values = message.fields.get("participants")?.as_array()?;
        let mut player = false;
        let mut bits = 0u16;
        for value in values {
            match value.as_str()? {
                "player" => player = true,
                character => bits |= 1 << CharacterId::parse(character)?.index(),
            }
        }
        (player && bits != 0).then_some(Self(bits))
    }
}

/// The roster and its CAS token are published atomically by the same owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ChatScope {
    pub selection: ChatSelection,
    pub roster: ChatRoster,
}

pub struct ChatSelectionPresenter {
    value: watch::Sender<ChatScope>,
    mutation: Mutex<()>,
    speech_capture: SharedSpeechCapture,
}

enum CaptureTrigger {
    VoiceActivity,
    Configured { press_on_start: bool },
}

impl ChatSelectionPresenter {
    pub(crate) fn new(speech_capture: SharedSpeechCapture) -> Self {
        let selected = ChatSelection {
            character: CharacterId::Crazy,
            revision: 0,
        };
        let (value, _) = watch::channel(ChatScope {
            selection: selected,
            roster: ChatRoster::single(selected.character),
        });
        Self {
            value,
            mutation: Mutex::new(()),
            speech_capture,
        }
    }

    pub fn snapshot(&self) -> ChatSelection {
        self.scope().selection
    }

    pub fn scope(&self) -> ChatScope {
        *self.value.borrow()
    }

    pub fn observe(&self) -> watch::Receiver<ChatScope> {
        self.value.subscribe()
    }

    /// Capture admission and push-to-talk are one selection-fenced operation.
    /// The mutex is held until the microphone controller has accepted the entire request.
    pub async fn start_capture(
        &self,
        expected: ChatSelection,
        ffmpeg: std::path::PathBuf,
        ffplay: std::path::PathBuf,
    ) -> Result<(), String> {
        self.start_capture_and_press(expected, ffmpeg, ffplay, false)
            .await
    }

    /// The persisted input policy determines whether capture starts with a press.
    pub async fn start_capture_from_settings(
        &self,
        expected: ChatSelection,
        ffmpeg: PathBuf,
        ffplay: PathBuf,
    ) -> Result<(), String> {
        // The controller arms Radio itself. Manual PTT waits for an actual hold.
        self.start_capture_and_press(expected, ffmpeg, ffplay, false)
            .await
    }

    pub async fn start_vad_capture(&self, expected: ChatSelection) -> Result<(), String> {
        self.start_capture_with_trigger(
            expected,
            PathBuf::new(),
            PathBuf::new(),
            CaptureTrigger::VoiceActivity,
        )
        .await
    }

    pub async fn set_vad_capture_at(
        &self,
        expected: ChatSelection,
        session: SpeechSessionStamp,
        enabled: bool,
    ) -> Result<(), String> {
        let _mutation = self.mutation.lock().await;
        if self.snapshot() != expected {
            return Err("chat selection revision conflict".into());
        }
        if !matches!(
            (session.phase, enabled),
            (
                SpeechSessionPhase::Stopped | SpeechSessionPhase::Failed,
                true
            ) | (SpeechSessionPhase::Listening, false)
        ) {
            return Err("speech session phase conflict".into());
        }
        if self
            .speech_capture
            .controller
            .lock()
            .await
            .observation()
            .stamp()
            != session
        {
            return Err("speech session identity conflict".into());
        }
        if enabled {
            self.speech_capture
                .start(
                    expected.character,
                    expected.revision,
                    CaptureTools::default(),
                    true,
                    Some(session),
                    None,
                )
                .await
        } else {
            self.speech_capture.stop_at(session).await
        }
    }

    pub async fn begin_speech_hold(
        &self,
        expected: ChatSelection,
        session: SpeechSessionStamp,
        hold: uuid::Uuid,
    ) -> Result<(), String> {
        let _mutation = self.mutation.lock().await;
        if self.snapshot() != expected {
            return Err("chat selection revision conflict".into());
        }
        if self
            .speech_capture
            .controller
            .lock()
            .await
            .observation()
            .stamp()
            != session
        {
            return Err("speech session identity conflict".into());
        }
        match session.phase {
            SpeechSessionPhase::Listening => self.speech_capture.begin_hold(session, hold).await,
            SpeechSessionPhase::Stopped | SpeechSessionPhase::Failed => {
                self.speech_capture
                    .start(
                        expected.character,
                        expected.revision,
                        CaptureTools::default(),
                        false,
                        Some(session),
                        Some(hold),
                    )
                    .await
            }
            _ => Err("speech session phase conflict".into()),
        }
    }

    pub async fn end_speech_hold(&self, hold: uuid::Uuid) {
        let _mutation = self.mutation.lock().await;
        self.speech_capture.end_hold(hold).await;
    }

    pub async fn start_capture_and_press(
        &self,
        expected: ChatSelection,
        ffmpeg: std::path::PathBuf,
        ffplay: std::path::PathBuf,
        press_on_start: bool,
    ) -> Result<(), String> {
        self.start_capture_with_trigger(
            expected,
            ffmpeg,
            ffplay,
            CaptureTrigger::Configured { press_on_start },
        )
        .await
    }

    async fn start_capture_with_trigger(
        &self,
        expected: ChatSelection,
        ffmpeg: PathBuf,
        ffplay: PathBuf,
        trigger: CaptureTrigger,
    ) -> Result<(), String> {
        let _mutation = self.mutation.lock().await;
        if self.snapshot() != expected {
            return Err("chat selection revision conflict".into());
        }
        self.start_capture_admitted(expected, ffmpeg, ffplay, trigger)
            .await
    }

    async fn start_capture_admitted(
        &self,
        expected: ChatSelection,
        ffmpeg: PathBuf,
        ffplay: PathBuf,
        trigger: CaptureTrigger,
    ) -> Result<(), String> {
        self.speech_capture
            .start(
                expected.character,
                expected.revision,
                CaptureTools { ffmpeg, ffplay },
                matches!(trigger, CaptureTrigger::VoiceActivity),
                None,
                None,
            )
            .await?;
        if matches!(
            trigger,
            CaptureTrigger::Configured {
                press_on_start: true
            }
        ) && let Err(error) = self.speech_capture.press(true).await
        {
            self.speech_capture.stop().await;
            return Err(error);
        }
        Ok(())
    }

    pub async fn press(&self, pressed: bool) -> Result<(), String> {
        let _mutation = self.mutation.lock().await;
        self.speech_capture.press(pressed).await
    }

    pub async fn stop_capture(&self) {
        let _mutation = self.mutation.lock().await;
        self.speech_capture.stop().await;
    }

    /// Execute a synchronous mutation while the selected-character CAS gate is held.
    pub(crate) async fn run_fenced<T>(
        &self,
        expected: ChatSelection,
        action: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let _mutation = self.mutation.lock().await;
        if self.snapshot() != expected {
            return Err("chat selection revision conflict".into());
        }
        action()
    }

    pub async fn select(
        &self,
        expected: ChatSelection,
        character: CharacterId,
    ) -> Result<ChatSelection, String> {
        self.select_roster(expected, ChatRoster::single(character))
            .await
            .map(|scope| scope.selection)
    }

    pub async fn select_roster(
        &self,
        expected: ChatSelection,
        roster: ChatRoster,
    ) -> Result<ChatScope, String> {
        let _mutation = self.mutation.lock().await;
        let previous = self.scope();
        if previous.selection != expected {
            return Err("chat selection revision conflict".into());
        }
        if previous.roster == roster {
            return Ok(previous);
        }
        let character = if roster.contains(expected.character) {
            expected.character
        } else {
            roster.members().next().expect("nonempty roster")
        };
        let revision = expected
            .revision
            .checked_add(1)
            .ok_or("chat selection revision exhausted")?;
        self.speech_capture.stop().await;
        let updated = ChatScope {
            selection: ChatSelection {
                character,
                revision,
            },
            roster,
        };
        self.value.send_replace(updated);
        Ok(updated)
    }
}

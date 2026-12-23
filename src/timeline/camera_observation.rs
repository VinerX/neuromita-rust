//! Canonical in-game camera observations, distinct from player attachments.
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::identity::{CharacterId, EventId};

use super::{
    SessionTimeline,
    domain::{
        AppendGuard, EventDraft, EventKind, TimelineAssetRef, TimelineError, TimelineFact,
        TimelineMessagePart,
    },
    selection::TimelineAdmission,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CameraMode {
    Continuous,
    OnDemand,
}

pub(crate) struct CameraFrame {
    pub captured_at_unix_ms: Option<u64>,
    pub asset: TimelineAssetRef,
}

pub(crate) struct CameraObservation {
    pub event_id: EventId,
    pub character: CharacterId,
    pub occurred_at_unix_ms: u64,
    pub game_session: Option<Uuid>,
    pub mode: CameraMode,
    pub frames: Vec<CameraFrame>,
    pub provenance: crate::vision::VisualProvenance,
}

impl SessionTimeline {
    pub(crate) fn publish_camera_observation(
        &mut self,
        admission: TimelineAdmission,
        observation: CameraObservation,
    ) -> Result<TimelineFact, TimelineError> {
        self.assert_admission(observation.character, admission)?;
        let mut parts = vec![TimelineMessagePart::Text {
            text: "[Your eyes (in-game camera)] These frames show your own view of the game world."
                .into(),
        }];
        let times = observation
            .frames
            .iter()
            .map(|frame| frame.captured_at_unix_ms)
            .collect::<Option<Vec<_>>>();
        for frame in observation.frames {
            parts.push(TimelineMessagePart::Image { asset: frame.asset });
        }
        let mut draft = EventDraft::new(EventKind::CharacterObservation);
        draft.id = observation.event_id;
        draft.actor = Some(observation.character.to_string());
        draft.observers.insert(observation.character);
        draft.occurred_at_unix_ms = observation.occurred_at_unix_ms;
        let mut provenance = json!(observation.provenance);
        provenance["mode"] = json!(observation.mode);
        if let Some(session) = observation.game_session {
            provenance["game_session"] = json!(session);
        }
        if let Some(times) = times {
            provenance["captured_at_unix_ms"] = json!(times);
        }
        draft.payload.insert(
            "message".into(),
            json!({
                "content": parts,
                "provenance": provenance
            }),
        );
        match self.store.event(self.branch, draft.id) {
            Ok(old) if old.draft.same_intent(&draft) => {
                let epoch = self.store.context_epoch_at(
                    self.branch,
                    observation.character,
                    Some(old.sequence),
                )?;
                if epoch != admission.context_epoch {
                    return Err(TimelineError::ConcurrentWrite);
                }
                return Ok(old);
            }
            Ok(_) => return Err(TimelineError::Conflict),
            Err(TimelineError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let head = self.anchor().through;
        let facts = self.store.append_guarded(
            self.branch,
            head,
            &format!("camera-observation:{}", draft.id.0),
            json!({"kind": "camera_observation"}),
            vec![draft],
            AppendGuard {
                selection_generation: admission.selection.generation,
                context: Some((observation.character, admission.context_epoch, None)),
                accepted_reply_revision: None,
            },
        )?;
        facts.into_iter().next().ok_or(TimelineError::Invalid(
            "camera observation must commit one fact",
        ))
    }
}

//! Recipient-private observations from the in-game television.
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    identity::{CharacterId, EventId, RequestId},
    vision::{MAX_TV_FRAMES, Perspective, Trigger, VisualProvenance, VisualSource},
};

use super::{
    SessionTimeline,
    domain::{
        AppendGuard, EventDraft, EventKind, TimelineAssetRef, TimelineError, TimelineFact,
        TimelineMessagePart,
    },
    selection::TimelineAdmission,
};

#[derive(Debug, Serialize)]
pub(crate) struct TvObservation {
    source: &'static str,
    title: String,
    author: String,
    url: String,
    subtitles: String,
    time_seconds: f64,
    frame_count: usize,
    frame_spacing_seconds: f64,
    frame_times_seconds: Vec<f64>,
    frame_order: &'static str,
    context_window_seconds: f64,
    observation_kind: &'static str,
}

impl TvObservation {
    pub(crate) fn from_wire(
        value: &Value,
        frame_count: usize,
        automatic: bool,
    ) -> Result<Self, &'static str> {
        if value["source"] != "youtube" || frame_count > MAX_TV_FRAMES {
            return Err("invalid TV observation source or frame count");
        }
        let text = |key: &str, limit| {
            value[key]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(limit)
                .collect()
        };
        let bounded = |key: &str, limit: f64| {
            value[key]
                .as_f64()
                .filter(|n| n.is_finite())
                .unwrap_or_default()
                .clamp(0.0, limit)
        };
        let frame_times_seconds = if frame_count == 0 {
            Vec::new()
        } else {
            if value["frame_count"].as_u64() != Some(frame_count as u64) {
                return Err("TV observation does not match the attached frames");
            }
            let times = value["frame_times_seconds"]
                .as_array()
                .ok_or("TV observation has no frame timestamps")?;
            if times.len() != frame_count {
                return Err("TV observation does not match the frame timestamps");
            }
            let times = times
                .iter()
                .map(|time| {
                    time.as_f64()
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| n.min(864000.0))
                        .ok_or("invalid TV frame timestamp")
                })
                .collect::<Result<Vec<_>, _>>()?;
            if times.windows(2).any(|pair| pair[0] > pair[1])
                || value["frame_order"] != "oldest_first"
            {
                return Err("TV frames must be in chronological order");
            }
            times
        };
        Ok(Self {
            source: "youtube",
            title: text("title", 500),
            author: text("author", 300),
            url: text("url", 2000),
            subtitles: text("subtitles", 4096),
            time_seconds: bounded("time_seconds", 864000.0),
            frame_count,
            frame_spacing_seconds: if frame_count > 1 {
                bounded("frame_spacing_seconds", 1800.0)
            } else {
                0.0
            },
            frame_times_seconds,
            frame_order: "oldest_first",
            context_window_seconds: bounded("context_window_seconds", 864000.0),
            observation_kind: if automatic {
                "automatic_reaction"
            } else {
                "player_turn"
            },
        })
    }

    fn prompt(&self) -> String {
        let author = if self.author.is_empty() {
            "unknown"
        } else {
            &self.author
        };
        let mut text = format!(
            "[TV observation] You and the player are watching YouTube on the in-game TV. Video: {}. Author: {}. Playback position: {:.1} seconds. ",
            self.title, author, self.time_seconds
        );
        if self.frame_count == 0 {
            text.push_str("No TV frames are attached. ");
        } else {
            text.push_str(&format!("The attached {} frames show the TV screen in chronological order, {:.1} seconds apart. These are observations of the TV screen. ", self.frame_count, self.frame_spacing_seconds));
        }
        text.push_str("Distinguish the player's current words from the video dialogue. Do not assume that events shown in the video happened to you in the game.");
        if !self.frame_times_seconds.is_empty() {
            let timestamps = self
                .frame_times_seconds
                .iter()
                .map(|time| format!("{time:.1}"))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!(
                "\nFrame playback timestamps (seconds, same order as images): {timestamps}"
            ));
        }
        if !self.subtitles.is_empty() {
            text.push_str(&format!("\nHeard on TV (YouTube): {}", self.subtitles));
        }
        text.push_str("\n[/TV observation]");
        text
    }
}

impl SessionTimeline {
    pub(crate) fn publish_tv_observation(
        &mut self,
        admission: TimelineAdmission,
        character: CharacterId,
        request: RequestId,
        observation: TvObservation,
        frames: Vec<TimelineAssetRef>,
    ) -> Result<TimelineFact, TimelineError> {
        self.assert_admission(character, admission)?;
        if observation.frame_count != frames.len() {
            return Err(TimelineError::Invalid(
                "TV frame count changed during preparation",
            ));
        }
        let key = format!("tv-observation:{request}:{character}");
        let hash = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash.as_ref()[..16]);
        let mut draft = EventDraft::new(EventKind::CharacterObservation);
        draft.id = EventId(uuid::Uuid::from_bytes(bytes));
        draft.actor = Some(character.to_string());
        draft.observers.insert(character);
        let mut parts = vec![TimelineMessagePart::Text {
            text: observation.prompt(),
        }];
        let trigger = if observation.observation_kind == "automatic_reaction" {
            Trigger::AutomaticReaction
        } else {
            Trigger::PlayerTurn
        };
        let provenance = VisualProvenance::new(
            VisualSource::TvObserver,
            Perspective::Character,
            trigger,
            frames.len(),
        );
        parts.extend(
            frames
                .into_iter()
                .map(|asset| TimelineMessagePart::Image { asset }),
        );
        draft.payload.insert(
            "message".into(),
            json!({
                "content": parts,
                "provenance": provenance,
                "tv_observation": observation,
            }),
        );
        match self.store.event(self.branch, draft.id) {
            Ok(old) if old.draft.same_intent(&draft) => {
                if self
                    .store
                    .context_epoch_at(self.branch, character, Some(old.sequence))?
                    != admission.context_epoch
                {
                    return Err(TimelineError::ConcurrentWrite);
                }
                return Ok(old);
            }
            Ok(_) => return Err(TimelineError::Conflict),
            Err(TimelineError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let facts = self.store.append_guarded(
            self.branch,
            self.anchor().through,
            &key,
            json!({"request": request}),
            vec![draft],
            AppendGuard {
                selection_generation: admission.selection.generation,
                context: Some((character, admission.context_epoch, None)),
                accepted_reply_revision: None,
            },
        )?;
        facts.into_iter().next().ok_or(TimelineError::Invalid(
            "TV observation must commit one fact",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_observation_subtitles_are_private_and_replay_is_idempotent() {
        let wire = json!({
            "source": "youtube", "title": "Test video", "author": "Channel",
            "time_seconds": 18.5, "subtitles": "Dialogue on television",
            "frame_count": 8, "frame_times_seconds": [1,2,3,4,5,6,7,8],
            "frame_order": "oldest_first",
        });
        let mut timeline = SessionTimeline::new();
        let character = CharacterId::Kind;
        let admission = timeline.admission(character, timeline.selection()).unwrap();
        let request = RequestId::new();
        let first = timeline
            .publish_tv_observation(
                admission,
                character,
                request,
                TvObservation::from_wire(&wire, 0, false).unwrap(),
                Vec::new(),
            )
            .unwrap();
        let second = timeline
            .publish_tv_observation(
                admission,
                character,
                request,
                TvObservation::from_wire(&wire, 0, false).unwrap(),
                Vec::new(),
            )
            .unwrap();
        assert_eq!(first, second);
        let view = timeline
            .capture_context(character, super::super::ContextPosition::Latest)
            .unwrap()
            .view;
        let messages = view.messages();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].content.contains("Dialogue on television"));
        assert!(messages[0].content.contains("No TV frames are attached"));
        assert_eq!(messages[0].fields["tv_observation"]["frame_count"], 0);
        let other = timeline
            .capture_context(CharacterId::Crazy, super::super::ContextPosition::Latest)
            .unwrap()
            .view;
        assert!(other.messages().is_empty());
        let mut changed = wire.clone();
        changed["subtitles"] = json!("different dialogue");
        assert!(
            timeline
                .publish_tv_observation(
                    admission,
                    character,
                    request,
                    TvObservation::from_wire(&changed, 0, false).unwrap(),
                    Vec::new(),
                )
                .is_err()
        );
        assert!(TvObservation::from_wire(&wire, 4, false).is_err());
        assert!(TvObservation::from_wire(&wire, 8, false).is_ok());
        changed["frame_times_seconds"] = json!([8, 7, 6, 5, 4, 3, 2, 1]);
        assert!(TvObservation::from_wire(&changed, 8, false).is_err());
    }
}

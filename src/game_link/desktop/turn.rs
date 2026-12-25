use super::{GameLinkServices, hub::Lease};
use crate::{
    game_context::{GameExecutor, GameRuntimeContext},
    game_link::unity::TaskRoute,
    request::{
        InitiateRequest, ProcessingStage, ReplyRequest, RequestHandle, RequestObserver,
        RequestSource, RequestState, TimelineFence, UserInput,
    },
    timeline::{
        conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
        selection::TimelineSelection,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    message: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Flags {
    desktop_mode: bool,
    desktop_proactive: bool,
}

pub(super) struct Turn {
    handle: RequestHandle,
    observer: RequestObserver,
    route: TaskRoute,
    deadline: Instant,
    phase: Option<&'static str>,
    pub id: String,
}

pub(super) fn fence(
    api: &GameLinkServices,
    selection: TimelineSelection,
) -> Result<TimelineFence, String> {
    let timeline = api.timeline.lock().map_err(|_| "timeline unavailable")?;
    timeline
        .assert_selection(selection)
        .and_then(|_| timeline.assert_sandbox_write())
        .map_err(|_| "desktop requires an active writable Sandbox")?;
    Ok(TimelineFence {
        at: timeline.anchor(),
        selection,
    })
}

impl Turn {
    pub(super) fn submit(
        api: &GameLinkServices,
        lease: &Lease<'_>,
        selection: TimelineSelection,
        id: String,
        data: Input,
        flags: Flags,
        mut runtime: GameRuntimeContext,
    ) -> Result<Self, String> {
        if !flags.desktop_mode || flags.desktop_proactive != data.message.is_empty() {
            return Err("invalid desktop turn".into());
        }
        let character = lease.character;
        let source = RequestSource::Game(lease.id);
        let audience = ConversationAudience::player_to(character);
        runtime.executor = GameExecutor::Unity;
        runtime.world.insert("desktop_mode".into(), json!(true));
        runtime
            .world
            .insert("desktop_proactive".into(), json!(flags.desktop_proactive));
        runtime.validate()?;
        let runtime = Arc::new(runtime);
        let fence = fence(api, selection)?;
        let handle = if flags.desktop_proactive {
            api.chat.send(
                InitiateRequest::new(
                    character,
                    "Initiate a conversation with the player on the desktop.",
                    source,
                )
                .with_audience(audience)
                .with_game_context(runtime)
                .with_admission_fence(fence),
            )
        } else {
            let input = UserInput::new(data.message).map_err(|err| err.to_string())?;
            let mut message = ConversationMessage::new(
                input.event_id().0.simple().to_string(),
                ConversationSpeaker::Player,
                json!(input.text()),
                [character],
            );
            message.id = input.event_id();
            message.audience = audience.clone();
            api.chat.reply_with_input(
                ReplyRequest::new(character, message.id, source)
                    .with_audience(audience)
                    .with_game_context(runtime),
                message,
                fence,
            )
        }
        .map_err(|err| err.to_string())?;
        Ok(Self {
            observer: handle.observe(),
            handle,
            route: TaskRoute::new(&id, character.as_str(), "answer"),
            id,
            deadline: Instant::now() + Duration::from_secs(120),
            phase: None,
        })
    }

    pub(super) async fn next(&mut self) -> Option<Arc<crate::request::RequestSnapshot>> {
        loop {
            let snapshot = match tokio::time::timeout_at(self.deadline, self.observer.next()).await
            {
                Ok(Ok(Some(snapshot))) => snapshot,
                _ => return None,
            };
            let stage = match &snapshot.state {
                RequestState::Processing(ProcessingStage::GeneratingVoice { .. }) => {
                    Some("VOICING")
                }
                RequestState::Pending | RequestState::Processing(_) => {
                    Some(self.phase.unwrap_or("PENDING"))
                }
                _ => None,
            };
            if stage.is_some() && self.phase == stage {
                continue;
            }
            self.phase = stage;
            return Some(snapshot);
        }
    }

    pub(super) async fn prepare(
        &self,
        api: &GameLinkServices,
        snapshot: Option<Arc<crate::request::RequestSnapshot>>,
    ) -> (Value, bool, Option<crate::game_link::unity::VoiceFile>) {
        let Some(snapshot) = snapshot else {
            return (super::error(&self.id, "desktop turn expired"), true, None);
        };
        let stage = self.phase;
        let (mut frame, audio) = self.route.update(&snapshot).await;
        let admission = self.handle.record.admission();
        let valid = api.timeline.lock().is_ok_and(|timeline| {
            timeline
                .assert_sandbox_write()
                .and_then(|_| timeline.assert_admission(snapshot.metadata.character_id, admission))
                .is_ok()
        });
        if !valid {
            return (
                super::error(&self.id, "desktop timeline changed"),
                true,
                None,
            );
        }

        if let Some(stage) = stage {
            frame["status"] = json!(stage);
            frame["body"]["status"] = json!(stage);
        } else {
            presentation(&mut frame);
        }
        (frame, stage.is_none(), audio)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if !self.handle.snapshot().is_resolved() {
            self.handle.cancel();
        }
    }
}

fn presentation(frame: &mut Value) {
    if let Some(segments) = frame["body"]["result"]["segments"].as_array_mut() {
        for segment in segments {
            if let Some(fields) = segment.as_object_mut() {
                if let Some(commands) = fields.get_mut("commands").and_then(Value::as_array_mut) {
                    commands.retain(|c| {
                        c.as_str().is_some_and(|s| {
                            s.get(..4)
                                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("eye:"))
                        })
                    });
                }
                if let Some(intents) = fields.get_mut("intents").and_then(Value::as_array_mut) {
                    intents.retain(|intent| {
                        matches!(
                            intent["type"].as_str(),
                            Some(
                                "mita.emotion"
                                    | "mita.animation"
                                    | "mita.idle_animation"
                                    | "mita.outfit"
                                    | "eye.command"
                            )
                        )
                    });
                }
                fields.retain(|name, _| {
                    matches!(
                        name.as_str(),
                        "text"
                            | "emotions"
                            | "animations"
                            | "idle_animations"
                            | "clothes"
                            | "commands"
                            | "intents"
                    )
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_desktop_visual_directives_reach_the_overlay() {
        let mut frame = json!({"body":{"result":{"segments":[{
            "text":"hi","target":"Crazy","animations":["Wave"],"clothes":["A"],
            "commands":["eye:on","world:change"],"intents":[{"type":"eye.command"},{"type":"world.change"}],
            "interactions":["hug"],"start_game":"battleship"
        }]}}});
        presentation(&mut frame);
        assert_eq!(
            frame["body"]["result"]["segments"][0],
            json!({
                "text":"hi","animations":["Wave"],"clothes":["A"],
                "commands":["eye:on"],"intents":[{"type":"eye.command"}]
            })
        );
    }
}

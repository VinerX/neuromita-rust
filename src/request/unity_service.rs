//! Core policy for private observations and character event flushes.
use super::ChatApiState;
use crate::{
    character::{CharacterContext, GenerationFocus, character_definition},
    game_context::{GameExecutor, GameRuntimeContext},
    generation::{
        GenerationRequest, PreparedPrompt, ProposedResponse, ResponseGenerator, ResponseSegment,
    },
    identity::CharacterId,
    prompt_text::neutralize,
    request::TurnIntent,
    timeline::{ContextAnchor, selection::TimelineTurn, view::MitaView},
};
use serde_json::{Map, json};
use std::sync::Arc;

pub(crate) enum ServiceInput<'a> {
    Observe(Option<&'a str>),
    Flush {
        message: Option<&'a str>,
        has_events: bool,
    },
}

pub(crate) struct ServiceContext {
    pub runtime: Arc<GameRuntimeContext>,
    pub instruction: String,
}

impl ServiceInput<'_> {
    pub(crate) fn prepare(
        &self,
        character: CharacterId,
        mut runtime: Arc<GameRuntimeContext>,
    ) -> Result<ServiceContext, String> {
        if matches!(self, Self::Observe(_)) != (character == CharacterId::GameMaster) {
            return Err("invalid Unity service recipient".into());
        }
        if runtime.executor != GameExecutor::Unity {
            return Err("service task requires Unity scene context".into());
        }
        let instruction = match self {
            Self::Observe(command) => command.unwrap_or(
                "Review the active conversation and emit only the structured GameMaster intents needed to correct or guide it."),
            Self::Flush {message: Some(message), ..} => message,
            Self::Flush {has_events: true, ..} => "React to the accumulated Unity runtime events.",
            Self::Flush {..} => return Err("No runtime events or instruction to flush".into()),
        };
        let instruction = neutralize(instruction);
        Arc::make_mut(&mut runtime)
            .world
            .insert("unity_system_input".into(), json!(instruction));
        runtime.validate()?;
        Ok(ServiceContext {
            runtime,
            instruction,
        })
    }
}

pub(crate) struct Observation(GenerationRequest);

impl Observation {
    pub(crate) async fn generate(
        self,
        generator: &ResponseGenerator,
    ) -> Result<Vec<ResponseSegment>, crate::generation::GenerationError> {
        generator
            .generate(self.0)
            .await
            .map(|response| control_segments(&response))
    }
}

// Capture the configured prompt and provider at the actual owner/branch, without
// loading a character's conversation, memory, attachments or mutable variables.
pub(crate) fn observation_request(
    chat: &ChatApiState,
    turn: TimelineTurn,
    runtime: Arc<GameRuntimeContext>,
    instruction: String,
) -> Result<Observation, String> {
    if turn.character != CharacterId::GameMaster {
        return Err("invalid observation owner".into());
    }
    let anchor = ContextAnchor {
        branch_id: turn.selection.branch_id.0,
        through: turn.context_head,
    };
    let character = turn.character;
    let intent = TurnIntent::Initiate;
    let (_, preset, prompt) = chat
        .capture_model(character, intent)
        .map_err(|e| e.to_string())?;
    let definition = character_definition(character);
    let variables = std::collections::BTreeMap::from([
        ("CHARACTER_ID".to_owned(), json!(character)),
        ("CURRENT_INPUT".to_owned(), json!(instruction)),
        ("GM_INSTRUCTION".to_owned(), json!("")),
    ]);
    let rendered = prompt
        .as_ref()
        .map(|snapshot| snapshot.render(variables.clone(), "main_template.txt"))
        .transpose()
        .map_err(|e| e.to_string())?;
    let context = CharacterContext {
        character_id: character,
        description: definition.description.into(),
        prompt: definition.prompt.into(),
        runtime_context: Some(runtime),
        variables,
        state: Default::default(),
        working_state: Default::default(),
        memories: Vec::new(),
        memory_islands: Vec::new(),
        memory_relations: Vec::new(),
        reminders: Vec::new(),
        game: None,
        game_guard: None,
        player_relationship: Default::default(),
        game_key: None,
        view: MitaView::from_known(turn.selection.branch_id, turn.context_head, character, &[]),
        current_input: instruction.into(),
        focus: GenerationFocus {
            intent,
            reaction: None,
        },
        anchor,
        turn,
    };
    Ok(Observation(
        GenerationRequest::new(context, preset, None)
            .with_prompt(rendered.map(|p| PreparedPrompt::new(p.set_name, p.stable, p.context)))
            .with_post_dsl(prompt.and_then(|p| p.post_dsl())),
    ))
}

fn control_segments(proposal: &ProposedResponse) -> Vec<ResponseSegment> {
    proposal
        .segments()
        .iter()
        .filter_map(|segment| {
            let intents: Vec<_> = segment
                .intents
                .iter()
                .filter_map(|intent| {
                    let message = intent.payload.get("message")?.as_str()?.trim();
                    if message.is_empty() {
                        return None;
                    }
                    let mut payload = Map::from_iter([("message".to_owned(), json!(message))]);
                    match intent.kind.as_str() {
                        "dialogue.send_system_message" => {
                            let target = CharacterId::parse(
                                intent.payload.get("character")?.as_str()?.trim(),
                            )?;
                            if target == CharacterId::GameMaster {
                                return None;
                            }
                            payload.insert("character".to_owned(), json!(target));
                        }
                        "dialogue.broadcast_system_message" => {}
                        _ => return None,
                    }
                    Some(crate::generation::SegmentIntent {
                        kind: intent.kind.clone(),
                        payload,
                    })
                })
                .collect();
            (!intents.is_empty()).then(|| ResponseSegment {
                intents,
                ..Default::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_requires_the_right_recipient_and_fresh_input() {
        let runtime = Arc::new(GameRuntimeContext {
            executor: GameExecutor::Unity,
            revision: 1,
            ..Default::default()
        });
        let observe = ServiceInput::Observe(Some("observe"));
        assert!(observe.prepare(CharacterId::Kind, runtime.clone()).is_err());
        let gm = observe
            .prepare(CharacterId::GameMaster, runtime.clone())
            .unwrap();
        assert_eq!(gm.runtime.world["unity_system_input"], "observe");
        assert!(runtime.world.is_empty());
        let flush = ServiceInput::Flush {
            message: None,
            has_events: true,
        };
        assert!(
            flush
                .prepare(CharacterId::GameMaster, runtime.clone())
                .is_err()
        );
        assert!(flush.prepare(CharacterId::Kind, runtime.clone()).is_ok());
        assert!(
            ServiceInput::Flush {
                message: None,
                has_events: false
            }
            .prepare(CharacterId::Kind, runtime)
            .is_err()
        );
    }
}

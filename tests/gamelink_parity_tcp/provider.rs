use neuromita::{
    app::{ApplicationConfig, RuntimeLimits},
    game_link::GameLinkConfig,
    generation::{
        GenerationError, GenerationInput, GenerationPreset, GenerationProvider,
        MessageTransformKind, PromptMessage, PromptRole, ProviderFuture, ProviderKind,
        ProviderTemplate, ResponseGenerator, StructuredResponse, apply_message_transforms,
        gemini::{GeminiTemplate, GenerationSettings},
    },
    request::TurnIntent,
    timeline::TimelineConfig,
};
use serde_json::{Value, json};
use std::{num::NonZeroUsize, path::Path, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

pub struct Call {
    pub evidence: Value,
    pub release: oneshot::Sender<()>,
}

struct Synthetic {
    calls: mpsc::UnboundedSender<Call>,
    response: String,
    lore: Value,
}

fn messages(prompt: &[PromptMessage]) -> Value {
    Value::Array(
        prompt
            .iter()
            .map(|m| {
                let role = match m.role {
                    PromptRole::User => "user",
                    PromptRole::Assistant => "assistant",
                    PromptRole::System => "system",
                };
                json!({"role":role,"content":m.text.as_ref()})
            })
            .collect(),
    )
}

impl GenerationProvider for Synthetic {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(&self, input: GenerationInput, template: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            let ProviderTemplate::Gemini(template) = template else {
                return Err(GenerationError::Unavailable(template.kind()));
            };
            // This fixture consumes the admitted turn only, without replaying prior dialogue.
            let owner = input.character_id.to_string();
            let mut prompt = vec![PromptMessage {
                role: PromptRole::System,
                text: "synthetic state".into(),
            }];
            if let Some(runtime) = &input.runtime_context {
                if let Some(lore) = runtime
                    .world
                    .get("worldMita")
                    .and_then(Value::as_str)
                    .or(runtime.scene.as_deref())
                    .and_then(|world| self.lore[world].as_str())
                {
                    prompt.push(PromptMessage {
                        role: PromptRole::System,
                        text: lore.into(),
                    });
                }
                prompt.push(PromptMessage {
                    role: PromptRole::User,
                    text: runtime.render(),
                });
            }
            if let TurnIntent::React(id) = input.focus.intent
                && let Some(event) = input
                    .view
                    .world_events()
                    .into_iter()
                    .find(|e| e.event_id == id)
            {
                prompt.push(PromptMessage {
                    role: PromptRole::User,
                    text: json!(event.payload).to_string().into(),
                });
            }
            // Reply requests carry the visible message by event ID, not in current_input.
            let text = match input.focus.intent {
                TurnIntent::Reply(id) => input
                    .view
                    .message_by_event(id)
                    .map(|message| Arc::from(message.content.as_str()))
                    .unwrap_or_else(|| input.current_input.clone()),
                _ => input.current_input.clone(),
            };
            prompt.push(PromptMessage {
                role: PromptRole::User,
                text,
            });
            let before = messages(&prompt);
            let final_prompt = apply_message_transforms(prompt, template.transforms());
            let (release, wait) = oneshot::channel();
            let stopped = || GenerationError::Transport("fixture stopped".into());
            self.calls
                .send(Call {
                    release,
                    evidence: json!({
                        "owner": owner,
                        "before": before,
                        "messages": messages(&final_prompt)
                    }),
                })
                .map_err(|_| stopped())?;
            wait.await.map_err(|_| stopped())?;
            Ok(StructuredResponse::spoken(self.response.clone()))
        })
    }
}

pub fn config(
    plan: &Value,
    database: &Path,
    calls: mpsc::UnboundedSender<Call>,
) -> ApplicationConfig {
    let normalize = MessageTransformKind::NormalizeSystemMessages;
    assert_eq!(plan["transforms"], json!([{"id":normalize.id()}]));
    let template = GeminiTemplate::new(
        "http://127.0.0.1:0/",
        "fixture",
        "synthetic",
        GenerationSettings::new(0.0, 128, Duration::from_secs(120)).unwrap(),
    )
    .unwrap()
    .with_transforms(vec![normalize.instantiate()]);
    let provider: Arc<dyn GenerationProvider> = Arc::new(Synthetic {
        calls,
        response: plan["stub"]["response"].as_str().unwrap().into(),
        lore: plan["lore"].clone(),
    });
    let capacity = NonZeroUsize::new(plan["steps"].as_array().unwrap().len()).unwrap();
    let bind = "127.0.0.1:0".parse().unwrap();
    let mut cfg = ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::Gemini(template)),
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: capacity,
            discovery_buffer: capacity,
            character_commands: capacity,
            presenter_updates: capacity,
            retained_finished: capacity,
        },
        bind,
    );
    cfg.game_link = Some(GameLinkConfig::new(bind));
    cfg.timeline = TimelineConfig::Persistent {
        database: database.to_owned(),
    };
    cfg
}

use neuromita::{
    app::{ApplicationConfig, RuntimeLimits},
    game_context::HardcoreTurnScope,
    game_link::GameLinkConfig,
    generation::{
        GenerationError, GenerationInput, GenerationObserver, GenerationPreset, GenerationProvider,
        MessageTransformKind, PromptMessage, PromptRole, ProviderFuture, ProviderKind,
        ProviderTemplate, ResponseGenerator, StructuredResponse, VirtualPrompt,
        apply_message_transforms,
        gemini::{GeminiTemplate, GenerationSettings},
    },
    request::TurnIntent,
    timeline::TimelineConfig,
};
use ring::digest::{self, SHA256};
use serde_json::{Value, json};
use std::{num::NonZeroUsize, path::Path, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

pub const VIRTUAL_OWNER_SOURCE: &str = "task_update.data.character";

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

// Use the parity protocol's UnitySessions owner key, derived only from the
// admitted provider scope. Rust stores the session as a UUID, GameLink uses hex.
fn hardcore_owner(scope: &HardcoreTurnScope) -> String {
    let scope = json!(scope);
    let session: Uuid = serde_json::from_value(scope["session_id"].clone()).unwrap();
    let key = json!({
        "instance_id": scope["actor_instance_id"].as_str().unwrap(),
        "session_id": session.simple().to_string(),
    });
    let hash: String = digest::digest(&SHA256, key.to_string().as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("hc_actor_{hash}_{}", scope["epoch"].as_u64().unwrap())
}

impl Synthetic {
    async fn dispatch(
        &self,
        mut evidence: Value,
        prompt: Vec<PromptMessage>,
        template: ProviderTemplate,
    ) -> Result<StructuredResponse, GenerationError> {
        let ProviderTemplate::Gemini(template) = template else {
            return Err(GenerationError::Unavailable(template.kind()));
        };
        let before = messages(&prompt);
        let final_prompt = apply_message_transforms(prompt, template.transforms());
        evidence["before"] = before;
        evidence["messages"] = messages(&final_prompt);
        let (release, wait) = oneshot::channel();
        let stopped = || GenerationError::Transport("fixture stopped".into());
        self.calls
            .send(Call { release, evidence })
            .map_err(|_| stopped())?;
        wait.await.map_err(|_| stopped())?;
        Ok(StructuredResponse::spoken(self.response.clone()))
    }
}

impl GenerationProvider for Synthetic {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(&self, input: GenerationInput, template: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            // This fixture consumes the admitted turn only, without replaying prior dialogue.
            let owner = input
                .runtime_context
                .as_ref()
                .and_then(|runtime| runtime.hardcore_scope.as_ref())
                .map(hardcore_owner)
                .unwrap_or_else(|| input.character_id.to_string());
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
            self.dispatch(json!({"owner":owner}), prompt, template)
                .await
        })
    }

    fn generate_virtual<'a>(
        &'a self,
        prompt: VirtualPrompt<'a>,
        template: ProviderTemplate,
        _observer: &'a mut dyn GenerationObserver,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            prompt.authorize()?;
            // VirtualPrompt carries text and permission only. Wire supplies the task identity.
            let response = self
                .dispatch(
                    json!({"owner_source":VIRTUAL_OWNER_SOURCE}),
                    prompt.messages().to_vec(),
                    template,
                )
                .await?;
            prompt.authorize()?;
            Ok(response)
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

#[test]
fn hardcore_owner_uses_session_instance_and_epoch_from_provider_scope() {
    let owner = |session: Uuid, instance: &str, epoch: u64| {
        let scope = serde_json::from_value(json!({
            "session_id":session,"branch_id":Uuid::new_v4(),"character_id":"Kind",
            "actor_instance_id":instance,"epoch":epoch
        }))
        .unwrap();
        hardcore_owner(&scope)
    };
    let a = owner(Uuid::nil(), "actor-a", 0);
    assert_eq!(
        a,
        "hc_actor_a48b9836bed2565320e9f86b13b59e1a49666f71a0427de7f6ea8ee585687b5a_0"
    );
    assert_eq!(a, owner(Uuid::nil(), "actor-a", 0));
    assert_ne!(a, owner(Uuid::nil(), "actor-b", 0));
    assert_ne!(a, owner(Uuid::nil(), "actor-a", 1));
    assert_ne!(a, owner(Uuid::new_v4(), "actor-a", 0));
}

//! Transient runtime information captured from one connected game session.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;

pub(crate) mod novel;
mod skills;
pub(crate) mod unity_prompt;
mod world_context;
pub use skills::GameSkills;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GameExecutor {
    #[default]
    Native,
    Unity,
    Novel,
}

impl GameExecutor {
    pub(crate) fn action_guidance(self) -> Option<&'static str> {
        match self {
            Self::Native => None,
            Self::Novel => Some(
                "Use only the visual novel's documented poses, emotions and novel.* intents. Unity owns the room, placement and appearance; never invent player movement.",
            ),
            Self::Unity => Some(concat!(
                "For game actions, follow the Unity scene's intent_rules, runtime_capabilities and documented action commands. ",
                "Use segment intents for named intents and the specified fields for other commands. ",
                "Unity's invitation commands hug, patting and carry are executed through the segment animations field, ",
                "even when the scene calls them interaction commands. The interactions field is for registered world interactions. ",
                "When you agree to offer an available contact that requires the player's acceptance, include its invitation animation command ",
                "in the same response and wait for acceptance. The game checks what is currently possible. ",
                "Do not report outcomes before the world confirms them."
            )),
        }
    }

    pub(crate) fn normalize_response_segments(
        self,
        segments: &mut [crate::generation_contract::ResponseSegment],
    ) {
        if self != Self::Unity {
            return;
        }
        for segment in segments {
            let mut interactions = Vec::with_capacity(segment.interactions.len());
            for command in std::mem::take(&mut segment.interactions) {
                if let Some(invitation) = unity_invitation(&command) {
                    if !segment
                        .animations
                        .iter()
                        .any(|animation| unity_invitation(animation) == Some(invitation))
                    {
                        segment.animations.push(invitation.into());
                    }
                } else {
                    interactions.push(command);
                }
            }
            segment.interactions = interactions;
        }
    }
}

fn unity_invitation(command: &str) -> Option<&'static str> {
    match command.trim().to_ascii_lowercase().as_str() {
        "hug" => Some("hug"),
        "patting" => Some("patting"),
        "carry" | "carry_mita" | "carrymita" => Some("carry"),
        _ => None,
    }
}

pub use crate::identity::HardcoreTurnScope;

/// One Unity request owns the ordered directives. Only GameLink admits them.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneDirectives {
    pub(crate) recipient: crate::identity::CharacterId,
    pub(crate) scene: Option<String>,
    pub(crate) instructions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GameRuntimeContext {
    pub revision: u64,
    pub scene: Option<String>,
    pub world: Map<String, Value>,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing)]
    pub skills: GameSkills,
    #[serde(skip)]
    pub executor: GameExecutor,
    #[serde(skip)]
    pub hardcore_scope: Option<HardcoreTurnScope>,
    #[serde(skip)]
    /// Internally admitted observation required by this turn.
    pub current_observation: Option<crate::identity::EventId>,
    #[serde(skip)]
    pub interim_tool_speech: bool,
    #[serde(skip)]
    pub relationship_time_ms: Option<u64>,
    #[serde(skip)]
    pub scene_directives: Option<Box<SceneDirectives>>,
}

impl GameRuntimeContext {
    pub fn validate(&self) -> Result<(), &'static str> {
        let world_limit = match self.executor {
            GameExecutor::Native | GameExecutor::Novel => 32 * 1024,
            GameExecutor::Unity => 512 * 1024,
        };
        if self.scene.as_ref().is_some_and(|s| s.len() > 256)
            || self.capabilities.len() > 64
            || self
                .capabilities
                .iter()
                .any(|c| c.is_empty() || c.len() > 128)
            || self.world.len() > 128
            || self.world.keys().any(|key| key.len() > 128)
            || serde_json::to_vec(&self.world).map_or(true, |data| data.len() > world_limit)
        {
            return Err("game runtime context exceeds limits");
        }
        Ok(())
    }

    pub fn render(&self) -> Arc<str> {
        if self.executor == GameExecutor::Novel {
            return Arc::from(
                self.world
                    .get("novel")
                    .map(Value::to_string)
                    .unwrap_or_default(),
            );
        }
        if self.hardcore_scope.is_some()
            && let Some(prompt) = self
                .world
                .get("exact_gameplay_context")
                .and_then(Value::as_str)
        {
            return Arc::from(prompt);
        }
        Arc::from(serde_json::to_string(self).expect("validated runtime context is serializable"))
    }
}

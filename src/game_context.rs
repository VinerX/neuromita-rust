//! Transient runtime information captured from one connected game session.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;

mod skills;
pub use skills::GameSkills;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GameExecutor {
    #[default]
    Native,
    Unity,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HardcoreTurnScope {
    pub(crate) session_id: crate::identity::SessionId,
    pub(crate) branch_id: crate::identity::BranchId,
    pub(crate) actor_instance_id: String,
    pub(crate) character_id: crate::identity::CharacterId,
    pub(crate) epoch: u64,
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
}

impl GameRuntimeContext {
    pub fn validate(&self) -> Result<(), &'static str> {
        let world_limit = match self.executor {
            GameExecutor::Native => 32 * 1024,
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
        if self.hardcore_scope.is_some()
            && let Some(prompt) = self.world.get("exact_gameplay_context").and_then(Value::as_str)
        {
            return Arc::from(prompt);
        }
        Arc::from(serde_json::to_string(self).expect("validated runtime context is serializable"))
    }
}

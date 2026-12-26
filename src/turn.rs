use crate::{
    character_state::{CharacterStateDelta, CharacterWorkingState},
    games::ModelGameAction,
    memory::MemoryCommand,
};
use serde_json::Value;
use std::sync::Arc;

/// A typed change proposed by a validated model response. No world mutation
/// occurs while these values are being assembled.
#[derive(Debug, Clone, PartialEq)]
pub enum ResponseEffect {
    DescribeImage(crate::timeline::domain::ImageDescriptionTarget, String),
    ChangeCharacterState(CharacterStateDelta),
    ReplaceWorkingState(CharacterWorkingState),
    UpdatePlayerRelationship(crate::relationships::PlayerPatch),
    MutateMemory(Vec<MemoryCommand>),
    /// Validated model-authored game commands, applied atomically with the reply.
    Game(Vec<ModelGameAction>),
    MutateReminders(Vec<crate::reminder_contract::ReminderRequest>),
    ChangeCharacterVariables(std::collections::BTreeMap<String, Value>),
}

pub use crate::generation_contract::{ResponseSegment, SegmentIntent};

#[derive(Debug, Clone)]
pub struct TurnProposal {
    text: Arc<str>,
    segments: Arc<[ResponseSegment]>,
    effects: Arc<[ResponseEffect]>,
}

impl TurnProposal {
    pub(crate) fn validated(
        text: Arc<str>,
        segments: Vec<ResponseSegment>,
        effects: Vec<ResponseEffect>,
    ) -> Self {
        Self {
            text,
            segments: segments.into(),
            effects: effects.into(),
        }
    }
    pub(crate) fn with_character_variables(
        mut self,
        variables: std::collections::BTreeMap<String, Value>,
    ) -> Self {
        if !variables.is_empty() {
            let mut effects = self.effects.to_vec();
            effects.push(ResponseEffect::ChangeCharacterVariables(variables));
            self.effects = effects.into();
        }
        self
    }
    pub fn text(&self) -> &Arc<str> {
        &self.text
    }
    pub fn segments(&self) -> &[ResponseSegment] {
        &self.segments
    }
    pub fn effects(&self) -> &[ResponseEffect] {
        &self.effects
    }
}

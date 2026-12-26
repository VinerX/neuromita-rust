use std::collections::BTreeMap;

use neuromita::{
    character::CharacterState,
    timeline::domain::{ActorKey, CharacterBehavior, TimelineError},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::model::{RelationshipContext, SubjectId};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Counters {
    revision: u64,
    accepted_replies: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Baseline {
    owner: ActorKey,
    counters: Counters,
    values: BTreeMap<String, Value>,
    bindings: BTreeMap<String, SubjectId>,
}

impl Baseline {
    pub fn migrate(
        owner: ActorKey,
        state: &CharacterState,
        variables: &BTreeMap<String, Value>,
        bindings: BTreeMap<String, SubjectId>,
    ) -> Result<Self, TimelineError> {
        let behavior = CharacterBehavior {
            attitude: state.attitude,
            boredom: state.boredom,
            stress: state.stress,
        };
        if !behavior.is_valid() {
            return Err(TimelineError::Invalid("invalid accepted behavior"));
        }
        let mut values = variables.clone();
        for (name, value) in [
            ("attitude", behavior.attitude),
            ("boredom", behavior.boredom),
            ("stress", behavior.stress),
        ] {
            if values.insert(name.into(), json!(value)).is_some() {
                return Err(TimelineError::Invalid("reserved variable collision"));
            }
        }
        for (name, subject) in &bindings {
            if *subject == SubjectId::Character(owner)
                || matches!(name.as_str(), "boredom" | "stress")
                || !values.get(name).is_some_and(Value::is_number)
            {
                return Err(TimelineError::Invalid("invalid explicit metric binding"));
            }
        }
        Ok(Self {
            owner,
            counters: Counters {
                revision: state.revision,
                accepted_replies: state.accepted_replies,
            },
            values,
            bindings,
        })
    }

    pub fn owner(&self) -> ActorKey {
        self.owner
    }

    pub fn subjects(&self) -> impl Iterator<Item = SubjectId> + '_ {
        self.bindings.values().copied()
    }

    pub fn project(self, context: &mut RelationshipContext) {
        context.counters = Some(self.counters);
        for (name, value) in self.values {
            let subject = self.bindings.get(&name).copied();
            context.seed(name, value, subject);
        }
    }
}

pub struct Restored {
    pub owner: ActorKey,
    pub state: CharacterState,
    pub variables: BTreeMap<String, Value>,
    pub bindings: BTreeMap<String, SubjectId>,
}

pub fn restore(context: &RelationshipContext) -> Option<Restored> {
    let counters = context.counters.as_ref()?;
    let mut variables: BTreeMap<_, _> = context
        .legacy()
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.clone()))
        .collect();
    let state = CharacterState {
        revision: counters.revision,
        accepted_replies: counters.accepted_replies,
        attitude: variables.remove("attitude")?.as_f64()?,
        boredom: variables.remove("boredom")?.as_f64()?,
        stress: variables.remove("stress")?.as_f64()?,
    };
    Some(Restored {
        owner: context.owner(),
        state,
        variables,
        bindings: context.bindings(),
    })
}

use std::sync::Arc;

use crate::{
    games::GameProjection,
    identity::CharacterId,
    interaction::TurnIntent,
    timeline::{
        ContextAnchor, ContextReadVersion, EventId,
        domain::{CharacterWorkingState, EventKind, MemoryRecord},
        selection::TimelineTurn,
        view::MitaView,
    },
};

use crate::localization::{LocalizedText, i18n};

/// Immutable Core-owned definition. Frontends may attach visual resources by stable ID.
#[derive(Debug, Clone)]
pub struct CharacterDefinition {
    pub id: CharacterId,
    pub name: LocalizedText,
    pub conversation_name: LocalizedText,
    pub description: &'static str,
    pub prompt: &'static str,
}

pub fn character_definition(id: CharacterId) -> CharacterDefinition {
    match id {
        CharacterId::Crazy => CharacterDefinition {
            id,
            name: i18n("character.crazy", "Безумная Мита"),
            conversation_name: i18n("character.crazy.with", "Безумной Митой"),
            description: "Безумная Мита — собеседница игрока.",
            prompt: "Отвечай от лица Безумной Миты. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::Kind => CharacterDefinition {
            id,
            name: i18n("character.kind", "Добрая Мита"),
            conversation_name: i18n("character.kind.with", "Доброй Митой"),
            description: "Добрая Мита — внимательная и спокойная собеседница игрока.",
            prompt: "Отвечай от лица Доброй Миты. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::Cappie => CharacterDefinition {
            id,
            name: i18n("character.cappie", "Кепочка"),
            conversation_name: i18n("character.cappie.with", "Кепочкой"),
            description: "Кепочка — собеседница игрока.",
            prompt: "Отвечай от лица Кепочки. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::ShortHair => CharacterDefinition {
            id,
            name: i18n("character.shorthair", "Коротковолосая Мита"),
            conversation_name: i18n("character.shorthair.with", "Коротковолосой Митой"),
            description: "Коротковолосая Мита — собеседница игрока.",
            prompt: "Отвечай от лица Коротковолосой Миты. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::Mila => CharacterDefinition {
            id,
            name: i18n("character.mila", "Мила"),
            conversation_name: i18n("character.mila.with", "Милой"),
            description: "Мила — собеседница игрока.",
            prompt: "Отвечай от лица Милы. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::Sleepy => CharacterDefinition {
            id,
            name: i18n("character.sleepy", "Сонная Мита"),
            conversation_name: i18n("character.sleepy.with", "Сонной Митой"),
            description: "Сонная Мита — собеседница игрока.",
            prompt: "Отвечай от лица Сонной Миты. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::Ghost => CharacterDefinition {
            id,
            name: i18n("character.ghost", "Призрачная Мита"),
            conversation_name: i18n("character.ghost.with", "Призрачной Митой"),
            description: "Призрачная Мита — собеседница игрока.",
            prompt: "Отвечай от лица Призрачной Миты. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::Creepy => CharacterDefinition {
            id,
            name: i18n("character.creepy", "Жуткая Мита"),
            conversation_name: i18n("character.creepy.with", "Жуткой Митой"),
            description: "Жуткая Мита — собеседница игрока.",
            prompt: "Отвечай от лица Жуткой Миты. Учитывай только предоставленные тебе сведения и историю.",
        },
        CharacterId::TwoD => CharacterDefinition {
            id,
            name: i18n("character.twod", "2D Мита"),
            conversation_name: i18n("character.twod.with", "2D Митой"),
            description: "2D Мита живёт в доме визуальной новеллы.",
            prompt: "Отвечай от лица 2D Миты. Используй только предоставленные сведения о доме визуальной новеллы и её истории.",
        },
        CharacterId::GameMaster => CharacterDefinition {
            id,
            name: i18n("character.gamemaster", "Мастер игры"),
            conversation_name: i18n("character.gamemaster.with", "Мастером игры"),
            description: "Мастер игры — ведущий разговора.",
            prompt: "Отвечай от лица Мастера игры. Учитывай только предоставленные тебе сведения и историю.",
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterRuntimeProfile {
    pub voice_enabled: bool,
    pub knowledge_enabled: bool,
    pub tools_enabled: bool,
    pub history_message_limit: Option<usize>,
    pub visual_novel: bool,
}

impl CharacterId {
    pub const fn runtime_profile(self) -> CharacterRuntimeProfile {
        match self {
            Self::TwoD => CharacterRuntimeProfile {
                voice_enabled: false,
                knowledge_enabled: false,
                tools_enabled: false,
                history_message_limit: Some(40),
                visual_novel: true,
            },
            _ => CharacterRuntimeProfile {
                voice_enabled: true,
                knowledge_enabled: true,
                tools_enabled: true,
                history_message_limit: None,
                visual_novel: false,
            },
        }
    }
}

pub fn character_catalog() -> impl ExactSizeIterator<Item = CharacterDefinition> {
    CharacterId::ALL.into_iter().map(character_definition)
}

use crate::character_state::CharacterState;

pub(crate) struct Character {
    pub(super) id: CharacterId,
    pub(super) description: Arc<str>,
    pub(super) prompt: Arc<str>,
    pub(super) state: CharacterState,
}

impl Character {
    pub(super) fn create(id: CharacterId) -> Self {
        let definition = character_definition(id);
        Self {
            id,
            description: Arc::from(definition.description),
            prompt: Arc::from(definition.prompt),
            state: CharacterState::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionCause {
    pub event_id: EventId,
    pub kind: EventKind,
    pub description: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationFocus {
    pub intent: TurnIntent,
    pub reaction: Option<ReactionCause>,
}

#[derive(Debug, Clone)]
pub struct CharacterContext {
    pub character_id: CharacterId,
    /// Variables captured by the character owner at the same Timeline anchor.
    pub variables: std::collections::BTreeMap<String, serde_json::Value>,
    pub description: Arc<str>,
    pub prompt: Arc<str>,
    pub runtime_context: Option<Arc<crate::game_context::GameRuntimeContext>>,
    pub state: CharacterState,
    pub working_state: CharacterWorkingState,
    pub memories: Vec<MemoryRecord>,
    pub memory_relations: Vec<crate::memory::MemoryRelation>,
    pub memory_islands: Vec<MemoryRecord>,
    pub view: MitaView,
    /// Role-limited board projection for this character only.
    pub game: Option<GameProjection>,
    /// Own active reminders of the selected branch; never another character's.
    pub reminders: Vec<crate::reminder_contract::ReminderPrompt>,
    pub current_input: Arc<str>,
    pub focus: GenerationFocus,
    pub anchor: ContextAnchor,
    pub(crate) turn: TimelineTurn,
    pub(crate) game_key: Option<crate::identity::EventId>,
    pub(crate) game_guard: Option<crate::identity::EventId>,
    pub(crate) player_relationship: crate::relationships::PlayerProjection,
}

impl CharacterContext {
    pub(crate) fn game_executor(&self) -> crate::game_context::GameExecutor {
        use crate::game_context::GameExecutor;

        if self.character_id.runtime_profile().visual_novel {
            return GameExecutor::Novel;
        }
        self.runtime_context
            .as_ref()
            .map_or(GameExecutor::Native, |runtime| runtime.executor)
    }

    pub(crate) fn supports_secret_reveal(&self) -> bool {
        matches!(
            self.character_id,
            CharacterId::Crazy | CharacterId::Ghost | CharacterId::Creepy
        )
    }

    pub(crate) fn secret_pending(&self) -> bool {
        self.supports_secret_reveal()
            && !["secretExposed", "secretExposedFirst"]
                .iter()
                .any(|key| self.variables.get(*key).and_then(|v| v.as_bool()) == Some(true))
    }

    /// Timeline owner that actually captured this context, independent of the requested template.
    pub fn actor_key(&self) -> crate::timeline::domain::ActorKey {
        self.turn.owner
    }
}

#[derive(Debug, Clone)]
pub struct CharacterView {
    pub read_version: ContextReadVersion,
    pub(crate) accepted_replies: super::accepted_reply::AcceptedReplies,
    pub game: Option<GameProjection>,
    pub character_id: CharacterId,
    pub description: Arc<str>,
    pub prompt: Arc<str>,
    pub state: CharacterState,
    pub working_state: CharacterWorkingState,
    pub memories: Vec<MemoryRecord>,
    pub memory_relations: Vec<crate::memory::MemoryRelation>,
    pub memory_islands: Vec<MemoryRecord>,
    pub view: MitaView,
}

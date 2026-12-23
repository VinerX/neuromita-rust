mod accepted_reply;
mod handler;
pub use crate::memory;
pub(crate) mod memory_access;
mod model;
mod portable_access;
pub use crate::character_state as state;
pub use crate::character_state::CharacterState;
mod variables_access;

pub use crate::identity::CharacterId;
pub(crate) use crate::timeline::CharacterConversationView;
pub(crate) use accepted_reply::LauncherReplyEffects;
pub use accepted_reply::{AcceptedReplyDetails, AcceptedReplyEffect};
pub(crate) use handler::AcceptanceContext;
pub(crate) use handler::CharacterRegistry;
pub use handler::{AcceptedResponse, CharacterError, CharacterHandle};
pub(crate) use handler::{GameStartGate, ReminderBridge, UnityConnectionPresence};
pub use model::{
    CharacterContext, CharacterDefinition, CharacterRuntimeProfile, CharacterView, GenerationFocus,
    ReactionCause, character_catalog, character_definition,
};

pub use memory_access::{CharacterMemorySnapshot, MemoryEditResult};
pub use portable_access::{CharacterPortableResult, CharacterPortableSnapshot};
pub use variables_access::CharacterVariablesSnapshot;

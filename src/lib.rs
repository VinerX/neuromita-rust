pub mod adapters;
pub mod agent_ipc;
pub mod ai_contract;
pub mod ai_runtime;
pub mod api;
pub mod app;
pub mod audio;
pub mod character;
pub mod character_state;
pub mod diagnostics;
pub mod document_revision;
pub mod export_publication;
pub mod finetune;
pub mod game_context;
pub mod game_link;
pub mod games;
pub mod generation;
pub use neuromita_contracts::generation_contract;
mod identity;
mod import_json;
mod interaction;
pub mod knowledge;
pub mod launcher;
pub mod lifecycle;
pub mod localization;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod music;
pub mod preset_transfer;
pub use neuromita_contracts::prompt_contract;
mod prompt_text;
pub mod prompts;
#[cfg(feature = "sqlite-system")]
pub mod python_knowledge;
pub mod relationships;
pub mod reminder_contract;
pub use neuromita_contracts::retrieval_contract;
// Administrative workflows are contract-tested; an authenticated control route is not yet wired.
#[cfg_attr(not(test), allow(dead_code))]
mod maintenance;
pub mod migration;
pub mod onboarding;
pub mod portable;
pub mod presentation;
pub use neuromita_radix::radix_index;
#[cfg(feature = "sqlite-system")]
pub mod recovery_inventory;
#[cfg(feature = "sqlite-system")]
pub mod recovery_snapshot;
pub mod reminders;
pub mod request;
pub(crate) mod request_wire;
mod runtime;
pub mod server;
pub mod settings;
pub mod telegram_admin;
pub mod telegram_sidecar;
pub mod telegram_voice;
pub mod timeline;
pub mod voice;

pub use interaction::UserInput;
pub use neuromita_memory::memory;
pub mod turn;
pub mod updater;

pub mod download_sources;
pub mod releases;
pub mod remote_voice;
pub mod version;
pub mod video_capture;

mod vision;

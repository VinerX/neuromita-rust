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
pub mod generation_contract;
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
pub mod prompt_contract;
pub mod prompts;
pub mod relationships;
pub mod reminder_contract;
pub mod retrieval_contract;
// Administrative workflows are contract-tested; an authenticated control route is not yet wired.
#[cfg_attr(not(test), allow(dead_code))]
mod maintenance;
pub mod migration;
pub mod onboarding;
pub mod portable;
pub mod presentation;
pub mod radix_index;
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

pub mod memory;
pub use interaction::UserInput;
pub mod turn;
pub mod updater;

pub mod download_sources;
pub mod releases;
pub mod remote_voice;
pub mod version;
pub mod video_capture;

mod vision;

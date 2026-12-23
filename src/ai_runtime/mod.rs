//! Official native AI workers, installation and service ownership.

pub mod install_operation;
pub mod installation_owner;
pub mod legacy_models;
pub mod live_speech;
pub mod model_identity;
pub mod native_approval;
pub mod native_controller;
pub mod native_download_operation;
pub mod native_https;
pub mod native_model;
pub mod native_package_install;
pub mod native_registry;
pub mod native_release_index;
pub mod native_revisions;
pub mod native_service;
pub mod native_speech;
pub mod native_trust;
mod native_vendor_release;
mod native_worker_installation;
pub mod native_worker_package;
pub mod native_worker_recipe;
pub mod native_worker_runtime;
mod native_worker_rvc;
mod native_worker_semantic;
mod native_worker_speech;
mod native_worker_store;
pub mod native_worker_weights;
pub mod native_workflow;
pub mod runtime_status;
pub mod semantic_workers;
pub mod service_workers;
pub mod speech;
pub mod speech_languages;
pub mod system_hardware;
pub mod voice_set;
mod voice_set_archive;
pub mod voice_set_distribution;

pub use crate::ai_contract::AiService;

pub(crate) fn valid_segment(name: &str) -> bool {
    !name.is_empty()
        && name.is_ascii()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

//! Observable snapshots of native worker lifecycle; not an install inventory.

use std::collections::HashMap;

use uuid::Uuid;

use super::AiService;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimePhase {
    Stopped,
    Starting,
    WorkerRunning,
    ModelReady,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedModel {
    pub plugin_id: String,
    pub asset_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryAttempts {
    pub generation: Uuid,
    pub attempted: u8,
    pub maximum: u8,
    pub exhausted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceRuntimeStatus {
    pub phase: RuntimePhase,
    pub generation: Option<Uuid>,
    pub active_model: Option<LoadedModel>,
    pub pending_model: Option<String>,
    pub last_error: Option<String>,
    pub recovery: Option<RecoveryAttempts>,
    pub asr_capabilities: Option<super::speech::AsrCapabilities>,
}

impl ServiceRuntimeStatus {
    pub(crate) fn from_native(
        worker: &super::native_model::NativeModelSnapshot,
        revision: Option<String>,
    ) -> Self {
        use super::native_model::NativePhase;
        Self {
            phase: match worker.phase {
                NativePhase::Ready => RuntimePhase::ModelReady,
                NativePhase::Failed => RuntimePhase::Failed,
                NativePhase::Stopped => RuntimePhase::Stopped,
                _ => RuntimePhase::WorkerRunning,
            },
            generation: Some(worker.session_id),
            active_model: (worker.phase == NativePhase::Ready).then(|| LoadedModel {
                plugin_id: worker.model_id.clone(),
                asset_revision: revision,
            }),
            last_error: worker
                .last_failure
                .as_ref()
                .map(|failure| format!("native worker: {failure:?}")),
            ..Default::default()
        }
    }
}

impl Default for ServiceRuntimeStatus {
    fn default() -> Self {
        Self {
            phase: RuntimePhase::Stopped,
            generation: None,
            active_model: None,
            pending_model: None,
            last_error: None,
            recovery: None,
            asr_capabilities: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeSnapshot {
    pub services: HashMap<AiService, ServiceRuntimeStatus>,
}

impl RuntimeSnapshot {
    pub fn service(&self, service: AiService) -> ServiceRuntimeStatus {
        self.services.get(&service).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_runtime::native_model::{
        NativeBackend, NativeFailure, NativeModelSnapshot, NativePhase,
    };

    #[test]
    fn native_projection_never_reports_failed_or_starting_model_as_ready() {
        let mut worker = NativeModelSnapshot {
            model_id: "fixture".into(),
            backend: NativeBackend::Cpu,
            session_id: Uuid::new_v4(),
            phase: NativePhase::Loaded,
            last_failure: None,
        };
        let starting = ServiceRuntimeStatus::from_native(&worker, Some("revision".into()));
        assert_eq!(starting.phase, RuntimePhase::WorkerRunning);
        assert!(starting.active_model.is_none());
        worker.phase = NativePhase::Ready;
        let ready = ServiceRuntimeStatus::from_native(&worker, Some("revision".into()));
        assert_eq!(
            ready.active_model.unwrap().asset_revision.as_deref(),
            Some("revision")
        );
        worker.phase = NativePhase::Failed;
        worker.last_failure = Some(NativeFailure::Timeout);
        let failed = ServiceRuntimeStatus::from_native(&worker, None);
        assert_eq!(failed.phase, RuntimePhase::Failed);
        assert!(failed.active_model.is_none());
        assert!(failed.last_error.unwrap().contains("Timeout"));
        assert_eq!(failed.generation, Some(worker.session_id));
    }
}

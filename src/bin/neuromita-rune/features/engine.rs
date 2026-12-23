//! Semantic lifetime of an Engine cleanup review and its admitted operation.
use uuid::Uuid;

#[derive(Default, Debug, PartialEq, Eq)]
pub enum Maintenance {
    #[default]
    Idle,
    Confirm,
    Running(Uuid),
    Finished(Result<usize, String>),
}

#[derive(Default)]
pub struct Cleanup {
    phase: Maintenance,
    generation: u64,
}

impl Cleanup {
    pub fn phase(&self) -> &Maintenance {
        &self.phase
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn running(&self) -> bool {
        matches!(self.phase, Maintenance::Running(_))
    }

    fn transition(&mut self, phase: Maintenance) {
        self.phase = phase;
        self.generation = self
            .generation
            .checked_add(1)
            .expect("cleanup generation exhausted");
    }

    pub fn review(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.running() || self.phase == Maintenance::Confirm {
            return false;
        }
        self.transition(Maintenance::Confirm);
        true
    }

    pub fn close_confirmation(&mut self) {
        if self.phase == Maintenance::Confirm {
            self.transition(Maintenance::Idle);
        }
    }

    pub fn cancel(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != Maintenance::Confirm {
            return false;
        }
        self.close_confirmation();
        true
    }

    pub fn can_submit(&self, generation: u64) -> bool {
        self.generation == generation && self.phase == Maintenance::Confirm
    }

    pub fn submitted(&mut self, generation: u64, ticket: Uuid, result: Result<(), String>) -> bool {
        if !self.can_submit(generation) {
            return false;
        }
        self.transition(match result {
            Ok(()) => Maintenance::Running(ticket),
            Err(error) => Maintenance::Finished(Err(error)),
        });
        true
    }

    pub fn finish(&mut self, ticket: Uuid, result: Result<usize, String>) -> bool {
        if self.phase != Maintenance::Running(ticket) {
            return false;
        }
        self.transition(Maintenance::Finished(result));
        true
    }

    pub fn interrupted(&mut self, error: &str) {
        if self.running() {
            self.transition(Maintenance::Finished(Err(error.into())));
        }
        self.close_confirmation();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerStop {
    pub service: neuromita::ai_runtime::AiService,
    pub model: neuromita::settings::InstalledWorkerReference,
    pub generation: Uuid,
}

impl WorkerStop {
    pub fn from_status(
        service: neuromita::ai_runtime::AiService,
        model: &neuromita::settings::InstalledWorkerReference,
        status: &neuromita::ai_runtime::runtime_status::ServiceRuntimeStatus,
    ) -> Option<Self> {
        use neuromita::ai_runtime::{AiService, runtime_status::RuntimePhase};
        if !matches!(
            service,
            AiService::Asr | AiService::Tts | AiService::VoiceConversion
        ) || status.phase != RuntimePhase::ModelReady
        {
            return None;
        }
        let active = status.active_model.as_ref()?;
        if active.plugin_id != model.model_id
            || active.asset_revision.as_deref() != Some(model.package_id.as_str())
        {
            return None;
        }
        Some(Self {
            service,
            model: model.clone(),
            generation: status.generation?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryProgress {
    pub attempted: u8,
    pub maximum: u8,
    pub exhausted: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerDiagnostics<'a> {
    pub pending: Option<&'a str>,
    pub error: Option<&'a str>,
    pub recovery: Option<RecoveryProgress>,
}

impl<'a> WorkerDiagnostics<'a> {
    pub fn project(
        status: Option<&'a neuromita::ai_runtime::runtime_status::ServiceRuntimeStatus>,
    ) -> Self {
        let Some(status) = status else {
            return Self::default();
        };
        Self {
            pending: status.pending_model.as_deref(),
            error: status.last_error.as_deref(),
            recovery: status.recovery.as_ref().map(|value| RecoveryProgress {
                attempted: value.attempted,
                maximum: value.maximum,
                exhausted: value.exhausted,
            }),
        }
    }
}

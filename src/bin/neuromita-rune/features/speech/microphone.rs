//! Semantic publication and single-flight admission for the Sandbox microphone.
use neuromita::audio::controller::SpeechSessionPhase;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    StartStopped,
    StartFailed,
    StopListening,
}

impl Action {
    pub fn expected(self) -> SpeechSessionPhase {
        match self {
            Self::StartStopped => SpeechSessionPhase::Stopped,
            Self::StartFailed => SpeechSessionPhase::Failed,
            Self::StopListening => SpeechSessionPhase::Listening,
        }
    }
    pub fn start(self) -> bool {
        self != Self::StopListening
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    generation: u64,
    pub action: Action,
}

#[derive(Default)]
pub struct Microphone {
    generation: u64,
    pending: Option<Uuid>,
}

impl Microphone {
    pub fn invalidate(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("microphone generation exhausted");
    }
    pub fn retire(&mut self) {
        self.pending = None;
        self.invalidate();
    }
    pub fn binding(&self, phase: &SpeechSessionPhase, enabled: bool) -> Option<Binding> {
        if self.pending.is_some() {
            return None;
        }
        let action = match phase {
            SpeechSessionPhase::Stopped if enabled => Action::StartStopped,
            SpeechSessionPhase::Failed if enabled => Action::StartFailed,
            SpeechSessionPhase::Listening => Action::StopListening,
            _ => return None,
        };
        Some(Binding {
            generation: self.generation,
            action,
        })
    }
    pub fn admits(&self, binding: Binding, phase: &SpeechSessionPhase, enabled: bool) -> bool {
        self.binding(phase, enabled) == Some(binding)
    }
    pub fn submitted(
        &mut self,
        binding: Binding,
        ticket: Uuid,
        phase: &SpeechSessionPhase,
        enabled: bool,
    ) -> bool {
        if !self.admits(binding, phase, enabled) {
            return false;
        }
        self.pending = Some(ticket);
        self.invalidate();
        true
    }
    pub fn finish(&mut self, ticket: Uuid) -> bool {
        if self.pending != Some(ticket) {
            return false;
        }
        self.pending = None;
        self.invalidate();
        true
    }
}

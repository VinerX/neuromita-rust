//! Admission of the Settings/ASR push-to-talk control. Native input owns event delivery.
use super::State;
use crate::desktop::{ptt_hold::Source, settings_state::Tab};
use crate::desktop_common::contracts::{Command, SpeechHold};
use neuromita::{
    ai_runtime::{AiService, runtime_status::RuntimePhase},
    audio::controller::{SpeechSessionPhase, SpeechSessionStamp},
    settings::SettingsArea,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) struct PttBinding {
    epoch: u64,
    session: SpeechSessionStamp,
}

impl State {
    pub(in crate::desktop) fn ptt_scope(&self) -> PttBinding {
        PttBinding {
            epoch: self.ptt.epoch(),
            session: self.speech.session_stamp(),
        }
    }

    pub(in crate::desktop) fn ptt_available(&self) -> bool {
        self.ptt_surface_current()
            && self.origin().is_some()
            && ((self.speech.session().phase == SpeechSessionPhase::Listening
                && self.speech.manual_hold_available())
                || (self.engine_ui.service(AiService::Asr).phase == RuntimePhase::ModelReady
                    && matches!(
                        self.speech.session().phase,
                        SpeechSessionPhase::Stopped | SpeechSessionPhase::Failed
                    )))
    }

    fn ptt_surface_current(&self) -> bool {
        self.mount().settings() == Some(Tab::Section(SettingsArea::Asr))
            && self.engine_live()
            && self.settings.as_ref().is_some_and(|snapshot| {
                !snapshot.closed
                    && snapshot.values.speech.asr.enabled
                    && snapshot.values.speech.asr.input_mode == "push_to_talk"
            })
    }

    pub(super) fn reconcile_ptt(&mut self) {
        if !self.ptt_surface_current() {
            self.ptt.cancel();
        }
    }

    pub(in crate::desktop) fn ptt_press(&mut self, binding: PttBinding, source: Source) {
        if self.ptt_scope() != binding || !self.ptt_available() {
            return;
        }
        let Some(runtime) = &self.runtime else {
            return;
        };
        let Some(origin) = self.origin() else {
            return;
        };
        let hold = uuid::Uuid::new_v4();
        let press = Command::SpeechPushToTalk(SpeechHold::Begin {
            hold,
            origin,
            session: binding.session,
        });
        let release = Command::SpeechPushToTalk(SpeechHold::End { hold });
        match self.ptt.begin(
            binding.epoch,
            source,
            binding.session,
            runtime.commands.speech_input(),
            press,
            release,
        ) {
            Ok(true) => self.error = None,
            Ok(false) => {}
            Err(error) => self.error = Some(error),
        }
    }

    pub(in crate::desktop) fn ptt_release(&mut self, binding: PttBinding, source: Option<Source>) {
        let current = self.speech.session_stamp();
        self.ptt.finish(binding.epoch, source, |admitted| {
            binding.session == *admitted || binding.session == current
        });
    }
}

use super::SpeechModelReference;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TtsInference {
    Silero(crate::settings::SileroVoice),
    Fish { token_limit: i32 },
    Diffusion { steps: i32, seed: i32 },
}

impl TtsInference {
    pub(crate) fn resolve(
        settings: &crate::settings::AppSettings,
        actor: Option<crate::identity::CharacterId>,
    ) -> Option<Self> {
        use crate::settings::InferenceParameter;
        let speech = &settings.speech;
        let model = speech.tts_model.as_ref()?;
        let package = model.worker_id()?;
        let options = settings.worker_inference.options(package, &model.model_id);
        match package {
            "silero-tts" => {
                let mut voice = actor
                    .map(|id| options.voice(&model.model_id, id))
                    .unwrap_or_default();
                if !speech.rvc_enabled_for(model) {
                    voice.pitch = 0;
                }
                Some(Self::Silero(voice))
            }
            "fish-speech-1.5" => Some(Self::Fish {
                token_limit: options.value(InferenceParameter::TokenLimit),
            }),
            "f5-tts" | "omnivoice" => Some(Self::Diffusion {
                steps: options.value(InferenceParameter::Steps),
                seed: options.value(InferenceParameter::Seed),
            }),
            _ => None,
        }
    }

    pub(crate) fn pitch(&self) -> i32 {
        match self {
            Self::Silero(voice) => voice.pitch,
            _ => 0,
        }
    }
}

fn same_worker_execution(
    before: &crate::settings::AppSettings,
    after: &crate::settings::AppSettings,
    package: &str,
    id: &str,
) -> bool {
    before
        .native_workers
        .for_package(package)
        .and_then(|models| models.get(id))
        == after
            .native_workers
            .for_package(package)
            .and_then(|models| models.get(id))
}

pub(crate) fn same_execution(
    before: &crate::settings::AppSettings,
    after: &crate::settings::AppSettings,
    model: &SpeechModelReference,
) -> bool {
    model
        .worker_id()
        .is_none_or(|package| same_worker_execution(before, after, package, &model.model_id))
}

pub(crate) fn same_tts_execution(
    before: &crate::settings::AppSettings,
    after: &crate::settings::AppSettings,
) -> bool {
    let Some(model) = before.speech.tts_model.as_ref() else {
        return false;
    };
    same_execution(before, after, model)
        && (!before.speech.rvc_enabled_for(model)
            || before.speech.rvc_model.as_ref().is_none_or(|rvc| {
                same_worker_execution(before, after, &rvc.package_id, &rvc.model_id)
            }))
}

pub(crate) fn same_local_tts_input(
    before: &crate::settings::AppSettings,
    after: &crate::settings::AppSettings,
    actor: crate::identity::CharacterId,
) -> bool {
    same_tts_execution(before, after)
        && TtsInference::resolve(before, Some(actor)) == TtsInference::resolve(after, Some(actor))
}

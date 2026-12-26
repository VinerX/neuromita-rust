use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::identity::CharacterId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferenceParameter {
    Steps,
    Seed,
    TokenLimit,
}

impl InferenceParameter {
    pub fn key(self) -> &'static str {
        match self {
            Self::Steps => "steps",
            Self::Seed => "seed",
            Self::TokenLimit => "token_limit",
        }
    }

    pub fn parameters(package: &str) -> &'static [Self] {
        match package {
            "f5-tts" | "omnivoice" => &[Self::Steps, Self::Seed],
            "fish-speech-1.5" => &[Self::TokenLimit],
            _ => &[],
        }
    }

    pub fn range(self) -> (i32, i32, i32) {
        match self {
            Self::Steps => (1, 64, 32),
            Self::Seed => (0, i32::MAX, 42),
            Self::TokenLimit => (1, 2048, 1024),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SileroVoice {
    pub speaker: String,
    pub pitch: i32,
}

fn speaker_names(model: &str) -> &'static [String] {
    use std::sync::LazyLock;
    static EN: LazyLock<Vec<String>> =
        LazyLock::new(|| (0..118).map(|id| format!("en_{id}")).collect());
    static RU: LazyLock<[String; 5]> =
        LazyLock::new(|| ["aidar", "baya", "eugene", "kseniya", "xenia"].map(str::to_owned));
    match model {
        "v3_en" => EN.as_slice(),
        "v5_ru" => RU.as_slice(),
        _ => &[],
    }
}

pub fn silero_speakers(model: &str) -> Vec<String> {
    speaker_names(model).to_vec()
}

#[derive(Clone, Copy)]
pub struct VoiceControls {
    speakers: &'static [String],
}

impl VoiceControls {
    pub fn for_model(package: &str, model: &str) -> Option<Self> {
        let speakers = speaker_names(model);
        (package == "silero-tts" && !speakers.is_empty()).then_some(Self { speakers })
    }

    pub fn speakers(self) -> &'static [String] {
        self.speakers
    }

    pub fn pitch_range(self) -> std::ops::RangeInclusive<i32> {
        -24..=24
    }

    fn accepts(self, speaker: &str, pitch: i32) -> bool {
        self.pitch_range().contains(&pitch) && self.speakers.iter().any(|name| name == speaker)
    }

    pub fn edit(
        self,
        character: CharacterId,
        speaker: &str,
        pitch: i32,
    ) -> Option<WorkerInferenceEdit> {
        self.accepts(speaker, pitch).then(|| {
            WorkerInferenceEdit::SileroVoice(
                character,
                SileroVoice {
                    speaker: speaker.to_owned(),
                    pitch,
                },
            )
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerInferenceOptions {
    parameters: BTreeMap<InferenceParameter, i32>,
    voices: BTreeMap<CharacterId, SileroVoice>,
}

impl WorkerInferenceOptions {
    pub fn value(&self, parameter: InferenceParameter) -> i32 {
        self.parameters
            .get(&parameter)
            .copied()
            .unwrap_or(parameter.range().2)
    }

    pub fn voice(&self, model: &str, character: CharacterId) -> SileroVoice {
        self.voices.get(&character).cloned().unwrap_or_else(|| {
            let speaker = match model {
                "v3_en" => format!("en_{}", character.index()),
                "v5_ru" => match character {
                    CharacterId::Crazy | CharacterId::Creepy => "xenia",
                    CharacterId::Kind | CharacterId::Ghost => "baya",
                    CharacterId::ShortHair | CharacterId::Sleepy => "kseniya",
                    CharacterId::GameMaster => "eugene",
                    CharacterId::TwoD => "",
                    CharacterId::Mila | CharacterId::Cappie => "xenia",
                }
                .into(),
                _ => String::new(),
            };
            SileroVoice { speaker, pitch: 0 }
        })
    }

    pub(crate) fn set_parameter(
        &mut self,
        package: &str,
        parameter: InferenceParameter,
        value: i32,
    ) -> Result<(), String> {
        let (min, max, _) = parameter.range();
        if !InferenceParameter::parameters(package).contains(&parameter)
            || !(min..=max).contains(&value)
        {
            return Err("Недопустимое значение параметра инференса".into());
        }
        self.parameters.insert(parameter, value);
        Ok(())
    }

    pub(crate) fn set_voice(
        &mut self,
        model: &str,
        character: CharacterId,
        voice: SileroVoice,
    ) -> Result<(), String> {
        let controls =
            VoiceControls::for_model("silero-tts", model).ok_or("Недопустимая модель Silero")?;
        // Imported profiles may leave the speaker unset to use a default.
        if !controls.pitch_range().contains(&voice.pitch)
            || (!voice.speaker.is_empty() && !controls.speakers().contains(&voice.speaker))
        {
            return Err("Недопустимый голос или высота тона Silero".into());
        }
        self.voices.insert(character, voice);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerInferenceEdit {
    Parameter(InferenceParameter, i32),
    SileroVoice(CharacterId, SileroVoice),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerVoiceConversionEdit {
    pub model: super::SpeechModelReference,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkerInferenceSettings(
    pub(super) BTreeMap<String, BTreeMap<String, WorkerInferenceOptions>>,
);

impl WorkerInferenceSettings {
    pub fn options(&self, package: &str, model: &str) -> WorkerInferenceOptions {
        self.0
            .get(package)
            .and_then(|models| models.get(model))
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn edit(
        &mut self,
        package: &str,
        model: &str,
        edit: WorkerInferenceEdit,
    ) -> Result<(), String> {
        let mut options = self.options(package, model);
        match edit {
            WorkerInferenceEdit::Parameter(parameter, value) => {
                options.set_parameter(package, parameter, value)?
            }
            WorkerInferenceEdit::SileroVoice(character, value) if package == "silero-tts" => {
                options.set_voice(model, character, value)?
            }
            WorkerInferenceEdit::SileroVoice(..) => {
                return Err("Воркер не использует голоса Silero".into());
            }
        }
        self.0
            .entry(package.to_owned())
            .or_default()
            .insert(model.to_owned(), options);
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<(), super::SettingsError> {
        let invalid = self.0.iter().any(|(package, models)| {
            models.len() > 256
                || models.iter().any(|(model, options)| {
                    let mut validated = WorkerInferenceOptions::default();
                    options
                        .parameters
                        .iter()
                        .any(|(&p, &v)| validated.set_parameter(package, p, v).is_err())
                        || options.voices.iter().any(|(&character, voice)| {
                            package != "silero-tts"
                                || validated
                                    .set_voice(model, character, voice.clone())
                                    .is_err()
                        })
                })
        });
        if invalid || self.0.len() > 16 {
            return Err(super::SettingsError::Validation(
                "invalid native worker inference options".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_controls_validate_the_package_model_and_character_together() {
        assert!(VoiceControls::for_model("f5-tts", "v5_ru").is_none());
        assert!(VoiceControls::for_model("silero-tts", "unknown").is_none());
        let mut settings = WorkerInferenceSettings::default();
        for (model, count, valid, invalid) in [
            ("v5_ru", 5, "aidar", "en_0"),
            ("v3_en", 118, "en_117", "aidar"),
        ] {
            let controls = VoiceControls::for_model("silero-tts", model).unwrap();
            assert_eq!(controls.speakers().len(), count);
            assert!(controls.edit(CharacterId::Kind, invalid, 0).is_none());
            for pitch in [-25, 25] {
                assert!(controls.edit(CharacterId::Kind, valid, pitch).is_none());
            }
            for pitch in [-24, 24] {
                let edit = controls.edit(CharacterId::Kind, valid, pitch).unwrap();
                settings.edit("silero-tts", model, edit).unwrap();
                settings.validate().unwrap();
                let options = settings.options("silero-tts", model);
                let voice = options.voice(model, CharacterId::Kind);
                assert_eq!((voice.speaker.as_str(), voice.pitch), (valid, pitch));
                assert_eq!(options.voice(model, CharacterId::Crazy).pitch, 0);
            }
        }
    }
}

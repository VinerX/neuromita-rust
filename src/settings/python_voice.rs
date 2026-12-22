use super::*;
use crate::settings::{InferenceParameter, WorkerInferenceEdit};

const FILE: &str = "voice_model_settings.json";

struct Variant {
    source: &'static str,
    package: &'static str,
    model: &'static str,
    fields: &'static [(&'static str, InferenceParameter)],
}

use InferenceParameter::{Seed, Steps, TokenLimit};

const F5: &[(&str, InferenceParameter)] = &[("nfe_step", Steps), ("seed", Seed)];
const CONVERTED_F5: &[(&str, InferenceParameter)] =
    &[("f5rvc_f5_nfe_step", Steps), ("f5rvc_f5_seed", Seed)];

fn variant(id: &str) -> Option<Variant> {
    let (source, model, fields) = match id {
        "high" => ("high", "f5_tts_ru", F5),
        "high+low" => ("high+low", "f5_tts_ru", CONVERTED_F5),
        "high_clf5" => ("high_clf5", "f5_tts_cross_lingual", F5),
        "high_clf5+low" => ("high_clf5+low", "f5_tts_cross_lingual", CONVERTED_F5),
        "medium" => (
            "medium",
            "fish_speech_1_5",
            &[("max_new_tokens", TokenLimit)][..],
        ),
        "medium+" => (
            "medium+",
            "fish_speech_1_5",
            &[("max_new_tokens", TokenLimit)][..],
        ),
        "medium+low" => (
            "medium+low",
            "fish_speech_1_5",
            &[("fsprvc_fsp_max_tokens", TokenLimit)][..],
        ),
        _ => return None,
    };
    let package = if model == "fish_speech_1_5" {
        "fish-speech-1.5"
    } else {
        "f5-tts"
    };
    Some(Variant {
        source,
        package,
        model,
        fields,
    })
}

pub(super) struct VoiceChange {
    source: &'static str,
    package: &'static str,
    model: &'static str,
    name: String,
    detail: String,
    changed: bool,
    edit: WorkerInferenceEdit,
}

impl VoiceChange {
    pub(super) fn conflicts(&self, other: &Self) -> bool {
        self.package == other.package && self.model == other.model && self.source != other.source
    }
}

fn number(value: &serde_json::Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

// Python edge_tts_rvc_model._preprocess_text_to_ssml applies character offsets
// to the same configured RVC pitch for both language models.
fn silero_changes(
    source: &'static str,
    fields: &serde_json::Map<String, serde_json::Value>,
    current: &SettingsSnapshot,
    skipped: &mut Vec<String>,
) -> Vec<VoiceChange> {
    use crate::{identity::CharacterId::*, settings::SileroVoice};
    let mut changes = Vec::new();
    skipped.extend(
        fields
            .keys()
            .filter(|k| *k != "silero_rvc_pitch")
            .map(|_| source.to_owned()),
    );
    let Some(raw) = fields.get("silero_rvc_pitch") else {
        return changes;
    };
    let base = raw
        .as_f64()
        .or_else(|| raw.as_str()?.trim().parse::<f64>().ok());
    let Some(base) = base.filter(|p| {
        p.is_finite() && p.fract() == 0.0 && (f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(p)
    }) else {
        skipped.push(format!("{source}.silero_rvc_pitch"));
        return changes;
    };
    for (model, ru) in [("v5_ru", true), ("v3_en", false)] {
        let options = current.values.worker_inference.options("silero-tts", model);
        for (character, russian, english) in [
            (Crazy, ("kseniya", 2), ("en_60", 6)),
            (Kind, ("kseniya", 1), ("en_33", 3)),
            (Cappie, ("kseniya", 6), ("en_26", 6)),
            (ShortHair, ("kseniya", 2), ("en_60", 6)),
            (Mila, ("kseniya", 2), ("en_88", 6)),
            (Sleepy, ("baya", 2), ("en_33", 6)),
            (Ghost, ("baya", 1), ("en_33", 6)),
            (Creepy, ("baya", 1), ("en_33", 6)),
        ] {
            let (speaker, reference) = if ru { russian } else { english };
            let pitch = base as i32 - (6 - reference);
            let name = format!("{source}.{model}.{character}");
            let voice = SileroVoice {
                speaker: speaker.to_owned(),
                pitch,
            };
            if options
                .clone()
                .set_voice(model, character, voice.clone())
                .is_err()
            {
                skipped.push(name);
                continue;
            }
            let old = options.voice(model, character);
            changes.push(VoiceChange {
                source,
                package: "silero-tts",
                model,
                detail: format!(
                    "{name} · {} {:+} → {speaker} {pitch:+}",
                    old.speaker, old.pitch
                ),
                name,
                changed: old != voice,
                edit: WorkerInferenceEdit::SileroVoice(character, voice),
            });
        }
    }
    changes
}

impl PythonFolderReview {
    pub fn inspect_voice(
        source: PathBuf,
        current: &SettingsSnapshot,
    ) -> Result<Self, SettingsError> {
        let bytes = read_file(&source, FILE)?;
        let json = crate::preset_transfer::parse_unique_json(&bytes)
            .map_err(|_| invalid("Invalid or duplicate Python voice settings"))?;
        let rows = json
            .as_object()
            .ok_or_else(|| invalid("Expected Python voice model settings"))?;
        let mut edits = Vec::new();
        let mut skipped = Vec::new();
        for (id, row) in rows {
            if let Some(fields) = row.as_object()
                && let Some(source) = ["silero_rvc_cuda", "silero_rvc_onnx"]
                    .into_iter()
                    .find(|k| *k == id)
            {
                edits.extend(silero_changes(source, fields, current, &mut skipped));
                continue;
            }
            let (Some(spec), Some(fields)) = (variant(id), row.as_object()) else {
                skipped.push("unsupported model".into());
                continue;
            };
            let options = current
                .values
                .worker_inference
                .options(spec.package, spec.model);
            for (key, raw) in fields {
                let Some(&(_, parameter)) = spec.fields.iter().find(|(name, _)| *name == key)
                else {
                    skipped.push(spec.source.to_owned());
                    continue;
                };
                let name = format!("{}.{}", spec.source, key);
                let Some(input) = number(raw) else {
                    skipped.push(name);
                    continue;
                };
                let (min, max, _) = parameter.range();
                // Python F5 uses 42 for seeds outside the positive signed 32-bit range.
                let value = if parameter == Seed && !(1..=i64::from(i32::MAX)).contains(&input) {
                    42
                } else if (i64::from(min)..=i64::from(max)).contains(&input) {
                    input as i32
                } else {
                    skipped.push(name);
                    continue;
                };
                let old = options.value(parameter);
                edits.push(VoiceChange {
                    source: spec.source,
                    package: spec.package,
                    model: spec.model,
                    detail: format!(
                        "{name} = {input} → {}.{} · {old} → {value}",
                        spec.model,
                        parameter.key()
                    ),
                    name,
                    changed: value != old,
                    edit: WorkerInferenceEdit::Parameter(parameter, value),
                });
            }
        }
        Ok(Self {
            source,
            fingerprint: sha256_hex(&bytes),
            revision: current.revision,
            selected: vec![false; edits.len()],
            imported: edits.iter().map(|e| e.name.clone()).collect(),
            details: edits.iter().map(|e| e.detail.clone()).collect(),
            skipped,
            changed: edits.iter().map(|e| e.changed).collect(),
            kind: ReviewKind::Voice(edits),
        })
    }

    pub(super) fn apply_voice(
        &self,
        edits: &[VoiceChange],
        current: &SettingsSnapshot,
    ) -> Result<AppSettings, SettingsError> {
        if sha256_hex(&read_file(&self.source, FILE)?) != self.fingerprint || !self.changed() {
            return Err(invalid(
                "Review the current Python voice settings and select changes",
            ));
        }
        let mut next = current.values.clone();
        for (edit, selected) in edits.iter().zip(&self.selected) {
            if *selected {
                next.worker_inference
                    .edit(edit.package, edit.model, edit.edit.clone())
                    .map_err(SettingsError::Validation)?;
            }
        }
        next.validate()?;
        Ok(next)
    }
}

//! A folder import only carries reviewed preferences. Credentials, access grants,
//! active model assignments and timeline files never enter the UI receipt.
use super::{
    AppSettings, PythonSettingsMigration, SettingsError, SettingsOwner, SettingsSnapshot,
    StoredSettings,
};
use crate::portable::sha256_hex;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[path = "python_voice.rs"]
mod voice;

enum ReviewKind {
    Preferences { chat_voice: bool },
    Voice(Vec<voice::VoiceChange>),
}

pub struct PythonFolderReview {
    source: PathBuf,
    fingerprint: String,
    revision: u64,
    imported: Vec<String>,
    details: Vec<String>,
    selected: Vec<bool>,
    skipped: Vec<String>,
    changed: Vec<bool>,
    kind: ReviewKind,
}

pub struct PythonUndo {
    revision: u64,
    previous: AppSettings,
}

impl PythonUndo {
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

fn invalid(message: &str) -> SettingsError {
    SettingsError::Validation(message.into())
}

fn entry(path: &Path, directory: bool) -> Result<(), SettingsError> {
    let meta = fs::symlink_metadata(path).map_err(|_| {
        invalid("Python Settings directory or requested file is missing or inaccessible")
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("Python profile cannot use reparse points"));
        }
    }
    if if directory {
        !meta.is_dir()
    } else {
        !meta.is_file()
    } {
        return Err(invalid(
            "Expected a regular Python profile directory and file",
        ));
    }
    Ok(())
}

fn read(root: &Path) -> Result<Vec<u8>, SettingsError> {
    read_file(root, "settings.json")
}

pub(crate) fn read_file(root: &Path, name: &'static str) -> Result<Vec<u8>, SettingsError> {
    if !matches!(
        name,
        "remote_voice.json"
            | "settings.json"
            | "api_presets.json"
            | "api_templates.json"
            | "voice_model_settings.json"
    ) {
        return Err(invalid("Unsupported Python profile file"));
    }
    if !root.is_absolute() {
        return Err(invalid("Select the Python application folder"));
    }
    entry(root, true)?;
    let dir = if root
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Settings"))
    {
        root.to_owned()
    } else {
        root.join("Settings")
    };
    entry(&dir, true)?;
    let file = dir.join(name);
    entry(&file, false)?;
    let mut bytes = Vec::new();
    fs::File::open(file)
        .and_then(|f| f.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|_| invalid("Cannot read Python settings"))?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(invalid("Python settings exceed 8 MiB"));
    }
    Ok(bytes)
}

impl PythonFolderReview {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn imported(&self) -> &[String] {
        &self.imported
    }
    pub fn details(&self) -> &[String] {
        &self.details
    }
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }
    pub fn changed(&self) -> bool {
        self.changed
            .iter()
            .zip(&self.selected)
            .any(|(changed, selected)| *changed && *selected)
    }
    pub fn selected(&self, index: usize) -> bool {
        self.selected.get(index).copied().unwrap_or(false)
    }
    pub fn is_voice(&self) -> bool {
        matches!(self.kind, ReviewKind::Voice(_))
    }

    pub fn select(&mut self, index: usize, enabled: bool) {
        if enabled
            && let ReviewKind::Voice(edits) = &self.kind
            && let Some(chosen) = edits.get(index)
        {
            for (edit, on) in edits.iter().zip(&mut self.selected) {
                if chosen.conflicts(edit) {
                    *on = false;
                }
            }
        }
        if let Some(slot) = self.selected.get_mut(index) {
            *slot = enabled;
        }
    }

    pub fn inspect(root: PathBuf, current: &SettingsSnapshot) -> Result<Self, SettingsError> {
        let review = Self::inspect_with_catalog(root, current)?;
        if review.imported.is_empty() {
            return Err(invalid("No supported Python preferences found"));
        }
        Ok(review)
    }

    // A validated preset catalog can be the only portable part of a profile.
    pub(crate) fn inspect_with_catalog(
        root: PathBuf,
        current: &SettingsSnapshot,
    ) -> Result<Self, SettingsError> {
        let bytes = read(&root)?;
        let (mut review, _) = Self::prepare(root, current, bytes)?;
        if let Some(i) = review.imported.iter().position(|name| name == "AUDIO_BOT") {
            review.selected[i] = false;
        }
        Ok(review)
    }

    fn prepare(
        source: PathBuf,
        current: &SettingsSnapshot,
        bytes: Vec<u8>,
    ) -> Result<(Self, AppSettings), SettingsError> {
        let plan = PythonSettingsMigration
            .preview_fields(
                &bytes,
                &StoredSettings {
                    revision: current.revision,
                    settings: current.values.clone(),
                },
            )
            .map_err(|_| invalid("Invalid or incompatible Python settings"))?;
        let mut next = current.values.clone();
        plan.transfer.apply_preferences(&mut next);
        // Consent and worker startup are local decisions.
        next.onboarding.eula_accepted = current.values.onboarding.eula_accepted;
        let tts = &plan.transfer.stored().settings.speech.tts;
        next.speech.tts.telegram_wait_seconds = tts.telegram_wait_seconds;
        next.speech.tts.telegram_interval_seconds = tts.telegram_interval_seconds;
        let mut skipped = plan.skipped_keys;
        let mut imported = Vec::new();
        for key in plan.imported_keys {
            if key.starts_with("PROMPT_SET_")
                || matches!(key.as_str(), "LOCAL_VOICE_LOAD_LAST" | "EULA_ACCEPTED")
            {
                skipped.push(key);
            } else {
                imported.push(key);
            }
        }
        // Only values validated as portable scalar preferences may be displayed.
        // Never echo arbitrary source fields, credential values or file contents.
        let mut raw: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid Python settings"))?;
        if let Some(peer) = raw.get("AUDIO_BOT").and_then(|v| v.as_str()).map(str::trim)
            && peer.strip_prefix('@').is_some_and(|name| {
                !name.is_empty()
                    && name.len() <= 255
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
        {
            next.speech.tts.telegram_service = peer.to_owned();
            skipped.retain(|name| name != "AUDIO_BOT");
            imported.push("AUDIO_BOT".into());
        }
        if raw.get("VOICEOVER_LOCAL_CHAT").is_some() {
            raw["VOICEOVER_LOCAL_CHAT"] = next.voice.in_launcher.into();
        }
        let details = imported
            .iter()
            .map(|key| {
                let value = &raw[key];
                let display = value.as_str().unwrap_or("").trim();
                if value.is_boolean() || value.is_number() {
                    format!("{key} = {value}")
                } else if !display.is_empty()
                    && display.len() <= 32
                    && display
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
                {
                    format!("{key} = {display}")
                } else {
                    key.clone()
                }
            })
            .collect();
        let baseline = StoredSettings {
            revision: current.revision,
            settings: current.values.clone(),
        };
        let changed = imported
            .iter()
            .map(|key| {
                if key == "AUDIO_BOT" {
                    return Ok(next.speech.tts.telegram_service
                        != current.values.speech.tts.telegram_service);
                }
                let item = serde_json::json!({(key.as_str()):raw[key].clone()});
                PythonSettingsMigration
                    .preview(item.to_string().as_bytes(), &baseline)
                    .map(|field| field.changed)
                    .map_err(|_| invalid("Invalid Python preference"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        skipped.sort();
        Ok((
            Self {
                source,
                fingerprint: sha256_hex(&bytes),
                revision: current.revision,
                kind: ReviewKind::Preferences {
                    chat_voice: next.voice.in_launcher,
                },
                selected: changed.clone(),
                imported,
                details,
                skipped,
                changed,
            },
            next,
        ))
    }

    pub(crate) fn recheck(self, current: &SettingsSnapshot) -> Result<AppSettings, SettingsError> {
        if current.revision != self.revision {
            return Err(SettingsError::Conflict {
                expected: self.revision,
                actual: current.revision,
            });
        }
        let chat_voice = match &self.kind {
            ReviewKind::Voice(edits) => return self.apply_voice(edits, current),
            ReviewKind::Preferences { chat_voice } => *chat_voice,
        };
        let bytes = read(&self.source)?;
        if sha256_hex(&bytes) != self.fingerprint {
            return Err(invalid("Python settings changed. Review again."));
        }
        // The reviewed chat value already accounts for the Python master switch.
        let mut raw: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid Python settings"))?;
        if raw.get("VOICEOVER_LOCAL_CHAT").is_some() {
            raw["VOICEOVER_LOCAL_CHAT"] = chat_voice.into();
        }
        let fields = self
            .imported
            .iter()
            .zip(&self.selected)
            .filter(|(_, on)| **on)
            .map(|(key, _)| (key.clone(), raw[key].clone()))
            .collect::<serde_json::Map<_, _>>();
        let selected = serde_json::to_vec(&fields).map_err(|_| invalid("Invalid selection"))?;
        let (actual, next) = Self::prepare(self.source, current, selected)?;
        if !actual.skipped.is_empty() || !actual.changed() {
            return Err(invalid(
                "Python profile changed or has no changes. Review again.",
            ));
        }
        Ok(next)
    }
}

impl SettingsOwner {
    pub(crate) async fn apply_python_folder(
        &self,
        review: PythonFolderReview,
    ) -> Result<PythonUndo, SettingsError> {
        let current = self.snapshot_all()?;
        let expected = review.revision;
        let previous = current.values.clone();
        let next = tokio::task::spawn_blocking(move || review.recheck(&current))
            .await
            .map_err(|_| invalid("Python profile inspection failed"))??;
        let applied = self.change(Some(expected), |settings| *settings = next)?;
        let undo = PythonUndo {
            revision: applied.revision,
            previous,
        };
        if let Err(error) = self.flush().await {
            self.undo_python_folder(undo).await?;
            return Err(error);
        }
        Ok(undo)
    }

    pub(crate) async fn undo_python_folder(&self, undo: PythonUndo) -> Result<(), SettingsError> {
        self.change(Some(undo.revision), |settings| {
            settings.worker_inference = undo.previous.worker_inference.clone();
            super::profile::UserPreferences::read(&undo.previous).apply(settings);
            settings
                .speech
                .tts
                .telegram_service
                .clone_from(&undo.previous.speech.tts.telegram_service);
            settings.speech.tts.telegram_wait_seconds =
                undo.previous.speech.tts.telegram_wait_seconds;
            settings.speech.tts.telegram_interval_seconds =
                undo.previous.speech.tts.telegram_interval_seconds;
        })?;
        self.flush().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{
        CancellationToken, Lifecycle, MemorySettingsRepository, SettingsConfig, SettingsLifecycle,
        SettingsRepository, SettingsSource,
    };
    use std::sync::Arc;

    #[tokio::test]
    async fn python_voice_review_is_selective_exclusive_and_reversible() {
        let root = std::env::temp_dir().join(format!("голос Python {}", uuid::Uuid::new_v4()));
        let dir = root.join("Settings");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("voice_model_settings.json");
        let bytes = br#"{
            "high":{"seed":"0","nfe_step":24,"private":"secret-marker"},
            "high+low":{"f5rvc_f5_seed":91,"f5rvc_f5_nfe_step":22},
            "high_clf5":{"seed":73,"nfe_step":65},
            "high_clf5+low":{"f5rvc_f5_seed":-1},
            "medium":{"max_new_tokens":0},
            "medium+":{"max_new_tokens":512},
            "medium+low":{"fsprvc_fsp_max_tokens":"900"},
            "silero_rvc_cuda":{"silero_rvc_pitch":"6.0"},
            "silero_rvc_onnx":{"silero_rvc_pitch":"8"},
            "secret-marker":{"seed":6}
        }"#;
        fs::write(&file, bytes).unwrap();
        let mut settings = AppSettings::initial_profile();
        settings
            .worker_inference
            .edit(
                "f5-tts",
                "f5_tts_ru",
                crate::settings::WorkerInferenceEdit::Parameter(
                    crate::settings::InferenceParameter::Seed,
                    131,
                ),
            )
            .unwrap();
        let repo = Arc::new(MemorySettingsRepository::new());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(settings),
            repository: repo.clone(),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let stop = CancellationToken::new();
        let task = tokio::spawn(lifecycle.run(stop.clone()));
        let initial = owner.snapshot_all().unwrap();
        let review = || PythonFolderReview::inspect_voice(dir.clone(), &initial).unwrap();
        let mut stale = review();
        assert!(stale.is_voice());
        assert_eq!(stale.imported().len(), 40);
        assert_eq!(stale.skipped().len(), 4);
        assert!(!stale.changed());
        assert!(!stale.details().join("").contains("secret-marker"));
        assert!(!stale.skipped().join("").contains("secret-marker"));
        assert!(stale.details().iter().any(|d| d.contains("131 → 42")));
        assert!(owner.apply_python_folder(review()).await.is_err());
        stale.select(0, true);
        fs::write(&file, br#"{"high":{"seed":1,"seed":2}}"#).unwrap();
        assert!(PythonFolderReview::inspect_voice(root.clone(), &initial).is_err());
        assert!(owner.apply_python_folder(stale).await.is_err());
        fs::write(&file, bytes).unwrap();
        let mut draft = review();
        let keys = draft.imported().to_vec();
        let index = |name: &str| keys.iter().position(|k| k == name).unwrap();
        for key in [
            "high+low.f5rvc_f5_seed",
            "high+low.f5rvc_f5_nfe_step",
            "high.seed",
            "high.nfe_step",
            "high_clf5.seed",
            "medium+.max_new_tokens",
            "medium+low.fsprvc_fsp_max_tokens",
            "silero_rvc_cuda.v5_ru.Cappie",
            "silero_rvc_onnx.v5_ru.Crazy",
            "silero_rvc_onnx.v5_ru.Kind",
            "silero_rvc_cuda.v3_en.Creepy",
        ] {
            draft.select(index(key), true);
        }
        assert!(!draft.selected(index("silero_rvc_cuda.v5_ru.Cappie")));
        assert!(!draft.selected(index("medium+.max_new_tokens")));
        assert!(!draft.selected(index("high+low.f5rvc_f5_seed")));
        assert!(!draft.selected(index("high+low.f5rvc_f5_nfe_step")));
        let undo = owner.apply_python_folder(draft).await.unwrap();
        use crate::settings::{InferenceParameter::*, WorkerInferenceEdit::Parameter};
        let mut expected = initial.values.clone();
        for (package, model, key, value) in [
            ("f5-tts", "f5_tts_ru", Seed, 42),
            ("f5-tts", "f5_tts_ru", Steps, 24),
            ("f5-tts", "f5_tts_cross_lingual", Seed, 73),
            ("fish-speech-1.5", "fish_speech_1_5", TokenLimit, 900),
        ] {
            expected
                .worker_inference
                .edit(package, model, Parameter(key, value))
                .unwrap();
        }
        use crate::{identity::CharacterId, settings::SileroVoice};
        for (model, character, speaker, pitch) in [
            ("v5_ru", CharacterId::Crazy, "kseniya", 4),
            ("v5_ru", CharacterId::Kind, "kseniya", 3),
            ("v3_en", CharacterId::Creepy, "en_33", 6),
        ] {
            expected
                .worker_inference
                .edit(
                    "silero-tts",
                    model,
                    crate::settings::WorkerInferenceEdit::SileroVoice(
                        character,
                        SileroVoice {
                            speaker: speaker.to_owned(),
                            pitch,
                        },
                    ),
                )
                .unwrap();
        }
        assert_eq!(repo.load().unwrap().settings, expected);
        assert!(owner.apply_python_folder(review()).await.is_err());
        owner.undo_python_folder(undo).await.unwrap();
        assert_eq!(repo.load().unwrap().settings, initial.values);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        stop.cancel();
        task.await.unwrap().unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn review_python_folder_apply_undo_and_reject_stale_source() {
        let root = std::env::temp_dir().join(format!("python-профиль {}", uuid::Uuid::new_v4()));
        let dir = root.join("Settings");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        let bytes = br#"{"CHAT_FONT_SIZE":33,"TG_MIN_REQUEST_INTERVAL":"5","SILERO_TIME":"15",
           "USE_VOICEOVER":false,"VOICEOVER_LOCAL_CHAT":true,
           "IMAGE_QUALITY_REDUCTION_ENABLED":true,"IMAGE_QUALITY_REDUCTION_USE_PERCENTAGE":true,
           "IMAGE_QUALITY_REDUCTION_MIN_QUALITY":0,"IMAGE_QUALITY_REDUCTION_START_INDEX":"10",
           "IMAGE_QUALITY_REDUCTION_DECREASE_RATE":15,"SCREEN_CAPTURE_QUALITY":"90",
           "IMAGE_DESCRIPTION_DETAIL":"brief","IMAGE_INLINE_DESCRIPTION":true,"HISTORY_IMAGE_DESCRIPTION_KEEP_RECENT":2,
           "MODEL_MESSAGE_ATTEMPTS_COUNT":4,"MODEL_MESSAGE_ATTEMPTS_TIME":"0.4","LLM_MAX_RETRY_DELAY_SECONDS":20,
           "RAG_MAX_RESULTS":"7","RAG_CLIP_MAX_CHARS":750,
           "RAG_QUERY_TAIL_MESSAGES":"3","RAG_QUERY_TAIL_ROLE_FILTER":"assistant_only",
           "ASR_INPUT_MODE":"ptt","RAG_CONTINUITY_MAX_RECORDS":12,"RAG_CONTINUITY_DECAY":"0.81",
           "RAG_CONTINUITY_TURNS":9,"TG_AUTOCONNECT":true,"EULA_ACCEPTED":true,
           "AUDIO_BOT":"@fixture_voice_bot","NM_TELEGRAM_API_HASH":"private-example","MIC_ACTIVE":true}"#;
        fs::write(&file, bytes).unwrap();
        let repo = Arc::new(MemorySettingsRepository::new());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repo.clone(),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let stop = CancellationToken::new();
        let task = tokio::spawn(lifecycle.run(stop.clone()));
        let initial = owner.snapshot_all().unwrap();
        let stale = PythonFolderReview::inspect(root.clone(), &initial).unwrap();
        fs::write(&file, br#"{"CHAT_FONT_SIZE":31}"#).unwrap();
        assert!(owner.apply_python_folder(stale).await.is_err());
        assert_eq!(owner.snapshot_all().unwrap().revision, initial.revision);
        fs::write(&file, bytes).unwrap();
        let review = PythonFolderReview::inspect(dir.clone(), &initial).unwrap();
        assert!(
            review
                .skipped()
                .iter()
                .any(|k| k == "RAG_CONTINUITY_MAX_RECORDS")
        );
        assert_eq!(review.imported().len(), 25);
        assert!(
            review
                .details()
                .contains(&"VOICEOVER_LOCAL_CHAT = false".to_owned())
        );
        assert!(review.details().contains(&"CHAT_FONT_SIZE = 33".to_owned()));
        assert!(!review.details().join(" ").contains("private-example"));
        let stale_target = PythonFolderReview::inspect(root.clone(), &initial).unwrap();
        let mut review = review;
        let peer = review
            .imported()
            .iter()
            .position(|k| k == "AUDIO_BOT")
            .unwrap();
        assert!(!review.selected(peer));
        assert!(!review.details().join(" ").contains("@fixture_voice_bot"));
        review.select(peer, true);
        let index = review
            .imported()
            .iter()
            .position(|key| key == "ASR_INPUT_MODE")
            .unwrap();
        review.select(index, false);
        for key in [
            "USE_VOICEOVER",
            "RAG_QUERY_TAIL_ROLE_FILTER",
            "LLM_MAX_RETRY_DELAY_SECONDS",
        ] {
            let i = review.imported().iter().position(|k| k == key).unwrap();
            review.select(i, false);
        }
        let chat = review
            .imported()
            .iter()
            .position(|k| k == "VOICEOVER_LOCAL_CHAT")
            .unwrap();
        review.select(chat, true);
        assert!(!review.selected(index));
        let undo = owner.apply_python_folder(review).await.unwrap();
        let mut expected = initial.values.clone();
        expected.interface.font_size = 33;
        expected.capture.jpeg_quality = 90;
        expected.dialogue.image_quality = crate::settings::HistoryImageQuality {
            enabled: true,
            percentage: true,
            start: 10,
            minimum: 0,
            step: 15,
            initial: 90,
        };
        expected.dialogue.image_inline_description = true;
        expected.dialogue.history_image_keep_recent = 2;
        expected.dialogue.image_description_detail = crate::settings::ImageDescriptionDetail::Brief;
        expected.dialogue.retries = crate::settings::DialogueRetries {
            attempts: 4,
            fixed_delay: true,
            delay_ms: 400,
            max_delay_ms: 120_000,
        };
        expected.speech.tts.telegram_service = "@fixture_voice_bot".into();
        expected.speech.tts.telegram_interval_seconds = 5;
        expected.speech.tts.telegram_wait_seconds = 15;

        expected.history_generation.max_results = 7;
        expected.history_generation.max_content_chars = 750;
        expected.history_generation.query_tail = Some(crate::settings::HistoryQueryTail {
            messages: 3,
            role: crate::settings::HistoryQueryRole::Conversation,
            ..Default::default()
        });
        expected.history_generation.continuity.decay_percent = 81;
        expected.history_generation.continuity.turns = 9;
        assert_eq!(repo.load().unwrap().settings, expected);
        assert!(owner.apply_python_folder(stale_target).await.is_err());
        owner.undo_python_folder(undo).await.unwrap();
        assert_eq!(repo.load().unwrap().settings, initial.values);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        stop.cancel();
        task.await.unwrap().unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

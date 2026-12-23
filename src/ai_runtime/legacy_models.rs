use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::migration::{Migration, MigrationError};
use crate::{
    ai_runtime::{
        native_registry::check_path,
        voice_set::{
            AudioReferenceDraft, CharacterVoiceDraft, CharacterVoiceResources, MAX_REFERENCE,
            MAX_TRANSCRIPT, MAX_VOICE_WEIGHT, RvcVoiceDraft, VoiceSetDraft, VoiceSetManifest,
        },
        voice_set_distribution::validate_resource,
    },
    character::CharacterId,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyModelsRequest {
    pub source: PathBuf,
    pub id: String,
    pub name: String,
    pub version: String,
    pub locale: String,
    pub authors: Vec<String>,
    pub license: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LegacyAsset {
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LegacyModelsPlan {
    pub draft: VoiceSetDraft,
    pub files: BTreeMap<PathBuf, LegacyAsset>,
    pub missing_characters: Vec<CharacterId>,
    pub short_reference_count: usize,
    pub long_reference_count: usize,
    pub rvc_voice_count: usize,
    pub diagnostics: Vec<String>,
    pub total_bytes: u64,
}

impl LegacyModelsPlan {
    pub fn confirmation(&self) -> Result<String, MigrationError> {
        let bytes = serde_json::to_vec(self).map_err(invalid)?;
        Ok(hex_digest(ring::digest::digest(
            &ring::digest::SHA256,
            &bytes,
        )))
    }
}

fn invalid(error: impl std::fmt::Display) -> MigrationError {
    MigrationError::InvalidData(error.to_string())
}

fn hex_digest(hash: ring::digest::Digest) -> String {
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

pub struct LegacyModelsMigration;

impl Migration<LegacyModelsRequest> for LegacyModelsMigration {
    type Output = LegacyModelsPlan;
    type Error = MigrationError;

    fn migrate(&self, input: LegacyModelsRequest) -> Result<Self::Output, Self::Error> {
        Self::scan(input, &CancellationToken::new())
    }
}

fn legacy_name(character: CharacterId) -> Option<&'static str> {
    Some(match character {
        CharacterId::Crazy => "CrazyMita",
        CharacterId::Kind => "MitaKind",
        CharacterId::Cappie => "CappieMita",
        CharacterId::ShortHair => "ShorthairMita",
        CharacterId::Mila => "Mila",
        CharacterId::Sleepy => "SleepyMita",
        CharacterId::Ghost | CharacterId::Creepy => "GhostMita",
        CharacterId::GameMaster => "PhoneMita",
        CharacterId::TwoD => return None,
    })
}

struct Scanner<'a> {
    root: &'a Path,
    stop: &'a CancellationToken,
    files: BTreeMap<PathBuf, LegacyAsset>,
    diagnostics: Vec<String>,
    total_bytes: u64,
}

impl Scanner<'_> {
    fn present(&self, relative: &str) -> Result<Option<PathBuf>, MigrationError> {
        let path = self.root.join(relative);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                check_path(&path, false).map_err(invalid)?;
                Ok(Some(path))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(invalid(e)),
        }
    }

    fn record(&mut self, path: &Path, limit: u64) -> Result<(), MigrationError> {
        if let Some(file) = self.files.get(path) {
            self.total_bytes += file.size_bytes;
            return Ok(());
        }
        let mut file = File::open(path).map_err(invalid)?;
        let size_bytes = file.metadata().map_err(invalid)?.len();
        if !(1..=limit).contains(&size_bytes) {
            return Err(invalid(format!(
                "Invalid legacy resource length: {}",
                path.display()
            )));
        }
        validate_resource(path).map_err(invalid)?;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = [0u8; 65536];
        let mut total = 0u64;
        loop {
            if self.stop.is_cancelled() {
                return Err(invalid("Legacy Models scan cancelled"));
            }
            let n = file.read(&mut buffer).map_err(invalid)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > size_bytes {
                return Err(invalid("Legacy resource changed during scan"));
            }
            hash.update(&buffer[..n]);
        }
        if total != size_bytes {
            return Err(invalid("Legacy resource changed during scan"));
        }
        self.total_bytes += size_bytes;
        self.files.insert(
            path.to_owned(),
            LegacyAsset {
                size_bytes,
                sha256: hex_digest(hash.finish()),
            },
        );
        Ok(())
    }

    fn reference(&mut self, stem: &str) -> Result<Option<AudioReferenceDraft>, MigrationError> {
        let wav = self.present(&format!("{stem}.wav"))?;
        let txt = self.present(&format!("{stem}.txt"))?;
        match (wav, txt) {
            (Some(audio), Some(transcript)) => {
                for (path, limit) in [(&audio, MAX_REFERENCE), (&transcript, MAX_TRANSCRIPT)] {
                    let size = fs::metadata(path).map_err(invalid)?.len();
                    if size > limit {
                        self.diagnostics.push(format!(
                            "Reference {stem} skipped: {} bytes exceeds the {} byte limit for {}",
                            size,
                            limit,
                            path.extension().unwrap_or_default().to_string_lossy(),
                        ));
                        return Ok(None);
                    }
                }
                self.record(&audio, MAX_REFERENCE)?;
                self.record(&transcript, MAX_TRANSCRIPT)?;
                Ok(Some(AudioReferenceDraft { audio, transcript }))
            }
            (None, None) => Ok(None),
            _ => {
                self.diagnostics
                    .push(format!("Incomplete WAV/TXT pair: {stem}"));
                Ok(None)
            }
        }
    }

    fn character(&mut self, character: CharacterId) -> Result<CharacterVoiceDraft, MigrationError> {
        let name = legacy_name(character)
            .ok_or_else(|| invalid("Character has no legacy voice profile"))?;
        if self.present(&format!("{name}.onnx"))?.is_some() {
            self.diagnostics.push(format!(
                "Unsupported RVC ONNX checkpoint skipped: {name}.onnx"
            ));
        }
        let checkpoint = self.present(&format!("{name}.pth"))?;
        let index = self.present(&format!("{name}.index"))?;
        let rvc_v2 = if let Some(checkpoint) = checkpoint {
            self.record(&checkpoint, MAX_VOICE_WEIGHT)?;
            if let Some(index) = &index {
                self.record(index, MAX_VOICE_WEIGHT)?;
            }
            Some(RvcVoiceDraft { checkpoint, index })
        } else {
            if index.is_some() {
                self.diagnostics
                    .push(format!("RVC index without PTH skipped: {name}.index"));
            }
            None
        };
        Ok(CharacterVoiceDraft {
            character,
            short_reference: self.reference(&format!("{name}_Cuts/{name}_default"))?,
            long_reference: self.reference(name)?,
            rvc_v2,
        })
    }
}

impl LegacyModelsMigration {
    pub fn scan(
        request: LegacyModelsRequest,
        stop: &CancellationToken,
    ) -> Result<LegacyModelsPlan, MigrationError> {
        check_path(&request.source, true).map_err(invalid)?;
        let mut scanner = Scanner {
            root: &request.source,
            stop,
            files: BTreeMap::new(),
            diagnostics: Vec::new(),
            total_bytes: 0,
        };
        let mut characters = Vec::new();
        let mut missing_characters = Vec::new();
        for character in CharacterId::ALL
            .into_iter()
            .filter(|id| id.runtime_profile().voice_enabled)
        {
            let entry = scanner.character(character)?;
            if entry.short_reference.is_none()
                && entry.long_reference.is_none()
                && entry.rvc_v2.is_none()
            {
                missing_characters.push(character);
            } else {
                characters.push(entry);
            }
        }
        if characters.is_empty() {
            return Err(invalid(
                "No supported complete voice resources in legacy Models",
            ));
        }
        scanner.diagnostics.sort();
        scanner.diagnostics.dedup();
        let draft = VoiceSetDraft {
            id: request.id,
            name: request.name,
            version: request.version,
            locale: request.locale,
            authors: request.authors,
            license: request.license,
            characters,
        };
        VoiceSetManifest {
            schema_version: 1,
            id: draft.id.clone(),
            version: draft.version.clone(),
            name: draft.name.clone(),
            locale: draft.locale.clone(),
            authors: draft.authors.clone(),
            license: draft.license.clone(),
            characters: draft
                .characters
                .iter()
                .map(|entry| CharacterVoiceResources {
                    character: entry.character,
                    short_reference: None,
                    long_reference: None,
                    rvc_v2: None,
                })
                .collect(),
        }
        .validate()
        .map_err(invalid)?;
        let total_bytes = scanner.total_bytes;
        let short_reference_count = draft
            .characters
            .iter()
            .filter(|entry| entry.short_reference.is_some())
            .count();
        let long_reference_count = draft
            .characters
            .iter()
            .filter(|entry| entry.long_reference.is_some())
            .count();
        let rvc_voice_count = draft
            .characters
            .iter()
            .filter(|entry| entry.rvc_v2.is_some())
            .count();
        Ok(LegacyModelsPlan {
            draft,
            short_reference_count,
            long_reference_count,
            rvc_voice_count,
            files: scanner.files,
            missing_characters,
            diagnostics: scanner.diagnostics,
            total_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_exact_names_and_counts_independent_character_copies() {
        let root = std::env::temp_dir().join(format!("legacy-models-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("Mila_Cuts")).unwrap();
        fs::write(root.join("GhostMita.pth"), b"weights").unwrap();
        fs::write(root.join("GhostMita.onnx"), b"unsupported").unwrap();
        fs::write(root.join("Mila.txt"), "incomplete").unwrap();
        File::create(root.join("GhostMita.wav"))
            .unwrap()
            .set_len(MAX_REFERENCE + 1)
            .unwrap();
        fs::write(root.join("GhostMita.txt"), "oversized reference").unwrap();
        let mut wav = [0; 44];
        wav[..4].copy_from_slice(b"RIFF");
        wav[8..12].copy_from_slice(b"WAVE");
        fs::write(root.join("Mila_Cuts/Mila_default.wav"), wav).unwrap();
        fs::write(root.join("Mila_Cuts/Mila_default.txt"), "reference").unwrap();
        let request = LegacyModelsRequest {
            source: root.clone(),
            id: "legacy-ru".into(),
            name: "Legacy".into(),
            version: "1".into(),
            locale: "ru".into(),
            authors: vec!["Unknown".into()],
            license: "Local use".into(),
        };
        let plan = LegacyModelsMigration.migrate(request.clone()).unwrap();
        assert_eq!(plan.draft.characters.len(), 3);
        assert_eq!(plan.files.len(), 3);
        assert_eq!(
            (
                plan.short_reference_count,
                plan.long_reference_count,
                plan.rvc_voice_count
            ),
            (1, 0, 2)
        );
        assert_eq!(
            plan.total_bytes,
            plan.files.values().map(|file| file.size_bytes).sum::<u64>() + 7
        );
        assert_eq!(plan.diagnostics.len(), 3);
        assert!(
            plan.diagnostics
                .iter()
                .any(|message| message.starts_with("Reference GhostMita skipped"))
        );
        assert!(!plan.files.contains_key(&root.join("GhostMita.txt")));
        assert_eq!(plan.missing_characters.len(), 6);
        assert_eq!(
            plan.confirmation().unwrap(),
            LegacyModelsMigration
                .migrate(request.clone())
                .unwrap()
                .confirmation()
                .unwrap()
        );
        fs::write(root.join("GhostMita.pth"), b"changed").unwrap();
        assert_ne!(
            plan.confirmation().unwrap(),
            LegacyModelsMigration
                .migrate(request)
                .unwrap()
                .confirmation()
                .unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }
}

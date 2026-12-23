//! Data-only, revision-pinned character voices. No worker or provider identity belongs here.
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::native_registry::{NativeFileRef, check_path, safe_relative, verify_file};
use crate::character::CharacterId;

const MAX_MANIFEST: u64 = 256 * 1024;
pub(crate) const MAX_REFERENCE: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_TRANSCRIPT: u64 = 128 * 1024;
pub(crate) const MAX_VOICE_WEIGHT: u64 = 2 * 1024 * 1024 * 1024;

pub use crate::ai_contract::VoiceSetReference;
use crate::ai_contract::{portable_component, valid_set_id};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioReference {
    pub audio: NativeFileRef,
    pub transcript: NativeFileRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RvcVoice {
    pub checkpoint: NativeFileRef,
    pub index: Option<NativeFileRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterVoiceResources {
    pub character: CharacterId,
    pub short_reference: Option<AudioReference>,
    pub long_reference: Option<AudioReference>,
    pub rvc_v2: Option<RvcVoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceSetManifest {
    pub schema_version: u32,
    pub id: String,
    pub version: String,
    pub name: String,
    pub locale: String,
    pub authors: Vec<String>,
    pub license: String,
    pub characters: Vec<CharacterVoiceResources>,
}

/// Authoring input only. Local source paths never appear in the published manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceSetDraft {
    pub id: String,
    pub version: String,
    pub name: String,
    pub locale: String,
    pub authors: Vec<String>,
    pub license: String,
    pub characters: Vec<CharacterVoiceDraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterVoiceDraft {
    pub character: CharacterId,
    pub short_reference: Option<AudioReferenceDraft>,
    pub long_reference: Option<AudioReferenceDraft>,
    pub rvc_v2: Option<RvcVoiceDraft>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioReferenceDraft {
    pub audio: PathBuf,
    pub transcript: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RvcVoiceDraft {
    pub checkpoint: PathBuf,
    pub index: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    Short,
    Long,
}

#[derive(Debug)]
pub struct ResolvedAudioReference {
    pub wav: Vec<u8>,
    pub transcript: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedRvcVoice {
    directory: PathBuf,
    files: RvcVoice,
}

impl ResolvedRvcVoice {
    pub(super) fn checkpoint(&self) -> PathBuf {
        self.directory.join(&self.files.checkpoint.path)
    }
    pub(super) fn index(&self) -> Option<PathBuf> {
        self.files
            .index
            .as_ref()
            .map(|file| self.directory.join(&file.path))
    }

    pub(super) fn verify(&self) -> Result<(), VoiceSetError> {
        verify_file(&self.directory, &self.files.checkpoint)?;
        if let Some(index) = &self.files.index {
            verify_file(&self.directory, index)?;
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum VoiceSetError {
    #[error("invalid voice set: {0}")]
    Invalid(&'static str),
    #[error("selected voice set manifest changed")]
    Revision,
    #[error("voice set does not contain {resource} for {character}")]
    Missing {
        character: CharacterId,
        resource: &'static str,
    },
    #[error("voice set filesystem: {0}")]
    Io(#[from] std::io::Error),
    #[error("voice set metadata: {0}")]
    Json(#[from] serde_json::Error),
    #[error("voice set resource: {0}")]
    Integrity(#[from] super::native_registry::NativeRegistryError),
}

pub(super) fn digest(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn valid_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn validate_file<'a>(
    file: &'a NativeFileRef,
    extension: &str,
    limit: u64,
    paths: &mut BTreeMap<String, &'a NativeFileRef>,
) -> Result<(), VoiceSetError> {
    if file
        .path
        .split('/')
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("manifest.json"))
        || !safe_relative(&file.path)
        || file.path.split('/').any(|part| !portable_component(part))
        || Path::new(&file.path)
            .extension()
            .and_then(|ext| ext.to_str())
            != Some(extension)
        || !(1..=limit).contains(&file.size_bytes)
        || !crate::ai_contract::model_identity::is_manifest_key(&file.sha256)
    {
        return Err(VoiceSetError::Invalid(
            "unsafe or unsupported resource declaration",
        ));
    }
    if let Some(prior) = paths.insert(file.path.to_ascii_lowercase(), file)
        && prior != file
    {
        return Err(VoiceSetError::Invalid(
            "conflicting declarations of the same file",
        ));
    }
    Ok(())
}

impl VoiceSetManifest {
    pub(super) fn files(&self) -> BTreeMap<String, NativeFileRef> {
        let mut files = BTreeMap::new();
        for character in &self.characters {
            for reference in [&character.short_reference, &character.long_reference]
                .into_iter()
                .flatten()
            {
                for file in [&reference.audio, &reference.transcript] {
                    files.insert(file.path.clone(), file.clone());
                }
            }
            if let Some(voice) = &character.rvc_v2 {
                for file in std::iter::once(&voice.checkpoint).chain(voice.index.iter()) {
                    files.insert(file.path.clone(), file.clone());
                }
            }
        }
        files
    }

    pub(crate) fn validate(&self) -> Result<(), VoiceSetError> {
        if self.schema_version != 1
            || !valid_set_id(&self.id)
            || !valid_text(&self.version, 64)
            || !valid_text(&self.name, 128)
            || !valid_text(&self.locale, 32)
            || !valid_text(&self.license, 256)
            || self.authors.is_empty()
            || self.authors.len() > 32
            || self.authors.iter().any(|name| !valid_text(name, 128))
            || self.characters.is_empty()
            || self.characters.len() > CharacterId::ALL.len()
        {
            return Err(VoiceSetError::Invalid("invalid manifest metadata"));
        }
        let mut characters = HashSet::new();
        let mut paths = BTreeMap::new();
        for character in &self.characters {
            if !characters.insert(character.character) {
                return Err(VoiceSetError::Invalid("duplicate character"));
            }
            for reference in [&character.short_reference, &character.long_reference]
                .into_iter()
                .flatten()
            {
                validate_file(&reference.audio, "wav", MAX_REFERENCE, &mut paths)?;
                validate_file(&reference.transcript, "txt", MAX_TRANSCRIPT, &mut paths)?;
            }
            if let Some(voice) = &character.rvc_v2 {
                validate_file(&voice.checkpoint, "pth", MAX_VOICE_WEIGHT, &mut paths)?;
                if let Some(index) = &voice.index {
                    validate_file(index, "index", MAX_VOICE_WEIGHT, &mut paths)?;
                }
            }
        }
        for path in paths.keys() {
            for (index, _) in path.match_indices('/') {
                if paths.contains_key(&path[..index]) {
                    return Err(VoiceSetError::Invalid(
                        "file and directory declarations conflict",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VoiceRequirements {
    pub reference: Option<ReferenceKind>,
    pub rvc: bool,
}

impl VoiceRequirements {
    pub fn for_package(package: &str, conversion: bool) -> Option<Self> {
        Some(match package {
            "silero-tts" => Self {
                reference: None,
                rvc: conversion,
            },
            "fish-speech-1.5" => Self {
                reference: Some(ReferenceKind::Long),
                rvc: conversion,
            },
            "f5-tts" | "omnivoice" => Self {
                reference: Some(ReferenceKind::Short),
                rvc: conversion,
            },
            _ => return None,
        })
    }
}

/// A published set contains every resource declared by its manifest.
#[derive(Debug)]
pub struct VoiceSet {
    directory: PathBuf,
    pub manifest: VoiceSetManifest,
}

pub(super) fn bounded_read(path: &Path, limit: u64) -> Result<Vec<u8>, VoiceSetError> {
    check_path(path, false)?;
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(VoiceSetError::Invalid("resource exceeds size limit"));
    }
    Ok(bytes)
}

#[derive(Debug, Serialize)]
pub struct VoiceSetSummary {
    pub identity: VoiceSetReference,
    pub name: String,
    pub locale: String,
    pub version: String,
    pub catalog_verified: bool,
}

#[derive(Debug, Default)]
pub struct VoiceSetInventory {
    pub installed: Vec<VoiceSetSummary>,
    pub available: Vec<VoiceSetSummary>,
    pub issues: Vec<String>,
}

pub fn installed_sets(root: &Path) -> (Vec<VoiceSetSummary>, Vec<String>) {
    let mut sets = Vec::new();
    let mut issues = Vec::new();
    let dirs = match std::fs::read_dir(root) {
        Ok(dirs) => dirs,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (sets, issues),
        Err(error) => return (sets, vec![error.to_string()]),
    };
    for directory in dirs.take(256).flatten() {
        let id = directory.file_name().to_string_lossy().into_owned();
        if !super::native_registry::valid_identifier(&id)
            || !directory.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let Ok(revisions) = std::fs::read_dir(directory.path()) else {
            continue;
        };
        for revision in revisions.take(256).flatten() {
            let identity = VoiceSetReference {
                id: id.clone(),
                revision: revision.file_name().to_string_lossy().into_owned(),
            };
            if !identity.valid() || !revision.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            match VoiceSet::open(root, &identity) {
                Ok(set) => sets.push(VoiceSetSummary {
                    identity,
                    name: set.manifest.name,
                    locale: set.manifest.locale,
                    version: set.manifest.version,
                    catalog_verified: false,
                }),
                Err(error) => {
                    issues.push(format!("{}/{}: {error}", identity.id, identity.revision))
                }
            }
        }
    }
    sets.sort_by(|a, b| {
        (&a.identity.id, &a.identity.revision).cmp(&(&b.identity.id, &b.identity.revision))
    });
    (sets, issues)
}

impl VoiceSet {
    pub fn open(root: &Path, reference: &VoiceSetReference) -> Result<Self, VoiceSetError> {
        let set = Self::open_manifest(root, reference)?;
        let files = set.manifest.files();
        if files.is_empty() {
            return Err(VoiceSetError::Invalid("empty VoiceSet revision"));
        }
        for file in files.values() {
            let path = set.directory.join(&file.path);
            check_path(&path, false)?;
            if std::fs::metadata(path)?.len() != file.size_bytes {
                return Err(VoiceSetError::Invalid("incomplete VoiceSet revision"));
            }
        }
        Ok(set)
    }

    pub(super) fn open_manifest(
        root: &Path,
        reference: &VoiceSetReference,
    ) -> Result<Self, VoiceSetError> {
        if !reference.valid() || !root.is_absolute() {
            return Err(VoiceSetError::Invalid("invalid set identity or root"));
        }
        let directory = root.join(&reference.id).join(&reference.revision);
        let bytes = bounded_read(&directory.join("manifest.json"), MAX_MANIFEST)?;
        if digest(&bytes) != reference.revision {
            return Err(VoiceSetError::Revision);
        }
        let manifest: VoiceSetManifest = serde_json::from_slice(&bytes)?;
        if manifest.id != reference.id {
            return Err(VoiceSetError::Invalid("set ID mismatch"));
        }
        manifest.validate()?;
        Ok(Self {
            directory,
            manifest,
        })
    }

    fn character(
        &self,
        character: CharacterId,
        resource: &'static str,
    ) -> Result<&CharacterVoiceResources, VoiceSetError> {
        self.manifest
            .characters
            .iter()
            .find(|entry| entry.character == character)
            .ok_or(VoiceSetError::Missing {
                character,
                resource,
            })
    }

    fn read(&self, file: &NativeFileRef) -> Result<Vec<u8>, VoiceSetError> {
        let bytes = bounded_read(&self.directory.join(&file.path), file.size_bytes)?;
        if bytes.len() as u64 != file.size_bytes || digest(&bytes) != file.sha256 {
            return Err(VoiceSetError::Integrity(
                super::native_registry::NativeRegistryError::Integrity,
            ));
        }
        Ok(bytes)
    }

    pub fn reference(
        &self,
        character: CharacterId,
        kind: ReferenceKind,
    ) -> Result<ResolvedAudioReference, VoiceSetError> {
        let resource = match kind {
            ReferenceKind::Short => "short reference",
            ReferenceKind::Long => "long reference",
        };
        let entry = self.character(character, resource)?;
        let reference = match kind {
            ReferenceKind::Short => &entry.short_reference,
            ReferenceKind::Long => &entry.long_reference,
        }
        .as_ref()
        .ok_or(VoiceSetError::Missing {
            character,
            resource,
        })?;
        let wav = self.read(&reference.audio)?;
        if wav.len() < 44 || !wav.starts_with(b"RIFF") || &wav[8..12] != b"WAVE" {
            return Err(VoiceSetError::Invalid("reference must be WAV"));
        }
        let transcript = String::from_utf8(self.read(&reference.transcript)?)
            .map_err(|_| VoiceSetError::Invalid("invalid reference transcript UTF-8"))?;
        if transcript.trim().is_empty() || transcript.contains('\0') {
            return Err(VoiceSetError::Invalid(
                "empty or invalid reference transcript",
            ));
        }
        Ok(ResolvedAudioReference { wav, transcript })
    }

    pub(crate) fn rvc_voice(
        &self,
        character: CharacterId,
    ) -> Result<ResolvedRvcVoice, VoiceSetError> {
        let resource = "RVC v2 voice";
        let files =
            self.character(character, resource)?
                .rvc_v2
                .clone()
                .ok_or(VoiceSetError::Missing {
                    character,
                    resource,
                })?;
        Ok(ResolvedRvcVoice {
            directory: self.directory.clone(),
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_sets_are_revision_pinned_and_never_substitute_another_character() {
        let root = std::env::temp_dir().join(format!("voiceset-{}", uuid::Uuid::new_v4()));
        let checkpoint = b"synthetic checkpoint fixture";
        let manifest = VoiceSetManifest {
            schema_version: 1,
            id: "fixture".into(),
            version: "1".into(),
            name: "Fixture".into(),
            locale: "ru".into(),
            authors: vec!["test".into()],
            license: "fixture".into(),
            characters: vec![CharacterVoiceResources {
                character: CharacterId::Kind,
                short_reference: None,
                long_reference: None,
                rvc_v2: Some(RvcVoice {
                    checkpoint: NativeFileRef {
                        path: "kind.pth".into(),
                        size_bytes: checkpoint.len() as u64,
                        sha256: digest(checkpoint),
                    },
                    index: None,
                }),
            }],
        };
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let selection = VoiceSetReference {
            id: manifest.id.clone(),
            revision: digest(&bytes),
        };
        let dir = root.join(&selection.id).join(&selection.revision);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), &bytes).unwrap();
        assert!(VoiceSet::open(&root, &selection).is_err());
        std::fs::write(dir.join("kind.pth"), checkpoint).unwrap();
        let set = VoiceSet::open(&root, &selection).unwrap();
        assert!(matches!(
            set.rvc_voice(CharacterId::Crazy),
            Err(VoiceSetError::Missing { .. })
        ));
        assert!(matches!(
            set.reference(CharacterId::Kind, ReferenceKind::Short),
            Err(VoiceSetError::Missing { .. })
        ));
        let voice = set.rvc_voice(CharacterId::Kind).unwrap();
        voice.verify().unwrap();
        std::fs::write(dir.join("kind.pth"), b"corrupted").unwrap();
        assert!(voice.verify().is_err());
        std::fs::write(dir.join("manifest.json"), b"{}").unwrap();
        assert!(matches!(
            VoiceSet::open(&root, &selection),
            Err(VoiceSetError::Revision)
        ));
        std::fs::remove_dir_all(root).unwrap();
    }
}

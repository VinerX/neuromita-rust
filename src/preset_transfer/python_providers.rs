//! Local-only review handles retain the source fingerprint, never provider credentials.
#[cfg(test)]
#[path = "python_provider_tests.rs"]
mod tests;
use crate::settings::python_folder::read_file;
use crate::{
    identity::CharacterId,
    import_json::parse_unique_json,
    portable::sha256_hex,
    presentation::RemoteVoicePresenter,
    remote_voice::{RemoteVoiceCatalogAction, RemoteVoiceConfig, RemoteVoicePreset},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

struct Source {
    root: PathBuf,
    file: &'static str,
    fingerprint: String,
}

impl Source {
    fn open(root: PathBuf, file: &'static str) -> Result<(Self, Vec<u8>), String> {
        let bytes = read_file(&root, file).map_err(|e| e.to_string())?;
        Ok((
            Self {
                root,
                file,
                fingerprint: sha256_hex(&bytes),
            },
            bytes,
        ))
    }

    fn verified(&self) -> Result<Vec<u8>, String> {
        let bytes = read_file(&self.root, self.file).map_err(|e| e.to_string())?;
        if sha256_hex(&bytes) != self.fingerprint {
            return Err("Python settings changed. Review again.".into());
        }
        Ok(bytes)
    }
}

pub struct TelegramCredentials {
    pub api_id: String,
    pub api_hash: String,
    pub phone: String,
}

fn credentials(bytes: &[u8]) -> Result<TelegramCredentials, String> {
    let invalid = || "Incomplete or incompatible Telegram credentials".to_owned();
    let data = parse_unique_json(bytes).map_err(|_| invalid())?;
    let field = |key: &str| data[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let id = field("NM_TELEGRAM_API_ID")
        .and_then(|s| s.parse::<u32>().ok())
        .or_else(|| u32::try_from(data["NM_TELEGRAM_API_ID"].as_u64()?).ok())
        .filter(|id| *id != 0)
        .ok_or_else(invalid)?;
    let hash = field("NM_TELEGRAM_API_HASH")
        .filter(|s| s.len() <= 128)
        .ok_or_else(invalid)?;
    let phone = field("NM_TELEGRAM_PHONE")
        .filter(|s| s.len() <= 64)
        .ok_or_else(invalid)?;
    Ok(TelegramCredentials {
        api_id: id.to_string(),
        api_hash: hash.into(),
        phone: phone.into(),
    })
}

pub struct TelegramReview(Source);

impl TelegramReview {
    /// The original Python test installation remains the sole credential store.
    pub fn transition_draft(
        data: &std::path::Path,
        operation: &str,
    ) -> Result<Option<TelegramCredentials>, String> {
        let marker = data.join("telegram-source.sha256");
        let invalid = || "Telegram source changed. Review the Python folder again.".to_string();
        if !marker.try_exists().map_err(|_| invalid())? {
            return Ok(None);
        }
        let transition = data.parent().ok_or_else(invalid)?;
        let root = transition.parent().ok_or_else(invalid)?;
        if data != root.join("TestTransition/UserData")
            || operation.len() != 32
            || !operation.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid());
        }
        let id = data.join("migration-id");
        for (path, length) in [(&id, 32), (&marker, 64)] {
            let metadata = std::fs::symlink_metadata(path).map_err(|_| invalid())?;
            if !metadata.is_file() || metadata.len() != length {
                return Err(invalid());
            }
        }
        if std::fs::read(id).map_err(|_| invalid())? != operation.as_bytes() {
            return Err(invalid());
        }
        let expected = std::fs::read(marker).map_err(|_| invalid())?;
        let bytes = read_file(root, "settings.json").map_err(|_| invalid())?;
        if expected != sha256_hex(&bytes).as_bytes() {
            return Err(invalid());
        }
        credentials(&bytes).map(Some)
    }

    pub fn inspect(root: PathBuf) -> Result<Self, String> {
        let (source, bytes) = Source::open(root, "settings.json")?;
        credentials(&bytes)?;
        Ok(Self(source))
    }

    pub fn into_credentials(self) -> Result<TelegramCredentials, String> {
        credentials(&self.0.verified()?)
    }
}

#[derive(Deserialize)]
struct Catalog {
    version: u8,
    active_id: String,
    presets: Vec<Preset>,
}

#[derive(Deserialize)]
struct Preset {
    id: String,
    name: String,
    template_id: Option<String>,
    model: Option<String>,
    speed: Option<f64>,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    voice_id: String,
    #[serde(default)]
    character_voices: Vec<Voice>,
}

#[derive(Deserialize)]
struct Voice {
    character_id: String,
    voice_id: String,
}

fn voice_id(value: String) -> Result<String, String> {
    if value.is_empty() {
        return Ok(value);
    }
    crate::remote_voice::normalize_voice_id(&value)
        .map_err(|_| "Incompatible Fish Audio voice".to_owned())
}

fn catalog_id(id: &str) -> Result<String, String> {
    if id == "fish_audio_default" {
        return Ok(id.into());
    }
    uuid::Uuid::parse_str(id)
        .map(|id| id.to_string())
        .map_err(|_| "Incompatible Fish Audio preset ID".into())
}

struct FishMerge {
    config: RemoteVoiceConfig,
    active: String,
    added: usize,
    updated: usize,
    conflicts: usize,
    key_only: usize,
}

fn merged(
    bytes: &[u8],
    current: &RemoteVoiceConfig,
    replace_keys: bool,
) -> Result<FishMerge, String> {
    let invalid = || "Incompatible Fish Audio catalog".to_owned();
    let json = parse_unique_json(bytes).map_err(|_| invalid())?;
    let catalog: Catalog = serde_json::from_value(json).map_err(|_| invalid())?;
    if !(1..=3).contains(&catalog.version) || catalog.presets.len() > 32 {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    let mut next = current.clone();
    let mut added = 0;
    let mut updated = 0;
    let mut conflicts = 0;
    let mut key_only = 0;
    let mut existing = BTreeMap::new();
    for (index, preset) in next.presets.iter().enumerate() {
        if existing.insert(catalog_id(&preset.id)?, index).is_some() {
            return Err(invalid());
        }
    }
    let source_active = catalog_id(&catalog.active_id)?;
    let mut active = None;
    for row in catalog.presets {
        let id = catalog_id(&row.id)?;
        if !ids.insert(id.clone()) {
            return Err(invalid());
        }
        let speed = row.speed.unwrap_or(1.0) * 100.0;
        if !(50.0..=200.0).contains(&speed) || (speed - speed.round()).abs() > 1e-8 {
            return Err(invalid());
        }
        let mut voices = BTreeMap::new();
        for voice in row.character_voices {
            let id = CharacterId::parse(&voice.character_id).ok_or_else(invalid)?;
            if voices.insert(id, voice_id(voice.voice_id)?).is_some() {
                return Err(invalid());
            }
        }
        let mut preset = RemoteVoicePreset {
            id: row.id,
            name: row.name,
            template_id: row.template_id.unwrap_or_else(|| "fish_audio".into()),
            model: row.model.unwrap_or_else(|| "s2.1-pro-free".into()),
            speed_percent: speed.round() as u16,
            default_voice_id: voice_id(row.voice_id)?,
            character_voice_ids: voices,
            api_key: row.api_key,
        };
        if let Some(&index) = existing.get(&id) {
            let old = &mut next.presets[index];
            preset.id.clone_from(&old.id);
            if id == source_active {
                active = Some(old.id.clone());
            }
            if preset.api_key.is_empty() {
                preset.api_key.clone_from(&old.api_key);
            } else if !old.api_key.is_empty() && old.api_key != preset.api_key {
                conflicts += 1;
                if !replace_keys {
                    preset.api_key.clone_from(&old.api_key);
                    if *old == preset {
                        key_only += 1;
                    }
                }
            }
            if *old != preset {
                updated += 1;
                *old = preset;
            }
        } else {
            if id == source_active {
                active = Some(preset.id.clone());
            }
            next.presets.push(preset);
            added += 1;
        }
    }
    let active = active.ok_or_else(invalid)?;
    if current.presets.is_empty() {
        next.active_id.clone_from(&active);
    }
    next.validate().map_err(|_| invalid())?;
    if serde_json::to_vec(&next).map_err(|_| invalid())?.len() > 128 * 1024 {
        return Err(invalid());
    }
    Ok(FishMerge {
        config: next,
        active,
        added,
        updated,
        conflicts,
        key_only,
    })
}

/// Build an offline catalog for a fresh profile without starting the provider.
pub fn initial_fish_catalog(root: PathBuf) -> Result<RemoteVoiceConfig, String> {
    let (_, bytes) = Source::open(root, "remote_voice.json")?;
    let mut empty = RemoteVoiceConfig::default();
    empty.presets.clear();
    Ok(merged(&bytes, &empty, false)?.config)
}

pub struct FishReview {
    source: Source,
    revision: u64,
    pub added: usize,
    updated: usize,
    key_only: usize,
    pub key_conflicts: usize,
    pub replace_keys: bool,
    pub active_differs: bool,
}

impl FishReview {
    pub fn updated(&self) -> usize {
        self.updated + if self.replace_keys { self.key_only } else { 0 }
    }

    pub fn inspect(root: PathBuf, owner: &RemoteVoicePresenter) -> Result<Self, String> {
        let (source, bytes) = Source::open(root, "remote_voice.json")?;
        let current = owner.configuration_snapshot();
        let FishMerge {
            active,
            added,
            updated,
            conflicts,
            key_only,
            ..
        } = merged(&bytes, &current.config, false)?;
        Ok(Self {
            source,
            revision: current.revision,
            added,
            updated,
            active_differs: active != current.config.active_id,
            key_conflicts: conflicts,
            key_only,
            replace_keys: false,
        })
    }

    pub fn apply(self, owner: &RemoteVoicePresenter, select_active: bool) -> Result<(), String> {
        let bytes = self.source.verified()?;
        let current = owner.configuration_snapshot();
        if current.revision != self.revision {
            return Err("Fish Audio catalog changed".into());
        }
        let FishMerge {
            config: mut next,
            active,
            added,
            updated,
            ..
        } = merged(&bytes, &current.config, self.replace_keys)?;
        if select_active {
            next.active_id = active;
        }
        if added + updated == 0 && next.active_id == current.config.active_id {
            return Ok(());
        }
        owner
            .change(RemoteVoiceCatalogAction::Import(next), Some(self.revision))
            .map_err(|_| "Cannot apply Fish Audio catalog".to_owned())?;
        Ok(())
    }
}

//! Immutable identity of a selected model implementation across AI services.
//! The visible model name is not its process identity or its worker backend.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerImplementation {
    Python,
    Rust,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiModelIdentity {
    pub model_id: String,
    pub implementation: WorkerImplementation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<NativeModelSource>,
}

/// Publisher worker identity is stable; standalone native packages use their own content pin.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeModelSource {
    Worker { package_id: String },
    Standalone { manifest_sha256: String },
}

impl NativeModelSource {
    pub fn from_key(key: impl Into<String>) -> Self {
        let key = key.into();
        if is_manifest_key(&key) {
            Self::Standalone {
                manifest_sha256: key,
            }
        } else {
            Self::Worker { package_id: key }
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Worker { package_id } => package_id,
            Self::Standalone { manifest_sha256 } => manifest_sha256,
        }
    }

    pub fn worker_id(&self) -> Option<&str> {
        match self {
            Self::Worker { package_id } => Some(package_id),
            Self::Standalone { .. } => None,
        }
    }

    pub fn valid(&self) -> bool {
        match self {
            Self::Worker { package_id } => valid_worker_id(package_id),
            Self::Standalone { manifest_sha256 } => is_manifest_key(manifest_sha256),
        }
    }
}

pub(crate) fn is_manifest_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn valid_worker_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !is_manifest_key(id)
        && !id.starts_with('.')
        && !id.ends_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl AiModelIdentity {
    pub fn python(model_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            implementation: WorkerImplementation::Python,
            source: None,
        }
    }

    pub fn rust(model_id: impl Into<String>, source_key: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            implementation: WorkerImplementation::Rust,
            source: Some(NativeModelSource::from_key(source_key)),
        }
    }

    pub fn source_key(&self) -> Option<&str> {
        self.source.as_ref().map(NativeModelSource::key)
    }

    pub fn worker_id(&self) -> Option<&str> {
        self.source.as_ref().and_then(NativeModelSource::worker_id)
    }

    pub fn variant_key(&self) -> String {
        match self.implementation {
            WorkerImplementation::Python => format!("python:{}", self.model_id),
            WorkerImplementation::Rust => format!(
                "rust:{}@{}",
                self.model_id,
                self.source_key().unwrap_or_default()
            ),
        }
    }

    /// Selection is narrower than discovery: an unresolved native catalog row
    /// must never become an installed speech selection.
    pub(crate) fn validate_speech_selection(&self) -> Result<(), &'static str> {
        let id = self.model_id.as_str();
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("invalid model identity");
        }
        if match self.implementation {
            WorkerImplementation::Rust => self.source.as_ref().is_none_or(|source| !source.valid()),
            WorkerImplementation::Python => self.source.is_some(),
        } {
            return Err("invalid model source");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_shared_but_catalog_discovery_does_not_authorize_selection() {
        let unresolved = AiModelIdentity {
            model_id: "pkg".into(),
            implementation: WorkerImplementation::Rust,
            source: None,
        };
        assert_eq!(
            unresolved.validate_speech_selection(),
            Err("invalid model source")
        );
        let python = AiModelIdentity::python("voice");
        let native = AiModelIdentity::rust("voice", "pkg");
        assert_ne!(python, native);
        assert!(python.validate_speech_selection().is_ok());
        assert!(native.validate_speech_selection().is_ok());
        assert_eq!(
            serde_json::to_value(&python).unwrap(),
            serde_json::json!({"model_id":"voice","implementation":"python"})
        );
        assert_eq!(
            serde_json::from_value::<AiModelIdentity>(serde_json::to_value(&native).unwrap())
                .unwrap(),
            native
        );
        assert!(
            serde_json::from_value::<AiModelIdentity>(
                serde_json::json!({"model_id":"voice","implementation":"python","unknown":true})
            )
            .is_err()
        );
    }
}

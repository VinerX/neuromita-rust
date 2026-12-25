//! Read-only installation review. Execution is owned by the native service.
use std::path::PathBuf;

use serde::Serialize;

use super::native_worker_package::{WorkerBackendDependency, WorkerPackage, WorkerPackagePlan};
use crate::settings::WorkerExecutionPreference;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkerRecipeSelection {
    pub package_id: String,
    pub archive_sha256: String,
    pub model_ids: Vec<String>,
    pub include_rvc: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace_archive: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RvcOffer {
    Recommended,
    Optional,
}

impl RvcOffer {
    pub fn for_package(package: &str) -> Option<Self> {
        use super::native_worker_package::WorkerPurpose;
        match WorkerPurpose::from_declaration(package, None) {
            Some(WorkerPurpose::Tts) if package == "silero-tts" => Some(Self::Recommended),
            Some(WorkerPurpose::Tts) => Some(Self::Optional),
            _ => None,
        }
    }
}

impl WorkerRecipeSelection {
    pub fn rvc_offer(&self) -> Option<RvcOffer> {
        if self.replace_archive.is_some() {
            return None;
        }
        RvcOffer::for_package(&self.package_id)
    }
}

#[derive(Debug)]
pub struct WorkerRecipeInstallOutcome {
    pub reused: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct WorkerRecipeModel {
    pub id: String,
    pub title: String,
    pub bytes: u64,
    pub installed: bool,
    pub destination: PathBuf,
    pub revision: [u8; 32],
}

#[derive(Debug, Serialize)]
pub struct WorkerRecipeEntry {
    pub package: WorkerPackage,
    pub execution: WorkerExecutionPreference,
    pub recommended: bool,
    pub installed: bool,
    pub destination: PathBuf,
    pub models: Vec<WorkerRecipeModel>,
    pub archive_cached: bool,
}

#[derive(Debug, Serialize)]
pub struct WorkerRecipeRuntime {
    pub dependency: WorkerBackendDependency,
    pub revision: &'static str,
    pub version: &'static str,
    pub bytes: u64,
    pub installed: bool,
    pub destination: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct WorkerRecipePlan {
    pub selection: WorkerRecipeSelection,
    pub entries: Vec<WorkerRecipeEntry>,
    pub runtimes: Vec<WorkerRecipeRuntime>,
    pub pending_rvc: Option<WorkerPackage>,
    pub settings_revision: Option<u64>,
    pub inventory_revision: u64,
}

impl WorkerRecipePlan {
    pub fn has_installation_targets(&self) -> bool {
        self.selection.replace_archive.is_some()
            || self.pending_rvc.is_some()
            || self.entries.iter().any(|entry| !entry.models.is_empty())
    }

    pub fn already_installed(&self, package: &WorkerPackagePlan) -> bool {
        self.selection.replace_archive.is_none()
            && !self.selection.include_rvc
            && self.has_installation_targets()
            && self.download_bytes() == 0
            && self.runtimes.iter().all(|runtime| runtime.installed)
            && self.entries.iter().all(|entry| {
                entry.installed
                    && entry.models.iter().all(|installed| {
                        installed.installed
                            && package.models.iter().any(|model| {
                                if model.model_id != installed.id {
                                    return false;
                                }
                                let readiness = package.readiness(model);
                                readiness.selectable && readiness.execution_configured
                            })
                    })
            })
    }

    pub fn revision(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        Ok(ring::digest::digest(&ring::digest::SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    pub fn download_bytes(&self) -> u64 {
        self.pending_rvc
            .as_ref()
            .map_or(0, |package| package.archive.size_bytes)
            + self
                .entries
                .iter()
                .map(|entry| {
                    (if entry.installed || entry.archive_cached {
                        0
                    } else {
                        entry.package.archive.size_bytes
                    }) + entry
                        .models
                        .iter()
                        .filter(|model| !model.installed)
                        .map(|model| model.bytes)
                        .sum::<u64>()
                })
                .sum::<u64>()
            + self
                .runtimes
                .iter()
                .filter(|runtime| !runtime.installed)
                .map(|runtime| runtime.bytes)
                .sum::<u64>()
    }

    pub fn requires_license(&self) -> bool {
        self.runtimes.iter().any(|runtime| {
            !runtime.installed && runtime.dependency == WorkerBackendDependency::TensorRtRtx
        })
    }
}

#[cfg(test)]
mod rvc_tests {
    use super::*;

    #[test]
    fn recipe_rvc_offer_follows_worker_purpose_and_never_extends_updates() {
        for (id, expected) in [
            ("silero-tts", Some(RvcOffer::Recommended)),
            ("f5-tts", Some(RvcOffer::Optional)),
            ("fish-speech-1.5", Some(RvcOffer::Optional)),
            ("omnivoice", Some(RvcOffer::Optional)),
            ("whisper", None),
            ("semantic", None),
            ("rvc-v2", None),
            ("unknown", None),
        ] {
            let mut selection = WorkerRecipeSelection {
                package_id: id.into(),
                archive_sha256: String::new(),
                model_ids: Vec::new(),
                include_rvc: false,
                replace_archive: None,
            };
            assert_eq!(selection.rvc_offer(), expected, "{id}");
            selection.replace_archive = Some("old".into());
            assert_eq!(selection.rvc_offer(), None, "{id}");
        }
    }
}

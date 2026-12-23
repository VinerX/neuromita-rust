//! Resource inventory owned by the current publisher worker.
use std::{collections::BTreeMap, fs, io::Read, path::Path};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{
    AiService,
    native_https::{DownloadStage, NativeHttpsError, NativeTransferProgress, ensure_not_cancelled},
    native_package_install::NativePackageInstallResult,
    native_registry::{NativeFileRef, check_path},
    native_speech::NativeSpeechKind,
    native_worker_package::WorkerPackage,
    native_worker_store as store,
    native_worker_weights::{LocalWorkerArtifact, WorkerModelRequest, WorkerWeightsPlan},
};

const MAX_RECORD_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledServiceWorker {
    pub model_id: String,
    pub package_id: String,
    pub service: AiService,
    pub weights_ready: bool,
    pub selected: bool,
    pub worker_ready: bool,
    pub verification_error: Option<String>,
}

impl InstalledServiceWorker {
    pub(super) fn matches(&self, model_id: &str, package_id: &str) -> bool {
        self.model_id == model_id && self.package_id == package_id
    }

    pub(super) fn is_selected(&self, settings: &crate::settings::AppSettings) -> bool {
        match self.service {
            AiService::Tts | AiService::Asr => {
                settings
                    .speech
                    .model_for(self.service)
                    .is_some_and(|model| {
                        model
                            .worker_id()
                            .is_some_and(|id| self.matches(&model.model_id, id))
                    })
            }
            AiService::Embedding => settings
                .native_knowledge
                .0
                .as_ref()
                .is_some_and(|selection| {
                    self.matches(
                        &selection.embedding.model_id,
                        &selection.embedding.package_id,
                    )
                }),
            AiService::Reranker => settings
                .native_knowledge
                .0
                .as_ref()
                .and_then(|selection| selection.reranker.as_ref())
                .is_some_and(|selection| {
                    self.matches(&selection.model.model_id, &selection.model.package_id)
                }),
            AiService::VoiceConversion => {
                settings.speech.rvc_model.as_ref().is_some_and(|selection| {
                    self.matches(&selection.model_id, &selection.package_id)
                })
            }
            AiService::Beats => false,
        }
    }
}

/// The stored resource contains only its input pins, not the owning worker descriptor.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceRecord {
    model_id: String,
    service: Option<AiService>,
    local_artifacts: BTreeMap<String, NativeFileRef>,
}

/// Resolved view of a resource within the verified current worker or explicit candidate.
#[derive(Debug)]
pub(super) struct InstalledWorkerResource {
    pub package: WorkerPackage,
    pub request: WorkerModelRequest,
    pub service: Option<AiService>,
}

impl InstalledWorkerResource {
    fn record(&self) -> ResourceRecord {
        ResourceRecord {
            model_id: self.request.model_id.clone(),
            service: self.service,
            local_artifacts: self
                .request
                .local_artifacts
                .iter()
                .map(|(key, artifact)| (key.clone(), artifact.file.clone()))
                .collect(),
        }
    }

    pub fn speech_kind(&self) -> Option<NativeSpeechKind> {
        match self.service {
            Some(AiService::Tts) => Some(NativeSpeechKind::Tts),
            Some(AiService::Asr) => Some(NativeSpeechKind::Asr),
            _ => None,
        }
    }

    pub fn models_for_package(
        root: &Path,
        package: &WorkerPackage,
    ) -> Result<Vec<Self>, NativeHttpsError> {
        if !store::installed(root, package)? {
            return Ok(Vec::new());
        }
        let worker = package.worker_dir(root)?;
        let models = worker.join("resources");
        if !models.try_exists()? {
            return Ok(Vec::new());
        }
        check_path(&models, true)?;
        let mut records = Vec::new();
        for entry in fs::read_dir(models)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path().join("resource.json");
            if !path.try_exists()? {
                continue;
            }
            let record = Self::read_path(package, &path)?;
            if store::model_directory(&worker, &record.request.model_id)? != entry.path() {
                return Err(NativeHttpsError::Integrity);
            }
            records.push(record);
            if records.len() > 256 {
                return Err(NativeHttpsError::TooLarge);
            }
        }
        records.sort_by(|a, b| a.request.model_id.cmp(&b.request.model_id));
        Ok(records)
    }

    pub fn services_for_package(
        root: &Path,
        package: &WorkerPackage,
    ) -> Result<Vec<InstalledServiceWorker>, NativeHttpsError> {
        Ok(Self::models_for_package(root, package)?
            .into_iter()
            .filter_map(|record| {
                Some(InstalledServiceWorker {
                    model_id: record.request.model_id,
                    package_id: package.package_id.clone(),
                    service: record.service?,
                    weights_ready: false,
                    selected: false,
                    worker_ready: false,
                    verification_error: None,
                })
            })
            .collect())
    }

    pub fn new(
        package: WorkerPackage,
        mut request: WorkerModelRequest,
        declared_service: Option<&str>,
    ) -> Self {
        request.tensorrt = None;
        for artifact in request.local_artifacts.values_mut() {
            artifact.source = None;
        }
        let service = super::native_worker_package::WorkerPurpose::from_declaration(
            &package.package_id,
            declared_service,
        )
        .and_then(super::native_worker_package::WorkerPurpose::service);
        Self {
            package,
            request,
            service,
        }
    }

    pub async fn install(
        &self,
        root: &Path,
        weights: WorkerWeightsPlan,
        sources: &BTreeMap<String, LocalWorkerArtifact>,
        stop: &CancellationToken,
        progress: &tokio::sync::mpsc::UnboundedSender<NativeTransferProgress>,
    ) -> Result<NativePackageInstallResult, NativeHttpsError> {
        ensure_not_cancelled(stop)?;
        if !store::installed(root, &self.package)? {
            return Err(NativeHttpsError::Invalid("worker is not prepared"));
        }
        let record = self.record();
        let bytes = serde_json::to_vec(&record)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(NativeHttpsError::TooLarge);
        }
        let worker = self.package.worker_dir(root)?;
        let directory = store::model_directory(&worker, &self.request.model_id)?;
        let staging = store::transfer_root(root, &self.package.package_id)?;
        if directory.try_exists()? {
            check_path(&directory, true)?;
            let target = directory.join("resource.json");
            if Self::read_path(&self.package, &target)?.record() != record {
                return Err(NativeHttpsError::Invalid(
                    "model already has different resource pins",
                ));
            }
            return weights
                .install(&worker, &staging, sources, stop, progress)
                .await;
        }
        let stage = DownloadStage::new(&staging, "resource")?;
        let result = weights
            .install(&stage.package, &staging, sources, stop, progress)
            .await?;
        let staged = store::model_directory(&stage.package, &self.request.model_id)?;
        use tokio::io::AsyncWriteExt as _;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(staged.join("resource.json"))
            .await?;
        file.write_all(&bytes).await?;
        file.sync_all().await?;
        drop(file);
        let parent = directory
            .parent()
            .expect("worker resource folder has a parent");
        fs::create_dir_all(parent)?;
        check_path(parent, true)?;
        ensure_not_cancelled(stop)?;
        fs::rename(staged, directory)?;
        Ok(result)
    }

    pub fn read_for_package(
        root: &Path,
        package: &WorkerPackage,
        model_id: &str,
    ) -> Result<Option<Self>, NativeHttpsError> {
        if !store::installed(root, package)? {
            return Ok(None);
        }
        let dir = store::model_directory(&package.worker_dir(root)?, model_id)?;
        if !dir.try_exists()? {
            return Ok(None);
        }
        check_path(&dir, true)?;
        let path = dir.join("resource.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        let record = Self::read_path(package, &path)?;
        if record.request.model_id != model_id {
            return Err(NativeHttpsError::Integrity);
        }
        Ok(Some(record))
    }

    pub fn read(
        root: &Path,
        package_id: &str,
        model_id: &str,
    ) -> Result<Option<Self>, NativeHttpsError> {
        let Some(package) = store::active_package(root, package_id)? else {
            return Ok(None);
        };
        Self::read_for_package(root, &package, model_id)
    }

    fn read_path(package: &WorkerPackage, path: &Path) -> Result<Self, NativeHttpsError> {
        check_path(path, false)?;
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take((MAX_RECORD_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(NativeHttpsError::TooLarge);
        }
        let record: ResourceRecord = serde_json::from_slice(&bytes)?;
        let request = WorkerModelRequest {
            package_id: package.package_id.clone(),
            archive_sha256: package.archive.sha256.clone(),
            model_id: record.model_id,
            local_artifacts: record
                .local_artifacts
                .into_iter()
                .map(|(key, file)| {
                    (
                        key,
                        LocalWorkerArtifact {
                            file,
                            source: None,
                            retained: false,
                        },
                    )
                })
                .collect(),
            tensorrt: None,
        };
        Ok(Self {
            package: package.clone(),
            request,
            service: record.service,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AppSettings, SpeechModelReference};

    #[test]
    fn selection_is_scoped_to_worker_and_model() {
        let resource = InstalledServiceWorker {
            model_id: "same".into(),
            package_id: "whisper".into(),
            service: AiService::Asr,
            weights_ready: true,
            selected: false,
            worker_ready: false,
            verification_error: None,
        };
        let mut settings = AppSettings::initial_profile();
        for (reference, expected) in [
            (SpeechModelReference::python("same"), false),
            (SpeechModelReference::rust("same", "gigaam-v3"), false),
            (SpeechModelReference::rust("same", "whisper"), true),
        ] {
            settings
                .speech
                .select_model(AiService::Asr, Some(reference))
                .unwrap();
            assert_eq!(resource.is_selected(&settings), expected);
        }
    }

    #[tokio::test]
    async fn two_models_share_one_worker_and_have_independent_resource_records() {
        let temp = DownloadStage::new(&std::env::temp_dir(), "worker-resource").unwrap();
        let root = &temp.package;
        let package = super::super::native_worker_package::bundled_index()
            .unwrap()
            .into_iter()
            .find(|p| p.package_id == "silero-tts")
            .unwrap();
        let dir = package.worker_dir(root).unwrap();
        fs::create_dir_all(&dir).unwrap();
        store::write_descriptor(&dir, &package).unwrap();
        for id in ["v3_en", "v5_ru"] {
            let resource = InstalledWorkerResource::new(
                package.clone(),
                WorkerModelRequest {
                    package_id: package.package_id.clone(),
                    archive_sha256: package.archive.sha256.clone(),
                    model_id: id.into(),
                    local_artifacts: Default::default(),
                    tensorrt: None,
                },
                Some("tts"),
            );
            let plan = || WorkerWeightsPlan {
                model_id: id.into(),
                source_revision: package.source_revision.clone(),
                launch_arguments: Vec::new(),
                downloads: Vec::new(),
            };
            let stop = CancellationToken::new();
            let (events, _) = tokio::sync::mpsc::unbounded_channel();
            let cancelled = CancellationToken::new();
            cancelled.cancel();
            assert!(
                resource
                    .install(root, plan(), &BTreeMap::new(), &cancelled, &events)
                    .await
                    .is_err()
            );
            assert!(!store::model_directory(&dir, id).unwrap().exists());
            assert!(
                !resource
                    .install(root, plan(), &BTreeMap::new(), &stop, &events)
                    .await
                    .unwrap()
                    .reused_package
            );
            assert!(
                resource
                    .install(root, plan(), &BTreeMap::new(), &stop, &events)
                    .await
                    .unwrap()
                    .reused_package
            );
            let record = InstalledWorkerResource::read(root, &package.package_id, id)
                .unwrap()
                .unwrap();
            assert_eq!(record.request.model_id, id);
            let json = fs::read_to_string(
                store::model_directory(&dir, id)
                    .unwrap()
                    .join("resource.json"),
            )
            .unwrap();
            assert!(!json.contains("archive_sha256") && !json.contains("package_id"));
        }
        assert_eq!(store::active_packages(root).unwrap(), vec![package.clone()]);
        assert_eq!(
            InstalledWorkerResource::services_for_package(root, &package)
                .unwrap()
                .len(),
            2
        );
    }
}

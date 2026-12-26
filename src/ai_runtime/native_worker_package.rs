//! Installable worker distributions from the fixed Vendor-for-burn Windows release.

use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::{
    download_sources::GithubReleaseSource,
    settings::{WorkerExecutionPreference, WorkerGpuIdentity},
};

use super::{
    native_https::{
        DownloadSize, DownloadStage, NativeHttpsError, NativeHttpsPackageTransfer,
        NativeTransferPhase, NativeTransferProgress, ensure_not_cancelled,
    },
    native_model::{
        NativeBackend, NativeModelLaunch, NativeModelProcess, NativeModelSnapshot,
        VendorWorkerContract,
    },
    native_registry::{NativeFileRef, check_path, parse_sha256, safe_relative, verify_file},
    native_vendor_release::{
        archive_member, bounded_archive_member, get_document, redirects, supported, version_key,
    },
    native_worker_runtime,
    native_worker_weights::{
        ModelArtifact, PublishedModelPlans, WorkerModelRequest, WorkerWeightsPlan,
    },
    system_hardware::{PciAddress, SystemHardware},
};

const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 512 * 1024;
const INSTALLED_ARCHIVE: &str = "worker-package.zip";
const BUNDLED_INDEX: &[u8] =
    include_bytes!("../../resources/native-workers/staged-release-index.json");
#[cfg(test)]
include!(concat!(env!("OUT_DIR"), "/bundled-worker-metadata.rs"));

pub(super) fn bundled_index() -> Result<Vec<WorkerPackage>, NativeHttpsError> {
    let mut packages = parse_index(BUNDLED_INDEX)?;
    packages.retain(WorkerPackage::is_official);
    Ok(packages)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerPackage {
    pub package_id: String,
    pub package_version: String,
    pub source_revision: String,
    #[serde(flatten)]
    pub archive: NativeFileRef,
}

#[derive(Deserialize)]
struct Index {
    schema_version: u32,
    os: String,
    arch: String,
    packages: Vec<WorkerPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalRuntime {
    backends: Vec<NativeBackend>,
    backend_path: String,
    runtime_dll: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct BackendArguments {
    required: Vec<String>,
    optional: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct WorkerAdapter {
    pub luid: String,
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_memory_bytes: u64,
    pub cuda_ordinal: Option<i32>,
    pub cuda_compute_capability: Option<(i32, i32)>,
    pub pci_address: Option<String>,
    pub device_argument: Option<[String; 2]>,
    #[serde(skip)]
    pub(super) identity: Option<WorkerGpuIdentity>,
}

impl WorkerAdapter {
    pub fn selectable(&self) -> bool {
        self.identity.is_some() && self.device_argument.is_some()
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum DeviceSelector {
    Luid,
    Pci,
    CudaOrdinal,
}

impl DeviceSelector {
    fn argument(
        self,
        luid: &str,
        pci: Option<PciAddress>,
        cuda_ordinal: Option<i32>,
    ) -> Option<[String; 2]> {
        match self {
            Self::Luid => Some(["--gpu-id".into(), format!("luid:{luid}")]),
            Self::Pci => pci.map(|address| ["--gpu-id".into(), format!("pci:{address}")]),
            Self::CudaOrdinal => {
                cuda_ordinal.map(|index| ["--gpu-index".into(), index.to_string()])
            }
        }
    }
}

pub(super) fn resolve_device_arguments(
    package: &str,
    backend: NativeBackend,
    declared: &BTreeMap<String, BackendArguments>,
    gpu_luid: &str,
    hardware: &SystemHardware,
) -> Result<[String; 2], NativeHttpsError> {
    let mut adapters = backend_view(package, backend, declared, hardware)
        .adapters
        .into_iter()
        .filter(|adapter| adapter.luid == gpu_luid);
    let selected = adapters.next().ok_or(NativeHttpsError::Invalid(
        "GPU is not available for the selected backend",
    ))?;
    if adapters.next().is_some() {
        return Err(NativeHttpsError::Invalid("ambiguous physical GPU identity"));
    }
    selected.device_argument.ok_or(NativeHttpsError::Invalid(
        "worker cannot select this physical GPU on the chosen backend",
    ))
}

#[derive(Debug, Serialize)]
pub struct WorkerBackend {
    pub backend: NativeBackend,
    pub needs_cuda_runtime: bool,
    device_selector: Option<DeviceSelector>,
    gpu_default_supported: bool,
    pub adapters: Vec<WorkerAdapter>,
    pub hardware_errors: Vec<String>,
}

impl WorkerBackend {
    pub fn uses_gpu(&self) -> bool {
        self.gpu_default_supported
    }

    pub fn hardware_available(&self) -> bool {
        self.hardware_errors.is_empty() && (!self.uses_gpu() || !self.adapters.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerModel {
    pub model_id: String,
    pub display_name: Option<String>,
    pub service: Option<String>,
    #[serde(default, alias = "arguments")]
    launch_arguments: Vec<String>,
    #[serde(default)]
    pub artifact_arguments: Vec<String>,
    #[serde(default)]
    external_files: Vec<serde_json::Value>,
    weights: Option<serde_json::Value>,
    checkpoint: Option<serde_json::Value>,
}

impl WorkerModel {
    pub fn catalog_title(&self) -> String {
        if let Some(title) = &self.display_name {
            let name = title.split(" \u{b7} ").next().unwrap_or(title).trim();
            if !name.is_empty() && name != self.model_id {
                return name.to_owned();
            }
        }
        match self.model_id.as_str() {
            "f5_tts_ru" => "F5-TTS Russian".into(),
            "f5_tts_cross_lingual" => "F5-TTS Cross-Lingual".into(),
            "v3_en" => "Silero v3 English".into(),
            "v5_ru" => "Silero v5 Russian".into(),
            "fish_speech_1_5" => "Fish Speech 1.5".into(),
            "omnivoice" => "OmniVoice".into(),
            "whisper_large_v3" => "Whisper Large v3".into(),
            "whisper_large_v3_turbo" => "Whisper Large v3 Turbo".into(),
            "rvc_v2" => "RVC v2".into(),
            id => id
                .split('/')
                .next_back()
                .unwrap_or(id)
                .replace("gigaam_", "GigaAM ")
                .replace("qwen3_", "Qwen3 ")
                .replace("e2e", "E2E")
                .replace("rnnt", "RNNT")
                .replace("ctc", "CTC")
                .replace('_', " "),
        }
    }

    pub fn catalog_description(&self) -> &'static str {
        match self.model_id.as_str() {
            "f5_tts_ru" => "Синтез русской речи по короткому образцу голоса.",
            "f5_tts_cross_lingual" => "Синтез с сохранением тембра образца при смене языка.",
            "v3_en" => "Английская модель Silero со встроенными голосами.",
            "v5_ru" => "Русская модель Silero со встроенными голосами.",
            "whisper_large_v3_turbo" => "Ускоренная версия Whisper Large v3.",
            "whisper_large_v3" => "Полная версия многоязычной модели Whisper.",
            _ => "",
        }
    }

    pub fn catalog_language(&self) -> &'static str {
        match self.model_id.as_str() {
            "f5_tts_ru" | "v5_ru" => "RU",
            "v3_en" => "EN",
            "f5_tts_cross_lingual"
            | "omnivoice"
            | "whisper_large_v3"
            | "whisper_large_v3_turbo" => "MULTI",
            id if id.starts_with("gigaam_") => "RU",
            _ => "",
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ModelEntry {
    Model(WorkerModel),
    Diagnostic(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Variants {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct WorkerManifest {
    schema_version: u32,
    package_id: String,
    package_version: String,
    source_revision: String,
    os: String,
    arch: String,
    worker_protocol: u32,
    executable: NativeFileRef,
    #[serde(default)]
    backends: Vec<NativeBackend>,
    #[serde(alias = "execution_variant")]
    execution_variants: Option<Variants>,
    #[serde(default)]
    runtime_files: Vec<NativeFileRef>,
    native_runtime: Option<ExternalRuntime>,
    #[serde(default)]
    backend_arguments: BTreeMap<String, BackendArguments>,
    #[serde(default)]
    required_launch_arguments: Vec<String>,
    #[serde(default)]
    external_files: Vec<serde_json::Value>,
    #[serde(default)]
    models: Vec<ModelEntry>,
    install_plan: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerPurpose {
    Tts,
    Asr,
    Embedding,
    Reranker,
    Beats,
    VoiceConversion,
}

impl WorkerPurpose {
    pub fn from_declaration(package: &str, service: Option<&str>) -> Option<Self> {
        match (package, service) {
            ("f5-tts" | "fish-speech-1.5" | "omnivoice" | "silero-tts", Some("tts") | None) => {
                Some(Self::Tts)
            }
            ("gigaam-v3" | "whisper", Some("asr") | None) => Some(Self::Asr),
            ("semantic", Some("embedding")) => Some(Self::Embedding),
            ("semantic", Some("reranker")) => Some(Self::Reranker),
            ("beat-this", Some("beats") | None) => Some(Self::Beats),
            ("rvc-v2", Some("voice_conversion")) => Some(Self::VoiceConversion),
            _ => None,
        }
    }

    pub fn category(self) -> &'static str {
        match self {
            Self::Tts => "tts",
            Self::Asr => "asr",
            Self::Embedding | Self::Reranker => "rag",
            Self::Beats | Self::VoiceConversion => "else",
        }
    }

    pub fn service(self) -> Option<super::AiService> {
        use super::AiService;
        match self {
            Self::Tts => Some(AiService::Tts),
            Self::Asr => Some(AiService::Asr),
            Self::Embedding => Some(AiService::Embedding),
            Self::Reranker => Some(AiService::Reranker),
            Self::Beats => Some(AiService::Beats),
            Self::VoiceConversion => Some(AiService::VoiceConversion),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerMetadataOrigin {
    VerifiedArchive,
    #[cfg(test)]
    SuppliedManifest,
}

pub(super) struct PackageMetadata {
    manifest_path: &'static str,
    manifest_bytes: Vec<u8>,
    manifest: WorkerManifest,
    model_plan: Option<Vec<u8>>,
    origin: WorkerMetadataOrigin,
}

fn manifest_path(package: &WorkerPackage) -> &'static str {
    if package.package_id == "rvc-v2" {
        "worker-manifest.json"
    } else {
        "worker-package.json"
    }
}

async fn read_archive_metadata(
    archive: &Path,
    package: &WorkerPackage,
    stop: &CancellationToken,
) -> Result<PackageMetadata, NativeHttpsError> {
    let manifest_path = manifest_path(package);
    let manifest_bytes =
        bounded_archive_member(archive, manifest_path, MAX_METADATA_BYTES, stop).await?;
    let manifest = parse_manifest(&manifest_bytes, package)?;
    let model_plan = match &manifest.install_plan {
        Some(path) => Some(bounded_archive_member(archive, path, MAX_METADATA_BYTES, stop).await?),
        None => None,
    };
    Ok(PackageMetadata {
        manifest_path,
        manifest_bytes,
        manifest,
        model_plan,
        origin: WorkerMetadataOrigin::VerifiedArchive,
    })
}

async fn read_catalog_metadata(
    root: &Path,
    package: &WorkerPackage,
    stop: &CancellationToken,
) -> Result<PackageMetadata, NativeHttpsError> {
    if package.has_retained_archive(root) {
        let directory = package.installed_dir(root)?;
        let archive = directory.join(INSTALLED_ARCHIVE);
        let expected = NativeFileRef {
            path: INSTALLED_ARCHIVE.into(),
            ..package.archive.clone()
        };
        tokio::task::spawn_blocking(move || verify_file(&directory, &expected))
            .await
            .map_err(|_| NativeHttpsError::InstallerTask)??;
        return read_archive_metadata(&archive, package, stop).await;
    }
    Err(NativeHttpsError::Invalid(
        "Install the worker package before discovering its models",
    ))
}

#[cfg(test)]
pub(super) fn read_bundled_metadata(
    package: &WorkerPackage,
) -> Result<Option<PackageMetadata>, NativeHttpsError> {
    let directory = Path::new(&package.package_id).join(&package.archive.sha256);
    let bundled = |path: &str| {
        let key = directory.join(path);
        BUNDLED_WORKER_METADATA
            .iter()
            .find_map(|(name, bytes)| (Path::new(name) == key).then_some(*bytes))
    };
    let manifest_path = manifest_path(package);
    let Some(manifest_bytes) = bundled(manifest_path) else {
        return Ok(None);
    };
    let manifest = parse_manifest(manifest_bytes, package)?;
    let model_plan = manifest
        .install_plan
        .as_deref()
        .map(|path| {
            bundled(path)
                .map(<[u8]>::to_vec)
                .ok_or(NativeHttpsError::Invalid(
                    "bundled model install plan is missing",
                ))
        })
        .transpose()?;
    Ok(Some(PackageMetadata {
        manifest_path,
        manifest_bytes: manifest_bytes.to_vec(),
        manifest,
        model_plan,
        origin: WorkerMetadataOrigin::SuppliedManifest,
    }))
}

#[derive(Debug, Serialize)]
pub struct CatalogIssue {
    pub package: WorkerPackage,
    pub error: String,
}

#[derive(Debug, Default, Serialize)]
pub struct IndexedCatalog {
    pub updates: std::collections::BTreeSet<String>,
    pub voice_sets: Vec<super::voice_set::VoiceSetSummary>,
    pub available_voice_sets: Vec<super::voice_set::VoiceSetSummary>,
    pub voice_set_issues: Vec<String>,
    pub packages: Vec<WorkerPackagePlan>,
    pub discovered: Vec<WorkerPackage>,
    pub issues: Vec<CatalogIssue>,
    pub cuda_ready: bool,
    pub tensorrt_ready: bool,
}

impl WorkerPackage {
    pub(super) fn update_from<'a>(&self, releases: &'a [Self]) -> Option<&'a Self> {
        releases
            .iter()
            .filter(|candidate| self.can_update_to(candidate))
            .max_by_key(|candidate| candidate.release_version())
    }

    pub fn can_update_to(&self, candidate: &Self) -> bool {
        self.package_id == candidate.package_id
            && self.archive.sha256 != candidate.archive.sha256
            && version_key(&candidate.package_version) >= version_key(&self.package_version)
    }
}

#[derive(Debug, Serialize)]
pub struct WorkerPackagePlan {
    pub package: WorkerPackage,
    pub url: String,
    executable: NativeFileRef,
    bundled_runtime: Vec<NativeFileRef>,
    external_runtime: Option<ExternalRuntime>,
    backend_arguments: BTreeMap<String, BackendArguments>,
    required_launch_arguments: Vec<String>,
    external_files: Vec<serde_json::Value>,
    pub models: Vec<WorkerModel>,
    model_install_plan: Option<serde_json::Value>,
    pub backends: Vec<WorkerBackend>,
    pub inference_options: BTreeMap<String, crate::settings::WorkerInferenceOptions>,
    pub saved_execution: BTreeMap<String, SavedWorkerExecution>,
    pub rvc_enabled_models: std::collections::BTreeSet<String>,
    pub rvc_available: bool,
    pub service_installations: Vec<super::native_worker_installation::InstalledServiceWorker>,
    pub metadata_origin: WorkerMetadataOrigin,
    pub package_verified: bool,
    pub host_supported: bool,
    pub cuda_ready: bool,
    pub nvrtc_ready: bool,
    pub tensorrt: Option<super::native_worker_runtime::TensorRtRuntime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum WorkerBackendDependency {
    CudaRuntime,
    TensorRtRtx,
}

#[derive(Debug, Clone, Serialize)]
pub struct SavedWorkerExecution {
    pub backend: NativeBackend,
    pub gpu_luid: Option<String>,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexedModelReadiness {
    pub available: bool,
    pub package_installed: bool,
    pub weights_ready: bool,
    pub execution_configured: bool,
    pub execution_suggested: bool,
    pub dependencies_ready: bool,
    pub selectable: bool,
    pub selected: bool,
    pub worker_ready: bool,
    pub diagnostics: Vec<String>,
}

impl WorkerPackagePlan {
    fn supports_selection(service: Option<super::AiService>) -> bool {
        matches!(
            service,
            Some(
                super::AiService::Tts
                    | super::AiService::Asr
                    | super::AiService::Embedding
                    | super::AiService::Reranker
                    | super::AiService::VoiceConversion
            )
        )
    }

    pub fn default_download_model(&self) -> Option<&WorkerModel> {
        if self.package.package_id == "silero-tts" {
            self.models.iter().find(|model| model.model_id == "v5_ru")
        } else if let [model] = self.models.as_slice() {
            Some(model)
        } else {
            None
        }
    }

    pub fn initial_recipe_models(&self, requested: Option<&str>) -> Result<Vec<String>, String> {
        let model = match requested {
            Some(id) => {
                let model = self
                    .models
                    .iter()
                    .find(|model| model.model_id == id)
                    .ok_or("Selected model is not declared by this worker")?;
                if self.uses_local_artifacts(model) {
                    return Err("This worker release does not provide an automatic download for the selected model".into());
                }
                Some(model)
            }
            None if self.allows_recipe_model_selection() => self.default_download_model(),
            None => None,
        };
        Ok(model
            .filter(|model| {
                !self.uses_local_artifacts(model) && !self.readiness(model).weights_ready
            })
            .map(|model| model.model_id.clone())
            .into_iter()
            .collect())
    }

    pub fn allows_recipe_model_selection(&self) -> bool {
        self.package.package_id != "rvc-v2"
    }

    pub(super) fn required_recipe_model(&self) -> Result<Option<&WorkerModel>, String> {
        if self.allows_recipe_model_selection() {
            return Ok(None);
        }
        self.models
            .iter()
            .find(|model| {
                model.model_id == "rvc_v2"
                    && WorkerPurpose::from_declaration(
                        &self.package.package_id,
                        model.service.as_deref(),
                    ) == Some(WorkerPurpose::VoiceConversion)
            })
            .map(Some)
            .ok_or_else(|| "RVC engine model is absent from the worker package".into())
    }

    pub(super) fn resolved_recipe_models(
        &self,
        selected: &[String],
    ) -> Result<Vec<String>, String> {
        let mut models = selected.to_vec();
        if let Some(required) = self.required_recipe_model()?
            && !models.contains(&required.model_id)
        {
            models.push(required.model_id.clone());
        }
        Ok(models)
    }

    fn backend_candidates(&self) -> &'static [NativeBackend] {
        match self.package.package_id.as_str() {
            "silero-tts" => &[NativeBackend::Flex, NativeBackend::Cpu],
            "f5-tts" | "fish-speech-1.5" | "omnivoice" => {
                &[NativeBackend::Cuda, NativeBackend::Wgpu, NativeBackend::Trt]
            }
            _ => &[
                NativeBackend::Cuda,
                NativeBackend::Wgpu,
                NativeBackend::Trt,
                NativeBackend::Cpu,
                NativeBackend::Flex,
                NativeBackend::Onnx,
            ],
        }
    }

    pub fn preferred_backend(&self) -> Option<NativeBackend> {
        self.installation_backend()
            .or_else(|| self.backends.first().map(|backend| backend.backend))
    }

    pub(crate) fn profile_backend_ready(&self, backend: NativeBackend) -> (bool, bool) {
        let execution = self
            .execution_preference(backend, None)
            .map(|choice| self.resolve_execution(choice));
        self.execution_facts(execution.as_ref().ok())
    }

    pub fn installation_backend(&self) -> Option<NativeBackend> {
        let candidates = self.backend_candidates();
        candidates
            .iter()
            .copied()
            .find(|backend| self.profile_backend_ready(*backend) == (true, true))
            .or_else(|| {
                candidates
                    .iter()
                    .copied()
                    .find(|backend| self.execution_preference(*backend, None).is_ok())
            })
    }

    pub(crate) fn suggested_speech_execution(
        &self,
    ) -> Option<(WorkerExecutionPreference, SavedWorkerExecution)> {
        let backend = self.preferred_backend()?;
        let choice = WorkerExecutionPreference {
            backend,
            gpu: self
                .backends
                .iter()
                .find(|item| item.backend == backend)?
                .adapters
                .iter()
                .find(|adapter| adapter.selectable())
                .and_then(|adapter| adapter.identity),
        };
        let execution = self.resolve_execution(choice);
        (self.execution_facts(Some(&execution)) == (true, true)).then_some((choice, execution))
    }

    pub fn missing_backend_dependency(
        &self,
        backend: &WorkerBackend,
    ) -> Option<WorkerBackendDependency> {
        self.backend_dependencies(backend)
            .into_iter()
            .find_map(|(dependency, ready)| (!ready).then_some(dependency))
    }

    pub fn backend_dependencies(
        &self,
        backend: &WorkerBackend,
    ) -> Vec<(WorkerBackendDependency, bool)> {
        let mut dependencies = Vec::new();
        if backend.backend == NativeBackend::Trt {
            dependencies.push((
                WorkerBackendDependency::TensorRtRtx,
                self.tensorrt.is_some(),
            ));
        }
        if backend.needs_cuda_runtime {
            let ready = if backend.backend == NativeBackend::Cuda {
                self.cuda_ready
            } else {
                self.nvrtc_ready
            };
            dependencies.push((WorkerBackendDependency::CudaRuntime, ready));
        }
        dependencies
    }

    pub(super) fn execution_facts(&self, choice: Option<&SavedWorkerExecution>) -> (bool, bool) {
        let backend = choice.and_then(|choice| {
            self.backends
                .iter()
                .find(|backend| backend.backend == choice.backend)
        });
        let execution_configured = self.host_supported
            && choice.is_some_and(|choice| choice.available)
            && backend.is_some_and(|backend| backend.hardware_errors.is_empty());
        let dependencies_ready =
            backend.is_some_and(|backend| self.missing_backend_dependency(backend).is_none());
        (execution_configured, dependencies_ready)
    }

    pub fn receipt_readiness(
        &self,
        model: &WorkerModel,
        receipt: &super::native_worker_installation::InstalledServiceWorker,
    ) -> IndexedModelReadiness {
        self.readiness_for(model, Some(receipt))
    }

    pub fn readiness(&self, model: &WorkerModel) -> IndexedModelReadiness {
        self.readiness_for(model, None)
    }

    fn readiness_for(
        &self,
        model: &WorkerModel,
        exact: Option<&super::native_worker_installation::InstalledServiceWorker>,
    ) -> IndexedModelReadiness {
        let purpose =
            WorkerPurpose::from_declaration(&self.package.package_id, model.service.as_deref());
        let service = purpose.and_then(WorkerPurpose::service);
        let receipts = self.service_installations.iter().filter(|receipt| {
            receipt.package_id == self.package.package_id
                && receipt.model_id == model.model_id
                && Some(receipt.service) == service
                && exact.is_none_or(|exact| {
                    exact.package_id == receipt.package_id
                        && exact.service == receipt.service
                        && exact.model_id == receipt.model_id
                })
        });
        let weights_ready = receipts.clone().any(|receipt| receipt.weights_ready);
        let selected = receipts.clone().any(|receipt| receipt.selected);
        let worker_ready = receipts.clone().any(|receipt| receipt.worker_ready);
        let configured = self.saved_execution.get(&model.model_id);
        let suggested = (configured.is_none()
            && matches!(
                service,
                Some(
                    super::AiService::Tts
                        | super::AiService::Asr
                        | super::AiService::VoiceConversion
                )
            ))
        .then(|| self.suggested_speech_execution())
        .flatten();
        let (execution_configured, saved_dependencies_ready) = self.execution_facts(configured);
        let execution_suggested = suggested.is_some();
        let dependencies_ready = saved_dependencies_ready || execution_suggested;
        let available = purpose.is_some();
        let package_installed = self.package_verified;
        let supported = Self::supports_selection(service);
        let selectable = supported
            && package_installed
            && weights_ready
            && (execution_configured || execution_suggested)
            && dependencies_ready;
        let mut diagnostics = Vec::new();
        if !available {
            diagnostics.push("Unknown model purpose".into());
        }
        if !package_installed {
            diagnostics.push("Worker package is not verified".into());
        }
        if !weights_ready {
            diagnostics.push("No verified installed resource for this service".into());
        }
        if !self.host_supported {
            diagnostics
                .push("Published worker package targets Windows x86_64, not this host".into());
        } else if !execution_configured && !execution_suggested {
            diagnostics.push("Saved backend or physical GPU is unavailable".into());
        }
        if !saved_dependencies_ready && !execution_suggested {
            diagnostics.push("Selected backend dependencies are unavailable".into());
        }
        if !supported {
            diagnostics.push("No selectable production service adapter".into());
        }
        if selected
            && !worker_ready
            && matches!(
                service,
                Some(super::AiService::Embedding | super::AiService::Reranker)
            )
        {
            diagnostics.push("Selected semantic worker is not ready; retry selection".into());
        }
        for receipt in receipts {
            if let Some(error) = &receipt.verification_error {
                diagnostics.push(format!("{}: {error}", receipt.model_id));
            }
        }
        IndexedModelReadiness {
            available,
            package_installed,
            weights_ready,
            execution_configured,
            execution_suggested,
            dependencies_ready,
            selectable,
            selected,
            worker_ready,
            diagnostics,
        }
    }

    pub(super) fn execution_preference(
        &self,
        backend: NativeBackend,
        gpu_luid: Option<&str>,
    ) -> Result<WorkerExecutionPreference, String> {
        let backend_plan = self
            .backends
            .iter()
            .find(|item| item.backend == backend)
            .ok_or("Worker backend is not listed in the approved package")?;
        if !backend_plan.uses_gpu() && gpu_luid.is_some() {
            return Err("CPU execution does not accept a GPU selection".into());
        }
        let gpu = gpu_luid
            .map(|luid| {
                let mut matches = backend_plan
                    .adapters
                    .iter()
                    .filter(|adapter| adapter.luid == luid);
                let adapter = matches
                    .next()
                    .ok_or("Selected GPU is unavailable for this backend")?;
                if matches.next().is_some() || !adapter.selectable() {
                    return Err("Worker cannot select this physical GPU on the chosen backend");
                }
                adapter
                    .identity
                    .ok_or("Selected GPU has no persistent physical identifier")
            })
            .transpose()?;
        let gpu = gpu.or_else(|| {
            backend_plan
                .adapters
                .iter()
                .find(|adapter| adapter.selectable())
                .and_then(|adapter| adapter.identity)
        });
        let preference = WorkerExecutionPreference { backend, gpu };
        if !self.host_supported || !self.resolve_execution(preference).available {
            return Err("Worker execution is unavailable on this host".into());
        }
        Ok(preference)
    }

    pub(super) fn resolve_execution(
        &self,
        choice: WorkerExecutionPreference,
    ) -> SavedWorkerExecution {
        let backend = self
            .backends
            .iter()
            .find(|backend| backend.backend == choice.backend);
        let gpu_luid = choice.gpu.and_then(|gpu| {
            let mut matching = backend?.adapters.iter().filter(|adapter| {
                adapter.identity == Some(gpu) && adapter.device_argument.is_some()
            });
            let adapter = matching.next()?;
            matching.next().is_none().then(|| adapter.luid.clone())
        });
        SavedWorkerExecution {
            backend: choice.backend,
            available: backend.is_some_and(|backend| {
                backend.hardware_available() && (choice.gpu.is_none() || gpu_luid.is_some())
            }),
            gpu_luid,
        }
    }

    pub fn uses_local_artifacts(&self, model: &WorkerModel) -> bool {
        self.package.package_id != "rvc-v2"
            && self.model_install_plan.is_none()
            && model.weights.is_none()
            && model.checkpoint.is_none()
    }

    pub fn optional_artifacts(&self) -> &'static [&'static str] {
        optional_artifacts(&self.package.package_id)
    }
}

fn optional_artifacts(package: &str) -> &'static [&'static str] {
    match package {
        "gigaam-v3" => &["--config"],
        _ => &[],
    }
}

#[allow(dead_code)]
pub(super) async fn list(
    source: &GithubReleaseSource,
    stop: &CancellationToken,
) -> Result<Vec<WorkerPackage>, NativeHttpsError> {
    if !supported() {
        return Ok(Vec::new());
    }
    let client = Client::builder()
        .redirect(redirects(&source.repository, true))
        .timeout(Duration::from_secs(15))
        .build()?;
    let url = source.asset_url("staged-release-index.json");
    let (_, bytes) = tokio::select! {
        _ = stop.cancelled() => return Err(NativeHttpsError::Canceled),
        result = get_document(&client, &url, MAX_METADATA_BYTES as usize) => result?,
    };
    let mut packages = parse_index(&bytes)?;
    packages.retain(WorkerPackage::is_official);
    Ok(packages)
}

fn parse_index(bytes: &[u8]) -> Result<Vec<WorkerPackage>, NativeHttpsError> {
    let index: Index = serde_json::from_slice(bytes)?;
    if index.schema_version != 2
        || index.os != "windows"
        || index.arch != "x86_64"
        || index.packages.is_empty()
        || index.packages.len() > 128
    {
        return Err(NativeHttpsError::Invalid(
            "unexpected Vendor worker release index",
        ));
    }
    let mut ids = HashSet::new();
    for entry in &index.packages {
        entry.validate()?;
        if !ids.insert(&entry.package_id) {
            return Err(NativeHttpsError::Invalid("duplicate worker package"));
        }
    }
    Ok(index.packages)
}

impl WorkerPackage {
    pub fn release_version(&self) -> Option<[u32; 3]> {
        version_key(&self.package_version)
    }

    pub(super) fn is_official(&self) -> bool {
        [None, Some("embedding"), Some("voice_conversion")]
            .into_iter()
            .any(|service| WorkerPurpose::from_declaration(&self.package_id, service).is_some())
    }

    pub(super) fn validate(&self) -> Result<(), NativeHttpsError> {
        let stem = format!("{}_v{}_win_x86_64", self.package_id, self.package_version);
        let digest = &self.archive.sha256;
        parse_sha256(digest)?;
        let valid_name = self.archive.path == format!("{stem}.zip")
            || self.archive.path == format!("{stem}-{}.zip", &digest[..12]);
        if !safe_relative(&self.package_id)
            || self.package_id.contains('/')
            || self.package_id.ends_with('.')
            || !digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || version_key(&self.package_version).is_none()
            || !valid_commit(&self.source_revision)
            || !valid_name
            || !(1..=MAX_PACKAGE_BYTES).contains(&self.archive.size_bytes)
        {
            return Err(NativeHttpsError::Invalid("invalid worker package"));
        }
        Ok(())
    }

    pub(super) fn worker_dir(&self, root: &Path) -> Result<PathBuf, NativeHttpsError> {
        super::native_worker_store::directory(root, self)
    }

    pub(super) fn installed_dir(&self, root: &Path) -> Result<PathBuf, NativeHttpsError> {
        Ok(self.worker_dir(root)?.join("runtime"))
    }

    pub(super) fn is_active(&self, root: &Path) -> bool {
        super::native_worker_store::is_active(root, self).unwrap_or(false)
    }

    pub(super) fn has_retained_archive(&self, root: &Path) -> bool {
        super::native_worker_store::installed(root, self).unwrap_or(false)
            && self
                .installed_dir(root)
                .is_ok_and(|dir| check_path(&dir.join(INSTALLED_ARCHIVE), false).is_ok())
    }
}

fn valid_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_manifest(
    bytes: &[u8],
    package: &WorkerPackage,
) -> Result<WorkerManifest, NativeHttpsError> {
    let manifest: WorkerManifest = serde_json::from_slice(bytes)?;
    if manifest.schema_version != 1
        || manifest.worker_protocol != 1
        || manifest.package_id != package.package_id
        || manifest.package_version != package.package_version
        || manifest.source_revision != package.source_revision
        || manifest.os != "windows"
        || manifest.arch != "x86_64"
        || !manifest.executable.path.ends_with(".exe")
        || manifest.runtime_files.len() > 128
        || manifest.models.len() > 256
    {
        return Err(NativeHttpsError::Invalid(
            "worker manifest does not match the release index",
        ));
    }
    let mut paths = HashSet::new();
    for file in std::iter::once(&manifest.executable).chain(&manifest.runtime_files) {
        if !safe_relative(&file.path)
            || file.path.split('/').any(|part| part.ends_with('.'))
            || file.size_bytes == 0
            || file.size_bytes > MAX_PACKAGE_BYTES
            || !paths.insert(file.path.to_ascii_lowercase())
        {
            return Err(NativeHttpsError::Invalid("unsafe bundled worker file"));
        }
        parse_sha256(&file.sha256)?;
    }
    if let Some(plan) = &manifest.install_plan
        && (!safe_relative(plan)
            || !plan.ends_with(".json")
            || paths.contains(&plan.to_ascii_lowercase()))
    {
        return Err(NativeHttpsError::Invalid(
            "unsafe worker model install plan path",
        ));
    }
    Ok(manifest)
}

fn package_backends(manifest: &WorkerManifest) -> Result<Vec<NativeBackend>, NativeHttpsError> {
    if !manifest.backends.is_empty() {
        let mut unique = HashSet::new();
        if manifest
            .backends
            .iter()
            .any(|backend| !unique.insert(backend.as_str()))
        {
            return Err(NativeHttpsError::Invalid("duplicate worker backend"));
        }
        return Ok(manifest.backends.clone());
    }
    let variants = match &manifest.execution_variants {
        Some(Variants::One(v)) => std::slice::from_ref(v),
        Some(Variants::Many(v)) => v.as_slice(),
        None => &[],
    };
    let mut backends = Vec::new();
    for variant in variants {
        let backend = match variant.as_str() {
            "burn_flex_cpu_fp32" | "candle_cpu_fp32" => NativeBackend::Cpu,
            "burn_cubecl_cuda_fp32" => NativeBackend::Cuda,
            "burn_cubecl_wgpu_fp32" => NativeBackend::Wgpu,
            _ => {
                return Err(NativeHttpsError::Invalid(
                    "unknown compiled worker execution variant",
                ));
            }
        };
        if !backends.contains(&backend) {
            backends.push(backend);
        }
    }
    if backends.is_empty() {
        return Err(NativeHttpsError::Invalid(
            "worker package has no execution variants",
        ));
    }
    Ok(backends)
}

fn backend_view(
    package: &str,
    backend: NativeBackend,
    declared: &BTreeMap<String, BackendArguments>,
    hardware: &SystemHardware,
) -> WorkerBackend {
    let gpu_default_supported = matches!(
        backend,
        NativeBackend::Cuda | NativeBackend::Wgpu | NativeBackend::Trt
    );
    let device_selector = if !gpu_default_supported {
        None
    } else if declared.get(backend.as_str()).is_some_and(|arguments| {
        arguments
            .required
            .iter()
            .chain(&arguments.optional)
            .any(|flag| flag == "--gpu-id")
    }) {
        Some(DeviceSelector::Pci)
    } else {
        // RVC's published manifest omits its optional arguments. Previously
        // installed F5 and Fish archives also retain their original selectors.
        match (package, backend) {
            ("rvc-v2", NativeBackend::Cuda | NativeBackend::Wgpu)
            | ("f5-tts", NativeBackend::Wgpu) => Some(DeviceSelector::Pci),
            ("f5-tts", NativeBackend::Cuda) => Some(DeviceSelector::Luid),
            ("fish-speech-1.5", NativeBackend::Cuda | NativeBackend::Trt) => {
                Some(DeviceSelector::CudaOrdinal)
            }
            _ => None,
        }
    };
    let mut adapters: Vec<WorkerAdapter> = hardware
        .adapters
        .iter()
        .filter(|adapter| match backend {
            NativeBackend::Cuda => adapter.cuda.is_some(),
            NativeBackend::Trt => {
                adapter.vendor_id == 0x10de
                    && adapter.cuda.as_ref().is_some_and(|cuda| {
                        (cuda.major, cuda.minor) >= (8, 6)
                            && (device_selector.is_some() || cuda.ordinal == 0)
                    })
            }
            NativeBackend::Wgpu => true,
            _ => false,
        })
        .map(|adapter| {
            let luid: String = adapter
                .luid
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let cuda_ordinal = adapter.cuda.as_ref().map(|cuda| cuda.ordinal);
            let pci = adapter.pci_address.filter(|address| {
                hardware
                    .adapters
                    .iter()
                    .filter(|other| other.pci_address.as_ref() == Some(address))
                    .count()
                    == 1
            });
            let device_argument =
                device_selector.and_then(|selector| selector.argument(&luid, pci, cuda_ordinal));
            WorkerAdapter {
                luid,
                name: adapter.name.clone(),
                vendor_id: adapter.vendor_id,
                dedicated_memory_bytes: adapter.dedicated_memory_bytes,
                cuda_ordinal,
                cuda_compute_capability: adapter.cuda.as_ref().map(|cuda| (cuda.major, cuda.minor)),
                pci_address: adapter.pci_address.map(|address| address.to_string()),
                device_argument,
                identity: pci.map(|pci_address| WorkerGpuIdentity {
                    pci_address,
                    vendor_id: adapter.vendor_id,
                    device_id: adapter.device_id,
                }),
            }
        })
        .collect();
    adapters.sort_by_key(|adapter| {
        let sm = if matches!(backend, NativeBackend::Cuda | NativeBackend::Trt) {
            adapter.cuda_compute_capability.unwrap_or_default()
        } else {
            (0, 0)
        };
        std::cmp::Reverse((adapter.selectable(), sm, adapter.dedicated_memory_bytes))
    });
    WorkerBackend {
        needs_cuda_runtime: needs_cuda_runtime(package, backend),
        backend,
        device_selector,
        gpu_default_supported,
        adapters,
        hardware_errors: if gpu_default_supported {
            hardware.errors.clone()
        } else {
            Vec::new()
        },
    }
}

fn needs_cuda_runtime(package: &str, backend: NativeBackend) -> bool {
    backend == NativeBackend::Cuda
        || (package == "fish-speech-1.5" && backend == NativeBackend::Trt)
}

struct PreparedPackage {
    stage: DownloadStage,
    archive: PathBuf,
    manifest_path: &'static str,
    manifest_bytes: Vec<u8>,
    manifest: WorkerManifest,
    model_plan: Option<Vec<u8>>,
}

#[derive(Deserialize)]
struct BeatWeights {
    role: String,
    argument: String,
    url: String,
    file: NativeFileRef,
}

#[derive(Deserialize)]
struct SileroCheckpoint {
    url: String,
    size_bytes: u64,
    sha256: String,
}

pub(super) struct IndexedWorkerModel {
    pub(super) package: WorkerPackage,
    pub(super) weights: WorkerWeightsPlan,
    pub(super) backends: Vec<NativeBackend>,
    pub(super) executable: NativeFileRef,
    pub(super) installed_package: PathBuf,
    pub(super) storage: PathBuf,
    pub(super) bundled_runtime: Vec<NativeFileRef>,
    pub(super) service: Option<String>,
    backend_arguments: BTreeMap<String, BackendArguments>,
}

impl IndexedWorkerModel {
    pub(super) fn content_digest(&self) -> Result<[u8; 32], NativeHttpsError> {
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(&parse_sha256(&self.package.archive.sha256)?);
        digest.update(&self.weights.digest()?);
        Ok(digest.finish().as_ref().try_into().expect("SHA-256 length"))
    }

    pub(super) fn verify_package(&self) -> Result<(), NativeHttpsError> {
        check_path(&self.installed_package, true)?;
        for file in std::iter::once(&self.executable).chain(&self.bundled_runtime) {
            verify_file(&self.installed_package, file)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WorkerProbe {
    Beats {
        wav_path: PathBuf,
    },
    Silero {
        text: String,
        speaker: String,
    },
    FishTensorRtPrecompile {
        text: String,
        wav_path: PathBuf,
        reference_text: String,
        max_new_tokens: u32,
    },
}

struct InputSnapshot(PathBuf);

impl Drop for InputSnapshot {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::debug!(%error, "cannot remove native worker input snapshot");
        }
    }
}

pub(super) struct IndexedWorkerSession {
    process: NativeModelProcess,
    directories: DownloadStage,
    package_id: String,
}

impl IndexedWorkerSession {
    #[cfg(all(test, unix))]
    pub(super) fn fixture(process: NativeModelProcess, directories: DownloadStage) -> Self {
        Self {
            process,
            directories,
            package_id: "rvc-v2".into(),
        }
    }

    pub(super) fn belongs_to(&self, package_id: &str) -> bool {
        self.package_id == package_id
    }

    pub(super) fn asr_capabilities(&self) -> Option<super::speech::AsrCapabilities> {
        self.process.asr_capabilities()
    }

    pub(super) async fn invalidate_asr_stream(&mut self) {
        self.process
            .invalidate(super::native_model::NativeFailure::Protocol)
            .await;
    }

    pub(super) async fn asr_stream_command(
        &mut self,
        command: &'static str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, super::native_model::NativeModelError> {
        self.process.asr_stream_command(command, payload).await
    }

    pub(super) async fn asr_stream_packet(
        &mut self,
        mut payload: serde_json::Value,
        pcm: &[i16],
    ) -> Result<serde_json::Value, super::native_model::NativeModelError> {
        let limit = self
            .process
            .asr_capabilities()
            .and_then(|caps| caps.streaming)
            .ok_or(super::native_model::NativeModelError::Phase)?
            .max_packet_samples;
        if pcm.is_empty() || pcm.len() > limit {
            return Err(super::native_model::NativeModelError::Protocol);
        }
        if self.process.uses_inline_asr_pcm() {
            let bytes: Vec<u8> = pcm.iter().flat_map(|sample| sample.to_le_bytes()).collect();
            payload["input"] =
                json!({"sample_count": pcm.len(), "pcm_i16le_base64": STANDARD.encode(bytes)});
            return self.asr_stream_command("stream_push", payload).await;
        }
        let bytes = pcm
            .iter()
            .flat_map(|sample| (f32::from(*sample) / 32768.0).to_le_bytes())
            .collect::<Vec<_>>();
        let name = format!("{}.f32", uuid::Uuid::new_v4());
        let snapshot = InputSnapshot(self.directories.package.join(&name));
        std::fs::write(&snapshot.0, &bytes)?;
        let sha256 = ring::digest::digest(&ring::digest::SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        payload["input"] =
            serde_json::json!({"file_name":name,"size_bytes":bytes.len(),"sha256":sha256});
        self.asr_stream_command("stream_push", payload).await
    }

    pub(super) fn snapshot(&self) -> NativeModelSnapshot {
        self.process.snapshot()
    }

    pub(super) async fn silero_source_speaker(
        &mut self,
        preferred: &str,
    ) -> Result<(String, u32), String> {
        self.process
            .silero_source_speaker(preferred)
            .await
            .map_err(|error| error.to_string())
    }

    pub(super) async fn abort(self) -> Result<(), String> {
        self.process
            .terminate()
            .await
            .map_err(|error| error.to_string())
    }

    pub(super) async fn set_rvc_voice(
        &mut self,
        voice: &super::voice_set::ResolvedRvcVoice,
    ) -> Result<(), String> {
        self.process
            .set_rvc_voice(&voice.checkpoint(), voice.index().as_deref())
            .await
            .map_err(|error| error.to_string())
    }

    pub(super) fn poll_liveness(&mut self) -> NativeModelSnapshot {
        self.process.poll_liveness()
    }

    pub(super) async fn probe(&mut self, probe: WorkerProbe) -> Result<Value, String> {
        match (self.process.vendor_contract(), probe) {
            (Some(VendorWorkerContract::Beats), WorkerProbe::Beats { wav_path }) => {
                const MAX_WAV_BYTES: usize = 1024 * 1024;
                check_path(&wav_path, false).map_err(|error| error.to_string())?;
                let input = tokio::fs::File::open(wav_path)
                    .await
                    .map_err(|error| error.to_string())?;
                let mut wav = Vec::new();
                input
                    .take(MAX_WAV_BYTES as u64 + 1)
                    .read_to_end(&mut wav)
                    .await
                    .map_err(|error| error.to_string())?;
                if wav.len() > MAX_WAV_BYTES {
                    return Err("Beat probe WAV exceeds 1 MiB".into());
                }
                crate::audio::wave::mono_pcm16(&wav, 16_000)?;
                self.infer_wav(json!({"beats_version":1,"kind":"beats"}), "input", &wav)
                    .await
            }
            (Some(VendorWorkerContract::Silero), WorkerProbe::Silero { text, speaker }) => {
                if text.trim().is_empty()
                    || text.len() > 4096
                    || text.contains('\0')
                    || speaker.is_empty()
                    || speaker.len() > 128
                    || speaker.contains('\0')
                {
                    return Err("Invalid text or speaker for Silero probe".into());
                }
                let response = self
                    .infer(json!({
                        "silero_version":1,"input":{"kind":"text","text":text},
                        "speaker":speaker,"sample_rate":8000
                    }))
                    .await?;
                let wav = self.read_output(&response["audio"])?;
                let samples = crate::audio::wave::mono_pcm16(&wav, 8_000)?
                    .as_chunks::<2>()
                    .0;
                let peak = samples
                    .iter()
                    .map(|sample| i16::from_le_bytes(*sample).unsigned_abs())
                    .max();
                Ok(
                    json!({"kind":"silero","sample_rate_hz":8000,"sample_count":samples.len(),"peak_pcm16":peak}),
                )
            }
            (
                Some(VendorWorkerContract::FishSpeech),
                WorkerProbe::FishTensorRtPrecompile {
                    text,
                    wav_path,
                    reference_text,
                    max_new_tokens,
                },
            ) => {
                if !(1..=2048).contains(&max_new_tokens)
                    || [&text, &reference_text].iter().any(|value| {
                        value.trim().is_empty() || value.len() > 4096 || value.contains('\0')
                    })
                {
                    return Err(
                        "Invalid prompt, reference transcript or token limit for Fish Speech"
                            .into(),
                    );
                }
                check_path(&wav_path, false).map_err(|error| error.to_string())?;
                let mut wav = Vec::new();
                let reference_limit = super::voice_set::MAX_REFERENCE;
                tokio::fs::File::open(wav_path)
                    .await
                    .map_err(|error| error.to_string())?
                    .take(reference_limit + 1)
                    .read_to_end(&mut wav)
                    .await
                    .map_err(|error| error.to_string())?;
                if wav.len() as u64 > reference_limit {
                    return Err("Fish Speech reference WAV exceeds 8 MiB".into());
                }
                self.request_wav(json!({
                    "tts_version":1,"text":text,"reference_text":reference_text,"max_new_tokens":max_new_tokens
                }), "reference", &wav, true).await
            }
            _ => Err("Probe does not match the active indexed worker contract".into()),
        }
    }

    pub(super) async fn infer(
        &mut self,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.process
            .infer(payload)
            .await
            .map_err(|error| error.to_string())
    }

    fn write_input(&self, wav: &[u8]) -> Result<(NativeFileRef, InputSnapshot), String> {
        let file_name = format!("{}.wav", uuid::Uuid::new_v4());
        let snapshot = InputSnapshot(self.directories.package.join(&file_name));
        std::fs::write(&snapshot.0, wav).map_err(|error| error.to_string())?;
        let sha256: String = ring::digest::digest(&ring::digest::SHA256, wav)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok((
            NativeFileRef {
                path: file_name,
                size_bytes: wav.len() as u64,
                sha256,
            },
            snapshot,
        ))
    }

    pub(super) async fn infer_wav(
        &mut self,
        payload: serde_json::Value,
        field: &str,
        wav: &[u8],
    ) -> Result<serde_json::Value, String> {
        self.request_wav(payload, field, wav, false).await
    }

    async fn request_wav(
        &mut self,
        mut payload: serde_json::Value,
        field: &str,
        wav: &[u8],
        precompile: bool,
    ) -> Result<serde_json::Value, String> {
        let (file, _snapshot) = self.write_input(wav)?;
        payload[field] = serde_json::json!({"file_name":file.path,"size_bytes":file.size_bytes,"sha256":file.sha256});
        if precompile {
            self.process
                .precompile(payload)
                .await
                .map_err(|error| error.to_string())
        } else {
            self.infer(payload).await
        }
    }

    pub(super) fn read_output(&self, audio: &serde_json::Value) -> Result<Vec<u8>, String> {
        let file = NativeFileRef {
            path: audio["file_name"]
                .as_str()
                .ok_or("No WAV file name")?
                .into(),
            size_bytes: audio["size_bytes"].as_u64().ok_or("No WAV file size")?,
            sha256: audio["sha256"]
                .as_str()
                .ok_or("No WAV file checksum")?
                .into(),
        };
        if !(44..=8 * 1024 * 1024).contains(&file.size_bytes) || file.path.contains(['/', '\\']) {
            return Err("Invalid native worker WAV output".into());
        }
        verify_file(&self.directories.runtime, &file).map_err(|error| error.to_string())?;
        let path = self.directories.runtime.join(&file.path);
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        let _ = std::fs::remove_file(path);
        Ok(bytes)
    }

    pub(super) async fn stop(self) -> Result<(), super::native_model::NativeModelError> {
        self.process.shutdown().await
    }
}

fn fish_tensorrt_cache(worker_directory: &Path) -> Result<PathBuf, String> {
    check_path(worker_directory, true).map_err(|error| error.to_string())?;
    let cache = worker_directory.join("tensorrt-cache");
    if let Err(error) = crate::portable::create_private_directory(&cache)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.to_string());
    }
    check_path(&cache, true).map_err(|error| error.to_string())?;
    Ok(cache)
}

pub(super) async fn launch_model(
    model: IndexedWorkerModel,
    request: &WorkerModelRequest,
    backend: NativeBackend,
    gpu_luid: Option<&str>,
    runtime_root: &Path,
    session_root: &Path,
    initial_rvc_voice: Option<&super::voice_set::ResolvedRvcVoice>,
) -> Result<(IndexedWorkerSession, NativeModelSnapshot), String> {
    let package = request.package_id.as_str();
    if (package == "rvc-v2") != initial_rvc_voice.is_some() {
        return Err("RVC requires a resolved character voice from the selected voice set".into());
    }
    if !model.backends.contains(&backend) {
        return Err("Worker package does not support the selected backend".into());
    }
    if (backend == NativeBackend::Trt) != request.tensorrt.is_some() {
        return Err(
            "TensorRT launch requires its exact installed runtime. Select it only for trt.".into(),
        );
    }
    let (contract, service) = match package {
        "beat-this" => (VendorWorkerContract::Beats, None),
        "silero-tts" => (VendorWorkerContract::Silero, Some("tts")),
        "whisper" => (VendorWorkerContract::Whisper, Some("asr")),
        "omnivoice" => (VendorWorkerContract::OmniVoice, Some("tts")),
        "semantic" => (VendorWorkerContract::Semantic, model.service.as_deref()),
        "gigaam-v3" => (VendorWorkerContract::GigaAm, None),
        "rvc-v2" => (VendorWorkerContract::Rvc, None),
        "f5-tts" => (VendorWorkerContract::F5, Some("tts")),
        "fish-speech-1.5" => (VendorWorkerContract::FishSpeech, Some("tts")),
        _ => return Err("No launch contract for this worker package".into()),
    };
    let weights_dir = model
        .weights
        .directory(&model.storage)
        .map_err(|e| e.to_string())?;
    let mut args = model_arguments(&model.weights).map_err(str::to_string)?;
    for file in &model.weights.downloads {
        args.push(file.argument.clone().into());
        args.push(weights_dir.join(&file.file.path).into_os_string());
    }
    if let Some(voice) = initial_rvc_voice {
        args.extend([
            OsString::from("--voice"),
            voice.checkpoint().into_os_string(),
        ]);
        if let Some(index) = voice.index() {
            args.extend([OsString::from("--index"), index.into_os_string()]);
        }
    }
    let dirs = DownloadStage::new(session_root, "ipc").map_err(|e| e.to_string())?;
    if matches!(
        package,
        "beat-this"
            | "whisper"
            | "omnivoice"
            | "silero-tts"
            | "gigaam-v3"
            | "rvc-v2"
            | "f5-tts"
            | "fish-speech-1.5"
    ) {
        args.extend([
            OsString::from("--input-dir"),
            dirs.package.as_os_str().into(),
        ]);
    }
    if matches!(
        package,
        "omnivoice" | "silero-tts" | "rvc-v2" | "f5-tts" | "fish-speech-1.5"
    ) {
        args.extend([
            OsString::from("--output-dir"),
            dirs.runtime.as_os_str().into(),
        ]);
    }
    if package == "beat-this" {
        args.extend([
            OsString::from("--runtime-dir"),
            model.installed_package.join("runtime").into_os_string(),
        ]);
    }
    if package == "fish-speech-1.5" && backend == NativeBackend::Trt {
        let cache = fish_tensorrt_cache(&model.storage)?;
        args.extend([OsString::from("--trt-cache-dir"), cache.into_os_string()]);
    }
    let gpu_luid = gpu_luid.map(str::to_owned);
    let family = package.to_owned();
    let runtime_root = runtime_root.to_owned();
    let service = service.map(str::to_owned);
    let tensorrt = request.tensorrt.clone();
    let (launch, args) = tokio::task::spawn_blocking(move || {
        model.verify_package().map_err(|e| e.to_string())?;
        model
            .weights
            .check_presence(&weights_dir)
            .map_err(|e| e.to_string())?;
        if backend == NativeBackend::Cuda {
            args.extend(
                native_worker_runtime::cuda_arguments(&runtime_root).map_err(|e| e.to_string())?,
            );
        } else if needs_cuda_runtime(&family, backend) {
            args.extend(
                native_worker_runtime::nvrtc_arguments(&runtime_root).map_err(|e| e.to_string())?,
            );
        }
        if let Some(runtime) = tensorrt {
            args.extend(
                runtime
                    .arguments(&runtime_root)
                    .map_err(|e| e.to_string())?,
            );
        }
        if let Some(id) = &gpu_luid {
            let arguments = resolve_device_arguments(
                &family,
                backend,
                &model.backend_arguments,
                id,
                &SystemHardware::detect(),
            )
            .map_err(|e| e.to_string())?;
            args.extend(arguments.into_iter().map(OsString::from));
        } else if backend == NativeBackend::Trt
            && !backend_view(
                &family,
                backend,
                &model.backend_arguments,
                &SystemHardware::detect(),
            )
            .hardware_available()
        {
            return Err(
                "TensorRT-RTX requires an available NVIDIA GPU with SM 8.6 or later".into(),
            );
        }
        let launch = NativeModelLaunch {
            model_id: model.weights.model_id,
            executable: model.installed_package.join(&model.executable.path),
            executable_sha256: parse_sha256(&model.executable.sha256).map_err(|e| e.to_string())?,
            model_directory: weights_dir,
            runtime_directory: model.installed_package,
            backend,
            request_timeout: Duration::from_secs(45),
            speech_contract_version: None,
            speech_capabilities: Vec::new(),
        };
        Ok::<_, String>((launch, args))
    })
    .await
    .map_err(|e| e.to_string())??;
    let mut process = NativeModelProcess::start_vendor(launch, args, contract, service.as_deref())
        .await
        .map_err(|e| format!("worker capabilities: {e}"))?;
    process
        .load()
        .await
        .map_err(|e| format!("worker load: {e}"))?;
    process
        .warmup()
        .await
        .map_err(|e| format!("worker warmup: {e}"))?;
    let snapshot = process
        .refresh()
        .await
        .map_err(|e| format!("worker status: {e}"))?;
    Ok((
        IndexedWorkerSession {
            process,
            directories: dirs,
            package_id: request.package_id.clone(),
        },
        snapshot,
    ))
}

fn model_arguments(plan: &WorkerWeightsPlan) -> Result<Vec<OsString>, &'static str> {
    let (pairs, remainder) = plan.launch_arguments.as_chunks::<2>();
    let mut flags = HashSet::new();
    if !remainder.is_empty() || pairs.len() > 16 {
        return Err("Invalid model launch argument pairs");
    }
    for pair in pairs {
        let (flag, value) = (&pair[0], &pair[1]);
        if !flags.insert(flag.as_str())
            || value.len() > 8192
            || value.starts_with("--")
            || !match flag.as_str() {
                "--model-id" | "--name" => value == &plan.model_id,
                "--task" | "--pooling" | "--max-tokens" | "--query-prefix"
                | "--document-prefix" => true,
                _ => false,
            }
        {
            return Err("Unexpected published model launch argument");
        }
    }
    Ok(plan.launch_arguments.iter().map(OsString::from).collect())
}

pub(super) async fn installed_model(
    root: &Path,
    package: &WorkerPackage,
    request: &WorkerModelRequest,
    stop: &CancellationToken,
) -> Result<IndexedWorkerModel, NativeHttpsError> {
    if !package.has_retained_archive(root) {
        return Err(NativeHttpsError::Invalid("worker archive not installed"));
    }
    let metadata = read_catalog_metadata(root, package, stop).await?;
    metadata.installed_model(root, package, request)
}

impl PackageMetadata {
    pub(super) fn installed_model(
        &self,
        root: &Path,
        package: &WorkerPackage,
        request: &WorkerModelRequest,
    ) -> Result<IndexedWorkerModel, NativeHttpsError> {
        if self.origin != WorkerMetadataOrigin::VerifiedArchive {
            return Err(NativeHttpsError::Invalid("worker archive not verified"));
        }
        self.preview_model(root, package, request)
    }

    pub(super) fn retain_verified_inputs(
        &self,
        root: &Path,
        package: &WorkerPackage,
        request: &mut WorkerModelRequest,
        candidates: BTreeMap<String, super::native_worker_weights::LocalWorkerArtifact>,
    ) -> Result<(), NativeHttpsError> {
        let mut complete = request.clone();
        for (argument, artifact) in &candidates {
            complete
                .local_artifacts
                .entry(argument.clone())
                .or_insert_with(|| artifact.clone());
        }
        if self.preview_model(root, package, &complete).is_ok() {
            *request = complete;
            return Ok(());
        }
        // A locally supplied plan may need several required inputs at once. If
        // the complete retained set was rejected, retry only against an
        // independently valid publisher plan, not an incomplete local plan.
        self.preview_model(root, package, request)?;
        for (argument, artifact) in candidates {
            if request.local_artifacts.contains_key(&argument) {
                continue;
            }
            request.local_artifacts.insert(argument.clone(), artifact);
            if self.preview_model(root, package, request).is_err() {
                request.local_artifacts.remove(&argument);
            }
        }
        Ok(())
    }

    pub(super) fn preview_model(
        &self,
        root: &Path,
        package: &WorkerPackage,
        request: &WorkerModelRequest,
    ) -> Result<IndexedWorkerModel, NativeHttpsError> {
        project_model(
            root,
            package,
            request,
            &self.manifest,
            self.model_plan.as_deref(),
        )
    }
}

fn project_model(
    root: &Path,
    package: &WorkerPackage,
    request: &WorkerModelRequest,
    m: &WorkerManifest,
    model_plan: Option<&[u8]>,
) -> Result<IndexedWorkerModel, NativeHttpsError> {
    let id = request.model_id.as_str();
    let voice_converter = rvc_model(m);
    let mut entries = m
        .models
        .iter()
        .filter_map(|entry| match entry {
            ModelEntry::Model(model) => Some(model),
            ModelEntry::Diagnostic(_) => None,
        })
        .chain(voice_converter.as_ref())
        .filter(|model| model.model_id == id);
    let declared = entries.next().ok_or(NativeHttpsError::Invalid(
        "model is not declared in this worker package",
    ))?;
    if entries.next().is_some() {
        return Err(NativeHttpsError::Invalid("duplicate worker model ID"));
    }
    if !supported_model_variant(&package.package_id, id)
        || WorkerPurpose::from_declaration(&package.package_id, declared.service.as_deref())
            .is_none()
    {
        return Err(NativeHttpsError::Invalid(
            "unsupported official worker purpose",
        ));
    }
    let external = matches!(
        package.package_id.as_str(),
        "f5-tts" | "fish-speech-1.5" | "gigaam-v3" | "rvc-v2"
    );
    let optional = optional_artifacts(&package.package_id);
    let weights = if let Some(raw) = model_plan {
        let plans: PublishedModelPlans = serde_json::from_slice(raw)?;
        if plans.schema_version != 1 || plans.models.len() > 256 {
            return Err(NativeHttpsError::Invalid(
                "unsupported worker weight plan schema",
            ));
        }
        let mut plans = plans
            .models
            .into_iter()
            .filter(|model| model.model_id == id);
        let mut plan = plans.next().ok_or(NativeHttpsError::Invalid(
            "published weight plan is missing the model",
        ))?;
        if plans.next().is_some()
            || declared.service.as_deref() != Some(&plan.service)
            || declared.launch_arguments != plan.launch_arguments
        {
            return Err(NativeHttpsError::Invalid(
                "weight plan does not match the worker model declaration",
            ));
        }
        for (argument, pins) in &plan.compatible_local {
            if pins.is_empty()
                || pins.len() > 8
                || !plan.downloads.iter().any(|file| &file.argument == argument)
                || pins
                    .iter()
                    .any(|file| file.size_bytes == 0 || parse_sha256(&file.sha256).is_err())
            {
                return Err(NativeHttpsError::Invalid("invalid compatible artifact pin"));
            }
        }
        for item in &mut plan.downloads {
            if let Some(local) = request.local_artifacts.get(&item.argument)
                && (local.file.sha256 != item.file.sha256
                    || local.file.size_bytes != item.file.size_bytes)
                && plan
                    .compatible_local
                    .get(&item.argument)
                    .is_some_and(|pins| {
                        pins.iter().any(|pin| {
                            pin.sha256 == local.file.sha256
                                && pin.size_bytes == local.file.size_bytes
                        })
                    })
            {
                item.file.sha256.clone_from(&local.file.sha256);
                item.file.size_bytes = local.file.size_bytes;
                item.url = None;
            }
        }
        WorkerWeightsPlan {
            model_id: plan.model_id,
            source_revision: plan.source_revision,
            launch_arguments: plan.launch_arguments,
            downloads: plan.downloads,
        }
    } else if package.package_id == "rvc-v2" {
        WorkerWeightsPlan {
            model_id: id.into(),
            source_revision: RVC_WEIGHT_REVISION.into(),
            launch_arguments: declared.launch_arguments.clone(),
            downloads: rvc_engine_artifacts(),
        }
    } else if external {
        let downloads = request
            .local_artifacts
            .iter()
            .map(|(argument, artifact)| ModelArtifact {
                role: argument.trim_start_matches("--").into(),
                argument: argument.clone(),
                url: None,
                file: artifact.file.clone(),
            })
            .collect();
        WorkerWeightsPlan {
            model_id: id.into(),
            source_revision: package.source_revision.clone(),
            launch_arguments: declared.launch_arguments.clone(),
            downloads,
        }
    } else {
        let download = match package.package_id.as_str() {
            "beat-this" => {
                let data: BeatWeights = serde_json::from_value(
                    declared
                        .weights
                        .clone()
                        .ok_or(NativeHttpsError::Invalid("missing Beat This weights"))?,
                )?;
                ModelArtifact {
                    role: data.role,
                    argument: data.argument,
                    url: Some(data.url),
                    file: data.file,
                }
            }
            "silero-tts" => {
                let data: SileroCheckpoint = serde_json::from_value(
                    declared
                        .checkpoint
                        .clone()
                        .ok_or(NativeHttpsError::Invalid("missing Silero checkpoint"))?,
                )?;
                ModelArtifact {
                    role: "checkpoint".into(),
                    argument: "--checkpoint".into(),
                    url: Some(data.url),
                    file: NativeFileRef {
                        path: "checkpoint.pt".into(),
                        size_bytes: data.size_bytes,
                        sha256: data.sha256,
                    },
                }
            }
            _ => {
                return Err(NativeHttpsError::Invalid(
                    "worker model requires an external artifact plan",
                ));
            }
        };
        WorkerWeightsPlan {
            model_id: id.into(),
            source_revision: package.source_revision.clone(),
            launch_arguments: declared.launch_arguments.clone(),
            downloads: vec![download],
        }
    };
    weights.validate(&declared.artifact_arguments, optional)?;
    weights.validate_sources(&request.local_artifacts)?;
    Ok(IndexedWorkerModel {
        package: package.clone(),
        backend_arguments: m.backend_arguments.clone(),
        weights,
        backends: package_backends(m)?,
        executable: m.executable.clone(),
        bundled_runtime: m.runtime_files.clone(),
        service: declared.service.clone(),
        installed_package: package.installed_dir(root)?,
        storage: package.worker_dir(root)?,
    })
}

const RVC_WEIGHT_REVISION: &str = "bc7576fa9b21e8a880e37c469c23e4d3e2d76cfb";

fn rvc_engine_artifacts() -> Vec<ModelArtifact> {
    [
        ("hubert", "--hubert", "hubert_base.pt", 189_507_909,
            "f54b40fd2802423a5643779c4861af1e9ee9c1564dc9d32f54f20b5ffba7db96"),
        ("rmvpe", "--rmvpe", "rmvpe.pt", 181_189_687,
            "a5ed4719f59085d1affc5d81354c70828c740584f2d24e782523345a6a278962"),
    ].into_iter().map(|(role, argument, path, size_bytes, sha256)| ModelArtifact {
        role: role.into(), argument: argument.into(),
        url: Some(format!("https://huggingface.co/lj1995/VoiceConversionWebUI/resolve/{RVC_WEIGHT_REVISION}/{path}")),
        file: NativeFileRef { path: path.into(), size_bytes, sha256: sha256.into() },
    }).collect()
}

fn rvc_model(manifest: &WorkerManifest) -> Option<WorkerModel> {
    if manifest.package_id != "rvc-v2" {
        return None;
    }
    let name = manifest.name.as_ref()?;
    Some(WorkerModel {
        model_id: name.clone(),
        display_name: Some("RVC v2".into()),
        service: Some("voice_conversion".into()),
        launch_arguments: vec!["--name".into(), name.clone()],
        artifact_arguments: manifest
            .required_launch_arguments
            .iter()
            .filter(|flag| matches!(flag.as_str(), "--hubert" | "--rmvpe"))
            .cloned()
            .collect(),
        external_files: Vec::new(),
        weights: None,
        checkpoint: None,
    })
}

async fn prepare(
    source: &GithubReleaseSource,
    root: &Path,
    package: &WorkerPackage,
    stop: &CancellationToken,
    progress: &tokio::sync::mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<PreparedPackage, NativeHttpsError> {
    let staging = super::native_worker_store::transfer_root(root, &package.package_id)?;
    let stage = DownloadStage::new(&staging, &package.package_id)?;
    let target = package.installed_dir(root)?;
    let installed_archive = target.join(INSTALLED_ARCHIVE);
    let archive = if package.has_retained_archive(root) {
        let file = NativeFileRef {
            path: INSTALLED_ARCHIVE.into(),
            ..package.archive.clone()
        };
        tokio::task::spawn_blocking(move || verify_file(&target, &file))
            .await
            .map_err(|_| NativeHttpsError::InstallerTask)??;
        installed_archive
    } else if super::native_worker_store::discovery_archive(root, &package.package_id)?
        .try_exists()?
        && verify_file(
            super::native_worker_store::discovery_archive(root, &package.package_id)?
                .parent()
                .unwrap(),
            &NativeFileRef {
                path: "discovery.zip".into(),
                ..package.archive.clone()
            },
        )
        .is_ok()
    {
        let cached = super::native_worker_store::discovery_archive(root, &package.package_id)?;
        let expected = NativeFileRef {
            path: cached.file_name().unwrap().to_string_lossy().into_owned(),
            ..package.archive.clone()
        };
        let parent = cached.parent().unwrap().to_owned();
        tokio::task::spawn_blocking(move || verify_file(&parent, &expected))
            .await
            .map_err(|_| NativeHttpsError::InstallerTask)??;
        let archive = stage.root.join("package.zip");
        tokio::fs::hard_link(cached, &archive).await?;
        archive
    } else {
        let archive = stage.root.join("package.zip");
        let url = Url::parse(&source.asset_url(&package.archive.path))
            .map_err(|_| NativeHttpsError::Invalid("invalid worker archive URL"))?;
        let transport = NativeHttpsPackageTransfer::with_redirect_policy(
            Duration::from_secs(40),
            redirects(&source.repository, true),
        )?;
        transport
            .fetch_verified(
                url,
                &archive,
                &parse_sha256(&package.archive.sha256)?,
                DownloadSize::exact(package.archive.size_bytes),
                stop,
                Some((progress, 0, package.archive.size_bytes)),
            )
            .await?;
        archive
    };
    let metadata = read_archive_metadata(&archive, package, stop).await?;
    Ok(PreparedPackage {
        stage,
        archive,
        manifest_path: metadata.manifest_path,
        manifest_bytes: metadata.manifest_bytes,
        manifest: metadata.manifest,
        model_plan: metadata.model_plan,
    })
}

pub(super) async fn cache_archive(
    source: &GithubReleaseSource,
    root: &Path,
    package: &WorkerPackage,
    stop: &CancellationToken,
    progress: &tokio::sync::mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<bool, NativeHttpsError> {
    if package.has_retained_archive(root) {
        return Ok(true);
    }
    let cached = super::native_worker_store::discovery_archive(root, &package.package_id)?;
    let staged = prepare(source, root, package, stop, progress).await?;
    if cached.try_exists()? {
        let expected = NativeFileRef {
            path: "discovery.zip".into(),
            ..package.archive.clone()
        };
        if verify_file(cached.parent().unwrap(), &expected).is_ok() {
            return Ok(true);
        }
        std::fs::remove_file(&cached)?;
    }
    ensure_not_cancelled(stop)?;
    let parent = cached.parent().unwrap();
    std::fs::create_dir_all(parent)?;
    check_path(parent, true)?;
    std::fs::rename(&staged.archive, cached)?;
    Ok(false)
}

pub(super) async fn cached_recipe_plan(
    source: &GithubReleaseSource,
    root: &Path,
    package: WorkerPackage,
    hardware: &SystemHardware,
    stop: &CancellationToken,
) -> Result<(WorkerPackagePlan, PackageMetadata), NativeHttpsError> {
    let archive = super::native_worker_store::discovery_archive(root, &package.package_id)?;
    let parent = archive.parent().unwrap().to_owned();
    let expected = NativeFileRef {
        path: archive.file_name().unwrap().to_string_lossy().into_owned(),
        ..package.archive.clone()
    };
    tokio::task::spawn_blocking(move || verify_file(&parent, &expected))
        .await
        .map_err(|_| NativeHttpsError::InstallerTask)??;
    let metadata = read_archive_metadata(&archive, &package, stop).await?;
    let plan = project_plan(
        source,
        package,
        &metadata.manifest,
        metadata.model_plan.as_deref(),
        metadata.origin,
        hardware,
    )?;
    Ok((plan, metadata))
}

pub(super) async fn catalog_plan(
    source: &GithubReleaseSource,
    root: &Path,
    package: WorkerPackage,
    hardware: &SystemHardware,
    stop: &CancellationToken,
) -> Result<(WorkerPackagePlan, PackageMetadata), NativeHttpsError> {
    let metadata = read_catalog_metadata(root, &package, stop).await?;
    let mut plan = project_plan(
        source,
        package,
        &metadata.manifest,
        metadata.model_plan.as_deref(),
        metadata.origin,
        hardware,
    )?;
    if plan.metadata_origin == WorkerMetadataOrigin::VerifiedArchive {
        let directory = plan.package.installed_dir(root)?;
        let files = std::iter::once(&plan.executable)
            .chain(&plan.bundled_runtime)
            .cloned()
            .collect::<Vec<_>>();
        plan.package_verified = tokio::task::spawn_blocking(move || {
            files
                .iter()
                .all(|file| verify_file(&directory, file).is_ok())
        })
        .await
        .map_err(|_| NativeHttpsError::InstallerTask)?;
    }
    Ok((plan, metadata))
}

fn supported_model_variant(package: &str, model: &str) -> bool {
    package != "silero-tts" || matches!(model, "v3_en" | "v5_ru")
}

fn project_plan(
    source: &GithubReleaseSource,
    package: WorkerPackage,
    manifest: &WorkerManifest,
    model_plan: Option<&[u8]>,
    origin: WorkerMetadataOrigin,
    hardware: &SystemHardware,
) -> Result<WorkerPackagePlan, NativeHttpsError> {
    let mut backends: Vec<_> = package_backends(manifest)?
        .into_iter()
        .map(|backend| {
            backend_view(
                &package.package_id,
                backend,
                &manifest.backend_arguments,
                hardware,
            )
        })
        .collect();
    backends.sort_by_key(|entry| match entry.backend {
        NativeBackend::Wgpu => 0,
        NativeBackend::Cuda => 1,
        NativeBackend::Trt => 2,
        _ => 3,
    });
    let parsed = model_plan.map(serde_json::from_slice).transpose()?;
    let m = manifest;
    let voice_converter = rvc_model(m);
    let mut ids = HashSet::new();
    for model in m
        .models
        .iter()
        .filter_map(|entry| match entry {
            ModelEntry::Model(model) => Some(model),
            _ => None,
        })
        .chain(voice_converter.as_ref())
    {
        if model.model_id.is_empty()
            || model.model_id.len() > 128
            || super::native_worker_store::model_directory(Path::new(""), &model.model_id).is_err()
            || !ids.insert(model.model_id.to_ascii_lowercase())
            || WorkerPurpose::from_declaration(&package.package_id, model.service.as_deref())
                .is_none()
        {
            return Err(NativeHttpsError::Invalid(
                "invalid or ambiguous worker model declaration",
            ));
        }
    }
    let models = m
        .models
        .iter()
        .filter_map(|entry| match entry {
            ModelEntry::Model(model) => Some(model.clone()),
            ModelEntry::Diagnostic(line) => {
                tracing::debug!(%line, "worker package model list contained CI output");
                None
            }
        })
        .chain(voice_converter)
        .filter(|model| supported_model_variant(&package.package_id, &model.model_id))
        .collect();
    Ok(WorkerPackagePlan {
        url: source.asset_url(&package.archive.path),
        package,
        executable: m.executable.clone(),
        bundled_runtime: m.runtime_files.clone(),
        external_runtime: m.native_runtime.clone(),
        backend_arguments: m.backend_arguments.clone(),
        required_launch_arguments: m.required_launch_arguments.clone(),
        external_files: m.external_files.clone(),
        models,
        model_install_plan: parsed,
        backends,
        inference_options: BTreeMap::new(),
        saved_execution: BTreeMap::new(),
        rvc_enabled_models: Default::default(),
        rvc_available: false,
        service_installations: Vec::new(),
        metadata_origin: origin,
        package_verified: false,
        host_supported: supported(),
        cuda_ready: false,
        nvrtc_ready: false,
        tensorrt: None,
    })
}

pub(super) async fn install(
    source: &GithubReleaseSource,
    root: &Path,
    package: &WorkerPackage,
    backend: Option<NativeBackend>,
    stop: &CancellationToken,
    progress: &tokio::sync::mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<bool, NativeHttpsError> {
    let staged = prepare(source, root, package, stop, progress).await?;
    let _ = progress.send(NativeTransferProgress {
        phase: NativeTransferPhase::Publishing,
        transferred_bytes: package.archive.size_bytes,
        planned_bytes: Some(package.archive.size_bytes),
    });
    let backends = package_backends(&staged.manifest)?;
    if backend.is_some_and(|backend| !backends.contains(&backend)) {
        return Err(NativeHttpsError::Invalid(
            "worker package does not support the selected backend",
        ));
    }
    use super::native_worker_store as slots;
    let active = slots::active_package(root, &package.package_id)?;
    if active
        .as_ref()
        .is_some_and(|old| old != package && !old.can_update_to(package))
    {
        return Err(NativeHttpsError::Invalid("worker downgrade is not allowed"));
    }
    let target_slot = package.worker_dir(root)?;
    let target = target_slot.join("runtime");
    let files = std::iter::once(&staged.manifest.executable).chain(&staged.manifest.runtime_files);
    if slots::descriptor(&target_slot)?.as_ref() == Some(package) {
        check_path(&target, true)?;
        for file in files {
            verify_file(&target, file)?;
        }
        if tokio::fs::read(target.join(staged.manifest_path)).await? != staged.manifest_bytes {
            return Err(NativeHttpsError::Integrity);
        }
        if let (Some(path), Some(bytes)) = (&staged.manifest.install_plan, &staged.model_plan)
            && tokio::fs::read(target.join(path)).await? != *bytes
        {
            return Err(NativeHttpsError::Integrity);
        }
        let cached = target.join(INSTALLED_ARCHIVE);
        if staged.archive != cached {
            ensure_not_cancelled(stop)?;
            std::fs::rename(&staged.archive, cached)?;
        }
        return Ok(true);
    }
    let payload = staged.stage.package.join("runtime");
    std::fs::create_dir(&payload)?;
    for file in files {
        let bytes = archive_member(&staged.archive, &file.path, file, stop).await?;
        write_member(&payload, &file.path, &bytes).await?;
    }
    write_member(&payload, staged.manifest_path, &staged.manifest_bytes).await?;
    if let (Some(path), Some(bytes)) = (&staged.manifest.install_plan, &staged.model_plan) {
        write_member(&payload, path, bytes).await?;
    }
    slots::write_descriptor(&staged.stage.package, package)?;
    ensure_not_cancelled(stop)?;
    if target_slot.try_exists()? {
        if active.as_ref() == Some(package) {
            return Err(NativeHttpsError::Integrity);
        }
        check_path(&target_slot, true)?;
        std::fs::remove_dir_all(&target_slot)?;
    }
    std::fs::create_dir_all(target_slot.parent().unwrap())?;
    std::fs::rename(&staged.archive, payload.join(INSTALLED_ARCHIVE))?;
    std::fs::rename(&staged.stage.package, target_slot)?;
    let _ = std::fs::remove_file(super::native_worker_store::discovery_archive(
        root,
        &package.package_id,
    )?);
    Ok(false)
}

async fn write_member(root: &Path, path: &str, bytes: &[u8]) -> Result<(), NativeHttpsError> {
    use tokio::io::AsyncWriteExt as _;
    let target = root.join(path);
    tokio::fs::create_dir_all(target.parent().expect("verified relative path")).await?;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .await?;
    file.write_all(bytes).await?;
    file.sync_all().await?;
    Ok(())
}

pub(super) fn installed(root: &Path, package: &WorkerPackage) -> bool {
    package.is_active(root) && package.has_retained_archive(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_runtime::system_hardware::{CudaDevice, SystemAdapter};

    #[test]
    fn cancelled_worker_input_removes_only_its_snapshot() {
        let path = std::env::temp_dir().join(format!("speech-input-{}.wav", uuid::Uuid::new_v4()));
        let mut pending = Box::pin(async {
            let snapshot = InputSnapshot(path.clone());
            std::fs::write(&snapshot.0, b"fixture").unwrap();
            std::future::pending::<()>().await;
        });
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(pending.as_mut().poll(&mut cx).is_pending());
        assert!(path.is_file());
        drop(pending);
        assert!(!path.exists());
    }

    fn synthetic_plan(
        family: &str,
        model: &str,
        backend: NativeBackend,
        service: &str,
    ) -> WorkerPackagePlan {
        let package = bundled_index()
            .unwrap()
            .into_iter()
            .find(|p| p.package_id == family)
            .unwrap();
        let manifest = parse_manifest(&serde_json::to_vec(&json!({
            "schema_version":1,"worker_protocol":1,"package_id":package.package_id,
            "package_version":package.package_version,"source_revision":package.source_revision,
            "os":"windows","arch":"x86_64","executable":{"path":"fixture.exe","size_bytes":1,"sha256":"a".repeat(64)},
            "backends":[backend],"models":[{"model_id":model,"display_name":"Fixture","service":service}]
        })).unwrap(), &package).unwrap();
        let hardware = SystemHardware {
            adapters: vec![],
            errors: vec![],
        };
        let mut plan = project_plan(
            &crate::download_sources::ChannelSources::default().workers,
            package,
            &manifest,
            None,
            WorkerMetadataOrigin::VerifiedArchive,
            &hardware,
        )
        .unwrap();
        plan.host_supported = true;
        plan.package_verified = true;
        plan.saved_execution.insert(
            model.into(),
            SavedWorkerExecution {
                backend,
                gpu_luid: None,
                available: true,
            },
        );
        plan
    }

    fn receipt(
        model: &str,
        package_id: &str,
        service: super::super::AiService,
        weights_ready: bool,
    ) -> super::super::native_worker_installation::InstalledServiceWorker {
        super::super::native_worker_installation::InstalledServiceWorker {
            model_id: model.into(),
            package_id: package_id.into(),
            service,
            weights_ready,
            selected: false,
            worker_ready: false,
            verification_error: (!weights_ready).then(|| "fixture weights missing".into()),
        }
    }

    #[test]
    fn rvc_recipe_resolves_required_resources_independently_of_the_picker() {
        use super::super::native_worker_recipe::{
            WorkerRecipeEntry, WorkerRecipeModel, WorkerRecipePlan, WorkerRecipeSelection,
        };

        let mut package =
            synthetic_plan("rvc-v2", "rvc_v2", NativeBackend::Cpu, "voice_conversion");
        package.service_installations.push(receipt(
            "rvc_v2",
            "rvc-v2",
            super::super::AiService::VoiceConversion,
            true,
        ));
        let selected = package.initial_recipe_models(None).unwrap();
        assert!(selected.is_empty());
        let resolved = package.resolved_recipe_models(&selected).unwrap();
        assert_eq!(resolved, ["rvc_v2"]);
        assert_eq!(package.resolved_recipe_models(&resolved).unwrap(), resolved);
        let mut plan = WorkerRecipePlan {
            selection: WorkerRecipeSelection {
                package_id: package.package.package_id.clone(),
                archive_sha256: package.package.archive.sha256.clone(),
                model_ids: selected,
                include_rvc: false,
                replace_archive: None,
            },
            entries: vec![WorkerRecipeEntry {
                package: package.package.clone(),
                execution: WorkerExecutionPreference {
                    backend: NativeBackend::Cpu,
                    gpu: None,
                },
                recommended: false,
                installed: true,
                destination: Default::default(),
                models: vec![WorkerRecipeModel {
                    id: resolved[0].clone(),
                    title: "RVC v2".into(),
                    bytes: 42,
                    installed: true,
                    destination: Default::default(),
                    revision: [0; 32],
                }],
                archive_cached: false,
            }],
            runtimes: Vec::new(),
            pending_rvc: None,
            settings_revision: None,
            inventory_revision: 0,
        };
        assert!(plan.has_installation_targets());
        assert_eq!(plan.download_bytes(), 0);
        assert!(plan.already_installed(&package));

        plan.selection.replace_archive = Some("a".repeat(64));
        assert!(!plan.already_installed(&package));
        plan.selection.replace_archive = None;
        package.service_installations[0].weights_ready = false;
        plan.entries[0].models[0].installed = false;
        assert_eq!(plan.download_bytes(), 42);
        assert!(!plan.already_installed(&package));
        assert_eq!(package.resolved_recipe_models(&[]).unwrap(), ["rvc_v2"]);
    }

    #[test]
    fn f5_published_plan_accepts_only_the_pinned_local_vocoder() {
        use super::super::native_worker_weights::LocalWorkerArtifact;
        let package = synthetic_plan("f5-tts", "f5_tts_ru", NativeBackend::Cuda, "tts").package;
        let manifest = parse_manifest(&serde_json::to_vec(&json!({
            "schema_version":1,"worker_protocol":1,"package_id":package.package_id,
            "package_version":package.package_version,"source_revision":package.source_revision,
            "os":"windows","arch":"x86_64","executable":{"path":"fixture.exe","size_bytes":1,"sha256":"a".repeat(64)},
            "backends":["cuda"],"models":[{"model_id":"f5_tts_ru","service":"tts","artifact_arguments":["--vocos-weights"]}]
        })).unwrap(), &package).unwrap();
        let published = serde_json::to_vec(&json!({"schema_version":1,"models":[{
            "model_id":"f5_tts_ru","service":"tts","source_revision":package.source_revision,"launch_arguments":[],
            "downloads":[{"role":"vocos","argument":"--vocos-weights","path":"vocos/model.safetensors",
                "size_bytes":2,"sha256":"b".repeat(64),"url":"https://huggingface.co/example/model"}],
            "compatible_local":{"--vocos-weights":[{"size_bytes":1,"sha256":"c".repeat(64)}]}
        }]})).unwrap();
        let mut request = WorkerModelRequest {
            package_id: package.package_id.clone(),
            archive_sha256: package.archive.sha256.clone(),
            model_id: "f5_tts_ru".into(),
            tensorrt: None,
            local_artifacts: BTreeMap::from([(
                "--vocos-weights".into(),
                LocalWorkerArtifact {
                    file: NativeFileRef {
                        path: "prior.safetensors".into(),
                        size_bytes: 1,
                        sha256: "c".repeat(64),
                    },
                    source: None,
                    retained: true,
                },
            )]),
        };
        let admitted = project_model(
            Path::new("."),
            &package,
            &request,
            &manifest,
            Some(&published),
        )
        .unwrap();
        assert_eq!(admitted.weights.downloads[0].file.sha256, "c".repeat(64));
        assert_eq!(
            admitted.weights.downloads[0].file.path,
            "vocos/model.safetensors"
        );
        assert!(admitted.weights.downloads[0].url.is_none());
        request
            .local_artifacts
            .get_mut("--vocos-weights")
            .unwrap()
            .file
            .sha256 = "d".repeat(64);
        assert!(
            project_model(
                Path::new("."),
                &package,
                &request,
                &manifest,
                Some(&published)
            )
            .is_err()
        );
    }

    #[test]
    fn update_retains_complete_local_resource_set() {
        use super::super::native_worker_weights::LocalWorkerArtifact;
        let package = synthetic_plan("f5-tts", "f5_tts_ru", NativeBackend::Cuda, "tts").package;
        let manifest_bytes = serde_json::to_vec(&json!({
            "schema_version":1,"worker_protocol":1,"package_id":package.package_id,
            "package_version":package.package_version,"source_revision":package.source_revision,
            "os":"windows","arch":"x86_64","executable":{"path":"fixture.exe","size_bytes":1,"sha256":"a".repeat(64)},
            "backends":["cuda"],"models":[{"model_id":"f5_tts_ru","service":"tts","artifact_arguments":["--vocos-weights","--checkpoint"]}]
        })).unwrap();
        let metadata = PackageMetadata {
            manifest: parse_manifest(&manifest_bytes, &package).unwrap(),
            manifest_bytes,
            manifest_path: manifest_path(&package),
            model_plan: None,
            origin: WorkerMetadataOrigin::VerifiedArchive,
        };
        let mut request = WorkerModelRequest {
            package_id: package.package_id.clone(),
            archive_sha256: package.archive.sha256.clone(),
            model_id: "f5_tts_ru".into(),
            tensorrt: None,
            local_artifacts: Default::default(),
        };
        let mut candidates = BTreeMap::new();
        for (argument, path) in [
            ("--vocos-weights", "vocos.bin"),
            ("--checkpoint", "checkpoint.bin"),
        ] {
            candidates.insert(
                argument.into(),
                LocalWorkerArtifact {
                    file: NativeFileRef {
                        path: path.into(),
                        size_bytes: 1,
                        sha256: "b".repeat(64),
                    },
                    source: Some(PathBuf::from(path)),
                    retained: true,
                },
            );
        }
        let mut incomplete = candidates.clone();
        incomplete.remove("--checkpoint");
        assert!(
            metadata
                .retain_verified_inputs(Path::new("."), &package, &mut request, incomplete)
                .is_err()
        );
        assert!(request.local_artifacts.is_empty());
        metadata
            .retain_verified_inputs(Path::new("."), &package, &mut request, candidates)
            .unwrap();
        let model = metadata
            .preview_model(Path::new("."), &package, &request)
            .unwrap();
        assert_eq!(request.local_artifacts.len(), 2);
        assert_eq!(
            model.weights.download_size_bytes(&request.local_artifacts),
            0
        );
    }

    #[test]
    fn package_only_gigaam_can_update_to_the_published_release() {
        let installed = synthetic_plan("gigaam-v3", "gigaam_v4_rnnt", NativeBackend::Cuda, "asr");
        assert!(installed.service_installations.is_empty());
        let old = installed.package.clone();
        let mut released = old.clone();
        released.package_version = "1.0.2".into();
        released.archive.sha256 = "f".repeat(64);
        let releases = std::slice::from_ref(&released);
        assert_eq!(old.update_from(releases), Some(&released));
        assert_eq!(released.update_from(releases), None);
        let mut newer = old;
        newer.package_version = "1.0.3".into();
        assert_eq!(newer.update_from(releases), None);
    }

    #[test]
    fn silero_defaults_to_russian_and_is_selectable_without_rvc() {
        use crate::ai_runtime::AiService;
        let mut plan = synthetic_plan("silero-tts", "v5_ru", NativeBackend::Flex, "tts");
        let mut english = plan.models[0].clone();
        english.model_id = "v3_en".into();
        plan.models.insert(0, english);
        assert_eq!(plan.default_download_model().unwrap().model_id, "v5_ru");
        plan.service_installations
            .push(receipt("v5_ru", "silero-tts", AiService::Tts, true));
        assert!(plan.readiness(&plan.models[1]).selectable);
        plan.rvc_available = true;
        assert!(plan.readiness(&plan.models[1]).selectable);
        assert!(!plan.backends[0].uses_gpu());
    }

    #[test]
    fn rvc_default_artifacts_are_exact_and_downloadable() {
        let package = bundled_index()
            .unwrap()
            .into_iter()
            .find(|p| p.package_id == "rvc-v2")
            .unwrap();
        let metadata = read_bundled_metadata(&package).unwrap().unwrap();
        let mut request = WorkerModelRequest {
            package_id: package.package_id.clone(),
            archive_sha256: package.archive.sha256.clone(),
            model_id: "rvc_v2".into(),
            local_artifacts: Default::default(),
            tensorrt: None,
        };
        let model = project_model(
            Path::new("."),
            &package,
            &request,
            &metadata.manifest,
            metadata.model_plan.as_deref(),
        )
        .unwrap();
        let plan = model.weights;
        assert_eq!(plan.size_bytes(), 370_697_596);
        assert_eq!(plan.source_revision, RVC_WEIGHT_REVISION);
        assert!(
            plan.downloads.iter().all(|item| item
                .url
                .as_deref()
                .unwrap()
                .contains(RVC_WEIGHT_REVISION))
        );
        request.local_artifacts.insert(
            "--hubert".into(),
            super::super::native_worker_weights::LocalWorkerArtifact {
                file: NativeFileRef {
                    path: "hubert_base.pt".into(),
                    size_bytes: 1,
                    sha256: "a".repeat(64),
                },
                source: None,
                retained: true,
            },
        );
        assert!(
            metadata
                .preview_model(Path::new("."), &package, &request)
                .is_err()
        );
    }

    #[test]
    fn resource_readiness_is_scoped_to_worker_and_model() {
        use crate::{
            ai_runtime::AiService,
            presentation::ai_hub_catalog::{UnifiedHubCatalog, indexed_speech_choices},
        };
        let id = "v3_en";
        let mut plan = synthetic_plan("silero-tts", id, NativeBackend::Cpu, "tts");
        let mut failed = receipt(id, "silero-tts", AiService::Tts, false);
        failed.selected = true;
        let foreign = receipt(id, "f5-tts", AiService::Tts, true);
        plan.service_installations = vec![failed];
        assert!(!plan.readiness(&plan.models[0]).selectable);
        assert!(!plan.receipt_readiness(&plan.models[0], &foreign).selectable);
        plan.service_installations[0].weights_ready = true;
        plan.service_installations[0].verification_error = None;
        let archive = plan.package.archive.sha256.clone();
        let indexed = IndexedCatalog {
            packages: vec![plan],
            ..Default::default()
        };
        let choices = indexed_speech_choices(&indexed, AiService::Tts);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].identity.worker_id(), Some("silero-tts"));
        let catalog = UnifiedHubCatalog::from_indexed(&indexed);
        let entry = catalog
            .entries
            .iter()
            .find(|entry| entry.service == "tts")
            .unwrap();
        assert_eq!(entry.indexed_key.as_ref().unwrap().archive_sha256, archive);
        assert_eq!(entry.installations.len(), 1);
        assert_eq!(entry.installations[0].model.package_id, "silero-tts");
        assert!(entry.installations[0].readiness.selectable);
    }

    #[test]
    fn readiness_keeps_resources_execution_dependencies_and_host_independent() {
        use crate::ai_runtime::AiService;
        let id = "fish_speech_1_5";
        let mut plan = synthetic_plan("fish-speech-1.5", id, NativeBackend::Cuda, "tts");
        plan.service_installations
            .push(receipt(id, "fish-speech-1.5", AiService::Tts, true));
        assert!(plan.readiness(&plan.models[0]).weights_ready);
        assert!(!plan.readiness(&plan.models[0]).dependencies_ready);
        assert!(!plan.readiness(&plan.models[0]).selectable);
        plan.cuda_ready = true;
        assert!(plan.readiness(&plan.models[0]).selectable);
        plan.package_verified = false;
        assert!(plan.readiness(&plan.models[0]).weights_ready);
        assert!(!plan.readiness(&plan.models[0]).selectable);
        plan.package_verified = true;
        plan.host_supported = false;
        assert!(!plan.readiness(&plan.models[0]).execution_configured);
        assert!(!plan.readiness(&plan.models[0]).selectable);
    }

    #[test]
    fn installed_speech_model_without_saved_execution_offers_a_usable_backend() {
        use crate::{ai_runtime::AiService, presentation::ai_hub_catalog::indexed_speech_choices};
        let model = "f5_tts_ru";
        let mut plan = synthetic_plan("f5-tts", model, NativeBackend::Cuda, "tts");
        plan.backends[0].gpu_default_supported = false;
        plan.saved_execution.clear();
        plan.cuda_ready = true;
        plan.service_installations
            .push(receipt(model, "f5-tts", AiService::Tts, true));
        let readiness = plan.readiness(&plan.models[0]);
        assert!(readiness.selectable && readiness.execution_suggested);
        assert!(!readiness.execution_configured);
        let mut indexed = IndexedCatalog {
            packages: vec![plan],
            ..Default::default()
        };
        assert_eq!(
            indexed_speech_choices(&indexed, AiService::Tts)[0].title,
            "Fixture"
        );
        assert_eq!(
            indexed_speech_choices(&indexed, AiService::Tts)[0].backend,
            Some(NativeBackend::Cuda)
        );
        indexed.packages[0].cuda_ready = false;
        assert!(
            !indexed.packages[0]
                .readiness(&indexed.packages[0].models[0])
                .selectable
        );
        assert_eq!(indexed_speech_choices(&indexed, AiService::Tts).len(), 1);
    }

    #[test]
    fn tensorrt_filters_sm_and_checks_workers_default_cuda_device() {
        fn adapter(ordinal: i32, major: i32, minor: i32) -> SystemAdapter {
            SystemAdapter {
                name: format!("GPU {ordinal}"),
                vendor_id: 0x10de,
                device_id: 0,
                dedicated_memory_bytes: 0,
                luid: [ordinal as u8; 8],
                pci_address: None,
                physical_device_key: None,
                cuda: Some(CudaDevice {
                    ordinal,
                    major,
                    minor,
                }),
            }
        }
        let mut hardware = SystemHardware {
            adapters: vec![adapter(0, 7, 5), adapter(1, 8, 9)],
            errors: vec![],
        };
        let args = BTreeMap::new();
        let f5 =
            |hardware: &SystemHardware| backend_view("f5-tts", NativeBackend::Trt, &args, hardware);
        let fish = |hardware: &SystemHardware| {
            backend_view("fish-speech-1.5", NativeBackend::Trt, &args, hardware)
        };
        assert!(!f5(&hardware).hardware_available());
        assert_eq!(fish(&hardware).adapters[0].cuda_ordinal, Some(1));
        hardware.adapters[0] = adapter(0, 8, 6);
        assert!(f5(&hardware).hardware_available());
        assert_eq!(f5(&hardware).adapters.len(), 1);
    }

    #[test]
    fn default_gpu_picks_physical_device_by_sm_then_memory() {
        fn adapter(ordinal: i32, sm: (i32, i32), memory: u64) -> SystemAdapter {
            SystemAdapter {
                name: format!("GPU {ordinal}"),
                vendor_id: 0x10de,
                device_id: ordinal as u32,
                dedicated_memory_bytes: memory,
                luid: [ordinal as u8; 8],
                pci_address: Some(PciAddress {
                    domain: 0,
                    bus: ordinal as u8 + 1,
                    device: 0,
                    function: 0,
                }),
                physical_device_key: None,
                cuda: Some(CudaDevice {
                    ordinal,
                    major: sm.0,
                    minor: sm.1,
                }),
            }
        }
        let hardware = SystemHardware {
            adapters: vec![
                adapter(0, (8, 6), 24),
                adapter(1, (8, 9), 8),
                adapter(2, (8, 9), 16),
            ],
            errors: vec![],
        };
        let mut plan = synthetic_plan("f5-tts", "f5_tts_ru", NativeBackend::Cuda, "tts");
        plan.backends = vec![
            backend_view("f5-tts", NativeBackend::Cuda, &BTreeMap::new(), &hardware),
            backend_view("f5-tts", NativeBackend::Wgpu, &BTreeMap::new(), &hardware),
        ];
        assert_eq!(plan.backends[0].adapters[0].cuda_ordinal, Some(2));
        assert_eq!(plan.backends[1].adapters[0].cuda_ordinal, Some(0));
        let choice = plan
            .execution_preference(NativeBackend::Cuda, None)
            .unwrap();
        assert_eq!(
            plan.resolve_execution(choice).gpu_luid.as_deref(),
            Some("0202020202020202")
        );
        let explicit = plan
            .execution_preference(NativeBackend::Cuda, Some("0101010101010101"))
            .unwrap();
        assert_eq!(
            plan.resolve_execution(explicit).gpu_luid.as_deref(),
            Some("0101010101010101")
        );
    }

    #[test]
    fn default_execution_prefers_installed_cuda_then_usable_wgpu() {
        let mut plan = synthetic_plan(
            "fish-speech-1.5",
            "fish_speech_1_5",
            NativeBackend::Cuda,
            "tts",
        );
        plan.backends[0].gpu_default_supported = false;
        let hardware = SystemHardware {
            adapters: vec![],
            errors: vec![],
        };
        let mut wgpu = backend_view(
            "fish-speech-1.5",
            NativeBackend::Wgpu,
            &BTreeMap::new(),
            &hardware,
        );
        wgpu.gpu_default_supported = false;
        plan.backends.push(wgpu);
        assert_eq!(plan.preferred_backend(), Some(NativeBackend::Wgpu));
        assert_eq!(plan.installation_backend(), Some(NativeBackend::Wgpu));
        plan.cuda_ready = true;
        assert_eq!(plan.preferred_backend(), Some(NativeBackend::Cuda));
        assert_eq!(plan.installation_backend(), Some(NativeBackend::Cuda));
    }

    #[test]
    fn only_supported_worker_families_enter_the_catalog() {
        let packages = bundled_index().unwrap();
        assert_eq!(packages.len(), 9);
        assert!(packages.iter().all(WorkerPackage::is_official));
        let mut arbitrary = packages[0].clone();
        arbitrary.package_id = "community-tts".into();
        assert!(!arbitrary.is_official());
        assert!(WorkerPurpose::from_declaration("community-tts", Some("tts")).is_none());
    }

    #[test]
    fn bundled_publishers_metadata_projects_every_indexed_worker() {
        let hardware = SystemHardware {
            adapters: vec![],
            errors: vec![],
        };
        for package in bundled_index().unwrap() {
            let metadata = read_bundled_metadata(&package)
                .unwrap()
                .unwrap_or_else(|| panic!("missing metadata for {}", package.package_id));
            let id = package.package_id.clone();
            let plan = project_plan(
                &crate::download_sources::ChannelSources::default().workers,
                package,
                &metadata.manifest,
                metadata.model_plan.as_deref(),
                metadata.origin,
                &hardware,
            )
            .unwrap_or_else(|error| panic!("invalid bundled metadata for {id}: {error}"));
            assert!(!plan.models.is_empty(), "no models for {id}");
            if id == "silero-tts" {
                assert_eq!(
                    plan.models
                        .iter()
                        .map(|model| model.model_id.as_str())
                        .collect::<Vec<_>>(),
                    ["v3_en", "v5_ru"],
                );
            }
            assert!(!plan.package_verified);
            assert!(plan.service_installations.is_empty());
        }
    }

    #[test]
    fn clean_profile_exposes_pending_packages_without_inventing_models() {
        use crate::presentation::ai_hub_catalog::UnifiedHubCatalog;
        let indexed = IndexedCatalog {
            issues: bundled_index()
                .unwrap()
                .into_iter()
                .map(|package| CatalogIssue {
                    package,
                    error: "missing metadata".into(),
                })
                .collect(),
            ..Default::default()
        };
        let catalog = UnifiedHubCatalog::from_indexed(&indexed);
        assert_eq!(catalog.entries.len(), 2);
        assert!(catalog.entries.iter().all(|entry| entry.service == "core"));
        assert_eq!(catalog.pending_packages.len(), 9);
        for (category, count) in [("tts", 4), ("asr", 2), ("rag", 1), ("else", 2)] {
            assert_eq!(
                catalog
                    .pending_packages
                    .iter()
                    .filter(|p| p.category == category)
                    .count(),
                count
            );
        }
        assert!(
            catalog
                .pending_packages
                .iter()
                .all(|p| p.package_id != "dettato")
        );
    }

    #[test]
    fn gpu_arguments_follow_driver_identity_and_worker_backend() {
        let hardware = SystemHardware {
            adapters: vec![
                SystemAdapter {
                    physical_device_key: None,
                    name: "GPU A".into(),
                    vendor_id: 0x1002,
                    device_id: 1,
                    dedicated_memory_bytes: 0,
                    luid: [1, 2, 3, 4, 5, 6, 7, 8],
                    pci_address: Some(PciAddress {
                        domain: 0,
                        bus: 2,
                        device: 0,
                        function: 0,
                    }),
                    cuda: None,
                },
                SystemAdapter {
                    physical_device_key: None,
                    name: "GPU B".into(),
                    vendor_id: 0x10de,
                    device_id: 2,
                    dedicated_memory_bytes: 0,
                    luid: [9, 8, 7, 6, 5, 4, 3, 2],
                    pci_address: Some(PciAddress {
                        domain: 0,
                        bus: 1,
                        device: 0,
                        function: 0,
                    }),
                    cuda: Some(CudaDevice {
                        ordinal: 0,
                        major: 8,
                        minor: 9,
                    }),
                },
            ],
            errors: vec![],
        };
        let legacy = BTreeMap::new();
        let rvc = backend_view("rvc-v2", NativeBackend::Wgpu, &legacy, &hardware);
        assert_eq!(
            rvc.adapters[1].device_argument.as_ref().unwrap(),
            &["--gpu-id", "pci:0000:01:00.0"]
        );
        let rvc_cuda = backend_view("rvc-v2", NativeBackend::Cuda, &legacy, &hardware);
        assert_eq!(
            rvc_cuda.adapters[0].device_argument.as_ref().unwrap(),
            &["--gpu-id", "pci:0000:01:00.0"]
        );
        let fish = backend_view("fish-speech-1.5", NativeBackend::Cuda, &legacy, &hardware);
        assert_eq!(fish.adapters.len(), 1);
        assert_eq!(
            fish.adapters[0].device_argument.as_ref().unwrap(),
            &["--gpu-index", "0"]
        );
        let fish_wgpu = backend_view("fish-speech-1.5", NativeBackend::Wgpu, &legacy, &hardware);
        assert!(
            fish_wgpu
                .adapters
                .iter()
                .all(|adapter| adapter.device_argument.is_none())
        );
        let exact = ["cuda", "wgpu", "trt", "flex"]
            .map(|backend| {
                (
                    backend.into(),
                    BackendArguments {
                        optional: vec!["--gpu-id".into()],
                        ..Default::default()
                    },
                )
            })
            .into();
        for (luid, pci) in [
            ("0102030405060708", "pci:0000:02:00.0"),
            ("0908070605040302", "pci:0000:01:00.0"),
        ] {
            assert_eq!(
                resolve_device_arguments(
                    "fish-speech-1.5",
                    NativeBackend::Wgpu,
                    &exact,
                    luid,
                    &hardware
                )
                .unwrap(),
                ["--gpu-id", pci]
            );
        }
        for package in [
            "f5-tts",
            "fish-speech-1.5",
            "gigaam-v3",
            "whisper",
            "omnivoice",
            "semantic",
        ] {
            for backend in [NativeBackend::Cuda, NativeBackend::Wgpu, NativeBackend::Trt] {
                assert_eq!(
                    resolve_device_arguments(
                        package,
                        backend,
                        &exact,
                        "0908070605040302",
                        &hardware
                    )
                    .unwrap(),
                    ["--gpu-id", "pci:0000:01:00.0"],
                );
            }
            assert!(
                backend_view(package, NativeBackend::Flex, &exact, &hardware)
                    .device_selector
                    .is_none()
            );
        }
    }
    #[test]
    fn fish_tensorrt_cache_survives_worker_session_cleanup() {
        let worker = DownloadStage::new(&std::env::temp_dir(), "fish-cache-test").unwrap();
        let cache = fish_tensorrt_cache(&worker.package).unwrap();
        let plan = cache.join("engine.rtxplan");
        {
            let session = DownloadStage::new(&worker.runtime, "ipc").unwrap();
            std::fs::write(session.package.join("reference.wav"), b"session input").unwrap();
            std::fs::write(&plan, b"compiled engine").unwrap();
        }
        assert_eq!(fish_tensorrt_cache(&worker.package).unwrap(), cache);
        assert_eq!(std::fs::read(plan).unwrap(), b"compiled engine");
    }
}

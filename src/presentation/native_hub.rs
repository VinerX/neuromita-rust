//! Pure application presentation of durable native selection versus a live worker snapshot.
//! This module never reads files, starts workers or infers readiness from installed packages.

use crate::ai_runtime::{
    native_model::{NativeBackend, NativePhase},
    native_revisions::NativeSelectionManifestState,
    native_trust::NativeTrustVerdict,
    native_workflow::NativeWorkflowSnapshot,
};

use super::{native_model::NativeModelPresenter, native_revisions::NativeRevisionPresenter};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHubView {
    pub revisions: Vec<NativeHubRevision>,
    pub has_active_worker: bool,
    pub invalid_selection: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHubRevision {
    pub model_id: String,
    pub display_name: String,
    pub package_version: String,
    pub manifest_sha256: String,
    pub backend: NativeBackend,
    pub selected: bool,
    pub active: bool,
    pub active_services: Vec<crate::ai_runtime::native_speech::NativeSpeechKind>,
    pub observed_phase: Option<NativePhase>,
    pub trust: NativeTrustVerdict,
}

pub struct NativeHubPresenter;

/// Typed application API for a single Core native owner. GUI and MCP hold
/// clones of this façade, not independent workflow or download state.
#[derive(Clone)]
pub struct NativeHubApi {
    owner: std::sync::Arc<crate::ai_runtime::native_service::AiHubNativeService>,
}

impl NativeHubApi {
    pub(crate) async fn select_rvc_engine(
        &self,
        model: &crate::settings::InstalledWorkerReference,
    ) -> Result<(), String> {
        self.owner
            .ensure_rvc_selection(Some(model))
            .await
            .map(|_| ())
    }
    pub(crate) async fn prepare_tts_dependencies(
        &self,
        model: &crate::settings::SpeechModelReference,
    ) -> Result<(), String> {
        self.owner.prepare_tts_dependencies(model).await
    }
    pub(crate) async fn validate_voice_set(
        &self,
        selection: &crate::ai_runtime::voice_set::VoiceSetReference,
    ) -> Result<(), String> {
        self.owner.validate_voice_set(selection).await
    }

    pub(crate) async fn validate_tts_conversion(
        &self,
        model: &crate::settings::SpeechModelReference,
        enabled: bool,
    ) -> Result<(), String> {
        self.owner.prepare_tts_conversion(model, enabled).await
    }

    pub(crate) async fn speech_selection_suggestion(
        &self,
        service: crate::ai_runtime::AiService,
        model: &crate::settings::SpeechModelReference,
    ) -> Result<Option<(String, crate::settings::WorkerExecutionPreference)>, String> {
        self.owner.speech_selection_suggestion(service, model).await
    }

    pub(crate) async fn apply_knowledge_selection(
        &self,
        runtime: std::sync::Arc<crate::knowledge::runtime::KnowledgeRuntime>,
        expected: Option<crate::settings::NativeKnowledgeSelection>,
        next: Option<crate::settings::NativeKnowledgeSelection>,
    ) -> Result<(), String> {
        let owner = self.owner.clone();
        tokio::spawn(async move {
            owner
                .apply_knowledge_selection(&runtime, expected, next)
                .await
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn preview_worker_weights(
        &self,
        request: crate::ai_runtime::native_worker_weights::WorkerModelRequest,
        paths: std::collections::BTreeMap<String, std::path::PathBuf>,
    ) -> Result<
        (
            crate::ai_runtime::native_worker_weights::WorkerModelRequest,
            crate::ai_runtime::native_worker_weights::WorkerWeightsPlan,
        ),
        String,
    > {
        self.owner.preview_worker_weights(request, paths).await
    }

    pub async fn worker_weights_plan(
        &self,
        request: &crate::ai_runtime::native_worker_weights::WorkerModelRequest,
    ) -> Result<crate::ai_runtime::native_worker_weights::WorkerWeightsPlan, String> {
        self.owner.worker_weights_plan(request).await
    }

    pub async fn start_worker_weights(
        &self,
        request: &crate::ai_runtime::native_worker_weights::WorkerModelRequest,
    ) -> Result<uuid::Uuid, String> {
        self.owner.start_worker_weights(request).await
    }

    pub async fn start_indexed_worker(
        &self,
        request: &crate::ai_runtime::native_worker_weights::WorkerModelRequest,
        backend: NativeBackend,
        gpu_luid: Option<&str>,
    ) -> Result<crate::ai_runtime::native_model::NativeModelSnapshot, String> {
        self.owner
            .start_indexed_worker(request, backend, gpu_luid)
            .await
    }

    pub async fn stop_indexed_worker(&self, session_id: uuid::Uuid) -> Result<(), String> {
        self.owner.stop_indexed_worker(session_id).await
    }

    pub(crate) async fn infer_worker_probe(
        &self,
        session_id: uuid::Uuid,
        probe: crate::ai_runtime::native_worker_package::WorkerProbe,
    ) -> Result<serde_json::Value, String> {
        self.owner.infer_worker_probe(session_id, probe).await
    }

    pub fn cuda_runtime_plan(&self) -> crate::ai_runtime::native_worker_runtime::CudaRuntimePlan {
        self.owner.cuda_runtime_plan()
    }

    pub fn tensorrt_runtime_plan(
        &self,
    ) -> crate::ai_runtime::native_worker_runtime::TensorRtRuntimePlan {
        self.owner.tensorrt_runtime_plan()
    }

    pub async fn start_tensorrt_runtime_install(
        &self,
        revision: &str,
        license_accepted: bool,
    ) -> Result<uuid::Uuid, String> {
        self.owner
            .start_tensorrt_runtime_install(revision, license_accepted)
            .await
    }

    pub async fn start_cuda_runtime_install(&self, revision: &str) -> Result<uuid::Uuid, String> {
        self.owner.start_cuda_runtime_install(revision).await
    }

    pub async fn download_operation(
        &self,
        id: uuid::Uuid,
    ) -> Option<crate::ai_runtime::native_service::NativeDownloadStatus> {
        self.owner.download_operation(id).await
    }

    pub async fn start_voice_set_import(
        &self,
        path: std::path::PathBuf,
    ) -> Result<uuid::Uuid, String> {
        self.owner.start_voice_set_import(path).await
    }
    pub async fn preview_legacy_models(
        &self,
        request: crate::ai_runtime::legacy_models::LegacyModelsRequest,
    ) -> Result<crate::ai_runtime::legacy_models::LegacyModelsPlan, String> {
        self.owner.preview_legacy_models(request).await
    }

    pub async fn start_legacy_models_migration(
        &self,
        request: crate::ai_runtime::legacy_models::LegacyModelsRequest,
        confirmation: String,
    ) -> Result<uuid::Uuid, String> {
        self.owner
            .start_legacy_models_migration(request, confirmation)
            .await
    }

    pub async fn export_voice_set(
        &self,
        identity: crate::ai_runtime::voice_set::VoiceSetReference,
        path: std::path::PathBuf,
    ) -> Result<(), String> {
        self.owner.export_voice_set(identity, path).await
    }

    pub async fn create_voice_set_archive(
        &self,
        draft: crate::ai_runtime::voice_set::VoiceSetDraft,
        path: std::path::PathBuf,
    ) -> Result<crate::ai_runtime::voice_set::VoiceSetReference, String> {
        self.owner.create_voice_set_archive(draft, path).await
    }

    pub async fn refresh_voice_sets(&self) -> Result<(), String> {
        self.owner.refresh_voice_sets().await
    }
    pub async fn voice_set_plan(
        &self,
        selection: &crate::ai_runtime::voice_set::VoiceSetReference,
    ) -> Result<crate::ai_runtime::voice_set_distribution::VoiceSetInstallPlan, String> {
        self.owner.voice_set_plan(selection).await
    }
    pub async fn start_voice_set_install(
        &self,
        selection: &crate::ai_runtime::voice_set::VoiceSetReference,
        confirmation: &str,
    ) -> Result<uuid::Uuid, String> {
        self.owner
            .start_voice_set_install(selection, confirmation)
            .await
    }

    pub async fn refresh_worker_index(&self) -> Result<(), String> {
        self.owner.refresh_worker_index().await
    }

    pub async fn indexed_catalog(
        &self,
    ) -> Result<crate::ai_runtime::native_worker_package::IndexedCatalog, String> {
        self.owner.indexed_catalog().await
    }

    pub async fn worker_catalog(
        &self,
    ) -> Result<crate::ai_runtime::native_worker_package::IndexedCatalog, String> {
        self.owner.worker_catalog().await
    }

    pub async fn voice_set_inventory(
        &self,
    ) -> Result<crate::ai_runtime::voice_set::VoiceSetInventory, String> {
        self.owner.voice_set_inventory().await
    }

    pub async fn worker_packages(
        &self,
    ) -> Result<
        Vec<(
            crate::ai_runtime::native_worker_package::WorkerPackage,
            bool,
        )>,
        String,
    > {
        self.owner.worker_packages().await
    }

    pub async fn worker_package_plan(
        &self,
        package_id: &str,
        archive_sha256: &str,
    ) -> Result<crate::ai_runtime::native_worker_package::WorkerPackagePlan, String> {
        self.owner
            .worker_package_plan(package_id, archive_sha256)
            .await
    }

    pub async fn preview_worker_recipe(
        &self,
        selection: crate::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
    ) -> Result<crate::ai_runtime::native_worker_recipe::WorkerRecipePlan, String> {
        self.owner.preview_worker_recipe(selection).await
    }

    pub async fn prepare_worker_update(
        &self,
        id: &str,
        digest: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::ai_runtime::native_worker_recipe::WorkerRecipePlan, String> {
        self.owner.prepare_worker_update(id, digest, cancel).await
    }

    pub async fn remove_worker(
        &self,
        id: &str,
        digest: &str,
        model: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.owner.remove_worker(id, digest, model).await
    }

    pub async fn stop_service_worker(
        &self,
        service: crate::ai_runtime::AiService,
        model: &crate::settings::InstalledWorkerReference,
        generation: uuid::Uuid,
    ) -> Result<(), String> {
        self.owner
            .stop_service_worker(service, model, generation)
            .await
    }

    pub async fn discover_recipe_rvc(
        &self,
        selection: crate::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
        revision: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::ai_runtime::native_worker_recipe::WorkerRecipePlan, String> {
        self.owner
            .discover_recipe_rvc(selection, revision, cancel)
            .await
    }

    pub(crate) async fn install_reviewed_worker_recipe(
        &self,
        selection: crate::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
        revision: &str,
        license_accepted: bool,
        cancel: &tokio_util::sync::CancellationToken,
        knowledge: Option<&crate::knowledge::runtime::KnowledgeRuntime>,
    ) -> Result<crate::ai_runtime::native_worker_recipe::WorkerRecipeInstallOutcome, String> {
        self.owner
            .install_reviewed_worker_recipe(
                selection,
                revision,
                license_accepted,
                cancel,
                knowledge,
            )
            .await
    }

    pub async fn install_worker_recipe(
        &self,
        package_id: &str,
        archive_sha256: &str,
    ) -> Result<bool, String> {
        self.owner
            .install_worker_recipe(package_id, archive_sha256, None)
            .await
    }

    pub async fn save_worker_configuration(
        &self,
        request: &crate::ai_runtime::native_worker_weights::WorkerModelRequest,
        execution: Option<(NativeBackend, Option<String>)>,
        edits: Vec<crate::settings::WorkerInferenceEdit>,
        conversions: Vec<crate::settings::WorkerVoiceConversionEdit>,
    ) -> Result<crate::ai_runtime::native_worker_package::WorkerPackagePlan, String> {
        self.owner
            .save_worker_configuration(request, execution, edits, conversions)
            .await
    }

    pub async fn save_worker_inference(
        &self,
        request: &crate::ai_runtime::native_worker_weights::WorkerModelRequest,
        edit: crate::settings::WorkerInferenceEdit,
    ) -> Result<crate::ai_runtime::native_worker_package::WorkerPackagePlan, String> {
        self.owner.save_worker_inference(request, edit).await
    }

    pub async fn save_worker_execution(
        &self,
        package_id: &str,
        archive_sha256: &str,
        model_id: &str,
        backend: NativeBackend,
        gpu_luid: Option<&str>,
    ) -> Result<crate::ai_runtime::native_worker_package::SavedWorkerExecution, String> {
        self.owner
            .save_worker_execution(package_id, archive_sha256, model_id, backend, gpu_luid)
            .await
    }

    pub async fn prepare_worker_package(
        &self,
        package_id: &str,
        archive_sha256: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<bool, String> {
        self.owner
            .install_worker_package_cancellable(package_id, archive_sha256, None, cancel)
            .await
    }

    pub async fn install_worker_package(
        &self,
        package_id: &str,
        archive_sha256: &str,
        backend: Option<NativeBackend>,
    ) -> Result<bool, String> {
        self.owner
            .install_worker_package(package_id, archive_sha256, backend)
            .await
    }

    pub fn new(
        owner: std::sync::Arc<crate::ai_runtime::native_service::AiHubNativeService>,
    ) -> Self {
        Self { owner }
    }

    pub async fn snapshot(&self) -> Result<NativeWorkflowSnapshot, String> {
        self.owner.snapshot().await
    }

    pub async fn refresh(&self) -> Result<NativeWorkflowSnapshot, String> {
        self.owner.refresh().await
    }

    pub async fn cleanup_runtime(&self) -> Result<usize, String> {
        self.owner.cleanup_runtime().await
    }

    pub async fn preview_download(
        &self,
        request: &crate::ai_runtime::native_download_operation::NativeDownloadSelection,
    ) -> Result<crate::ai_runtime::native_https::NativeInstallPlan, String> {
        self.owner.preview_download(request).await
    }

    pub fn authorized_releases(
        &self,
    ) -> Result<Vec<crate::ai_runtime::native_trust::NativeAuthorizedRelease>, String> {
        self.owner.authorized_releases()
    }

    pub async fn refresh_releases(&self) -> Result<(), String> {
        self.owner.refresh_releases().await
    }

    pub async fn select(
        &self,
        model: &str,
        manifest: &str,
        backend: NativeBackend,
    ) -> Result<(), String> {
        self.owner.select(model, manifest, backend).await
    }

    pub async fn activate_exact_for_service(
        &self,
        service: crate::ai_runtime::native_speech::NativeSpeechKind,
        model: &str,
        revision: &str,
    ) -> Result<crate::ai_runtime::native_model::NativeModelSnapshot, String> {
        self.owner
            .activate_exact_for_service(service, model, revision)
            .await
    }

    pub async fn activate_generic_exact(
        &self,
        model: &str,
        revision: &str,
    ) -> Result<crate::ai_runtime::native_model::NativeModelSnapshot, String> {
        self.owner.activate_generic_exact(model, revision).await
    }

    pub async fn deactivate_generic_exact(
        &self,
        model: &str,
        revision: &str,
    ) -> Result<(), String> {
        self.owner.deactivate_generic_exact(model, revision).await
    }

    pub async fn deactivate_exact_for_service(
        &self,
        service: crate::ai_runtime::native_speech::NativeSpeechKind,
        model: &str,
        revision: &str,
    ) -> Result<(), String> {
        self.owner
            .deactivate_exact_for_service(service, model, revision)
            .await
    }

    pub async fn start_download(
        &self,
        request: crate::ai_runtime::native_download_operation::NativeDownloadSelection,
    ) -> Result<uuid::Uuid, String> {
        self.owner.start_download(request).await
    }

    pub async fn cancel_download(&self) -> bool {
        self.owner.cancel_download().await
    }

    pub async fn cancel_download_at(&self, id: uuid::Uuid) -> bool {
        self.owner.cancel_download_at(id).await
    }

    pub fn download_snapshot(&self) -> crate::ai_runtime::native_service::NativeDownloadStatus {
        self.owner.download_snapshot()
    }

    pub fn observe_inventory(&self) -> tokio::sync::watch::Receiver<u64> {
        self.owner.observe_inventory()
    }

    pub fn observe_download(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::ai_runtime::native_service::NativeDownloadStatus> {
        self.owner.observe_download()
    }

    pub async fn refresh_worker(&self) -> Result<(), String> {
        self.owner.refresh_worker().await
    }
}

impl NativeHubPresenter {
    pub fn project(snapshot: NativeWorkflowSnapshot) -> NativeHubView {
        let trust = snapshot.trust;
        let inventory = NativeRevisionPresenter::project(snapshot.inventory);
        let invalid_selection = inventory
            .selections
            .iter()
            .any(|item| item.manifest_state != NativeSelectionManifestState::Present);
        let service_workers = snapshot.service_workers;
        let active = snapshot.active_revision;
        let worker = snapshot.worker.as_ref().map(NativeModelPresenter::project);
        let mut revisions = Vec::new();
        for item in inventory.models {
            for backend in item.backends {
                let selected = inventory.selections.iter().any(|selection| {
                    selection.model_id == item.model_id
                        && selection.manifest_sha256 == item.manifest_sha256
                        && selection.backend == backend
                });
                let is_selected_revision =
                    |choice: &crate::ai_runtime::native_revisions::NativeRevisionChoice| {
                        choice.model_id == item.model_id
                            && choice.backend == backend
                            && hex_digest(choice.manifest_sha256) == item.manifest_sha256
                    };
                let running = active.as_ref().is_some_and(is_selected_revision)
                    || service_workers
                        .iter()
                        .any(|session| is_selected_revision(&session.choice));
                let active_services = service_workers
                    .iter()
                    .filter(|session| is_selected_revision(&session.choice))
                    .map(|session| session.service)
                    .collect::<Vec<_>>();
                let observed_phase = if running {
                    worker
                        .as_ref()
                        .filter(|worker| {
                            worker.model_id == item.model_id && worker.backend == backend
                        })
                        .map(|worker| worker.phase)
                        .or_else(|| {
                            service_workers
                                .iter()
                                .find(|session| is_selected_revision(&session.choice))
                                .and_then(|session| {
                                    session.worker.as_ref().map(|worker| worker.phase)
                                })
                        })
                } else {
                    None
                };
                revisions.push(NativeHubRevision {
                    model_id: item.model_id.clone(),
                    display_name: item.display_name.clone(),
                    package_version: item.package_version.clone(),
                    manifest_sha256: item.manifest_sha256.clone(),
                    backend,
                    selected,
                    active: running,
                    active_services,
                    observed_phase,
                    trust: trust
                        .iter()
                        .find(|entry| {
                            entry.model_id == item.model_id
                                && hex_digest(entry.manifest_sha256) == item.manifest_sha256
                        })
                        .map_or(NativeTrustVerdict::Missing, |entry| entry.verdict.clone()),
                });
            }
        }
        NativeHubView {
            revisions,
            has_active_worker: active.is_some() || !service_workers.is_empty(),
            invalid_selection,
        }
    }
}

fn hex_digest(value: [u8; 32]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_runtime::{
        native_model::NativeModelSnapshot,
        native_revisions::{
            NativeRevisionChoice, NativeRevisionMetadata, NativeRevisionOverview,
            NativeSelectionMetadata,
        },
        native_workflow::NativeRevisionTrust,
    };
    use uuid::Uuid;

    #[test]
    fn signed_approval_is_scoped_to_exact_model_and_revision() {
        let first = [0x11; 32];
        let second = [0x22; 32];
        let view = NativeHubPresenter::project(NativeWorkflowSnapshot {
            inventory: NativeRevisionOverview {
                revisions: [first, second]
                    .into_iter()
                    .map(|digest| NativeRevisionMetadata {
                        model_id: "voice".into(),
                        display_name: "Voice".into(),
                        package_version: "1".into(),
                        manifest_sha256: digest,
                        backends: vec![NativeBackend::Cpu],
                        speech_services: vec![],
                    })
                    .collect(),
                selections: vec![],
            },
            trust: vec![NativeRevisionTrust {
                model_id: "voice".into(),
                manifest_sha256: first,
                verdict: NativeTrustVerdict::Authorized {
                    publisher_id: "author".into(),
                },
            }],
            active_revision: None,
            worker: None,
            service_workers: Vec::new(),
        });
        assert!(matches!(
            view.revisions[0].trust,
            NativeTrustVerdict::Authorized { .. }
        ));
        assert_eq!(view.revisions[1].trust, NativeTrustVerdict::Missing);
        assert!(!view.has_active_worker);
    }

    #[test]
    fn a_new_selection_does_not_redirect_the_resident_worker() {
        let old = [1; 32];
        let new = [2; 32];
        let view = NativeHubPresenter::project(NativeWorkflowSnapshot {
            trust: Vec::new(),
            inventory: NativeRevisionOverview {
                revisions: [old, new]
                    .into_iter()
                    .map(|digest| NativeRevisionMetadata {
                        model_id: "voice".into(),
                        display_name: "Voice".into(),
                        package_version: "1".into(),
                        manifest_sha256: digest,
                        backends: vec![NativeBackend::Cpu],
                        speech_services: vec![],
                    })
                    .collect(),
                selections: vec![NativeSelectionMetadata {
                    choice: NativeRevisionChoice {
                        model_id: "voice".into(),
                        manifest_sha256: new,
                        backend: NativeBackend::Cpu,
                    },
                    manifest_state: NativeSelectionManifestState::Present,
                }],
            },
            active_revision: Some(NativeRevisionChoice {
                model_id: "voice".into(),
                manifest_sha256: old,
                backend: NativeBackend::Cpu,
            }),
            worker: Some(NativeModelSnapshot {
                model_id: "voice".into(),
                backend: NativeBackend::Cpu,
                session_id: Uuid::new_v4(),
                phase: NativePhase::Ready,
                last_failure: None,
            }),
            service_workers: Vec::new(),
        });
        assert!(view.has_active_worker);
        assert!(!view.invalid_selection);
        assert!(view.revisions[0].active);
        assert!(!view.revisions[0].selected);
        assert_eq!(view.revisions[0].observed_phase, Some(NativePhase::Ready));
        assert!(view.revisions[1].selected);
        assert!(!view.revisions[1].active);
        assert_eq!(view.revisions[1].observed_phase, None);
    }

    #[test]
    fn missing_selected_version_is_not_promoted_to_ready() {
        let view = NativeHubPresenter::project(NativeWorkflowSnapshot {
            trust: Vec::new(),
            inventory: NativeRevisionOverview {
                revisions: Vec::new(),
                selections: vec![NativeSelectionMetadata {
                    choice: NativeRevisionChoice {
                        model_id: "voice".into(),
                        manifest_sha256: [7; 32],
                        backend: NativeBackend::Cuda,
                    },
                    manifest_state: NativeSelectionManifestState::Missing,
                }],
            },
            active_revision: None,
            worker: None,
            service_workers: Vec::new(),
        });
        assert!(view.invalid_selection);
        assert!(!view.has_active_worker);
        assert!(view.revisions.is_empty());
    }
}

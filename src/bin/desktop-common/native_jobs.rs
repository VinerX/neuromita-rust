use super::contracts::{
    HubWorkerAction, Update, VoiceSetAction, VoiceSetUpdate, WorkerBrowserCommand,
    WorkerBrowserUpdate,
};
use super::receipt_task::{ReceiptTask, VoiceSetOperation, WorkerOperation};
use neuromita::{
    ai_runtime::{
        native_download_operation::NativeDownloadSelection, native_model::NativeBackend,
        native_service::NativeDownloadStatus, native_worker_package::IndexedCatalog,
        native_worker_weights::WorkerModelRequest, native_workflow::NativeWorkflowSnapshot,
    },
    presentation::{NativeHubApi, SettingsPresenter, native_download::NativeDownloadPresenter},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::watch,
    task::{JoinError, JoinSet},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

impl HubWorkerAction {
    fn recipe_cancellable(&self) -> bool {
        matches!(
            self,
            Self::Browse(
                WorkerBrowserCommand::PrepareRecipe { .. }
                    | WorkerBrowserCommand::DiscoverRecipeRvc { .. }
                    | WorkerBrowserCommand::ConfirmRecipe { .. }
            )
        )
    }

    async fn run(
        self,
        selection: WorkerBrowserSelection,
        native: NativeHubApi,
        settings: Arc<neuromita::presentation::SettingsPresenter>,
        cancel: CancellationToken,
    ) -> Result<WorkerBrowserUpdate, String> {
        match self {
            Self::Browse(action) => selection.run(native, settings, action, cancel).await,
            Self::SelectKnowledge(service, model) => {
                settings
                    .select_indexed_knowledge_model(&native, service, model)
                    .await?;
                Ok(WorkerBrowserUpdate::KnowledgeSelected)
            }
            Self::ConfigureKnowledge {
                expected,
                selection,
            } => {
                settings
                    .apply_native_knowledge(&native, Some(expected), Some(selection))
                    .await?;
                Ok(WorkerBrowserUpdate::KnowledgeSelected)
            }
        }
    }
}

#[derive(Clone, Default)]
struct WorkerBrowserSelection {
    reviewed: Option<Box<WorkerModelRequest>>,
}

impl WorkerBrowserSelection {
    fn reviewed(&self, request: &WorkerModelRequest) -> Result<&WorkerModelRequest, String> {
        self.reviewed
            .as_deref()
            .filter(|reviewed| {
                reviewed.package_id == request.package_id
                    && reviewed.archive_sha256 == request.archive_sha256
                    && reviewed.model_id == request.model_id
            })
            .ok_or_else(|| "Сначала проверьте план весов этой модели".to_owned())
    }

    async fn run(
        self,
        owner: NativeHubApi,
        settings: Arc<neuromita::presentation::SettingsPresenter>,
        action: WorkerBrowserCommand,
        cancel: CancellationToken,
    ) -> Result<WorkerBrowserUpdate, String> {
        match action {
            WorkerBrowserCommand::Plan { id, digest } => owner
                .worker_package_plan(&id, &digest)
                .await
                .map(|plan| WorkerBrowserUpdate::Plan(Box::new(plan))),
            WorkerBrowserCommand::Install {
                id,
                digest,
                backend,
            } => owner
                .install_worker_package(&id, &digest, backend)
                .await
                .map(|reused| WorkerBrowserUpdate::Installed {
                    reused,
                    warning: None,
                }),
            WorkerBrowserCommand::PrepareRecipe {
                id,
                digest,
                model,
                update,
            } => {
                if update {
                    let plan = owner.prepare_worker_update(&id, &digest, &cancel).await?;
                    return Ok(WorkerBrowserUpdate::RecipePrepared {
                        package: None,
                        selection: plan.selection.clone(),
                        review: Ok(Box::new(plan)),
                        already_installed: false,
                    });
                }
                let mut selection =
                    neuromita::ai_runtime::native_worker_recipe::WorkerRecipeSelection {
                        model_ids: Vec::new(),
                        include_rvc: false,
                        replace_archive: None,
                        package_id: id,
                        archive_sha256: digest,
                    };
                owner
                    .prepare_worker_package(
                        &selection.package_id,
                        &selection.archive_sha256,
                        &cancel,
                    )
                    .await?;
                if cancel.is_cancelled() {
                    return Err("Installation cancelled".into());
                }
                let package = owner
                    .worker_package_plan(&selection.package_id, &selection.archive_sha256)
                    .await?;
                selection.include_rvc = selection.rvc_offer()
                    == Some(neuromita::ai_runtime::native_worker_recipe::RvcOffer::Recommended)
                    && !package.rvc_available;
                selection.model_ids = package.initial_recipe_models(model.as_deref())?;
                let review = owner
                    .preview_worker_recipe(selection.clone())
                    .await
                    .map(Box::new);
                let already_installed = review
                    .as_ref()
                    .is_ok_and(|plan| plan.already_installed(&package));
                Ok(WorkerBrowserUpdate::RecipePrepared {
                    package: Some(Box::new(package)),
                    selection,
                    review,
                    already_installed,
                })
            }
            WorkerBrowserCommand::DiscoverRecipeRvc {
                selection,
                revision,
            } => owner
                .discover_recipe_rvc(selection, &revision, &cancel)
                .await
                .map(|plan| WorkerBrowserUpdate::RecipePlan(Box::new(plan))),
            WorkerBrowserCommand::PreviewRecipe(selection) => owner
                .preview_worker_recipe(selection)
                .await
                .map(|plan| WorkerBrowserUpdate::RecipePlan(Box::new(plan))),
            WorkerBrowserCommand::ConfirmRecipe {
                selection,
                revision,
                license_accepted,
            } => settings
                .install_reviewed_worker_recipe(
                    &owner,
                    selection,
                    &revision,
                    license_accepted,
                    &cancel,
                )
                .await
                .map(|outcome| WorkerBrowserUpdate::Installed {
                    reused: outcome.reused,
                    warning: outcome.warning,
                }),
            WorkerBrowserCommand::InstallRecipe { id, digest } => owner
                .install_worker_recipe(&id, &digest)
                .await
                .map(|reused| WorkerBrowserUpdate::Installed {
                    reused,
                    warning: None,
                }),
            WorkerBrowserCommand::SaveConfiguration {
                request,
                execution,
                edits,
                conversions,
            } => owner
                .save_worker_configuration(&request, execution, edits, conversions)
                .await
                .map(|plan| WorkerBrowserUpdate::Plan(Box::new(plan))),
            WorkerBrowserCommand::SaveInference { request, edit } => owner
                .save_worker_inference(&request, edit)
                .await
                .map(|plan| WorkerBrowserUpdate::Plan(Box::new(plan))),
            WorkerBrowserCommand::InstallRuntime(dependency) => {
                use neuromita::ai_runtime::native_worker_package::WorkerBackendDependency;
                let mut updates = owner.observe_download();
                let operation = match dependency {
                    WorkerBackendDependency::CudaRuntime => {
                        owner
                            .start_cuda_runtime_install(owner.cuda_runtime_plan().revision)
                            .await?
                    }
                    WorkerBackendDependency::TensorRtRtx => {
                        owner
                            .start_tensorrt_runtime_install(
                                owner.tensorrt_runtime_plan().revision,
                                true,
                            )
                            .await?
                    }
                };
                loop {
                    if let Some(status) = owner.download_operation(operation).await {
                        match status.succeeded {
                            Some(true) => {
                                return Ok(WorkerBrowserUpdate::RuntimeInstalled(
                                    dependency,
                                    status.reused.unwrap_or(false),
                                ));
                            }
                            Some(false) => {
                                return Err(format!(
                                    "Установка бэкенда завершилась ошибкой: {}",
                                    status.failure_code.unwrap_or("install_failed")
                                ));
                            }
                            None => {}
                        }
                    }
                    updates.changed().await.map_err(|error| error.to_string())?;
                }
            }
            WorkerBrowserCommand::PreviewWeights { request, paths } => {
                let (request, plan) = owner.preview_worker_weights(request, paths).await?;
                Ok(WorkerBrowserUpdate::WeightsPlan(plan, Box::new(request)))
            }
            WorkerBrowserCommand::InstallWeights(request) => {
                let mut updates = owner.observe_download();
                let operation = owner.start_worker_weights(self.reviewed(&request)?).await?;
                loop {
                    if let Some(status) = owner.download_operation(operation).await {
                        match status.succeeded {
                            Some(true) => {
                                return Ok(WorkerBrowserUpdate::Installed {
                                    reused: status.reused.unwrap_or(false),
                                    warning: None,
                                });
                            }
                            Some(false) => {
                                return Err(format!(
                                    "Weights installation failed: {}",
                                    status.failure_code.unwrap_or("install_failed")
                                ));
                            }
                            None => {}
                        }
                    }
                    updates.changed().await.map_err(|error| error.to_string())?;
                }
            }
            WorkerBrowserCommand::SaveExecution {
                request,
                backend,
                gpu_luid,
            } => {
                let choice = owner
                    .save_worker_execution(
                        &request.package_id,
                        &request.archive_sha256,
                        &request.model_id,
                        backend,
                        gpu_luid.as_deref(),
                    )
                    .await?;
                Ok(WorkerBrowserUpdate::ExecutionSaved(
                    request.model_id,
                    choice,
                ))
            }
            WorkerBrowserCommand::Start {
                request,
                backend,
                gpu_luid,
            } => {
                let mut request = self.reviewed(&request)?.clone();
                if backend == NativeBackend::Trt {
                    request.tensorrt = Some(
                        owner
                            .worker_package_plan(&request.package_id, &request.archive_sha256)
                            .await?
                            .tensorrt
                            .ok_or("Сначала установите DLL TensorRT-RTX")?,
                    );
                }
                owner
                    .start_indexed_worker(&request, backend, gpu_luid.as_deref())
                    .await
                    .map(WorkerBrowserUpdate::Started)
            }
            WorkerBrowserCommand::Stop(session) => owner
                .stop_indexed_worker(session)
                .await
                .map(|()| WorkerBrowserUpdate::Stopped),
            WorkerBrowserCommand::StopService(service, model, generation) => owner
                .stop_service_worker(service, &model, generation)
                .await
                .map(|()| WorkerBrowserUpdate::Stopped),
            WorkerBrowserCommand::RemoveWorker { id, digest, model } => owner
                .remove_worker(&id, &digest, model.as_deref())
                .await
                .map(WorkerBrowserUpdate::Removed),
        }
    }
}

impl VoiceSetAction {
    async fn run(self, native: NativeHubApi) -> Result<VoiceSetUpdate, String> {
        match self {
            Self::Refresh => native
                .refresh_voice_sets()
                .await
                .map(|_| VoiceSetUpdate::Refreshed),
            Self::Import(path) => native
                .start_voice_set_import(path)
                .await
                .map(|_| VoiceSetUpdate::Requested),
            #[cfg(not(feature = "rune-ui"))]
            Self::Export(selection, path) => native
                .export_voice_set(selection, path)
                .await
                .map(|_| VoiceSetUpdate::Exported),
            Self::Preview(selection) => native
                .voice_set_plan(&selection)
                .await
                .map(VoiceSetUpdate::Plan),
            Self::Install(selection, confirmation) => native
                .start_voice_set_install(&selection, &confirmation)
                .await
                .map(|_| VoiceSetUpdate::Requested),
        }
    }
}

fn start_worker_operation(
    tasks: &mut ReceiptTask<WorkerOperation>,
    recipe_cancel: &mut Option<CancellationToken>,
    ticket: uuid::Uuid,
    action: HubWorkerAction,
    selection: WorkerBrowserSelection,
    native: NativeHubApi,
    settings: Arc<neuromita::presentation::SettingsPresenter>,
) -> Option<Update> {
    let cancel = CancellationToken::new();
    if !tasks.busy() {
        *recipe_cancel = action.recipe_cancellable().then(|| cancel.clone());
    }
    let operation = WorkerOperation(ticket);
    tasks.start(operation, async move {
        operation.finish(action.run(selection, native, settings, cancel).await)
    })
}

fn start_voice_operation(
    tasks: &mut ReceiptTask<VoiceSetOperation>,
    ticket: uuid::Uuid,
    action: VoiceSetAction,
    native: NativeHubApi,
) -> Option<Update> {
    let operation = VoiceSetOperation(ticket);
    tasks.start(operation, async move {
        operation.finish(action.run(native).await)
    })
}

fn publish_indexed_catalog(
    result: Result<neuromita::ai_runtime::native_worker_package::IndexedCatalog, String>,
    publish: &impl Fn(Update),
) {
    match result {
        Ok(catalog) => {
            tracing::debug!(
                packages = catalog.packages.len(),
                tts_choices = neuromita::presentation::ai_hub_catalog::indexed_speech_choices(
                    &catalog,
                    neuromita::ai_runtime::AiService::Tts
                )
                .len(),
                asr_choices = neuromita::presentation::ai_hub_catalog::indexed_speech_choices(
                    &catalog,
                    neuromita::ai_runtime::AiService::Asr
                )
                .len(),
                "publishing worker catalog"
            );
            publish(Update::IndexedCatalog(Box::new(catalog)));
        }
        Err(error) => {
            tracing::warn!(%error, "worker catalog refresh failed");
            publish(Update::WorkerCatalogError(error));
        }
    }
}

pub(super) async fn publish_native(native: &NativeHubApi, publish: &impl Fn(Update)) {
    match native.snapshot().await {
        Ok(snapshot) => publish(Update::NativeModels(Box::new(snapshot))),
        Err(error) => publish(Update::NativeError(format!(
            "Не удалось прочитать каталог нативных ревизий: {error}"
        ))),
    }
}

pub(super) fn publish_native_download(
    state: &neuromita::ai_runtime::native_service::NativeDownloadStatus,
    publish: &impl Fn(Update),
) {
    let view = NativeDownloadPresenter::status(state);
    publish(Update::NativeDownloadStatus {
        summary: view.summary,
        percent: view.percent,
        active: view.active,
        #[cfg(feature = "rune-ui")]
        cancel_target: view.cancel_target,
    });
}

#[derive(Default)]
struct IndexRefresh {
    receipt: Option<IndexReceipt>,
    last_success: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum IndexReceipt {
    Checking(Uuid),
    Publishing(Uuid),
}

impl IndexRefresh {
    fn admit(&mut self, ticket: Uuid) -> Result<(), String> {
        match self.receipt {
            Some(IndexReceipt::Checking(active) | IndexReceipt::Publishing(active))
                if active == ticket =>
            {
                Ok(())
            }
            Some(_) => Err("Worker update check already in progress".into()),
            None => {
                self.receipt = Some(IndexReceipt::Checking(ticket));
                Ok(())
            }
        }
    }
    fn can_check(&self) -> bool {
        !matches!(self.receipt, Some(IndexReceipt::Publishing(_)))
    }
    fn needs_check(&self) -> bool {
        self.can_check()
            && (self.receipt.is_some()
                || self
                    .last_success
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(300)))
    }
    fn checked(&mut self, result: Result<(), String>) -> Option<Update> {
        let ticket = match self.receipt.take() {
            Some(IndexReceipt::Checking(ticket)) => Some(ticket),
            None => None,
            Some(IndexReceipt::Publishing(_)) => {
                unreachable!("index check while catalog receipt is pending")
            }
        };
        match result {
            Ok(()) => {
                self.last_success = Some(Instant::now());
                self.receipt = ticket.map(IndexReceipt::Publishing);
                None
            }
            Err(error) => {
                tracing::warn!(%error, "worker release check failed");
                ticket.map(|ticket| WorkerOperation(ticket).finish(Err(error)))
            }
        }
    }
    fn published(&mut self, outcome: Result<WorkerBrowserUpdate, String>) -> Option<Update> {
        match self.receipt {
            Some(IndexReceipt::Publishing(ticket)) => {
                self.receipt = None;
                Some(WorkerOperation(ticket).finish(outcome))
            }
            _ => None,
        }
    }
}

pub(super) enum NativeEvent {
    Voice(Update),
    #[cfg(feature = "rune-ui")]
    VoiceInventory(Result<neuromita::ai_runtime::voice_set::VoiceSetInventory, String>),
    Index(Result<(), String>),
    Catalog(Result<IndexedCatalog, String>),
    Discovery(Result<NativeWorkflowSnapshot, String>),
    Worker(Update),
    Download(Result<(), watch::error::RecvError>),
    Inventory(Result<(), watch::error::RecvError>),
}

fn joined<T>(result: Result<Result<T, String>, JoinError>) -> Result<T, String> {
    result
        .map_err(|error| error.to_string())
        .and_then(|result| result)
}

/// Desktop-owned job lifetimes only. Model state and installation authority remain in NativeHubApi.
/// `next` yields a completion before any further await or publication.
pub(super) struct NativeJobs {
    owner: NativeHubApi,
    settings: Arc<SettingsPresenter>,
    installed: watch::Receiver<u64>,
    download: watch::Receiver<NativeDownloadStatus>,
    index_tasks: JoinSet<Result<(), String>>,
    index: IndexRefresh,
    catalog_tasks: JoinSet<Result<IndexedCatalog, String>>,
    catalog_dirty: bool,
    #[cfg(feature = "rune-ui")]
    voice_inventory: JoinSet<Result<neuromita::ai_runtime::voice_set::VoiceSetInventory, String>>,
    #[cfg(feature = "rune-ui")]
    voice_inventory_dirty: bool,
    discovery: JoinSet<Result<NativeWorkflowSnapshot, String>>,
    worker: ReceiptTask<WorkerOperation>,
    recipe_cancel: Option<CancellationToken>,
    voice: ReceiptTask<VoiceSetOperation>,
    selection: WorkerBrowserSelection,
}

pub(crate) fn native_backend(value: &str) -> Option<NativeBackend> {
    match value {
        "cpu" => Some(NativeBackend::Cpu),
        "cuda" => Some(NativeBackend::Cuda),
        "wgpu" => Some(NativeBackend::Wgpu),
        "onnx" => Some(NativeBackend::Onnx),
        "flex" => Some(NativeBackend::Flex),
        "trt" => Some(NativeBackend::Trt),
        _ => None,
    }
}

impl NativeJobs {
    pub(super) async fn cleanup_runtime(
        &self,
        #[cfg(feature = "rune-ui")] ticket: uuid::Uuid,
        publish: &impl Fn(Update),
    ) {
        let result = self.owner.cleanup_runtime().await;
        #[cfg(not(feature = "rune-ui"))]
        publish(Update::NativeRuntimeCleaned(result));
        #[cfg(feature = "rune-ui")]
        publish(Update::NativeRuntimeCleaned(ticket, result));
    }
    pub(super) async fn select_revision(
        &self,
        model_id: String,
        manifest_sha256: String,
        backend: String,
        publish: &impl Fn(Update),
    ) {
        let result = match native_backend(&backend) {
            Some(backend) => {
                self.owner
                    .select(&model_id, &manifest_sha256, backend)
                    .await
            }
            None => Err("Нативная ревизия или backend недоступны".into()),
        };
        publish_native(&self.owner, publish).await;
        if result.is_err() {
            publish(Update::NativeError(
                "Выбор отклонён: требуется проверенный источник и совместимый пакет".into(),
            ));
        }
    }
    pub(super) async fn activate_model(
        &self,
        model_id: String,
        service: String,
        revision: String,
        publish: &impl Fn(Update),
    ) {
        let result = match service.as_str() {
            "tts" => {
                self.owner
                    .activate_exact_for_service(
                        neuromita::ai_runtime::native_speech::NativeSpeechKind::Tts,
                        &model_id,
                        &revision,
                    )
                    .await
            }
            "asr" => {
                self.owner
                    .activate_exact_for_service(
                        neuromita::ai_runtime::native_speech::NativeSpeechKind::Asr,
                        &model_id,
                        &revision,
                    )
                    .await
            }
            "else" => {
                self.owner
                    .activate_generic_exact(&model_id, &revision)
                    .await
            }
            _ => Err("Модель не объявляет типизированный сервис".into()),
        };
        publish_native(&self.owner, publish).await;
        if result.is_err() {
            publish(Update::NativeError(
                "Не удалось подтвердить источник, целостность пакета или готовность worker".into(),
            ));
        }
    }
    pub(super) async fn stop_model(
        &self,
        service: String,
        model_id: String,
        revision: String,
        publish: &impl Fn(Update),
    ) {
        let result = match service.as_str() {
            "tts" => {
                self.owner
                    .deactivate_exact_for_service(
                        neuromita::ai_runtime::native_speech::NativeSpeechKind::Tts,
                        &model_id,
                        &revision,
                    )
                    .await
            }
            "asr" => {
                self.owner
                    .deactivate_exact_for_service(
                        neuromita::ai_runtime::native_speech::NativeSpeechKind::Asr,
                        &model_id,
                        &revision,
                    )
                    .await
            }
            "else" => {
                self.owner
                    .deactivate_generic_exact(&model_id, &revision)
                    .await
            }
            _ => Err("Невозможно остановить сервис с неизвестным типом".into()),
        };
        publish_native(&self.owner, publish).await;
        if result.is_err() {
            publish(Update::NativeError(
                "Завершение нативного worker не подтверждено".into(),
            ));
        }
    }
    pub(super) async fn install_package(
        &self,
        model_id: String,
        manifest_sha256: String,
        backend: String,
        publish: &impl Fn(Update),
    ) {
        let result = match native_backend(&backend) {
            Some(backend) => {
                self.owner
                    .start_download(NativeDownloadSelection {
                        model_id,
                        manifest_sha256,
                        backend,
                    })
                    .await
            }
            None => Err("Неизвестный native backend".into()),
        };
        if let Err(error) = result {
            publish(Update::NativeError(error));
        }
        publish_native_download(&self.owner.download_snapshot(), publish);
    }
    pub(super) async fn preview_package(
        &self,
        model_id: String,
        manifest_sha256: String,
        backend: String,
        publish: &impl Fn(Update),
    ) {
        let plan = match native_backend(&backend) {
            Some(backend) => {
                self.owner
                    .preview_download(&NativeDownloadSelection {
                        model_id,
                        manifest_sha256,
                        backend,
                    })
                    .await
            }
            None => Err("Неизвестный native backend".into()),
        };
        publish(Update::NativeInstallPlan(plan));
    }
    #[cfg(not(feature = "rune-ui"))]
    pub(super) async fn cancel_package(&self, publish: &impl Fn(Update)) {
        self.owner.cancel_download().await;
        publish_native_download(&self.owner.download_snapshot(), publish);
    }
    #[cfg(feature = "rune-ui")]
    pub(super) async fn cancel_package(&self, operation: Uuid, publish: &impl Fn(Update)) {
        self.owner.cancel_download_at(operation).await;
        publish_native_download(&self.owner.download_snapshot(), publish);
    }
    pub(super) async fn reconcile_worker(&self, publish: &impl Fn(Update)) {
        let lost = self.owner.refresh_worker().await.is_err();
        publish_native(&self.owner, publish).await;
        if lost {
            publish(Update::NativeError(
                "Связь с нативным worker прервана".into(),
            ));
        }
    }
    pub(super) async fn select_rvc_model(
        &mut self,
        model: neuromita::settings::InstalledWorkerReference,
    ) -> Result<(), String> {
        let result = self
            .settings
            .select_rvc_model(&self.owner, Some(model))
            .await;
        self.invalidate_catalog();
        result
    }
    #[cfg(not(feature = "rune-ui"))]
    pub(super) async fn set_voice_conversion(
        &mut self,
        model: neuromita::settings::SpeechModelReference,
        enabled: bool,
        publish: &impl Fn(Update),
    ) {
        let result = self
            .settings
            .set_tts_voice_conversion(&self.owner, &model, enabled)
            .await
            .map(|_| WorkerBrowserUpdate::VoiceConversionSaved);
        publish(Update::WorkerBrowser(result));
        self.invalidate_catalog();
    }

    pub(super) fn new(
        owner: NativeHubApi,
        settings: Arc<SettingsPresenter>,
        publish: &impl Fn(Update),
    ) -> Self {
        let mut jobs = Self {
            installed: owner.observe_inventory(),
            download: owner.observe_download(),
            owner,
            settings,
            index_tasks: JoinSet::new(),
            index: IndexRefresh::default(),
            catalog_tasks: JoinSet::new(),
            catalog_dirty: true,
            #[cfg(feature = "rune-ui")]
            voice_inventory: JoinSet::new(),
            #[cfg(feature = "rune-ui")]
            voice_inventory_dirty: true,
            discovery: JoinSet::new(),
            worker: ReceiptTask::new(),
            recipe_cancel: None,
            voice: ReceiptTask::new(),
            selection: WorkerBrowserSelection::default(),
        };
        jobs.start_index();
        publish_native_download(&jobs.download.borrow().clone(), publish);
        jobs.start_discovery();
        jobs
    }
    fn start_index(&mut self) {
        if self.index.can_check() && self.index_tasks.is_empty() {
            let owner = self.owner.clone();
            self.index_tasks
                .spawn(async move { owner.refresh_worker_index().await });
        }
    }
    fn start_discovery(&mut self) {
        if self.discovery.is_empty() {
            let owner = self.owner.clone();
            self.discovery.spawn(async move { owner.refresh().await });
        }
    }
    pub(super) fn refresh(&mut self) {
        self.start_index();
        self.start_discovery();
        self.invalidate_catalog();
    }
    pub(super) fn check_updates(&mut self, explicit: Option<Uuid>, publish: &impl Fn(Update)) {
        if let Some(ticket) = explicit
            && let Err(error) = self.index.admit(ticket)
        {
            publish(WorkerOperation(ticket).finish(Err(error)));
        }
        if self.index.needs_check() {
            self.start_index();
        }
    }
    pub(super) fn invalidate_catalog(&mut self) {
        self.catalog_dirty = true;
    }
    pub(super) fn drive(&mut self) {
        if self.catalog_dirty && self.catalog_tasks.is_empty() {
            self.catalog_dirty = false;
            let owner = self.owner.clone();
            self.catalog_tasks.spawn(async move {
                #[cfg(feature = "rune-ui")]
                {
                    owner.worker_catalog().await
                }
                #[cfg(not(feature = "rune-ui"))]
                {
                    owner.indexed_catalog().await
                }
            });
        }
        #[cfg(feature = "rune-ui")]
        if self.voice_inventory_dirty && self.voice_inventory.is_empty() {
            self.voice_inventory_dirty = false;
            let owner = self.owner.clone();
            self.voice_inventory
                .spawn(async move { owner.voice_set_inventory().await });
        }
    }
    pub(super) fn start_worker(&mut self, ticket: Uuid, action: HubWorkerAction) -> Option<Update> {
        start_worker_operation(
            &mut self.worker,
            &mut self.recipe_cancel,
            ticket,
            action,
            self.selection.clone(),
            self.owner.clone(),
            self.settings.clone(),
        )
    }
    pub(super) fn start_voice(&mut self, ticket: Uuid, action: VoiceSetAction) -> Option<Update> {
        start_voice_operation(&mut self.voice, ticket, action, self.owner.clone())
    }
    pub(super) fn cancel_recipe(&mut self, ticket: Uuid) {
        if self.worker.active() == Some(WorkerOperation(ticket))
            && let Some(cancel) = &self.recipe_cancel
        {
            cancel.cancel();
        }
    }
    pub(super) async fn next(&mut self) -> NativeEvent {
        tokio::select! {
            biased;
            Some(update) = self.voice.complete(), if self.voice.busy() => NativeEvent::Voice(update),
            Some(result) = async {
                #[cfg(feature = "rune-ui")]
                { self.voice_inventory.join_next().await }
                #[cfg(not(feature = "rune-ui"))]
                { std::future::pending::<Option<()>>().await }
            } => {
                #[cfg(feature = "rune-ui")]
                { NativeEvent::VoiceInventory(joined(result)) }
                #[cfg(not(feature = "rune-ui"))]
                { let _ = result; unreachable!() }
            },
            Some(result) = self.index_tasks.join_next(), if !self.index_tasks.is_empty() => NativeEvent::Index(joined(result)),
            Some(result) = self.catalog_tasks.join_next(), if !self.catalog_tasks.is_empty() => NativeEvent::Catalog(joined(result)),
            Some(result) = self.discovery.join_next(), if !self.discovery.is_empty() => NativeEvent::Discovery(joined(result)),
            Some(update) = self.worker.complete(), if self.worker.busy() => NativeEvent::Worker(update),
            changed = self.download.changed() => NativeEvent::Download(changed),
            changed = self.installed.changed() => NativeEvent::Inventory(changed),
        }
    }
    pub(super) async fn apply(
        &mut self,
        event: NativeEvent,
        publish: &impl Fn(Update),
    ) -> Result<(), String> {
        match event {
            NativeEvent::Voice(update) => {
                let refreshed = match &update {
                    #[cfg(feature = "rune-ui")]
                    Update::VoiceSetAt(_, result) => {
                        matches!(result, Ok(VoiceSetUpdate::Refreshed))
                    }
                    #[cfg(not(feature = "rune-ui"))]
                    Update::VoiceSet(result) => matches!(result, Ok(VoiceSetUpdate::Refreshed)),
                    _ => false,
                };
                publish(update);
                #[cfg(feature = "rune-ui")]
                {
                    self.voice_inventory_dirty |= refreshed;
                }
                #[cfg(not(feature = "rune-ui"))]
                {
                    self.catalog_dirty |= refreshed;
                }
            }
            #[cfg(feature = "rune-ui")]
            NativeEvent::VoiceInventory(result) => {
                if !self.voice_inventory_dirty {
                    publish(Update::VoiceSetInventory(result.map(Box::new)));
                }
            }
            NativeEvent::Index(result) => {
                self.catalog_dirty |= result.is_ok();
                if let Some(update) = self.index.checked(result) {
                    publish(update);
                }
            }
            NativeEvent::Catalog(result) => {
                if !self.catalog_dirty {
                    let outcome = result
                        .as_ref()
                        .map(|_| WorkerBrowserUpdate::UpdatesChecked)
                        .map_err(Clone::clone);
                    publish_indexed_catalog(result, publish);
                    if let Some(update) = self.index.published(outcome) {
                        publish(update);
                    }
                }
            }
            NativeEvent::Discovery(result) => match result {
                Ok(snapshot) => publish(Update::NativeModels(Box::new(snapshot))),
                Err(error) => publish(Update::NativeError(format!(
                    "Ошибка при обнаружении нативных моделей: {error}"
                ))),
            },
            NativeEvent::Worker(update) => {
                self.recipe_cancel = None;
                let result = match &update {
                    #[cfg(feature = "rune-ui")]
                    Update::WorkerBrowserAt(_, result) => result,
                    #[cfg(not(feature = "rune-ui"))]
                    Update::WorkerBrowser(result) => result,
                    _ => unreachable!("worker receipt type"),
                };
                if let Ok(WorkerBrowserUpdate::WeightsPlan(_, request)) = result {
                    self.selection.reviewed = Some(request.clone());
                }
                self.catalog_dirty |= matches!(result, Ok(update) if !matches!(update, WorkerBrowserUpdate::Plan(_) | WorkerBrowserUpdate::RecipePlan(_) | WorkerBrowserUpdate::WeightsPlan(..)));
                publish(update);
            }
            NativeEvent::Download(changed) => {
                changed.map_err(|_| "Native download observer closed")?;
                publish_native_download(&self.download.borrow_and_update().clone(), publish);
            }
            NativeEvent::Inventory(changed) => {
                changed.map_err(|_| "Installation inventory observation closed")?;
                let revision = *self.installed.borrow_and_update();
                tracing::debug!(revision, "refreshing catalog after verified installation");
                publish_native(&self.owner, publish).await;
                self.catalog_dirty = true;
                #[cfg(feature = "rune-ui")]
                {
                    self.voice_inventory_dirty = true;
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "rune-ui"))]
mod tests {
    use super::*;
    #[test]
    fn index_receipt_waits_for_catalog_and_rejects_conflicting_ticket() {
        let mut index = IndexRefresh::default();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        assert!(index.needs_check());
        index.admit(a).unwrap();
        index.admit(a).unwrap();
        assert!(index.admit(b).is_err());
        assert!(
            index
                .published(Ok(WorkerBrowserUpdate::UpdatesChecked))
                .is_none()
        );
        assert!(index.checked(Ok(())).is_none());
        assert!(!index.can_check());
        assert!(index.admit(b).is_err());
        index.admit(a).unwrap();
        assert!(
            matches!(index.published(Ok(WorkerBrowserUpdate::UpdatesChecked)), Some(Update::WorkerBrowserAt(ticket, Ok(WorkerBrowserUpdate::UpdatesChecked))) if ticket == a)
        );
        assert!(!index.needs_check());
        assert!(
            index
                .published(Ok(WorkerBrowserUpdate::UpdatesChecked))
                .is_none()
        );
        index.admit(b).unwrap();
        assert!(index.needs_check());
        assert!(
            matches!(index.checked(Err("network".into())), Some(Update::WorkerBrowserAt(ticket, Err(error))) if ticket == b && error == "network")
        );
        assert!(index.can_check());
    }
    #[test]
    fn index_receipt_reports_catalog_failure_once() {
        let mut index = IndexRefresh::default();
        let ticket = Uuid::new_v4();
        index.admit(ticket).unwrap();
        index.checked(Ok(()));
        assert!(
            matches!(index.published(Err("catalog".into())), Some(Update::WorkerBrowserAt(id, Err(error))) if id == ticket && error == "catalog")
        );
        assert!(index.published(Err("late".into())).is_none());
    }
}

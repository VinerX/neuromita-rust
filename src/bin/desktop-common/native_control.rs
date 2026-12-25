//! Serialized native lifecycle operations. Worker recipes and their cancellation
//! remain on the responsive side of the runtime in NativeJobs.
#[cfg(not(feature = "rune-ui"))]
use super::contracts::WorkerBrowserUpdate;
use super::{
    contracts::{NativeCommand, Update},
    native_jobs::{native_backend, publish_native, publish_native_download},
};
use neuromita::{
    ai_runtime::native_download_operation::NativeDownloadSelection,
    presentation::{NativeHubApi, SettingsPresenter},
};
use std::sync::Arc;
#[cfg(feature = "rune-ui")]
use uuid::Uuid;

pub(super) struct NativeControl {
    pub owner: NativeHubApi,
    pub settings: Arc<SettingsPresenter>,
}
impl NativeControl {
    pub(super) async fn execute(&self, command: NativeCommand, publish: &impl Fn(Update)) {
        match command {
            #[cfg(not(feature = "rune-ui"))]
            NativeCommand::SelectRvcModel(model) => match self.select_rvc_model(model).await {
                Ok(()) => publish(Update::AdminSaved),
                Err(error) => publish(Update::AdminError(error)),
            },
            #[cfg(feature = "rune-ui")]
            NativeCommand::SelectRvcModelAt(ticket, model) => {
                let result = self.select_rvc_model(model).await;
                publish(Update::RvcSelected(ticket, result));
            }
            #[cfg(not(feature = "rune-ui"))]
            NativeCommand::SetVoiceConversion(model, enabled) => {
                self.set_voice_conversion(model, enabled, publish).await;
            }
            #[cfg(not(feature = "rune-ui"))]
            NativeCommand::CleanupNativeRuntime => self.cleanup_runtime(publish).await,
            #[cfg(feature = "rune-ui")]
            NativeCommand::CleanupNativeRuntime(ticket) => {
                self.cleanup_runtime(ticket, publish).await
            }
            NativeCommand::SelectNativeRevision {
                model_id,
                manifest_sha256,
                backend,
            } => {
                self.select_revision(model_id, manifest_sha256, backend, publish)
                    .await
            }
            NativeCommand::ActivateNativeModel {
                model_id,
                service,
                revision,
            } => {
                self.activate_model(model_id, service, revision, publish)
                    .await
            }
            NativeCommand::StopNativeModel {
                service,
                model_id,
                revision,
            } => self.stop_model(service, model_id, revision, publish).await,
            NativeCommand::InstallNativePackage {
                model_id,
                manifest_sha256,
                backend,
            } => {
                self.install_package(model_id, manifest_sha256, backend, publish)
                    .await
            }
            NativeCommand::PreviewNativePackage {
                model_id,
                manifest_sha256,
                backend,
            } => {
                self.preview_package(model_id, manifest_sha256, backend, publish)
                    .await
            }
            #[cfg(not(feature = "rune-ui"))]
            NativeCommand::CancelNativePackageInstall => self.cancel_package(publish).await,
            #[cfg(feature = "rune-ui")]
            NativeCommand::CancelNativePackageInstall(operation) => {
                self.cancel_package(operation, publish).await
            }
        }
    }
    async fn cleanup_runtime(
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
    async fn select_revision(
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
    async fn activate_model(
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
    async fn stop_model(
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
    async fn install_package(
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
    async fn preview_package(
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
    async fn cancel_package(&self, publish: &impl Fn(Update)) {
        self.owner.cancel_download().await;
        publish_native_download(&self.owner.download_snapshot(), publish);
    }
    #[cfg(feature = "rune-ui")]
    async fn cancel_package(&self, operation: Uuid, publish: &impl Fn(Update)) {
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
    async fn select_rvc_model(
        &self,
        model: neuromita::settings::InstalledWorkerReference,
    ) -> Result<(), String> {
        let result = self
            .settings
            .select_rvc_model(&self.owner, Some(model))
            .await;
        result
    }
    #[cfg(not(feature = "rune-ui"))]
    async fn set_voice_conversion(
        &self,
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
    }
}

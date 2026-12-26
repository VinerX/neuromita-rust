//! Serialized native lifecycle operations. Worker recipes and their cancellation
//! remain on the responsive side of the runtime in NativeJobs.
#[cfg(not(feature = "rune-ui"))]
use super::contracts::WorkerBrowserUpdate;
use super::{
    contracts::{NativeCommand, Update},
    native_jobs::publish_native_download,
};
use neuromita::presentation::{NativeHubApi, SettingsPresenter};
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
        if self.owner.refresh_worker().await.is_err() {
            publish(Update::NativeError(
                "Связь с нативным worker прервана".into(),
            ));
        }
    }
    async fn select_rvc_model(
        &self,
        model: neuromita::settings::InstalledWorkerReference,
    ) -> Result<(), String> {
        self.settings
            .select_rvc_model(&self.owner, Some(model))
            .await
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

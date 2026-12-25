//! Single UI read projection of Core-owned worker and voice catalogs.
//! Browser selection, pending commands and render state do not belong here.
mod choices;
pub(super) use choices::{Choice, SpeechPickerProjection};
use neuromita::{
    ai_runtime::{
        AiService,
        native_model::NativeBackend,
        native_worker_package::{
            IndexedCatalog, IndexedModelReadiness, WorkerBackendDependency, WorkerPackage,
            WorkerPackagePlan,
        },
        voice_set::{VoiceRequirements, VoiceSetInventory},
    },
    presentation::ai_hub_catalog::{
        PublishedWorkerPackageKey, SpeechHubResourceState, UnifiedHubCatalog, worker_label,
    },
    settings::{InstalledWorkerReference, WorkerInferenceOptions},
};

pub type Key = PublishedWorkerPackageKey;

pub fn package_description(package_id: &str) -> neuromita::localization::LocalizedText {
    use neuromita::localization::i18n;
    match package_id {
        "f5-tts" => i18n("rune.hub.desc-f5", "Клонирование голоса по короткой записи"),
        "fish-speech-1.5" => i18n("rune.hub.desc-fish", "Клонирование по записи и расшифровке"),
        "omnivoice" => i18n("rune.hub.desc-omni", "Многоязычное клонирование тембра"),
        "silero-tts" => i18n(
            "rune.hub.desc-silero",
            "Встроенные голоса · преобразование RVC",
        ),
        "gigaam-v3" => i18n("rune.hub.desc-gigaam", "Русская речь · декодеры CTC и RNNT"),
        "whisper" => i18n(
            "rune.hub.desc-whisper",
            "Многоязычное распознавание Large v3",
        ),
        "semantic" => i18n(
            "rune.hub.desc-semantic",
            "Векторный поиск и переранжирование",
        ),
        "beat-this" => i18n("rune.hub.desc-beat", "Удары и первые доли тактов"),
        "rvc-v2" => i18n("rune.hub.desc-rvc", "Перенос тембра на голос персонажа"),
        _ => i18n(
            "rune.hub.runtime-desc",
            "Этот компонент нужен некоторым моделям.",
        ),
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    pub key: Option<Key>,
    pub id: String,
    pub category: String,
    pub title: String,
    pub status: SpeechHubResourceState,
    pub ready: bool,
    pub selected: bool,
    pub dependency: Option<WorkerBackendDependency>,
    pub issue: Option<String>,
    pub version: Option<String>,
    pub bytes: Option<u64>,
    pub update_available: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backend {
    pub id: NativeBackend,
    pub gpu: bool,
    pub available: bool,
    pub adapters: Vec<(String, String)>,
    pub missing: Option<WorkerBackendDependency>,
    pub errors: Vec<String>,
}
impl Backend {
    pub fn title(&self) -> &'static str {
        match self.id {
            NativeBackend::Cpu => "CPU",
            NativeBackend::Flex => "Flex",
            NativeBackend::Cuda => "CUDA",
            NativeBackend::Wgpu => "WGPU",
            NativeBackend::Trt => "TensorRT-RTX",
            NativeBackend::Onnx => "ONNX",
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Receipt {
    pub reference: InstalledWorkerReference,
    pub service: AiService,
    pub selectable: bool,
    pub selected: bool,
    pub ready: bool,
    pub rvc_available: bool,
    pub rvc_required: bool,
    pub rvc_enabled: bool,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub title: String,
    pub language: String,
    pub readiness: IndexedModelReadiness,
    pub receipts: Vec<Receipt>,
    pub execution: Option<(NativeBackend, Option<String>, bool)>,
    pub inference: WorkerInferenceOptions,
    pub artifacts: Vec<(String, bool)>,
    pub automatic_download: bool,
}
impl Model {
    pub fn voice_controls(&self, package: &Package) -> Option<neuromita::settings::VoiceControls> {
        neuromita::settings::VoiceControls::for_model(&package.key.package_id, &self.id)
    }

    pub fn recipe_installable(&self) -> bool {
        self.automatic_download && !self.readiness.weights_ready
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Package {
    pub key: Key,
    pub title: String,
    pub version: String,
    pub verified: bool,
    pub supported: bool,
    pub bytes: u64,
    pub rvc_available: bool,
    pub allows_recipe_model_selection: bool,
    pub preferred_model: Option<String>,
    pub preferred_backend: Option<NativeBackend>,
    pub models: Vec<Model>,
    pub backends: Vec<Backend>,
}
impl Package {
    pub fn catalog_languages(&self) -> Vec<&str> {
        if self.models.iter().any(|model| model.language == "MULTI") {
            return vec!["MULTI"];
        }
        let mut languages = Vec::new();
        for model in &self.models {
            let language = model.language.as_str();
            if !language.is_empty() && !languages.contains(&language) {
                languages.push(language);
            }
        }
        languages
    }

    pub fn rvc_repair_available(&self) -> bool {
        rvc_repair_available(
            neuromita::ai_runtime::native_worker_recipe::RvcOffer::for_package(
                &self.key.package_id,
            ),
            self.rvc_available,
        )
    }

    fn project(plan: &WorkerPackagePlan) -> Self {
        let id = &plan.package.package_id;
        let models = plan
            .models
            .iter()
            .map(|model| {
                let required = VoiceRequirements::for_package(id, false).is_some_and(|r| r.rvc);
                let rvc = VoiceRequirements::for_package(id, true).is_some_and(|r| r.rvc);
                let receipts = plan
                    .service_installations
                    .iter()
                    .filter(|r| r.model_id == model.model_id)
                    .map(|r| {
                        let ready = plan.receipt_readiness(model, r);
                        let rvc_available =
                            r.service == AiService::Tts && rvc && plan.rvc_available;
                        Receipt {
                            reference: InstalledWorkerReference {
                                model_id: r.model_id.clone(),
                                package_id: r.package_id.clone(),
                            },
                            service: r.service,
                            selectable: ready.selectable,
                            selected: ready.selected,
                            ready: ready.worker_ready,
                            rvc_available,
                            rvc_required: r.service == AiService::Tts && required,
                            rvc_enabled: r.service == AiService::Tts
                                && plan.rvc_enabled_models.contains(&r.model_id),
                        }
                    })
                    .collect();
                let local = plan.uses_local_artifacts(model);
                let artifacts = model
                    .artifact_arguments
                    .iter()
                    .map(|a| (a.clone(), local))
                    .chain(
                        plan.optional_artifacts()
                            .iter()
                            .filter(|a| !model.artifact_arguments.iter().any(|b| b == **a))
                            .map(|a| (a.to_string(), false)),
                    )
                    .collect();
                Model {
                    id: model.model_id.clone(),
                    title: model.catalog_title(),
                    language: model.catalog_language().into(),
                    readiness: plan.readiness(model),
                    receipts,
                    execution: plan
                        .saved_execution
                        .get(&model.model_id)
                        .map(|e| (e.backend, e.gpu_luid.clone(), e.available)),
                    inference: plan
                        .inference_options
                        .get(&model.model_id)
                        .cloned()
                        .unwrap_or_default(),
                    artifacts,
                    automatic_download: !local,
                }
            })
            .collect();
        let preferred_model = plan
            .models
            .iter()
            .find(|m| plan.readiness(m).selected)
            .or_else(|| plan.default_download_model())
            .or_else(|| plan.models.first())
            .map(|m| m.model_id.clone());
        Self {
            key: Key {
                package_id: id.clone(),
                archive_sha256: plan.package.archive.sha256.clone(),
            },
            title: worker_label(id).0.into(),
            version: plan.package.package_version.clone(),
            verified: plan.package_verified,
            supported: plan.host_supported,
            bytes: plan.package.archive.size_bytes,
            rvc_available: plan.rvc_available,
            allows_recipe_model_selection: plan.allows_recipe_model_selection(),
            preferred_model,
            preferred_backend: plan.preferred_backend(),
            models,
            backends: plan
                .backends
                .iter()
                .map(|b| Backend {
                    id: b.backend,
                    gpu: b.uses_gpu(),
                    available: plan.host_supported && b.hardware_available(),
                    adapters: b
                        .adapters
                        .iter()
                        .filter(|a| a.selectable())
                        .map(|a| (a.luid.clone(), a.name.clone()))
                        .collect(),
                    missing: plan.missing_backend_dependency(b),
                    errors: b.hardware_errors.clone(),
                })
                .collect(),
        }
    }
}
#[derive(Default, PartialEq, Eq)]
pub(super) enum CatalogObservation {
    #[default]
    Awaiting,
    Ready,
    Failed(String),
}
impl CatalogObservation {
    pub fn awaiting(&self) -> bool {
        matches!(self, Self::Awaiting)
    }
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct ModelCatalog {
    catalog_observation: CatalogObservation,
    voice_inventory: Option<Result<Box<VoiceSetInventory>, String>>,
    cards: Vec<Card>,
    packages: Vec<Package>,
    loaded: bool,
    discovery_errors: usize,
}

impl ModelCatalog {
    pub fn catalog_observation(&self) -> &CatalogObservation {
        &self.catalog_observation
    }
    pub fn voice_inventory(&self) -> &Option<Result<Box<VoiceSetInventory>, String>> {
        &self.voice_inventory
    }
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }
    pub fn packages(&self) -> &[Package] {
        &self.packages
    }
    pub fn package_title<'a>(&'a self, key: &'a Key) -> &'a str {
        self.archive_title(&key.package_id, &key.archive_sha256)
    }

    pub fn recipe_package_title<'a>(&'a self, package: &'a WorkerPackage) -> &'a str {
        self.archive_title(&package.package_id, &package.archive.sha256)
    }

    fn archive_title<'a>(&'a self, id: &'a str, sha256: &str) -> &'a str {
        let matches = |key: &Key| key.package_id == id && key.archive_sha256 == sha256;
        self.cards
            .iter()
            .find(|card| card.key.as_ref().is_some_and(matches))
            .map(|card| card.title.as_str())
            .or_else(|| {
                self.packages
                    .iter()
                    .find(|package| matches(&package.key))
                    .map(|package| package.title.as_str())
            })
            .unwrap_or_else(|| worker_label(id).0)
    }

    pub fn installed_voice_conversion_title(&self) -> Option<&str> {
        let mut installed = self.packages.iter().filter(|package| {
            package
                .models
                .iter()
                .flat_map(|m| &m.receipts)
                .any(|r| r.service == AiService::VoiceConversion && r.selectable)
        });
        let package = installed.next()?;
        installed
            .next()
            .is_none()
            .then(|| self.package_title(&package.key))
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }
    pub fn discovery_errors(&self) -> usize {
        self.discovery_errors
    }

    pub(super) fn fixture(cards: Vec<Card>, packages: Vec<Package>) -> Self {
        Self {
            cards,
            packages,
            loaded: true,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_packages_mut(&mut self) -> &mut Vec<Package> {
        &mut self.packages
    }
    #[cfg(test)]
    pub(super) fn fixture_cards_mut(&mut self) -> &mut Vec<Card> {
        &mut self.cards
    }
    #[cfg(test)]
    pub(super) fn fixture_observation(&mut self, value: CatalogObservation) {
        self.catalog_observation = value;
    }
    #[cfg(test)]
    pub(super) fn fixture_voice_inventory(
        &mut self,
        value: Option<Result<Box<VoiceSetInventory>, String>>,
    ) {
        self.voice_inventory = value;
    }

    pub(super) fn observe_error(&mut self, error: String) -> bool {
        let next = CatalogObservation::Failed(error);
        if self.catalog_observation == next {
            return false;
        }
        self.catalog_observation = next;
        true
    }

    pub(super) fn save_execution(
        &mut self,
        key: &Key,
        id: &str,
        execution: (NativeBackend, Option<String>, bool),
    ) {
        if let Some(model) = self
            .packages
            .iter_mut()
            .find(|p| &p.key == key)
            .and_then(|p| p.models.iter_mut().find(|m| m.id == id))
        {
            model.execution = Some(execution);
        }
    }
    pub(super) fn replace_catalog(&mut self, catalog: &IndexedCatalog) -> bool {
        let projected = UnifiedHubCatalog::from_indexed(catalog);
        let mut cards: Vec<Card> = projected
            .entries
            .into_iter()
            .map(|e| Card {
                key: e.indexed_key,
                id: e.identity.model_id,
                category: e.service,
                title: e.title,
                status: e.state,
                ready: e.worker_ready,
                selected: e.selected,
                dependency: match e.dependency.as_deref() {
                    Some("cuda-runtime") => Some(WorkerBackendDependency::CudaRuntime),
                    Some("tensorrt-rtx") => Some(WorkerBackendDependency::TensorRtRtx),
                    _ => None,
                },
                issue: None,
                version: None,
                bytes: None,
                update_available: false,
            })
            .chain(projected.pending_packages.into_iter().map(|p| Card {
                key: Some(Key {
                    package_id: p.package_id.clone(),
                    archive_sha256: p.archive_sha256,
                }),
                id: p.package_id.clone(),
                category: p.category,
                title: worker_label(&p.package_id).0.into(),
                status: SpeechHubResourceState::Discovered,
                ready: false,
                selected: false,
                dependency: None,
                issue: Some(p.metadata_error),
                version: None,
                bytes: None,
                update_available: false,
            }))
            .collect();
        let metadata = catalog
            .packages
            .iter()
            .map(|plan| &plan.package)
            .chain(catalog.discovered.iter())
            .chain(catalog.issues.iter().map(|issue| &issue.package))
            .collect::<Vec<_>>();
        for card in &mut cards {
            let Some(key) = &card.key else {
                continue;
            };
            if let Some(package) = metadata
                .iter()
                .find(|p| p.package_id == key.package_id && p.archive.sha256 == key.archive_sha256)
            {
                card.update_available = catalog.updates.contains(&key.package_id);
                card.version = Some(package.package_version.clone());
                card.bytes = Some(package.archive.size_bytes);
            }
        }
        cards.sort_by(|a, b| a.id.cmp(&b.id));
        let packages: Vec<Package> = catalog.packages.iter().map(Package::project).collect();
        if self.loaded
            && self.catalog_observation == CatalogObservation::Ready
            && self.cards == cards
            && self.packages == packages
            && self.discovery_errors == projected.discovery_error_count
        {
            return false;
        }
        self.cards = cards;
        self.packages = packages;
        self.discovery_errors = projected.discovery_error_count;
        self.loaded = true;
        self.catalog_observation = CatalogObservation::Ready;
        true
    }
    pub(super) fn observe_voice_inventory(
        &mut self,
        result: Result<Box<neuromita::ai_runtime::voice_set::VoiceSetInventory>, String>,
    ) -> bool {
        use neuromita::ai_runtime::voice_set::VoiceSetSummary;
        fn summaries_equal(a: &[VoiceSetSummary], b: &[VoiceSetSummary]) -> bool {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.identity == b.identity
                        && a.name == b.name
                        && a.locale == b.locale
                        && a.version == b.version
                        && a.catalog_verified == b.catalog_verified
                })
        }
        let unchanged = match (&self.voice_inventory, &result) {
            (Some(Ok(old)), Ok(next)) => {
                old.issues == next.issues
                    && summaries_equal(&old.installed, &next.installed)
                    && summaries_equal(&old.available, &next.available)
            }
            (Some(Err(old)), Err(next)) => old == next,
            _ => false,
        };
        if unchanged {
            return false;
        }
        self.voice_inventory = Some(result);
        true
    }
    pub(super) fn replace_plan(&mut self, plan: &WorkerPackagePlan) -> Option<Key> {
        let p = Package::project(plan);
        let key = p.key.clone();
        if !self
            .cards
            .iter()
            .any(|card| card.key.as_ref() == Some(&key))
        {
            return None;
        }
        if let Some(existing) = self
            .packages
            .iter_mut()
            .find(|old| old.key.package_id == key.package_id)
        {
            *existing = p;
        } else {
            self.packages.push(p);
        }
        Some(key)
    }
}

fn rvc_repair_available(
    offer: Option<neuromita::ai_runtime::native_worker_recipe::RvcOffer>,
    available: bool,
) -> bool {
    use neuromita::ai_runtime::native_worker_recipe::RvcOffer;
    offer == Some(RvcOffer::Recommended) && !available
}

#[cfg(test)]
mod rvc_projection_tests {
    use super::*;
    use neuromita::ai_runtime::native_worker_recipe::RvcOffer;

    #[test]
    fn repair_requires_missing_recommended_rvc() {
        for offer in [None, Some(RvcOffer::Optional), Some(RvcOffer::Recommended)] {
            for available in [false, true] {
                assert_eq!(
                    rvc_repair_available(offer, available),
                    matches!(offer, Some(RvcOffer::Recommended)) && !available
                );
            }
        }
    }

    #[test]
    fn repair_policy_uses_core_offers() {
        for package in ["silero-tts", "f5-tts", "whisper", "unknown"] {
            let offer = RvcOffer::for_package(package);
            assert_eq!(
                rvc_repair_available(offer, false),
                offer == Some(RvcOffer::Recommended)
            );
            assert!(!rvc_repair_available(offer, true));
        }
    }
}

//! Hub browser owns only selection, local drafts and transient presentation.
//! Catalog and application-scoped operations are supplied by the composition boundary.
use crate::desktop::model_catalog::{Backend, Card, Key, Model, ModelCatalog, Package, Receipt};
use neuromita::{
    ai_runtime::{
        AiService, native_model::NativeBackend, native_worker_package::WorkerBackendDependency,
        native_worker_weights::WorkerModelRequest,
    },
    character::CharacterId,
    presentation::ai_hub_catalog::SpeechHubResourceState,
    settings::{
        InferenceParameter, SpeechModelReference, VoiceControls, WorkerInferenceEdit,
        WorkerVoiceConversionEdit,
    },
};
use rune::TextEdit;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Category {
    #[default]
    Tts,
    Asr,
    Runtime,
    Rag,
    Other,
    Voices,
}
impl Category {
    pub const ALL: [Self; 6] = [
        Self::Tts,
        Self::Asr,
        Self::Runtime,
        Self::Rag,
        Self::Voices,
        Self::Other,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Tts => "tts",
            Self::Asr => "asr",
            Self::Runtime => "core",
            Self::Rag => "rag",
            Self::Other => "else",
            Self::Voices => "voices",
        }
    }
    pub fn accepts(self, category: &str) -> bool {
        self.key() == category
    }
}
#[derive(Clone)]
pub enum Confirm {
    Package(Key),
    Remove {
        key: Key,
        model: Option<String>,
    },
    CancelRecipe {
        key: Key,
        ticket: uuid::Uuid,
        return_to_recipe: bool,
    },
    VoiceSet(neuromita::ai_runtime::voice_set_distribution::VoiceSetInstallPlan),
    Runtime(WorkerBackendDependency),
    Execution,
    Discard,
    Model(String),
    Character(CharacterId),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DetailTab {
    #[default]
    Parameters,
    Resources,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DetailMenu {
    Model,
    Backend,
    Gpu,
    Character,
    Speaker,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DetailScope {
    revision: u64,
    package: Option<Key>,
    model: Option<String>,
    backend: Option<NativeBackend>,
    character: CharacterId,
    tab: DetailTab,
}

impl DetailScope {
    pub fn package(&self) -> Option<&Key> {
        self.package.as_ref()
    }
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
    pub fn tab(&self) -> DetailTab {
        self.tab
    }
}

pub struct HubBrowser {
    detail_revision: u64,
    category: Category,
    search: TextEdit,
    installed_only: bool,
    selected: Option<Key>,
    model: Option<String>,
    backend: Option<NativeBackend>,
    gpu: Option<String>,
    confirmation: Option<Confirm>,
    show_files: bool,
    detail_tab: DetailTab,
    detail_menu: Option<DetailMenu>,
    review: Option<(WorkerModelRequest, u64)>,
    paths: BTreeMap<String, PathBuf>,
    parameters: BTreeMap<InferenceParameter, TextEdit>,
    conversion_draft: BTreeMap<String, bool>,
    voice_character: CharacterId,
    voice_speaker: Option<String>,
    voice_pitch: TextEdit,
}

impl Default for HubBrowser {
    fn default() -> Self {
        Self {
            detail_revision: 0,
            category: Category::Tts,
            search: TextEdit::new(""),
            installed_only: false,
            selected: None,
            model: None,
            backend: None,
            gpu: None,
            confirmation: None,
            show_files: false,
            detail_tab: DetailTab::Parameters,
            detail_menu: None,
            review: None,
            paths: BTreeMap::new(),
            parameters: BTreeMap::new(),
            conversion_draft: BTreeMap::new(),
            voice_character: CharacterId::Crazy,
            voice_speaker: None,
            voice_pitch: TextEdit::new("0"),
        }
    }
}

impl HubBrowser {
    fn invalidate_detail(&mut self) {
        self.detail_revision = self
            .detail_revision
            .checked_add(1)
            .expect("Hub detail revision exhausted");
    }
    fn retire_detail_confirmation(&mut self) {
        if matches!(
            self.confirmation,
            Some(
                Confirm::Execution
                    | Confirm::Discard
                    | Confirm::Model(_)
                    | Confirm::Character(_)
                    | Confirm::Runtime(_)
                    | Confirm::Remove { .. }
            )
        ) {
            self.confirmation = None;
        }
    }
    fn clear_selection_without_catalog(&mut self) {
        self.invalidate_detail();
        self.retire_detail_confirmation();
        self.selected = None;
        self.model = None;
        self.backend = None;
        self.gpu = None;
        self.detail_tab = DetailTab::Parameters;
        self.detail_menu = None;
        self.review = None;
        self.show_files = false;
        self.paths.clear();
        self.parameters.clear();
        self.conversion_draft.clear();
    }
    pub fn category(&self) -> Category {
        self.category
    }
    pub fn set_category(&mut self, category: Category) {
        if self.category != category {
            self.category = category;
            self.invalidate_detail();
        }
    }
    pub fn search(&self) -> &TextEdit {
        &self.search
    }
    pub fn search_mut(&mut self) -> &mut TextEdit {
        &mut self.search
    }
    pub fn installed_only(&self) -> bool {
        self.installed_only
    }
    pub fn toggle_installed_only(&mut self) {
        self.installed_only = !self.installed_only;
        self.invalidate_detail();
    }
    pub fn selected(&self) -> Option<&Key> {
        self.selected.as_ref()
    }
    pub fn model_id(&self) -> Option<&str> {
        self.model.as_deref()
    }
    pub fn backend_id(&self) -> Option<NativeBackend> {
        self.backend
    }
    pub fn gpu_id(&self) -> Option<&str> {
        self.gpu.as_deref()
    }
    pub fn confirmation(&self) -> Option<&Confirm> {
        self.confirmation.as_ref()
    }
    pub fn set_confirmation(&mut self, next: Option<Confirm>) {
        if self.confirmation.is_some() || next.is_some() {
            self.invalidate_detail();
        }
        self.confirmation = next;
    }
    pub fn take_confirmation(&mut self) -> Option<Confirm> {
        let current = self.confirmation.take();
        if current.is_some() {
            self.invalidate_detail();
        }
        current
    }
    pub fn detail_tab(&self) -> DetailTab {
        self.detail_tab
    }
    pub fn set_detail_tab(&mut self, tab: DetailTab) {
        if self.detail_tab != tab || self.detail_menu.is_some() {
            self.invalidate_detail();
            self.detail_tab = tab;
            self.detail_menu = None;
        }
    }
    pub fn detail_menu(&self) -> Option<DetailMenu> {
        self.detail_menu
    }
    pub fn set_detail_menu(&mut self, menu: Option<DetailMenu>) {
        if self.detail_menu != menu {
            self.invalidate_detail();
            self.detail_menu = menu;
        }
    }
    pub fn show_files(&self) -> bool {
        self.show_files
    }
    pub fn toggle_show_files(&mut self) {
        self.show_files = !self.show_files;
        self.invalidate_detail();
    }
    pub fn paths(&self) -> &BTreeMap<String, PathBuf> {
        &self.paths
    }
    pub fn parameters(&self) -> &BTreeMap<InferenceParameter, TextEdit> {
        &self.parameters
    }
    pub fn parameter_edit(
        &mut self,
        locked: bool,
        scope: &DetailScope,
        key: InferenceParameter,
    ) -> Option<&mut TextEdit> {
        if !self.admits_detail(locked, scope) || self.detail_tab != DetailTab::Parameters {
            return None;
        }
        self.parameters.get_mut(&key)
    }
    #[cfg(test)]
    pub fn fixture_parameter_mut(&mut self, key: InferenceParameter) -> Option<&mut TextEdit> {
        self.parameters.get_mut(&key)
    }
    pub fn voice_character(&self) -> CharacterId {
        self.voice_character
    }
    pub fn voice_speaker(&self) -> Option<&str> {
        self.voice_speaker.as_deref()
    }
    pub fn voice_pitch(&self) -> &TextEdit {
        &self.voice_pitch
    }
    fn voice_controls(&self, catalog: &ModelCatalog) -> Option<VoiceControls> {
        self.model(catalog)?.voice_controls(self.package(catalog)?)
    }

    pub fn pitch_edit(
        &mut self,
        catalog: &ModelCatalog,
        locked: bool,
        scope: &DetailScope,
    ) -> Option<&mut TextEdit> {
        if !self.admits_detail(locked, scope)
            || self.detail_tab != DetailTab::Parameters
            || self.voice_controls(catalog).is_none()
        {
            return None;
        }
        Some(&mut self.voice_pitch)
    }
    pub fn review_bytes(&self) -> Option<u64> {
        self.review.as_ref().map(|(_, bytes)| *bytes)
    }
    pub fn presentation_revision(&self) -> u64 {
        self.detail_revision
    }
    pub fn set_review(&mut self, review: Option<(WorkerModelRequest, u64)>) {
        self.review = review;
    }
    pub fn clear_conversion_draft(&mut self) {
        self.conversion_draft.clear();
    }
    pub fn dismiss_surface(&mut self) {
        self.invalidate_detail();
        self.detail_menu = None;
        self.confirmation = None;
    }

    pub fn package<'a>(&self, catalog: &'a ModelCatalog) -> Option<&'a Package> {
        let key = self.selected.as_ref()?;
        catalog.packages().iter().find(|p| &p.key == key)
    }

    pub fn model<'a>(&self, catalog: &'a ModelCatalog) -> Option<&'a Model> {
        let id = self.model.as_ref()?;
        self.package(catalog)?.models.iter().find(|m| &m.id == id)
    }

    pub fn backend<'a>(&self, catalog: &'a ModelCatalog) -> Option<&'a Backend> {
        let id = self.backend?;
        self.package(catalog)?.backends.iter().find(|b| b.id == id)
    }

    pub fn request(&self, catalog: &ModelCatalog) -> Option<WorkerModelRequest> {
        let p = self.package(catalog)?;
        Some(WorkerModelRequest {
            package_id: p.key.package_id.clone(),
            archive_sha256: p.key.archive_sha256.clone(),
            model_id: self.model(catalog)?.id.clone(),
            local_artifacts: Default::default(),
            tensorrt: None,
        })
    }

    pub fn dirty_execution(&self, catalog: &ModelCatalog) -> bool {
        self.model(catalog).is_some_and(|m| {
            self.backend.is_some()
                && m.execution
                    .as_ref()
                    .is_none_or(|(b, g, ok)| Some(*b) != self.backend || g != &self.gpu || !ok)
        })
    }

    pub fn inference_edits(&self, catalog: &ModelCatalog) -> Result<Vec<WorkerInferenceEdit>, ()> {
        let m = self.model(catalog).ok_or(())?;
        let p = self.package(catalog).ok_or(())?;
        let mut edits = Vec::new();
        for (&k, text) in &self.parameters {
            let (min, max, _) = k.range();
            let value = text
                .text
                .parse::<i32>()
                .ok()
                .filter(|v| (min..=max).contains(v))
                .ok_or(())?;
            if value != m.inference.value(k) {
                edits.push(WorkerInferenceEdit::Parameter(k, value));
            }
        }
        if let Some(controls) = m.voice_controls(p) {
            let speaker = self.voice_speaker.as_deref().ok_or(())?;
            let pitch = self.voice_pitch.text.parse::<i32>().map_err(|_| ())?;
            let current = m.inference.voice(&m.id, self.voice_character);
            if current.speaker != speaker || current.pitch != pitch {
                let edit = controls
                    .edit(self.voice_character, speaker, pitch)
                    .ok_or(())?;
                edits.push(edit);
            }
        }
        Ok(edits)
    }

    pub fn voice_conversion_enabled(&self, receipt: &Receipt) -> bool {
        self.conversion_draft
            .get(&receipt.reference.package_id)
            .copied()
            .unwrap_or(receipt.rvc_enabled)
    }

    pub fn toggle_voice_conversion(
        &mut self,
        catalog: &ModelCatalog,
        locked: bool,
        revision: &str,
    ) {
        if locked {
            return;
        }
        let Some(receipt) = self.model(catalog).and_then(|m| {
            m.receipts.iter().find(|r| {
                r.service == AiService::Tts && r.reference.package_id == revision && !r.rvc_required
            })
        }) else {
            return;
        };
        let enabled = !self.voice_conversion_enabled(receipt);
        if enabled && !receipt.rvc_available {
            return;
        }
        if enabled == receipt.rvc_enabled {
            self.conversion_draft.remove(revision);
        } else {
            self.conversion_draft.insert(revision.into(), enabled);
        }
        self.invalidate_detail();
    }

    pub fn conversion_edits(
        &self,
        catalog: &ModelCatalog,
    ) -> Result<Vec<WorkerVoiceConversionEdit>, ()> {
        let model = self.model(catalog).ok_or(())?;
        self.conversion_draft
            .iter()
            .filter_map(|(revision, &enabled)| {
                let Some(receipt) = model.receipts.iter().find(|r| {
                    r.service == AiService::Tts
                        && r.reference.package_id == *revision
                        && !r.rvc_required
                }) else {
                    return Some(Err(()));
                };
                if enabled && !receipt.rvc_available {
                    return Some(Err(()));
                }
                (enabled != receipt.rvc_enabled).then(|| {
                    Ok(WorkerVoiceConversionEdit {
                        model: SpeechModelReference::rust(&receipt.reference.model_id, revision),
                        enabled,
                    })
                })
            })
            .collect()
    }

    pub fn can_save(&self, catalog: &ModelCatalog, busy: bool) -> bool {
        !busy
            && self.package(catalog).is_some_and(|p| p.verified)
            && self.inference_edits(catalog).is_ok_and(|edits| {
                self.conversion_edits(catalog).is_ok_and(|conversions| {
                    self.dirty_execution(catalog) || !edits.is_empty() || !conversions.is_empty()
                })
            })
            && (!self.dirty_execution(catalog)
                || self.backend(catalog).is_some_and(|b| {
                    b.available
                        && b.missing.is_none()
                        && (!b.gpu
                            || b.adapters.is_empty()
                            || self
                                .gpu
                                .as_ref()
                                .is_some_and(|id| b.adapters.iter().any(|(a, _)| a == id)))
                }))
    }

    fn default_gpu(
        p: &Package,
        backend: Option<NativeBackend>,
        saved: Option<&str>,
    ) -> Option<String> {
        let b = p.backends.iter().find(|b| Some(b.id) == backend && b.gpu)?;
        saved
            .filter(|id| b.adapters.iter().any(|(a, _)| a == id))
            .map(str::to_owned)
            .or_else(|| b.adapters.first().map(|(id, _)| id.clone()))
    }

    pub fn reviewed(&self, catalog: &ModelCatalog) -> bool {
        self.request(catalog)
            .zip(self.review.as_ref())
            .is_some_and(|(r, (a, _))| {
                r.package_id == a.package_id
                    && r.archive_sha256 == a.archive_sha256
                    && r.model_id == a.model_id
            })
    }

    pub fn filter(&self, card: &Card) -> bool {
        self.category.accepts(&card.category)
            && (!self.installed_only || card.status == SpeechHubResourceState::PackageAndAssets)
            && {
                let q = self.search.text.trim().to_lowercase();
                q.is_empty()
                    || card.title.to_lowercase().contains(&q)
                    || card.id.to_lowercase().contains(&q)
            }
    }

    pub fn reset_draft(&mut self, catalog: &ModelCatalog, model: Option<String>) {
        self.invalidate_detail();
        self.retire_detail_confirmation();
        self.model = model;
        self.detail_menu = None;
        self.review = None;
        self.show_files = false;
        self.paths.clear();
        self.parameters.clear();
        self.conversion_draft.clear();
        self.voice_speaker = None;
        self.voice_pitch.replace_text(String::new());
        let Some(p) = self.package(catalog) else {
            self.backend = None;
            self.gpu = None;
            return;
        };
        let Some(m) = self.model(catalog) else {
            self.backend = None;
            self.gpu = None;
            return;
        };
        let has_local_artifacts = m.artifacts.iter().any(|(_, required)| *required);
        let backend = m.execution.as_ref().map(|e| e.0).or(p.preferred_backend);
        let gpu = m
            .execution
            .as_ref()
            .filter(|e| Some(e.0) == backend)
            .and_then(|e| e.1.clone());
        let gpu = Self::default_gpu(p, backend, gpu.as_deref());
        let parameters = InferenceParameter::parameters(&p.key.package_id)
            .iter()
            .map(|&k| (k, TextEdit::new(m.inference.value(k).to_string())))
            .collect();
        let voice = m
            .voice_controls(p)
            .map(|_| m.inference.voice(&m.id, self.voice_character));
        self.backend = backend;
        if !has_local_artifacts {
            self.detail_tab = DetailTab::Parameters;
        }
        self.gpu = gpu;
        self.parameters = parameters;
        if !self.backend(catalog).is_some_and(|b| b.gpu) {
            self.gpu = None;
        }
        self.voice_pitch.replace_text(
            voice
                .as_ref()
                .map(|v| v.pitch.to_string())
                .unwrap_or_default(),
        );
        self.voice_speaker = voice.map(|v| v.speaker);
    }

    pub fn has_draft_changes(&self, catalog: &ModelCatalog) -> bool {
        let Some(m) = self.model(catalog) else {
            return false;
        };
        let p = self.package(catalog).unwrap();
        let expected_backend = m.execution.as_ref().map(|e| e.0).or(p.preferred_backend);
        let expected_gpu = m
            .execution
            .as_ref()
            .filter(|e| Some(e.0) == expected_backend)
            .and_then(|e| e.1.clone());
        let expected_gpu = Self::default_gpu(p, expected_backend, expected_gpu.as_deref());
        self.backend != expected_backend
            || self.gpu != expected_gpu
            || !self.paths.is_empty()
            || !self.conversion_draft.is_empty()
            || self
                .parameters
                .iter()
                .any(|(k, t)| t.text != m.inference.value(*k).to_string())
            || self.voice_changed(catalog)
    }

    pub fn show_catalog_category(&mut self, category: Category) {
        self.category = category;
        self.clear_selection_without_catalog();
    }

    pub fn clear_selection(&mut self) {
        self.clear_selection_without_catalog();
    }

    pub fn select_package(&mut self, catalog: &ModelCatalog, key: Key) {
        self.selected = Some(key);
        self.detail_tab = DetailTab::Parameters;
        let model = self
            .package(catalog)
            .and_then(|p| p.preferred_model.clone());
        self.reset_draft(catalog, model);
    }

    pub fn select_model(&mut self, catalog: &ModelCatalog, locked: bool, id: String) {
        if !locked
            && self.model.as_ref() != Some(&id)
            && self
                .package(catalog)
                .is_some_and(|p| p.models.iter().any(|m| m.id == id))
        {
            if self.has_draft_changes(catalog) {
                self.set_confirmation(Some(Confirm::Model(id)));
            } else {
                self.reset_draft(catalog, Some(id));
            }
        }
    }

    /// Reconcile selection against the new authoritative catalog, preserving drafts for unchanged models.
    /// Return true when the old presentation was replaced by a current package.
    pub fn reconcile_catalog(&mut self, catalog: &ModelCatalog) -> bool {
        let Some(key) = self.selected.clone() else {
            return false;
        };
        if self.package(catalog).is_none()
            && !catalog.cards().iter().any(|c| c.key.as_ref() == Some(&key))
        {
            if let Some(current) = catalog
                .packages()
                .iter()
                .find(|p| p.key.package_id == key.package_id)
            {
                let model = self
                    .model
                    .clone()
                    .filter(|id| current.models.iter().any(|m| &m.id == id));
                self.select_package(catalog, current.key.clone());
                if model.is_some() {
                    self.reset_draft(catalog, model);
                }
                return true;
            }
            self.clear_selection();
        } else if self.model(catalog).is_none() {
            self.select_package(catalog, key);
            return true;
        }
        false
    }

    pub fn reconcile_plan(&mut self, catalog: &ModelCatalog, key: Key) -> bool {
        if self.selected() == Some(&key) && self.model(catalog).is_none() {
            self.select_package(catalog, key);
            true
        } else {
            false
        }
    }

    pub fn detail_scope(&self) -> DetailScope {
        DetailScope {
            revision: self.detail_revision,
            package: self.selected.clone(),
            model: self.model.clone(),
            backend: self.backend,
            character: self.voice_character,
            tab: self.detail_tab,
        }
    }

    pub fn admits_detail(&self, locked: bool, scope: &DetailScope) -> bool {
        !locked && self.matches_detail(scope)
    }

    pub fn matches_detail(&self, scope: &DetailScope) -> bool {
        self.detail_revision == scope.revision
            && self.selected == scope.package
            && self.model == scope.model
            && self.backend == scope.backend
            && self.voice_character == scope.character
            && self.detail_tab == scope.tab
    }

    pub fn choose_gpu(&mut self, catalog: &ModelCatalog, locked: bool, id: &str) {
        if !locked
            && self
                .backend(catalog)
                .is_some_and(|b| b.available && b.gpu && b.adapters.iter().any(|(a, _)| a == id))
        {
            self.gpu = Some(id.to_owned());
        }
    }

    pub fn choose_speaker(&mut self, catalog: &ModelCatalog, locked: bool, id: &str) {
        if !locked
            && self
                .voice_controls(catalog)
                .is_some_and(|controls| controls.speakers().iter().any(|speaker| speaker == id))
        {
            self.voice_speaker = Some(id.to_owned());
        }
    }

    pub fn request_backend_install(
        &mut self,
        catalog: &ModelCatalog,
        locked: bool,
        backend: NativeBackend,
        dependency: WorkerBackendDependency,
    ) {
        if !locked
            && self.package(catalog).is_some_and(|p| {
                p.backends
                    .iter()
                    .any(|b| b.id == backend && b.available && b.missing == Some(dependency))
            })
        {
            self.set_detail_menu(None);
            self.set_confirmation(Some(Confirm::Runtime(dependency)));
        }
    }

    pub fn choose_backend(&mut self, catalog: &ModelCatalog, locked: bool, id: NativeBackend) {
        if !locked
            && self.backend != Some(id)
            && self.package(catalog).is_some_and(|p| {
                p.backends
                    .iter()
                    .any(|b| b.id == id && b.available && b.missing.is_none())
            })
        {
            self.invalidate_detail();
            self.backend = Some(id);
            self.gpu = self
                .package(catalog)
                .and_then(|p| Self::default_gpu(p, Some(id), None));
        }
    }

    pub fn change_artifact(
        &mut self,
        busy: bool,
        key: &Key,
        model: &str,
        arg: String,
        path: Option<PathBuf>,
    ) {
        if self.selected.as_ref() == Some(key) && self.model.as_deref() == Some(model) && !busy {
            self.invalidate_detail();
            self.review = None;
            if let Some(path) = path {
                self.paths.insert(arg, path);
            } else {
                self.paths.remove(&arg);
            }
        }
    }

    fn voice_changed(&self, catalog: &ModelCatalog) -> bool {
        self.voice_controls(catalog).is_some()
            && self.model(catalog).is_some_and(|m| {
                let v = m.inference.voice(&m.id, self.voice_character);
                self.voice_speaker.as_ref() != Some(&v.speaker)
                    || self.voice_pitch.text != v.pitch.to_string()
            })
    }

    pub fn change_voice_character(&mut self, catalog: &ModelCatalog, character: CharacterId) {
        if self.voice_character == character || self.voice_controls(catalog).is_none() {
            return;
        }
        if self.voice_changed(catalog) {
            self.set_confirmation(Some(Confirm::Character(character)));
            return;
        }
        self.reset_voice_character(catalog, character);
    }

    pub fn reset_voice_character(&mut self, catalog: &ModelCatalog, character: CharacterId) {
        if self.voice_controls(catalog).is_none() {
            return;
        }
        self.invalidate_detail();
        self.voice_character = character;
        self.detail_menu = None;
        if let Some(m) = self.model(catalog) {
            let v = m.inference.voice(&m.id, character);
            self.voice_speaker = Some(v.speaker);
            self.voice_pitch.replace_text(v.pitch.to_string());
        }
    }
    #[cfg(test)]
    pub fn fixture_gpu(&mut self, gpu: Option<String>) {
        self.gpu = gpu;
    }
}

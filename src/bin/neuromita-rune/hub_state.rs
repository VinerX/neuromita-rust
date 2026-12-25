//! UI projection and pending commands for the indexed AI Hub. Core owns all admission and receipts.
mod download;
use super::features::model_operations::{
    HubOperations, ModelOrigin, PendingOperation, RecipeApply, RecipeResume, WorkerCompletion,
};
pub(super) use super::features::model_operations::{Pending, RecipeSession, RecipeStage};
use super::{
    model_catalog::{Backend, Card, Key, Model, ModelCatalog, Package, Receipt},
    state::State,
    strings,
};
use crate::desktop_common::contracts::{
    Command, HubWorkerAction, NativeCommand, SpeechSelector, VoiceSetAction, WorkerBrowserCommand,
    WorkerBrowserUpdate,
};
pub(super) use download::{DownloadChange, DownloadUi};
use neuromita::{
    ai_runtime::{
        AiService,
        native_model::{NativeBackend, NativeModelSnapshot},
        native_worker_package::{IndexedCatalog, WorkerBackendDependency, WorkerPackagePlan},
        native_worker_weights::WorkerModelRequest,
    },
    character::CharacterId,
    settings::{
        InferenceParameter, SpeechModelReference, WorkerInferenceEdit, WorkerVoiceConversionEdit,
    },
};
use rune::TextEdit;
use std::path::PathBuf;

use super::features::model_browser::HubBrowser;
pub(super) use super::features::model_browser::{
    Category, Confirm, DetailMenu, DetailScope, DetailTab,
};

impl Category {
    pub fn title(self) -> neuromita::localization::LocalizedText {
        match self {
            Self::Tts => strings::hub_tts(),
            Self::Asr => strings::hub_asr(),
            Self::Runtime => strings::hub_runtime(),
            Self::Rag => strings::hub_rag(),
            Self::Other => strings::hub_other(),
            Self::Voices => strings::hub_voice_sets(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct HubReviewBinding {
    epoch: u64,
    presentation: u64,
    publication: super::features::model_operations::RecipePublication,
}

pub struct Hub {
    catalog: ModelCatalog,
    operations: HubOperations,
    browser: HubBrowser,
    file_session: super::features::session::SessionSlot<(u64, DetailScope)>,
    pub error: Option<String>,
    pub notice: Option<neuromita::localization::LocalizedText>,
    pub download: DownloadUi,
    pub session: Option<NativeModelSnapshot>,
}
impl Hub {
    pub fn new() -> Self {
        Self {
            catalog: ModelCatalog::default(),
            operations: HubOperations::default(),
            browser: HubBrowser::default(),
            file_session: Default::default(),
            error: None,
            notice: None,
            download: DownloadUi::default(),
            session: None,
        }
    }
    pub(super) fn browser(&self) -> &HubBrowser {
        &self.browser
    }
    pub(super) fn set_category(&mut self, category: Category) {
        self.browser.set_category(category);
    }
    pub(super) fn search_mut(&mut self) -> &mut TextEdit {
        self.browser.search_mut()
    }
    pub(super) fn toggle_installed_only(&mut self) {
        self.browser.toggle_installed_only();
    }
    pub(super) fn set_detail_menu(&mut self, menu: Option<DetailMenu>) {
        self.browser.set_detail_menu(menu);
    }
    pub(super) fn set_detail_tab(&mut self, tab: DetailTab) {
        self.browser.set_detail_tab(tab);
    }
    pub(super) fn toggle_show_files(&mut self) {
        self.browser.toggle_show_files();
    }
    pub(super) fn set_confirmation(&mut self, confirmation: Option<Confirm>) {
        self.browser.set_confirmation(confirmation);
    }
    pub(super) fn parameter_edit(
        &mut self,
        scope: &DetailScope,
        key: InferenceParameter,
    ) -> Option<&mut TextEdit> {
        let locked = self.locked();
        self.browser.parameter_edit(locked, scope, key)
    }
    pub(super) fn pitch_edit(&mut self, scope: &DetailScope) -> Option<&mut TextEdit> {
        let locked = self.locked();
        self.browser.pitch_edit(&self.catalog, locked, scope)
    }
    #[cfg(test)]
    pub(super) fn fixture_parameter_mut(
        &mut self,
        key: InferenceParameter,
    ) -> Option<&mut TextEdit> {
        self.browser.fixture_parameter_mut(key)
    }

    pub(super) fn catalog(&self) -> &ModelCatalog {
        &self.catalog
    }

    pub(super) fn with_fixture_catalog(catalog: ModelCatalog) -> Self {
        Self {
            catalog,
            ..Self::new()
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_catalog_mut(&mut self) -> &mut ModelCatalog {
        &mut self.catalog
    }

    pub fn verifying_install(&self, key: &Key) -> bool {
        self.operations.verifying_install(key)
    }

    pub fn update_available(&self, key: &Key) -> bool {
        !self.verifying_install(key)
            && self
                .catalog
                .cards()
                .iter()
                .any(|card| card.key.as_ref() == Some(key) && card.update_available)
    }
    pub fn package(&self) -> Option<&Package> {
        self.browser.package(&self.catalog)
    }
    pub fn model(&self) -> Option<&Model> {
        self.browser.model(&self.catalog)
    }
    pub fn backend(&self) -> Option<&Backend> {
        self.browser.backend(&self.catalog)
    }
    pub fn request(&self) -> Option<WorkerModelRequest> {
        self.browser.request(&self.catalog)
    }
    pub fn recipe_for(&self, key: &Key) -> Option<&RecipeSession> {
        self.operations.recipe().filter(|r| &r.key == key)
    }
    pub fn recipe_reserved(&self) -> bool {
        self.operations.recipe_reserved()
    }
    pub fn locked(&self) -> bool {
        self.busy() || self.browser.confirmation().is_some() || self.recipe_reserved()
    }
    pub fn busy(&self) -> bool {
        self.pending_kind().is_some() || self.download.as_ref().is_some_and(|d| d.2)
    }
    pub fn dirty_execution(&self) -> bool {
        self.browser.dirty_execution(&self.catalog)
    }
    pub fn inference_edits(&self) -> Result<Vec<WorkerInferenceEdit>, ()> {
        self.browser.inference_edits(&self.catalog)
    }
    pub fn voice_conversion_enabled(&self, receipt: &Receipt) -> bool {
        self.browser.voice_conversion_enabled(receipt)
    }
    pub fn pitch_conversion_enabled(&self) -> bool {
        self.model().is_some_and(|model| {
            model.receipts.iter().any(|r| {
                r.service == AiService::Tts
                    && r.rvc_available
                    && (r.rvc_required || self.voice_conversion_enabled(r))
            })
        })
    }
    pub fn toggle_voice_conversion(&mut self, revision: &str) {
        let locked = self.locked();
        self.browser
            .toggle_voice_conversion(&self.catalog, locked, revision);
    }
    pub fn conversion_edits(&self) -> Result<Vec<WorkerVoiceConversionEdit>, ()> {
        self.browser.conversion_edits(&self.catalog)
    }
    pub fn can_save(&self) -> bool {
        self.browser.can_save(&self.catalog, self.busy())
    }

    pub fn reviewed(&self) -> bool {
        self.browser.reviewed(&self.catalog)
    }
    pub fn filter(&self, card: &Card) -> bool {
        self.browser.filter(card)
    }
    fn reset_draft(&mut self, model: Option<String>) {
        self.browser.reset_draft(&self.catalog, model);
    }
    pub fn has_draft_changes(&self) -> bool {
        self.browser.has_draft_changes(&self.catalog)
    }
    pub(super) fn show_catalog_category(&mut self, category: Category) {
        self.browser.show_catalog_category(category);
    }

    pub fn clear_selection(&mut self) {
        self.browser.clear_selection();
        self.error = None;
        self.notice = None;
    }
    pub fn select_package(&mut self, key: Key) {
        self.browser.select_package(&self.catalog, key);
        self.error = None;
        self.notice = None;
    }
    pub fn select_model(&mut self, id: String) {
        let locked = self.locked();
        let before = self.browser.detail_scope();
        self.browser.select_model(&self.catalog, locked, id);
        if before.model() != self.browser.model_id() {
            self.error = None;
        }
    }
    pub(super) fn detail_scope(&self) -> DetailScope {
        self.browser.detail_scope()
    }
    pub(super) fn admits_detail(&self, scope: &DetailScope) -> bool {
        self.browser.admits_detail(self.locked(), scope)
    }
    pub(super) fn choose_gpu(&mut self, id: &str) {
        let locked = self.locked();
        self.browser.choose_gpu(&self.catalog, locked, id);
    }
    pub(super) fn choose_speaker(&mut self, id: &str) {
        let locked = self.locked();
        self.browser.choose_speaker(&self.catalog, locked, id);
    }
    pub(super) fn request_backend_install(
        &mut self,
        backend: NativeBackend,
        dependency: WorkerBackendDependency,
    ) {
        let locked = self.locked();
        self.browser
            .request_backend_install(&self.catalog, locked, backend, dependency);
    }
    pub fn choose_backend(&mut self, id: NativeBackend) {
        let locked = self.locked();
        self.browser.choose_backend(&self.catalog, locked, id);
    }
    pub fn change_artifact(&mut self, key: &Key, model: &str, arg: String, path: Option<PathBuf>) {
        let busy = self.busy();
        self.browser.change_artifact(busy, key, model, arg, path);
    }
    pub fn change_voice_character(&mut self, character: CharacterId) {
        self.browser
            .change_voice_character(&self.catalog, character);
    }
    fn reset_voice_character(&mut self, character: CharacterId) {
        self.browser.reset_voice_character(&self.catalog, character);
    }
    pub fn replace_catalog(&mut self, catalog: &IndexedCatalog) -> bool {
        let verifying = self.operations.take_verifying();
        if !self.catalog.replace_catalog(catalog) && verifying.is_empty() {
            return false;
        }
        if self.browser.reconcile_catalog(&self.catalog) {
            self.error = None;
            self.notice = None;
        }
        if !verifying.is_empty() {
            let confirmed = verifying.iter().all(|(id, digest)| {
                self.catalog.packages().iter().any(|package| {
                    &package.key.package_id == id
                        && &package.key.archive_sha256 == digest
                        && package.verified
                })
            });
            if confirmed && self.error.is_none() && self.pending_kind().is_none() {
                self.notice = Some(strings::hub_install_complete());
            }
        }
        true
    }

    pub fn observe_catalog_error(&mut self, error: String) -> bool {
        let cleared = !self.operations.take_verifying().is_empty();
        let changed = self.catalog.observe_error(error.clone());
        let changed = cleared || changed || self.error.as_deref() != Some(error.as_str());
        self.error = Some(error);
        changed
    }

    pub fn observe_voice_inventory(
        &mut self,
        result: Result<Box<neuromita::ai_runtime::voice_set::VoiceSetInventory>, String>,
    ) -> bool {
        self.catalog.observe_voice_inventory(result)
    }
    fn replace_plan(&mut self, plan: &WorkerPackagePlan) {
        let Some(key) = self.catalog.replace_plan(plan) else {
            return;
        };
        if self.browser.reconcile_plan(&self.catalog, key) {
            self.error = None;
            self.notice = None;
        }
    }
    pub fn pending_kind(&self) -> Option<Pending> {
        self.operations.pending_kind()
    }
    pub fn pending_ticket(&self) -> Option<uuid::Uuid> {
        self.operations.pending_ticket()
    }
    pub fn recipe(&self) -> Option<&RecipeSession> {
        self.operations.recipe()
    }

    fn begin_file(&mut self, epoch: u64, scope: &DetailScope) -> Option<uuid::Uuid> {
        self.file_session
            .retain(|(current_epoch, current)| *current_epoch == epoch && current == scope);
        self.file_session.try_open((epoch, scope.clone()))
    }
    fn finish_file(&mut self, ticket: uuid::Uuid) -> bool {
        self.file_session.take(ticket).is_some()
    }

    pub(super) fn dismiss_surface(&mut self) {
        self.browser.dismiss_surface();
        self.file_session.clear();
        self.operations.dismiss_recipe_presentation(None);
    }

    pub(super) fn open_recipe_model_menu(&mut self, key: &Key) {
        if self.busy() {
            return;
        }
        self.operations.open_model_menu(key);
    }

    #[cfg(test)]
    pub fn fixture_pending(&mut self, kind: Pending) -> uuid::Uuid {
        let ticket = uuid::Uuid::new_v4();
        self.operations.interrupt();
        assert!(
            self.operations.begin(
                PendingOperation::new(kind, ticket, None)
                    .expect("fixture kind without model origin")
                    .with_presentation_revision(self.browser.presentation_revision())
            )
        );
        ticket
    }

    #[cfg(test)]
    pub fn fixture_clear_pending(&mut self) {
        self.operations.interrupt();
    }
    #[cfg(test)]
    pub fn fixture_set_recipe(&mut self, recipe: RecipeSession) {
        self.operations.fixture_set_recipe(recipe);
    }
    #[cfg(test)]
    pub fn fixture_recipe_mut(&mut self) -> Option<&mut RecipeSession> {
        self.operations.fixture_recipe_mut()
    }

    pub fn voice_set_result(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<crate::desktop_common::contracts::VoiceSetUpdate, String>,
    ) -> bool {
        use crate::desktop_common::contracts::VoiceSetUpdate;
        let Some(operation) = self
            .operations
            .take_matching_operation(Pending::VoiceSet, ticket)
        else {
            return false;
        };
        match result {
            Ok(VoiceSetUpdate::Plan(plan)) => {
                if operation.presentation_revision() == Some(self.browser.presentation_revision()) {
                    self.browser.set_confirmation(Some(Confirm::VoiceSet(plan)));
                }
            }
            Ok(VoiceSetUpdate::Requested) => self.notice = Some(strings::hub_install_started()),
            Ok(VoiceSetUpdate::Refreshed | VoiceSetUpdate::Exported) => self.notice = None,
            Err(error) => self.error = Some(error),
        }
        true
    }
    pub fn result(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<WorkerBrowserUpdate, String>,
    ) -> bool {
        let plan_key;
        let completion = match &result {
            Err(_) => WorkerCompletion::Failed,
            Ok(WorkerBrowserUpdate::UpdatesChecked) => WorkerCompletion::Kind(Pending::Refresh),
            Ok(WorkerBrowserUpdate::ExecutionSaved(model, _)) => WorkerCompletion::Execution(model),
            Ok(WorkerBrowserUpdate::Plan(plan)) => {
                plan_key = Key {
                    package_id: plan.package.package_id.clone(),
                    archive_sha256: plan.package.archive.sha256.clone(),
                };
                WorkerCompletion::Configuration(&plan_key)
            }
            Ok(WorkerBrowserUpdate::WeightsPlan(_, request)) => {
                WorkerCompletion::WeightsReview(request)
            }
            Ok(WorkerBrowserUpdate::RecipePrepared {
                package,
                selection,
                review,
                ..
            }) => {
                if package.as_ref().is_some_and(|plan| {
                    plan.package.package_id != selection.package_id
                        || plan.package.archive.sha256 != selection.archive_sha256
                }) || review
                    .as_ref()
                    .is_ok_and(|plan| plan.selection != *selection)
                {
                    return false;
                }
                WorkerCompletion::RecipePrepared(selection)
            }
            Ok(WorkerBrowserUpdate::RecipePlan(plan)) => {
                WorkerCompletion::RecipePlan(&plan.selection)
            }
            Ok(WorkerBrowserUpdate::Installed { .. }) => WorkerCompletion::Installed,
            Ok(WorkerBrowserUpdate::RuntimeInstalled(..)) => {
                WorkerCompletion::Kind(Pending::Runtime)
            }
            Ok(WorkerBrowserUpdate::Removed(_)) => WorkerCompletion::Kind(Pending::Remove),
            Ok(WorkerBrowserUpdate::Stopped) => WorkerCompletion::Kind(Pending::Stop),
            Ok(WorkerBrowserUpdate::KnowledgeSelected) => {
                WorkerCompletion::Kind(Pending::KnowledgeSelection)
            }
            Ok(WorkerBrowserUpdate::WeightsRequested) => WorkerCompletion::Kind(Pending::Weights),
            Ok(WorkerBrowserUpdate::Started(_) | WorkerBrowserUpdate::VoiceConversionSaved) => {
                WorkerCompletion::Unsupported
            }
        };
        let Some(operation) = self.operations.take_worker(ticket, completion) else {
            return false;
        };
        let pending = Some(operation.kind());
        let current_presentation =
            operation.presentation_revision() == Some(self.browser.presentation_revision());
        let current_model = current_presentation
            && operation.origin().is_some_and(|origin| {
                origin.matches_selection(self.browser.selected(), self.browser.model_id())
            });
        let current_removal = current_presentation
            && operation.removal_origin().is_some_and(|origin| {
                origin.matches_selection(self.browser.selected(), self.browser.model_id())
            });
        match result {
            Err(e) => {
                if matches!(
                    pending,
                    Some(
                        Pending::RecipePrepare
                            | Pending::RecipeReview
                            | Pending::RecipeDiscover
                            | Pending::RecipeInstall
                    )
                ) {
                    self.operations.recipe_failed(operation.kind(), e, false);
                } else {
                    self.error = Some(e);
                }
                self.notice = None;
            }
            Ok(update) => {
                self.error = None;
                let install_warning = match &update {
                    WorkerBrowserUpdate::Installed { warning, .. } => warning.clone(),
                    _ => None,
                };
                self.notice = match update {
                    WorkerBrowserUpdate::UpdatesChecked => Some(strings::hub_updates_checked()),
                    WorkerBrowserUpdate::Plan(plan) => {
                        self.replace_plan(&plan);
                        if pending == Some(Pending::Inference) {
                            if current_model {
                                self.browser.clear_conversion_draft();
                            }
                            Some(strings::hub_saved())
                        } else {
                            None
                        }
                    }
                    WorkerBrowserUpdate::RecipePrepared {
                        package,
                        selection,
                        review,
                        already_installed,
                    } => {
                        if let Some(package) = package {
                            self.replace_plan(&package);
                        }
                        if let Some(completed) =
                            self.operations
                                .prepared_recipe(selection, review, already_installed)
                        {
                            if matches!(self.browser.confirmation(), Some(Confirm::Package(key)) if key == &completed)
                            {
                                self.browser.set_confirmation(None);
                            }
                            self.notice = None;
                            return true;
                        }
                        None
                    }
                    WorkerBrowserUpdate::RecipePlan(plan) => {
                        self.operations.receive_recipe_plan(plan);
                        None
                    }
                    WorkerBrowserUpdate::WeightsPlan(plan, request) => {
                        if current_model {
                            self.browser.set_review(Some((*request, plan.size_bytes())));
                        }
                        None
                    }
                    WorkerBrowserUpdate::ExecutionSaved(id, choice) => {
                        if let Some(origin) = operation.origin() {
                            self.catalog.save_execution(
                                origin.key(),
                                &id,
                                (choice.backend, choice.gpu_luid.clone(), choice.available),
                            );
                        }
                        Some(strings::hub_saved())
                    }
                    WorkerBrowserUpdate::Installed { .. }
                    | WorkerBrowserUpdate::RuntimeInstalled(..) => {
                        if pending == Some(Pending::Weights) && current_model {
                            self.browser.set_review(None);
                        }

                        if pending == Some(Pending::RecipeInstall) {
                            if let Some(recipe_key) =
                                self.operations.complete_recipe(install_warning.clone())
                            {
                                if current_presentation
                                    && self.browser.selected() == Some(&recipe_key)
                                {
                                    self.browser.set_review(None);
                                }
                                if let Some(Confirm::CancelRecipe {
                                    key,
                                    return_to_recipe,
                                    ..
                                }) = self.browser.confirmation()
                                {
                                    if key == &recipe_key {
                                        self.browser.set_confirmation(
                                            return_to_recipe.then(|| Confirm::Package(key.clone())),
                                        );
                                    }
                                }
                            }
                        }
                        self.error = install_warning;
                        (pending != Some(Pending::RecipeInstall)).then(strings::hub_installed)
                    }
                    WorkerBrowserUpdate::WeightsRequested => Some(strings::hub_install_started()),
                    WorkerBrowserUpdate::KnowledgeSelected
                    | WorkerBrowserUpdate::VoiceConversionSaved => Some(strings::hub_saved()),
                    WorkerBrowserUpdate::Started(s) => {
                        self.session = Some(s);
                        Some(strings::hub_ready())
                    }
                    WorkerBrowserUpdate::Removed(warning) => {
                        self.session = None;
                        if current_removal {
                            self.clear_selection();
                        }
                        self.error = warning;
                        Some(strings::hub_removed())
                    }
                    WorkerBrowserUpdate::Stopped => {
                        self.session = None;
                        Some(strings::hub_stopped())
                    }
                };
            }
        }
        true
    }
    pub(super) fn finish_rvc_selection(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<(), String>,
    ) -> bool {
        if !self.operations.take_matching(Pending::RvcSelection, ticket) {
            return false;
        }
        match result {
            Ok(()) => self.notice = Some(strings::hub_saved()),
            Err(error) => self.error = Some(error),
        }
        true
    }

    pub(super) fn interrupted(&mut self, error: &str) {
        self.dismiss_surface();
        self.operations.finish_models();
        if let Some(operation) = self.operations.interrupt() {
            if matches!(
                operation.kind(),
                Pending::RecipePrepare
                    | Pending::RecipeReview
                    | Pending::RecipeDiscover
                    | Pending::RecipeInstall
            ) {
                self.operations
                    .recipe_failed(operation.kind(), error.into(), true);
            } else {
                self.error = Some(error.into());
            }
        }
        // Core reconnect will publish the authoritative transfer state.
        self.download.set(None);
    }

    pub fn speech_result(&mut self, ticket: uuid::Uuid, result: Result<(), String>) -> bool {
        if !self
            .operations
            .take_matching(Pending::SpeechSelection, ticket)
        {
            return false;
        }
        match result {
            Ok(()) => self.notice = Some(strings::hub_saved()),
            Err(e) => self.error = Some(e),
        }
        true
    }
}
#[derive(Clone)]
pub(super) struct HubStopBinding {
    pub target: super::features::engine::WorkerStop,
    navigation: u64,
    detail: DetailScope,
}

impl State {
    fn hub_visible(&self, epoch: u64) -> bool {
        self.navigation_epoch() == epoch
            && self.mount() == super::shell_route::Mount::Page(super::state::Page::AiHub)
    }

    pub(super) fn hub_cancel_download_at(&mut self, epoch: u64, operation: uuid::Uuid) {
        if !self.hub_visible(epoch)
            || self.hub.recipe_reserved()
            || self.hub.browser.confirmation().is_some()
            || self.hub.download.cancel_target() != Some(operation)
        {
            return;
        }
        self.dispatch(Command::Native(NativeCommand::CancelNativePackageInstall(
            operation,
        )));
    }

    pub(super) fn hub_review_binding(&self) -> HubReviewBinding {
        HubReviewBinding {
            epoch: self.navigation_epoch(),
            presentation: self.hub.browser.presentation_revision(),
            publication: self.hub.operations.recipe_publication(),
        }
    }
    pub(super) fn hub_review_current(&self, binding: HubReviewBinding) -> bool {
        self.hub_confirmation_current(binding.epoch, binding.presentation)
            && self.hub_review_binding() == binding
    }
    pub(super) fn hub_review_confirm(&mut self, binding: HubReviewBinding) {
        if self.hub_review_current(binding) {
            self.hub_confirm();
        }
    }

    pub(super) fn hub_detail_current(&self, epoch: u64, scope: &DetailScope) -> bool {
        self.hub_visible(epoch) && self.hub.browser.matches_detail(scope)
    }

    pub(super) fn hub_admits_detail(&self, epoch: u64, scope: &DetailScope) -> bool {
        self.hub_visible(epoch) && self.hub.admits_detail(scope)
    }

    pub(super) fn hub_catalog_current(&self, epoch: u64, scope: &DetailScope) -> bool {
        self.hub_detail_current(epoch, scope)
            && self.hub.browser.selected().is_none()
            && self.hub.browser.confirmation().is_none()
    }
    pub(super) fn hub_card_current(&self, epoch: u64, scope: &DetailScope, key: &Key) -> bool {
        self.hub_catalog_current(epoch, scope)
            && self
                .hub
                .catalog
                .cards()
                .iter()
                .any(|card| card.key.as_ref() == Some(key) && self.hub.filter(card))
    }
    pub(super) fn hub_voice_action_at(
        &mut self,
        epoch: u64,
        scope: &DetailScope,
        action: VoiceSetAction,
    ) {
        if self.hub_voice_import_current(epoch, scope) {
            self.hub_voice_set(action);
        }
    }
    pub(super) fn hub_search_edit(
        &mut self,
        epoch: u64,
        scope: &DetailScope,
    ) -> Option<&mut TextEdit> {
        if !self.hub_visible(epoch)
            || !self.hub.browser.matches_detail(scope)
            || self.hub.browser.selected().is_some()
            || self.hub.browser.category() == Category::Voices
        {
            return None;
        }
        Some(self.hub.search_mut())
    }

    pub(super) fn hub_parameter_edit(
        &mut self,
        epoch: u64,
        scope: &DetailScope,
        key: InferenceParameter,
    ) -> Option<&mut TextEdit> {
        if !self.hub_visible(epoch) {
            return None;
        }
        self.hub.parameter_edit(scope, key)
    }

    pub(super) fn hub_pitch_edit(
        &mut self,
        epoch: u64,
        scope: &DetailScope,
    ) -> Option<&mut TextEdit> {
        if !self.hub_visible(epoch) {
            return None;
        }
        self.hub.pitch_edit(scope)
    }

    fn hub_voice_import_current(&self, epoch: u64, scope: &DetailScope) -> bool {
        self.hub_admits_detail(epoch, scope)
            && self.hub.browser.selected().is_none()
            && self.hub.browser.category() == Category::Voices
            && !self.hub.locked()
    }

    pub(super) fn choose_hub_voice_import(
        &mut self,
        epoch: u64,
        scope: DetailScope,
        tx: &mut rune::Tx,
    ) {
        if !self.hub_voice_import_current(epoch, &scope) {
            tx.live_only();
            return;
        }
        let Some(ticket) = self.hub.begin_file(epoch, &scope) else {
            tx.live_only();
            return;
        };
        tx.open_file(
            rune::FileDialogOptions {
                title: self.t(strings::hub_voice_set_import()),
                ..Default::default()
            },
            move |s: &mut State, result, tx| {
                if !s.hub.finish_file(ticket) || !s.hub_voice_import_current(epoch, &scope) {
                    tx.live_only();
                    return;
                }
                match result {
                    Ok(Some(path)) => s.hub_voice_set(VoiceSetAction::Import(path)),
                    Ok(None) => tx.live_only(),
                    Err(error) => s.hub.error = Some(error.to_string()),
                }
            },
        );
    }

    fn hub_artifact_current(
        &self,
        epoch: u64,
        scope: &DetailScope,
        arg: &str,
        previous: Option<&PathBuf>,
    ) -> bool {
        self.hub_visible(epoch)
            && self.hub.admits_detail(scope)
            && scope.tab() == DetailTab::Resources
            && self.hub.package().is_some_and(|p| p.verified)
            && self.hub.model().is_some_and(|m| {
                m.artifacts
                    .iter()
                    .any(|(a, required)| a == arg && (*required || self.hub.browser.show_files()))
            })
            && self.hub.browser.paths().get(arg) == previous
    }

    pub(super) fn choose_hub_artifact(
        &mut self,
        epoch: u64,
        scope: DetailScope,
        arg: String,
        previous: Option<PathBuf>,
        tx: &mut rune::Tx,
    ) {
        if !self.hub_artifact_current(epoch, &scope, &arg, previous.as_ref()) {
            tx.live_only();
            return;
        }
        let Some(ticket) = self.hub.begin_file(epoch, &scope) else {
            tx.live_only();
            return;
        };
        tx.open_file(
            rune::FileDialogOptions {
                title: arg.clone(),
                ..Default::default()
            },
            move |s: &mut State, result, tx| {
                if !s.hub.finish_file(ticket)
                    || !s.hub_artifact_current(epoch, &scope, &arg, previous.as_ref())
                {
                    tx.live_only();
                    return;
                }
                match result {
                    Ok(Some(path)) => s.hub.change_artifact(
                        scope.package().unwrap(),
                        scope.model().unwrap(),
                        arg,
                        Some(path),
                    ),
                    Ok(None) => tx.live_only(),
                    Err(error) => s.hub.error = Some(error.to_string()),
                }
            },
        );
    }

    pub(super) fn remove_hub_artifact(
        &mut self,
        epoch: u64,
        scope: &DetailScope,
        arg: &str,
        previous: Option<&PathBuf>,
        tx: &mut rune::Tx,
    ) {
        if !self.hub_artifact_current(epoch, scope, arg, previous) || previous.is_none() {
            tx.live_only();
            return;
        }
        self.hub.change_artifact(
            scope.package().unwrap(),
            scope.model().unwrap(),
            arg.to_owned(),
            None,
        );
    }

    fn hub_submit(&mut self, pending: Pending, ticket: uuid::Uuid, command: Command) -> bool {
        if self.hub.busy() {
            return false;
        }
        self.hub_dispatch(pending, ticket, command)
    }

    fn hub_dispatch(&mut self, kind: Pending, ticket: uuid::Uuid, command: Command) -> bool {
        self.hub.error = None;
        self.hub.notice = None;
        if self.preview {
            self.hub.notice = Some(strings::preview_no_action());
            return false;
        }
        let operation = match &command {
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::RemoveWorker { id, digest, model }),
            ) if kind == Pending::Remove => Some(PendingOperation::remove(
                ticket,
                Key {
                    package_id: id.clone(),
                    archive_sha256: digest.clone(),
                },
                model.clone(),
            )),
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(
                    WorkerBrowserCommand::SaveExecution { request, .. }
                    | WorkerBrowserCommand::SaveConfiguration { request, .. }
                    | WorkerBrowserCommand::SaveInference { request, .. }
                    | WorkerBrowserCommand::PreviewWeights { request, .. }
                    | WorkerBrowserCommand::InstallWeights(request),
                ),
            ) => PendingOperation::new(kind, ticket, Some(ModelOrigin::from_request(request))),
            _ => PendingOperation::new(kind, ticket, None),
        };
        let Some(operation) = operation
            .map(|op| op.with_presentation_revision(self.hub.browser.presentation_revision()))
        else {
            return false;
        };
        if self.hub.pending_kind().is_some() {
            return false;
        }
        if self.dispatch(command) {
            self.hub.operations.begin(operation)
        } else {
            self.hub.error = self.error.take();
            false
        }
    }
    pub fn hub_voice_set(&mut self, action: VoiceSetAction) {
        let ticket = uuid::Uuid::new_v4();
        self.hub_submit(
            Pending::VoiceSet,
            ticket,
            Command::VoiceSetAt(ticket, action),
        );
    }
    pub fn hub_browse(&mut self, pending: Pending, command: WorkerBrowserCommand) {
        let ticket = uuid::Uuid::new_v4();
        self.hub_submit(
            pending,
            ticket,
            Command::HubWorkerAt(ticket, HubWorkerAction::Browse(command)),
        );
    }
    pub fn hub_open(&mut self, key: Key) {
        if self.hub.busy() {
            return;
        }
        self.hub.select_package(key);
    }
    pub(super) fn hub_check_updates_at(&mut self, epoch: u64, scope: &DetailScope) {
        if self.hub_admits_detail(epoch, scope) {
            self.hub_check_updates();
        }
    }
    pub fn hub_check_updates(&mut self) {
        let ticket = uuid::Uuid::new_v4();
        self.hub_submit(
            Pending::Refresh,
            ticket,
            Command::CheckWorkerUpdates(Some(ticket)),
        );
    }

    pub(super) fn hub_stop_targets(
        &self,
        runtime: &neuromita::ai_runtime::runtime_status::RuntimeSnapshot,
    ) -> Vec<super::features::engine::WorkerStop> {
        use super::features::engine::WorkerStop;
        self.hub
            .package()
            .into_iter()
            .flat_map(|package| &package.models)
            .flat_map(|model| &model.receipts)
            .filter_map(|receipt| {
                WorkerStop::from_status(
                    receipt.service,
                    &receipt.reference,
                    runtime.services.get(&receipt.service)?,
                )
            })
            .collect()
    }

    pub(super) fn hub_stop_bindings(&self) -> Vec<HubStopBinding> {
        if !self.engine_ui.runtime_observed {
            return Vec::new();
        }
        let detail = self.hub.detail_scope();
        let navigation = self.navigation_epoch();
        self.hub_stop_targets(&self.engine_ui.runtime_status)
            .into_iter()
            .map(|target| HubStopBinding {
                target,
                navigation,
                detail: detail.clone(),
            })
            .collect()
    }

    pub(super) fn hub_stop_worker_at(&mut self, binding: &HubStopBinding) {
        let target = &binding.target;
        if !self.hub_admits_detail(binding.navigation, &binding.detail)
            || !self.engine_live()
            || !self.engine_ui.runtime_observed
            || !self
                .hub_stop_targets(&self.engine_ui.runtime_status)
                .contains(target)
        {
            return;
        }
        self.hub_browse(
            Pending::Stop,
            WorkerBrowserCommand::StopService(
                target.service,
                target.model.clone(),
                target.generation,
            ),
        );
    }

    pub fn hub_update_worker(&mut self, old: Key, model: Option<String>) {
        if self.hub.locked() {
            return;
        }
        if !self.hub.update_available(&old) {
            return;
        }
        self.hub_prepare_recipe(old, model, true);
    }
    pub fn hub_review_recipe(&mut self) {
        if self.hub.busy() {
            return;
        }
        if let Some(selection) = self.hub.operations.review_recipe() {
            self.hub_browse(
                Pending::RecipeReview,
                WorkerBrowserCommand::PreviewRecipe(selection),
            );
        }
    }
    pub fn hub_toggle_recipe_model(&mut self, id: &str) {
        if self.hub.busy() {
            return;
        }
        let Some(recipe) = self.hub.recipe() else {
            return;
        };
        if !self
            .hub
            .catalog
            .packages()
            .iter()
            .find(|p| p.key == recipe.key)
            .is_some_and(|p| {
                p.allows_recipe_model_selection
                    && p.models
                        .iter()
                        .any(|m| m.id == id && m.recipe_installable())
            })
        {
            return;
        }
        if self.hub.operations.toggle_model(id) {
            self.hub_review_recipe();
        }
    }
    pub fn hub_finish_recipe_models(&mut self) {
        if self.hub.operations.finish_models() {
            self.hub_review_recipe();
        }
    }
    pub fn hub_toggle_recipe_rvc(&mut self) {
        if self.hub.busy() {
            return;
        }
        let Some(recipe) = self.hub.recipe() else {
            return;
        };
        if self
            .hub
            .catalog
            .packages()
            .iter()
            .find(|p| p.key == recipe.key)
            .is_some_and(|p| p.rvc_available)
        {
            return;
        }
        if self.hub.operations.toggle_rvc() {
            self.hub_review_recipe();
        }
    }
    pub(super) fn hub_show_recipe_status_at(
        &mut self,
        scope: &DetailScope,
        binding: HubReviewBinding,
        key: &Key,
    ) {
        if self.hub_detail_current(binding.epoch, scope)
            && self.hub_review_binding() == binding
            && self.hub.browser.confirmation().is_none()
            && self.hub.recipe_for(key).is_some()
        {
            self.hub_show_recipe(key.clone());
        }
    }
    pub fn hub_show_recipe(&mut self, key: Key) {
        if let Some(Confirm::Package(_)) | None = self.hub.browser.confirmation() {
            self.hub.set_confirmation(Some(Confirm::Package(key)));
        }
    }
    pub(super) fn hub_open_recipe_at(&mut self, epoch: u64, scope: &DetailScope, key: Key) {
        if self.hub_admits_detail(epoch, scope) && self.hub.browser.selected() == Some(&key) {
            self.hub_open_recipe(key);
        }
    }
    pub fn hub_open_recipe(&mut self, key: Key) {
        self.hub_show_recipe(key.clone());
        self.hub_start_recipe(key);
    }
    pub fn hub_start_recipe(&mut self, key: Key) {
        self.hub_start_recipe_with_model(key, None);
    }
    pub fn hub_install_selected_model(&mut self, key: Key, model: String) {
        if self.hub.locked() {
            return;
        }
        if self.hub.update_available(&key) {
            self.hub_update_worker(key, Some(model));
            return;
        }
        if self
            .hub
            .catalog
            .packages()
            .iter()
            .find(|p| p.key == key)
            .is_some_and(|p| {
                p.models
                    .iter()
                    .any(|m| m.id == model && m.recipe_installable())
            })
        {
            self.hub_start_recipe_with_model(key, Some(model));
        }
    }
    fn hub_start_recipe_with_model(&mut self, key: Key, model: Option<String>) {
        self.hub_prepare_recipe(key, model, false);
    }
    fn hub_prepare_recipe(&mut self, key: Key, model: Option<String>, updating: bool) {
        if self.hub.busy() || self.hub.recipe_reserved() || self.hub.verifying_install(&key) {
            return;
        }
        if self.preview {
            self.hub.notice = Some(strings::preview_no_action());
            return;
        }
        if !self
            .hub
            .operations
            .start_recipe(key.clone(), model.clone(), updating)
        {
            return;
        }
        self.hub_browse(
            Pending::RecipePrepare,
            WorkerBrowserCommand::PrepareRecipe {
                id: key.package_id,
                digest: key.archive_sha256,
                model,
                update: updating,
            },
        );
        if self.hub.pending_kind() != Some(Pending::RecipePrepare) {
            let error = self
                .hub
                .error
                .take()
                .unwrap_or_else(|| "Could not start installation".into());
            self.hub
                .operations
                .recipe_failed(Pending::RecipePrepare, error, false);
        }
    }
    pub fn hub_worker_result(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<WorkerBrowserUpdate, String>,
    ) -> bool {
        let prepared = match &result {
            Ok(WorkerBrowserUpdate::RecipePrepared { .. }) => {
                self.hub.recipe().map(|recipe| recipe.key.clone())
            }
            _ => None,
        };
        if !self.hub.result(ticket, result) {
            return false;
        }
        if let Some(key) = prepared {
            self.hub_resume_prepared_recipe(key);
        }
        true
    }

    fn hub_resume_prepared_recipe(&mut self, key: Key) {
        match self.hub.operations.resume_recipe(&key) {
            Some(RecipeResume::Apply) => self.hub_apply_recipe_plan(),
            Some(RecipeResume::Offer { allow_catalog })
                if self.page == crate::desktop::state::Page::AiHub
                    && (self.hub.browser.selected() == Some(&key)
                        || (allow_catalog && self.hub.browser.selected().is_none())) =>
            {
                self.hub_show_recipe(key)
            }
            _ => {}
        }
    }

    fn hub_apply_recipe_plan(&mut self) {
        let (pending, command) = match self.hub.operations.apply_recipe() {
            None => return,
            Some(RecipeApply::Review) => {
                self.hub_review_recipe();
                return;
            }
            Some(RecipeApply::Discover {
                selection,
                revision,
            }) => (
                Pending::RecipeDiscover,
                WorkerBrowserCommand::DiscoverRecipeRvc {
                    selection,
                    revision,
                },
            ),
            Some(RecipeApply::Install {
                selection,
                revision,
                license_accepted,
            }) => (
                Pending::RecipeInstall,
                WorkerBrowserCommand::ConfirmRecipe {
                    selection,
                    revision,
                    license_accepted,
                },
            ),
        };
        let ticket = uuid::Uuid::new_v4();
        if !self.hub_dispatch(
            pending,
            ticket,
            Command::HubWorkerAt(ticket, HubWorkerAction::Browse(command)),
        ) {
            let error = self
                .hub
                .error
                .take()
                .unwrap_or_else(|| "Could not start installation".into());
            self.hub.operations.recipe_failed(pending, error, false);
        }
    }
    pub(super) fn hub_request_cancel_recipe_at(
        &mut self,
        epoch: u64,
        key: &Key,
        ticket: Option<uuid::Uuid>,
    ) {
        if self.hub_visible(epoch)
            && self
                .hub
                .operations
                .cancel_ticket(key)
                .is_some_and(|active| Some(active) == ticket)
        {
            self.hub_request_cancel_recipe();
        }
    }
    pub fn hub_request_cancel_recipe(&mut self) {
        let Some(recipe) = self.hub.recipe() else {
            return;
        };
        if !recipe.stage.transferring() || recipe.stage == RecipeStage::Cancelling {
            return;
        }
        let key = recipe.key.clone();
        let Some(ticket) = self.hub.operations.cancel_ticket(&key) else {
            return;
        };
        let return_to_recipe = match self.hub.browser.confirmation() {
            Some(Confirm::Package(current)) if current == &key => true,
            None => false,
            _ => return,
        };
        self.hub.set_confirmation(Some(Confirm::CancelRecipe {
            key,
            ticket,
            return_to_recipe,
        }));
    }
    pub(super) fn hub_can_cancel_recipe(&self, key: &Key, ticket: uuid::Uuid) -> bool {
        self.hub.operations.cancel_ticket(key) == Some(ticket)
    }
    fn hub_cancel_recipe(&mut self, key: &Key, ticket: uuid::Uuid) {
        if !self.hub_can_cancel_recipe(key, ticket) {
            return;
        }
        if self.dispatch(Command::CancelWorkerRecipe(ticket)) {
            self.hub.operations.mark_cancelling(key, ticket);
        }
    }
    pub fn hub_defer_recipe(&mut self) {
        if !self.hub.busy() && self.hub.operations.defer_recipe() {
            self.hub_cancel_confirmation();
        }
    }
    pub(super) fn hub_confirm_at(&mut self, epoch: u64, revision: u64) {
        if self.hub_confirmation_current(epoch, revision) {
            self.hub_confirm();
        }
    }
    pub(super) fn hub_cancel_confirmation_at(&mut self, epoch: u64, revision: u64) {
        if self.hub_confirmation_current(epoch, revision) {
            self.hub_cancel_confirmation();
        }
    }
    pub(super) fn hub_confirmation_current(&self, epoch: u64, revision: u64) -> bool {
        self.hub_visible(epoch)
            && self.hub.browser.presentation_revision() == revision
            && self.hub.browser.confirmation().is_some()
    }
    pub fn hub_cancel_confirmation(&mut self) {
        let previous = self.hub.browser.take_confirmation();
        if let Some(Confirm::Package(key)) = &previous {
            self.hub.operations.dismiss_recipe_presentation(Some(key));
        }
        self.hub_finish_recipe_models();
        if let Some(Confirm::CancelRecipe {
            key,
            return_to_recipe: true,
            ..
        }) = previous
        {
            self.hub.set_confirmation(Some(Confirm::Package(key)));
        }
    }
    pub fn hub_confirm(&mut self) {
        let Some(confirm) = self.hub.browser.take_confirmation() else {
            return;
        };
        match confirm {
            Confirm::CancelRecipe {
                key,
                ticket,
                return_to_recipe,
            } => {
                self.hub_cancel_recipe(&key, ticket);
                if return_to_recipe {
                    self.hub.set_confirmation(Some(Confirm::Package(key)));
                }
            }
            Confirm::Package(key) => {
                self.hub
                    .set_confirmation(Some(Confirm::Package(key.clone())));
                if self.hub.busy() {
                    return;
                }
                let Some(recipe) = self.hub.recipe_for(&key) else {
                    self.hub_start_recipe(key);
                    return;
                };
                match recipe.stage {
                    RecipeStage::Complete => {
                        self.hub_cancel_confirmation();
                        return;
                    }
                    RecipeStage::Failed | RecipeStage::Cancelled => {
                        self.hub_prepare_recipe(
                            key,
                            recipe.requested_model.clone(),
                            recipe.updating,
                        );
                        return;
                    }
                    RecipeStage::Review => {}
                    _ => return,
                }
                self.hub_apply_recipe_plan();
            }
            Confirm::VoiceSet(plan) => {
                let confirmation = plan.confirmation();
                self.hub_voice_set(VoiceSetAction::Install(plan.identity, confirmation));
            }
            Confirm::Runtime(dep) => {
                self.hub_browse(Pending::Runtime, WorkerBrowserCommand::InstallRuntime(dep))
            }
            Confirm::Remove { key, model } => self.hub_browse(
                Pending::Remove,
                WorkerBrowserCommand::RemoveWorker {
                    id: key.package_id,
                    digest: key.archive_sha256,
                    model,
                },
            ),
            Confirm::Execution => self.hub_save_execution(),
            Confirm::Discard => self.hub.clear_selection(),
            Confirm::Model(id) => self.hub.reset_draft(Some(id)),
            Confirm::Character(id) => self.hub.reset_voice_character(id),
        }
    }
    pub fn hub_save_execution(&mut self) {
        if !self.hub.can_save() {
            return;
        }
        let Some(request) = self.hub.request() else {
            return;
        };
        let Ok(edits) = self.hub.inference_edits() else {
            return;
        };
        let Ok(conversions) = self.hub.conversion_edits() else {
            return;
        };
        let execution = self
            .hub
            .dirty_execution()
            .then(|| {
                self.hub
                    .browser
                    .backend_id()
                    .map(|b| (b, self.hub.browser.gpu_id().map(str::to_owned)))
            })
            .flatten();
        self.hub_browse(
            Pending::Inference,
            WorkerBrowserCommand::SaveConfiguration {
                request,
                execution,
                edits,
                conversions,
            },
        );
    }
    pub fn hub_close(&mut self) {
        if self.hub.locked() {
            return;
        }
        if self.hub.has_draft_changes() {
            self.hub.set_confirmation(Some(Confirm::Discard))
        } else {
            self.hub.clear_selection()
        }
    }
    pub fn hub_review_weights(&mut self) {
        let Some(request) = self.hub.request() else {
            return;
        };
        self.hub_browse(
            Pending::Review,
            WorkerBrowserCommand::PreviewWeights {
                request,
                paths: self.hub.browser.paths().clone(),
            },
        );
    }
    pub fn hub_install_weights(&mut self) {
        if !self.hub.reviewed() {
            return;
        }
        if let Some(request) = self.hub.request() {
            self.hub_browse(
                Pending::Weights,
                WorkerBrowserCommand::InstallWeights(request),
            );
        }
    }
    pub(super) fn hub_select_at(&mut self, epoch: u64, scope: &DetailScope, receipt: Receipt) {
        if self.hub_admits_detail(epoch, scope)
            && self
                .hub
                .model()
                .is_some_and(|model| model.receipts.contains(&receipt))
        {
            self.hub_select(receipt);
        }
    }
    pub(super) fn hub_toggle_conversion_at(
        &mut self,
        epoch: u64,
        scope: &DetailScope,
        receipt: &Receipt,
        expected: bool,
    ) {
        if self.hub_admits_detail(epoch, scope)
            && self
                .hub
                .model()
                .is_some_and(|model| model.receipts.contains(receipt))
            && self.hub.voice_conversion_enabled(receipt) == expected
        {
            self.hub
                .toggle_voice_conversion(&receipt.reference.package_id);
        }
    }
    pub(super) fn hub_configure_knowledge(
        &mut self,
        expected: neuromita::settings::NativeKnowledgeSelection,
        selection: neuromita::settings::NativeKnowledgeSelection,
    ) -> bool {
        let ticket = uuid::Uuid::new_v4();
        self.hub_submit(
            Pending::KnowledgeSelection,
            ticket,
            Command::HubWorkerAt(
                ticket,
                HubWorkerAction::ConfigureKnowledge {
                    expected,
                    selection,
                },
            ),
        )
    }

    pub fn hub_select(&mut self, receipt: Receipt) {
        if !receipt.selectable {
            return;
        }
        let r = receipt.reference;
        match receipt.service {
            AiService::Tts | AiService::Asr
                if self
                    .settings_ui
                    .pending_speech_model(receipt.service)
                    .is_some() => {}
            AiService::Tts | AiService::Asr => {
                let selector = SpeechSelector::Model(
                    receipt.service,
                    SpeechModelReference::rust(r.model_id, r.package_id),
                );
                let ticket = uuid::Uuid::new_v4();
                if self.hub_submit(
                    Pending::SpeechSelection,
                    ticket,
                    Command::SpeechSelectAt(ticket, selector.clone()),
                ) {
                    self.settings_ui.begin_speech_selection(ticket, selector);
                }
            }
            AiService::Embedding | AiService::Reranker => {
                let ticket = uuid::Uuid::new_v4();
                self.hub_submit(
                    Pending::KnowledgeSelection,
                    ticket,
                    Command::HubWorkerAt(
                        ticket,
                        HubWorkerAction::SelectKnowledge(receipt.service, r),
                    ),
                );
            }
            AiService::VoiceConversion => {
                let ticket = uuid::Uuid::new_v4();
                self.hub_submit(
                    Pending::RvcSelection,
                    ticket,
                    Command::Native(NativeCommand::SelectRvcModelAt(ticket, r)),
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::ai_runtime::native_worker_recipe::{WorkerRecipePlan, WorkerRecipeSelection};
    fn open(id: &str) -> Hub {
        let mut hub = super::super::hub_fixture::fixture();
        let key = hub
            .catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == id)
            .unwrap()
            .key
            .clone();
        hub.select_package(key);
        hub
    }
    #[test]
    fn download_cancellation_requires_current_publication_even_for_equal_progress() {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.page = super::super::state::Page::AiHub;
        let epoch = state.navigation_epoch();
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let sample = || Some(("Downloading".into(), 5, true));
        assert_eq!(
            state.hub.download.observe(sample(), Some(first)),
            DownloadChange::Structural
        );
        assert_eq!(
            state
                .hub
                .download
                .observe(Some(("Downloading".into(), 6, true)), Some(first)),
            DownloadChange::Visual
        );
        assert_eq!(
            state.hub.download.observe(sample(), Some(first)),
            DownloadChange::Visual
        );
        assert_eq!(
            state.hub.download.observe(sample(), Some(second)),
            DownloadChange::Structural
        );
        state.hub_cancel_download_at(epoch, first);
        assert!(commands.try_recv().is_err());
        state.hub_cancel_download_at(epoch, second);
        assert!(
            matches!(commands.try_recv(), Ok(Command::Native(NativeCommand::CancelNativePackageInstall(id))) if id == second)
        );
        assert_eq!(
            state.hub.download.observe(sample(), None),
            DownloadChange::Structural
        );
        state.hub_cancel_download_at(epoch, second);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn recipe_review_rejects_an_old_publication_without_consuming_the_dialog() {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.page = super::super::state::Page::AiHub;
        state.hub = open("f5-tts");
        let key = state.hub.browser.selected().unwrap().clone();
        let selection = WorkerRecipeSelection {
            package_id: key.package_id.clone(),
            archive_sha256: key.archive_sha256.clone(),
            model_ids: vec!["f5_tts_ru".into()],
            include_rvc: false,
            replace_archive: None,
        };
        let plan = |inventory_revision| {
            Box::new(WorkerRecipePlan {
                selection: selection.clone(),
                entries: Vec::new(),
                runtimes: Vec::new(),
                pending_rvc: None,
                settings_revision: None,
                inventory_revision,
            })
        };
        let mut recipe = RecipeSession::new(key.clone());
        recipe.prepared(selection.clone(), Ok(plan(1)));
        state.hub.fixture_set_recipe(recipe);
        state.hub.set_confirmation(Some(Confirm::Package(key)));
        let old = state.hub_review_binding();
        assert!(state.hub_review_current(old));
        state.hub.operations.receive_recipe_plan(plan(2));
        assert!(!state.hub_review_current(old));
        state.hub_review_confirm(old);
        assert!(matches!(
            state.hub.browser.confirmation(),
            Some(Confirm::Package(_))
        ));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn hub_refresh_and_recipe_open_require_current_surface_and_publication() {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.page = super::super::state::Page::AiHub;
        state.hub = open("f5-tts");
        let key = state.hub.browser.selected().unwrap().clone();
        let epoch = state.navigation_epoch();
        let old_scope = state.hub.detail_scope();
        state.hub.clear_selection();
        state.hub.select_package(key.clone());
        state.hub_open_recipe_at(epoch, &old_scope, key.clone());
        assert!(state.hub.browser.confirmation().is_none());
        assert!(commands.try_recv().is_err());
        state.hub_check_updates_at(epoch, &old_scope);
        assert!(commands.try_recv().is_err());
        let scope = state.hub.detail_scope();
        assert!(state.hub_admits_detail(epoch, &scope));
        state.hub_check_updates_at(epoch, &scope);
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::CheckWorkerUpdates(Some(_)))
        ));

        let (mut state, _) = State::fixture_with_command_channel();
        state.page = super::super::state::Page::AiHub;
        state.hub = open("f5-tts");
        state
            .hub
            .fixture_set_recipe(RecipeSession::new(key.clone()));
        let scope = state.hub.detail_scope();
        let old = state.hub_review_binding();
        state
            .hub
            .fixture_set_recipe(RecipeSession::new(key.clone()));
        state.hub_show_recipe_status_at(&scope, old, &key);
        assert!(state.hub.browser.confirmation().is_none());
        let current = state.hub_review_binding();
        state.hub_show_recipe_status_at(&scope, current, &key);
        assert!(matches!(state.hub.browser.confirmation(), Some(Confirm::Package(k)) if k == &key));
    }

    #[test]
    fn hub_file_ticket_is_single_flight_and_cannot_consume_reopened_picker() {
        let mut hub = open("f5-tts");
        let scope = hub.detail_scope();
        let first = hub.begin_file(0, &scope).unwrap();
        assert!(hub.begin_file(0, &scope).is_none());
        hub.dismiss_surface();
        let scope = hub.detail_scope();
        let next = hub.begin_file(1, &scope).unwrap();
        assert_ne!(first, next);
        assert!(!hub.finish_file(first));
        assert!(hub.finish_file(next));
        assert!(!hub.finish_file(next));
    }

    #[test]
    fn hub_resumes_a_prepared_update_while_previous_progress_is_still_visible() {
        use crate::desktop::state::Page;

        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.page = Page::AiHub;
        let old = Key {
            package_id: "f5-tts".into(),
            archive_sha256: "a".repeat(64),
        };
        let next = Key {
            archive_sha256: "b".repeat(64),
            ..old.clone()
        };
        let selection = WorkerRecipeSelection {
            package_id: next.package_id.clone(),
            archive_sha256: next.archive_sha256.clone(),
            model_ids: vec!["f5_tts_ru".into()],
            include_rvc: false,
            replace_archive: Some(old.archive_sha256.clone()),
        };
        let plan = WorkerRecipePlan {
            selection: selection.clone(),
            entries: Vec::new(),
            runtimes: Vec::new(),
            pending_rvc: None,
            settings_revision: None,
            inventory_revision: 0,
        };
        let mut recipe = RecipeSession::new(old.clone());
        recipe.updating = true;
        recipe.review_auto_open = true;
        recipe.prepared(selection.clone(), Ok(Box::new(plan)));
        state.hub.fixture_set_recipe(recipe);
        state
            .hub
            .download
            .set(Some(("Previous archive is publishing".into(), 100, true)));

        state.hub_resume_prepared_recipe(old);

        assert!(state.hub.browser.confirmation().is_none());
        assert_eq!(state.hub.pending_kind(), Some(Pending::RecipeInstall));
        assert!(matches!(commands.try_recv().unwrap(),
            Command::HubWorkerAt(_, HubWorkerAction::Browse(WorkerBrowserCommand::ConfirmRecipe { selection: sent, .. }))
            if sent == selection));
    }

    #[test]
    fn late_execution_receipt_cannot_update_another_selected_package() {
        use neuromita::ai_runtime::native_worker_package::SavedWorkerExecution;
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.hub = open("f5-tts");
        let origin = state.hub.request().unwrap();
        let other = {
            let package = state
                .hub
                .fixture_catalog_mut()
                .fixture_packages_mut()
                .iter_mut()
                .find(|package| package.key.package_id == "whisper")
                .unwrap();
            package.models[0].id = origin.model_id.clone();
            package.preferred_model = Some(origin.model_id.clone());
            package.key.clone()
        };
        state.hub_browse(
            Pending::Execution,
            WorkerBrowserCommand::SaveExecution {
                request: origin.clone(),
                backend: NativeBackend::Cpu,
                gpu_luid: None,
            },
        );
        let Command::HubWorkerAt(
            ticket,
            HubWorkerAction::Browse(WorkerBrowserCommand::SaveExecution { .. }),
        ) = commands.try_recv().unwrap()
        else {
            panic!("expected execution command")
        };
        state.hub.select_package(other.clone());
        let before = state.hub.model().unwrap().execution.clone();
        let receipt = || {
            Ok(WorkerBrowserUpdate::ExecutionSaved(
                origin.model_id.clone(),
                SavedWorkerExecution {
                    backend: NativeBackend::Wgpu,
                    gpu_luid: None,
                    available: true,
                },
            ))
        };
        assert!(state.hub_worker_result(ticket, receipt()));
        assert_eq!(state.hub.browser.selected(), Some(&other));
        assert_eq!(state.hub.model().unwrap().execution, before);
        let first = state
            .hub
            .catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == origin.package_id)
            .unwrap();
        assert_eq!(
            first
                .models
                .iter()
                .find(|m| m.id == origin.model_id)
                .unwrap()
                .execution,
            Some((NativeBackend::Wgpu, None, true))
        );
        assert!(!state.hub_worker_result(ticket, receipt()));
    }

    #[test]
    fn late_removal_receipt_does_not_close_a_replacement_browser() {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.hub = open("f5-tts");
        let origin = state.hub.request().unwrap();
        let other = state
            .hub
            .catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == "whisper")
            .unwrap()
            .key
            .clone();
        state.hub_browse(
            Pending::Remove,
            WorkerBrowserCommand::RemoveWorker {
                id: origin.package_id,
                digest: origin.archive_sha256,
                model: Some(origin.model_id),
            },
        );
        let Command::HubWorkerAt(
            ticket,
            HubWorkerAction::Browse(WorkerBrowserCommand::RemoveWorker { .. }),
        ) = commands.try_recv().unwrap()
        else {
            panic!("expected removal command")
        };
        state.hub.select_package(other.clone());
        assert!(state.hub_worker_result(ticket, Ok(WorkerBrowserUpdate::Removed(None))));
        assert_eq!(state.hub.browser.selected(), Some(&other));
        assert!(!state.hub_worker_result(ticket, Ok(WorkerBrowserUpdate::Removed(None))));
    }

    #[test]
    fn retired_confirmation_cannot_submit_a_reopened_modal() {
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.page = super::super::state::Page::AiHub;
        state.hub = open("f5-tts");
        let key = state.hub.browser.selected().unwrap().clone();
        let confirm = Confirm::Remove { key, model: None };
        state.hub.set_confirmation(Some(confirm.clone()));
        let retired = state.hub.browser.presentation_revision();
        let epoch = state.navigation_epoch();
        state.hub.set_confirmation(None);
        state.hub.set_confirmation(Some(confirm));
        state.hub_confirm_at(epoch, retired);
        assert!(matches!(
            state.hub.browser.confirmation(),
            Some(Confirm::Remove { .. })
        ));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn voice_controls_follow_selected_model_and_ignore_stale_speaker_edits() {
        let mut hub = open("silero-tts");
        let initial = hub.browser.voice_speaker().unwrap().to_owned();
        hub.choose_speaker("en_0");
        assert_eq!(hub.browser.voice_speaker(), Some(initial.as_str()));
        let stale = hub.detail_scope();
        hub.browser.reset_draft(&hub.catalog, None);
        assert!(hub.browser.voice_speaker().is_none());
        assert!(hub.pitch_edit(&stale).is_none());
        let mut other = open("f5-tts");
        let character = other.browser.voice_character();
        other.choose_speaker("xenia");
        other.change_voice_character(neuromita::character::CharacterId::Kind);
        assert_eq!(other.browser.voice_character(), character);
        assert!(other.browser.voice_speaker().is_none());
        assert!(
            other
                .browser
                .inference_edits(&other.catalog)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn hub_imported_default_speaker_allows_conversion_only_save() {
        let mut hub = open("silero-tts");
        let character = hub.browser.voice_character();
        let model = hub.model().unwrap();
        let id = model.id.clone();
        let revision = model.receipts[0].reference.package_id.clone();
        let voices = std::collections::BTreeMap::from([(
            character,
            serde_json::json!({"speaker": "", "pitch": 3}),
        )]);
        let package = hub.package().unwrap().key.clone();
        let model = hub
            .catalog
            .fixture_packages_mut()
            .iter_mut()
            .find(|p| p.key == package)
            .unwrap()
            .models
            .iter_mut()
            .find(|m| m.id == id)
            .unwrap();
        model.inference = serde_json::from_value(serde_json::json!({"voices": voices})).unwrap();
        hub.reset_draft(Some(id));
        assert_eq!(hub.browser.voice_speaker(), Some(""));
        assert_eq!(hub.browser.voice_pitch().text, "3");
        assert!(!hub.pitch_conversion_enabled());
        hub.toggle_voice_conversion(&revision);
        assert!(hub.pitch_conversion_enabled());
        assert!(hub.can_save());
        assert!(hub.inference_edits().unwrap().is_empty());
        assert_eq!(hub.conversion_edits().unwrap().len(), 1);
        hub.toggle_voice_conversion(&revision);
        assert!(!hub.pitch_conversion_enabled());
        assert!(!hub.can_save());

        let scope = hub.detail_scope();
        hub.pitch_edit(&scope).unwrap().replace_text("4");
        assert!(hub.inference_edits().is_err());
        assert!(!hub.can_save());
        hub.choose_speaker("xenia");
        assert_eq!(hub.inference_edits().unwrap().len(), 1);
        assert!(hub.can_save());
    }

    #[test]
    fn silero_prefers_russian_and_cpu_has_no_gpu() {
        let hub = open("silero-tts");
        assert_eq!(hub.browser.model_id(), Some("v5_ru"));
        assert!(!hub.backend().unwrap().gpu);
        assert!(hub.browser.gpu_id().is_none());
        assert!(!hub.model().unwrap().receipts[0].rvc_required);
    }
    #[test]
    fn backend_switch_clears_gpu_and_preserves_dirty_model_selection() {
        let mut hub = open("f5-tts");
        assert_eq!(hub.browser.gpu_id(), Some("fixture-gpu"));
        hub.browser.fixture_gpu(Some("fixture-gpu2".into()));
        hub.choose_backend(NativeBackend::Wgpu);
        assert_eq!(hub.browser.gpu_id(), Some("fixture-gpu"));
        assert!(hub.can_save());
        hub.select_model("f5_tts_cross_lingual".into());
        assert!(matches!(
            hub.browser.confirmation(),
            Some(Confirm::Model(_))
        ));
        assert_eq!(hub.browser.model_id(), Some("f5_tts_ru"));
    }
    #[test]
    fn search_and_category_are_intersected() {
        let mut hub = super::super::hub_fixture::fixture();
        assert_eq!(
            hub.catalog()
                .cards()
                .iter()
                .filter(|c| hub.filter(c))
                .count(),
            4
        );
        hub.search_mut().replace_text("silero");
        assert_eq!(
            hub.catalog()
                .cards()
                .iter()
                .filter(|c| hub.filter(c))
                .count(),
            1
        );
        hub.set_category(Category::Asr);
        assert_eq!(
            hub.catalog()
                .cards()
                .iter()
                .filter(|c| hub.filter(c))
                .count(),
            0
        );
    }
    #[test]
    fn review_is_fenced_to_current_model_and_paths() {
        let mut hub = open("f5-tts");
        let request = hub.request().unwrap();
        hub.browser.set_review(Some((request, 10)));
        assert!(hub.reviewed());
        let key = hub.browser.selected().cloned().unwrap();
        hub.change_artifact(
            &key,
            "f5_tts_cross_lingual",
            "--checkpoint".into(),
            Some("foreign".into()),
        );
        assert!(hub.reviewed());
        hub.change_artifact(
            &key,
            "f5_tts_ru",
            "--checkpoint".into(),
            Some("current".into()),
        );
        assert!(!hub.reviewed());
    }
}

//! Application-scoped UI ownership of model operation receipts and recipe sessions.
//! Browser selection, Rune state, navigation, transport and domain execution stay outside.
use neuromita::{
    ai_runtime::{
        native_worker_recipe::{WorkerRecipePlan, WorkerRecipeSelection},
        native_worker_weights::WorkerModelRequest,
    },
    presentation::ai_hub_catalog::PublishedWorkerPackageKey as Key,
};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pending {
    Stop,
    Remove,
    RecipePrepare,
    RecipeReview,
    RecipeDiscover,
    RecipeInstall,
    VoiceSet,
    Install,
    Review,
    Weights,
    Execution,
    Inference,
    SpeechSelection,
    KnowledgeSelection,
    Runtime,
    Refresh,
    RvcSelection,
}

impl Pending {
    fn worker_receipt(self) -> bool {
        !matches!(
            self,
            Self::VoiceSet | Self::SpeechSelection | Self::RvcSelection
        )
    }

    fn recipe(self) -> bool {
        matches!(
            self,
            Self::RecipePrepare | Self::RecipeReview | Self::RecipeDiscover | Self::RecipeInstall
        )
    }

    fn requires_model_origin(self) -> bool {
        matches!(
            self,
            Self::Execution | Self::Inference | Self::Review | Self::Weights
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOrigin {
    key: Key,
    model_id: String,
}

impl ModelOrigin {
    pub fn from_request(request: &WorkerModelRequest) -> Self {
        Self {
            key: Key {
                package_id: request.package_id.clone(),
                archive_sha256: request.archive_sha256.clone(),
            },
            model_id: request.model_id.clone(),
        }
    }

    pub fn key(&self) -> &Key {
        &self.key
    }
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn matches_selection(&self, key: Option<&Key>, model: Option<&str>) -> bool {
        key == Some(&self.key) && model == Some(self.model_id.as_str())
    }

    fn matches_request(&self, request: &WorkerModelRequest) -> bool {
        self.key.package_id == request.package_id
            && self.key.archive_sha256 == request.archive_sha256
            && self.model_id == request.model_id
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RemovalOrigin {
    key: Key,
    model: Option<String>,
}

impl RemovalOrigin {
    pub fn matches_selection(&self, key: Option<&Key>, model: Option<&str>) -> bool {
        key == Some(&self.key)
            && self
                .model
                .as_deref()
                .is_none_or(|target| model == Some(target))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct PendingOperation {
    kind: Pending,
    ticket: Uuid,
    origin: Option<ModelOrigin>,
    removal: Option<RemovalOrigin>,
    presentation_revision: Option<u64>,
}

impl PendingOperation {
    pub fn new(kind: Pending, ticket: Uuid, origin: Option<ModelOrigin>) -> Option<Self> {
        if kind == Pending::Remove || kind.requires_model_origin() != origin.is_some() {
            return None;
        }
        Some(Self {
            kind,
            ticket,
            origin,
            removal: None,
            presentation_revision: None,
        })
    }

    pub fn remove(ticket: Uuid, key: Key, model: Option<String>) -> Self {
        Self {
            kind: Pending::Remove,
            ticket,
            origin: None,
            removal: Some(RemovalOrigin { key, model }),
            presentation_revision: None,
        }
    }

    /// Opaque correlation with the issuing presentation; never controls domain completion.
    pub fn with_presentation_revision(mut self, revision: u64) -> Self {
        self.presentation_revision = Some(revision);
        self
    }
    pub fn presentation_revision(&self) -> Option<u64> {
        self.presentation_revision
    }
    pub fn removal_origin(&self) -> Option<&RemovalOrigin> {
        self.removal.as_ref()
    }
    pub fn kind(&self) -> Pending {
        self.kind
    }
    pub fn origin(&self) -> Option<&ModelOrigin> {
        self.origin.as_ref()
    }

    fn accepts(&self, receipt: WorkerCompletion<'_>) -> bool {
        if !self.kind.worker_receipt() {
            return false;
        }
        match receipt {
            WorkerCompletion::Failed => true,
            WorkerCompletion::Kind(kind) => {
                self.kind == kind
                    && (!kind.requires_model_origin() || kind == Pending::Weights)
                    && !kind.recipe()
            }
            WorkerCompletion::Execution(model) => {
                self.kind == Pending::Execution
                    && self
                        .origin
                        .as_ref()
                        .is_some_and(|origin| origin.model_id() == model)
            }
            WorkerCompletion::Configuration(key) => {
                self.kind == Pending::Inference
                    && self
                        .origin
                        .as_ref()
                        .is_some_and(|origin| origin.key() == key)
            }
            WorkerCompletion::WeightsReview(request) => {
                self.kind == Pending::Review
                    && self
                        .origin
                        .as_ref()
                        .is_some_and(|origin| origin.matches_request(request))
            }
            WorkerCompletion::RecipePrepared(_) => self.kind == Pending::RecipePrepare,
            WorkerCompletion::RecipePlan(_) => {
                matches!(self.kind, Pending::RecipeReview | Pending::RecipeDiscover)
            }
            WorkerCompletion::Installed => matches!(
                self.kind,
                Pending::Install | Pending::Weights | Pending::RecipeInstall
            ),
            WorkerCompletion::Unsupported => false,
        }
    }
}

/// The receipt distinctions required for UI admission, not a second transport.
#[derive(Clone, Copy)]
pub enum WorkerCompletion<'a> {
    Failed,
    Kind(Pending),
    Execution(&'a str),
    Configuration(&'a Key),
    WeightsReview(&'a WorkerModelRequest),
    RecipePrepared(&'a WorkerRecipeSelection),
    RecipePlan(&'a WorkerRecipeSelection),
    Installed,
    Unsupported,
}

pub enum RecipeApply {
    Review,
    Discover {
        selection: WorkerRecipeSelection,
        revision: String,
    },
    Install {
        selection: WorkerRecipeSelection,
        revision: String,
        license_accepted: bool,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum RecipeResume {
    Apply,
    Offer { allow_catalog: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RecipePublication {
    revision: Option<Uuid>,
    pending: Option<Uuid>,
}

#[derive(Default)]
pub struct HubOperations {
    pending: Option<PendingOperation>,
    verifying: BTreeMap<String, String>,
    recipe: Option<RecipeSession>,
}

impl HubOperations {
    pub fn pending_kind(&self) -> Option<Pending> {
        self.pending.as_ref().map(|p| p.kind)
    }
    pub fn pending_ticket(&self) -> Option<Uuid> {
        self.pending.as_ref().map(|p| p.ticket)
    }

    pub fn begin(&mut self, operation: PendingOperation) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some(operation);
        true
    }

    pub fn take_matching(&mut self, kind: Pending, ticket: Uuid) -> bool {
        self.take_matching_operation(kind, ticket).is_some()
    }

    pub fn take_matching_operation(
        &mut self,
        kind: Pending,
        ticket: Uuid,
    ) -> Option<PendingOperation> {
        if kind.worker_receipt()
            || !self
                .pending
                .as_ref()
                .is_some_and(|p| p.kind == kind && p.ticket == ticket)
        {
            return None;
        }
        self.pending.take()
    }

    pub fn take_worker(
        &mut self,
        ticket: Uuid,
        receipt: WorkerCompletion<'_>,
    ) -> Option<PendingOperation> {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| p.ticket == ticket && p.accepts(receipt))
        {
            return None;
        }
        match receipt {
            WorkerCompletion::RecipePrepared(selection)
                if !self.recipe().is_some_and(|r| r.admits_prepared(selection)) =>
            {
                return None;
            }
            WorkerCompletion::RecipePlan(selection)
                if !self.recipe().is_some_and(|r| {
                    matches!(
                        r.stage,
                        RecipeStage::Review | RecipeStage::Discovering | RecipeStage::Cancelling
                    ) && r.selection.as_ref() == Some(selection)
                }) =>
            {
                return None;
            }
            WorkerCompletion::Installed
                if self.pending_kind() == Some(Pending::RecipeInstall)
                    && !self.recipe().is_some_and(|r| {
                        matches!(r.stage, RecipeStage::Installing | RecipeStage::Cancelling)
                    }) =>
            {
                return None;
            }
            _ => {}
        }
        self.pending.take()
    }

    pub fn interrupt(&mut self) -> Option<PendingOperation> {
        self.pending.take()
    }

    pub fn verifying_install(&self, key: &Key) -> bool {
        self.verifying.contains_key(&key.package_id)
    }
    pub fn take_verifying(&mut self) -> BTreeMap<String, String> {
        std::mem::take(&mut self.verifying)
    }

    pub fn recipe(&self) -> Option<&RecipeSession> {
        self.recipe.as_ref()
    }
    pub fn recipe_publication(&self) -> RecipePublication {
        RecipePublication {
            revision: self.recipe().map(|recipe| recipe.publication),
            pending: self.pending_ticket(),
        }
    }
    pub fn recipe_reserved(&self) -> bool {
        self.recipe().is_some_and(|recipe| !recipe.stage.terminal())
    }

    pub fn start_recipe(
        &mut self,
        key: Key,
        requested_model: Option<String>,
        updating: bool,
    ) -> bool {
        if self.pending.is_some() || self.recipe_reserved() || self.verifying_install(&key) {
            return false;
        }
        let mut recipe = RecipeSession::new(key);
        recipe.review_auto_open = requested_model.is_some() || updating;
        recipe.requested_model = requested_model;
        recipe.updating = updating;
        self.recipe = Some(recipe);
        true
    }

    pub fn dismiss_recipe_presentation(&mut self, key: Option<&Key>) {
        if let Some(recipe) = self
            .recipe
            .as_mut()
            .filter(|r| key.is_none_or(|key| key == &r.key))
        {
            recipe.review_auto_open = false;
        }
    }

    pub fn open_model_menu(&mut self, key: &Key) {
        if self.pending.is_some() {
            return;
        }
        if let Some(recipe) = self
            .recipe
            .as_mut()
            .filter(|r| &r.key == key && r.stage == RecipeStage::Review && !r.updating)
        {
            if !recipe.model_menu {
                recipe.republish();
                recipe.model_menu = true;
            }
        }
    }

    pub fn review_recipe(&mut self) -> Option<WorkerRecipeSelection> {
        if self.pending.is_some() {
            return None;
        }
        let recipe = self
            .recipe
            .as_mut()
            .filter(|r| r.stage == RecipeStage::Review)?;
        recipe.republish();
        recipe.plan = None;
        recipe.error = None;
        recipe.selection.clone()
    }

    /// The caller checks catalog availability; this owner only edits the UI selection.
    pub fn toggle_model(&mut self, id: &str) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let Some(recipe) = self
            .recipe
            .as_mut()
            .filter(|r| r.stage == RecipeStage::Review && !r.updating)
        else {
            return false;
        };
        let Some(selection) = &mut recipe.selection else {
            return false;
        };
        if selection.model_ids.iter().any(|m| m == id) {
            selection.model_ids.retain(|m| m != id);
        } else {
            selection.model_ids.push(id.into());
            selection.model_ids.sort();
        }
        recipe.republish();
        !recipe.model_menu
    }

    pub fn finish_models(&mut self) -> bool {
        let Some(recipe) = self.recipe.as_mut() else {
            return false;
        };
        if !recipe.model_menu {
            return false;
        }
        recipe.republish();
        recipe.model_menu = false;
        recipe.stage == RecipeStage::Review
            && recipe.plan.as_ref().map(|plan| &plan.selection) != recipe.selection.as_ref()
    }

    pub fn toggle_rvc(&mut self) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let Some(recipe) = self
            .recipe
            .as_mut()
            .filter(|r| r.stage == RecipeStage::Review && !r.updating)
        else {
            return false;
        };
        let Some(selection) = &mut recipe.selection else {
            return false;
        };
        if selection.rvc_offer().is_none() {
            return false;
        }
        selection.include_rvc = !selection.include_rvc;
        recipe.republish();
        true
    }

    /// Returns the completed package when a prepared recipe needs no installation.
    pub fn prepared_recipe(
        &mut self,
        selection: WorkerRecipeSelection,
        review: Result<Box<WorkerRecipePlan>, String>,
        already_installed: bool,
    ) -> Option<Key> {
        let recipe = self.recipe.as_mut()?;
        if !recipe.admits_prepared(&selection)
            || review
                .as_ref()
                .is_ok_and(|plan| plan.selection != selection)
        {
            return None;
        }
        if already_installed && recipe.stage == RecipeStage::Preparing && !recipe.updating {
            let key = recipe.key.clone();
            self.verifying
                .insert(key.package_id.clone(), key.archive_sha256.clone());
            self.recipe = None;
            return Some(key);
        }
        recipe.prepared(selection, review);
        None
    }

    pub fn receive_recipe_plan(&mut self, plan: Box<WorkerRecipePlan>) {
        let Some(recipe) = self.recipe.as_mut() else {
            return;
        };
        if recipe.stage == RecipeStage::Cancelling {
            recipe.transition(RecipeStage::Cancelled);
        } else if recipe.selection.as_ref() == Some(&plan.selection) {
            recipe.transition(RecipeStage::Review);
            recipe.plan = Some(plan);
            recipe.error = None;
        }
    }

    pub fn resume_recipe(&self, key: &Key) -> Option<RecipeResume> {
        let recipe = self
            .recipe()
            .filter(|r| &r.key == key && r.stage == RecipeStage::Review)?;
        let plan = recipe.plan.as_ref()?;
        if recipe.updating {
            if plan.download_bytes() == 0 && !plan.requires_license() {
                return Some(RecipeResume::Apply);
            }
            return recipe.review_auto_open.then_some(RecipeResume::Offer {
                allow_catalog: true,
            });
        }
        let model = recipe.requested_model.as_ref()?;
        if plan.selection.model_ids.len() == 1
            && plan.selection.model_ids.first() == Some(model)
            && !plan.selection.include_rvc
            && plan.pending_rvc.is_none()
            && !plan.requires_license()
        {
            return Some(RecipeResume::Apply);
        }
        recipe.review_auto_open.then_some(RecipeResume::Offer {
            allow_catalog: false,
        })
    }

    pub fn apply_recipe(&mut self) -> Option<RecipeApply> {
        if self.pending.is_some() {
            return None;
        }
        let recipe = self
            .recipe
            .as_mut()
            .filter(|r| r.stage == RecipeStage::Review && !r.model_menu)?;
        let Some(plan) = recipe.plan.as_ref() else {
            return Some(RecipeApply::Review);
        };
        if recipe.selection.as_ref() != Some(&plan.selection) {
            return Some(RecipeApply::Review);
        }
        if !plan.has_installation_targets() {
            return None;
        }
        let revision = match plan.revision() {
            Ok(revision) => revision,
            Err(error) => {
                recipe.error = Some(error);
                return None;
            }
        };
        let selection = plan.selection.clone();
        let license_accepted = plan.requires_license();
        let (stage, action) = if plan.pending_rvc.is_some() {
            (
                RecipeStage::Discovering,
                RecipeApply::Discover {
                    selection,
                    revision,
                },
            )
        } else {
            (
                RecipeStage::Installing,
                RecipeApply::Install {
                    selection,
                    revision,
                    license_accepted,
                },
            )
        };
        recipe.transition(stage);
        recipe.error = None;
        Some(action)
    }

    pub fn cancel_ticket(&self, key: &Key) -> Option<Uuid> {
        if !self.recipe().is_some_and(|r| {
            &r.key == key && r.stage.transferring() && r.stage != RecipeStage::Cancelling
        }) {
            return None;
        }
        self.pending
            .as_ref()
            .filter(|p| p.kind.recipe())
            .map(|p| p.ticket)
    }

    pub fn mark_cancelling(&mut self, key: &Key, ticket: Uuid) {
        if self.cancel_ticket(key) == Some(ticket) {
            if let Some(recipe) = self.recipe.as_mut() {
                recipe.transition(RecipeStage::Cancelling);
            }
        }
    }

    pub fn defer_recipe(&mut self) -> bool {
        if self.pending.is_some()
            || !self
                .recipe()
                .is_some_and(|r| r.stage == RecipeStage::Review)
        {
            return false;
        }
        self.recipe = None;
        true
    }

    pub fn recipe_failed(&mut self, kind: Pending, error: String, interrupted: bool) {
        if let Some(recipe) = self.recipe.as_mut().filter(|_| kind.recipe()) {
            if kind == Pending::RecipeReview && !interrupted {
                recipe.transition(RecipeStage::Review);
                recipe.error = Some(error);
            } else {
                recipe.fail(error);
            }
        }
    }

    pub fn complete_recipe(&mut self, warning: Option<String>) -> Option<Key> {
        let recipe = self
            .recipe
            .as_mut()
            .filter(|r| matches!(r.stage, RecipeStage::Installing | RecipeStage::Cancelling))?;
        let key = recipe.key.clone();
        recipe.transition(RecipeStage::Complete);
        recipe.error = warning;
        let digest = recipe.selection.as_ref().map_or_else(
            || key.archive_sha256.clone(),
            |selection| selection.archive_sha256.clone(),
        );
        self.verifying.insert(key.package_id.clone(), digest);
        Some(key)
    }

    #[cfg(test)]
    pub fn fixture_set_recipe(&mut self, recipe: RecipeSession) {
        self.recipe = Some(recipe);
    }
    #[cfg(test)]
    pub fn fixture_recipe_mut(&mut self) -> Option<&mut RecipeSession> {
        self.recipe.as_mut()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeStage {
    Preparing,
    Review,
    Discovering,
    Installing,
    Cancelling,
    Complete,
    Failed,
    Cancelled,
}
impl RecipeStage {
    pub fn transferring(self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Discovering | Self::Installing | Self::Cancelling
        )
    }
    pub fn terminal(self) -> bool {
        matches!(self, Self::Complete | Self::Failed | Self::Cancelled)
    }
}

/// The installation workflow survives dismissal of its presentation. The desktop
/// runtime owns the work and cancellation; this state only projects its results.
/// Production consumers of HubOperations can only borrow this view immutably.
pub struct RecipeSession {
    publication: Uuid,
    pub key: Key,
    pub requested_model: Option<String>,
    pub updating: bool,
    pub review_auto_open: bool,
    pub stage: RecipeStage,
    pub selection: Option<WorkerRecipeSelection>,
    pub plan: Option<Box<WorkerRecipePlan>>,
    pub error: Option<String>,
    pub model_menu: bool,
}
impl RecipeSession {
    pub fn new(key: Key) -> Self {
        Self {
            publication: Uuid::new_v4(),
            key,
            requested_model: None,
            updating: false,
            review_auto_open: false,
            stage: RecipeStage::Preparing,
            selection: None,
            plan: None,
            error: None,
            model_menu: false,
        }
    }
    fn republish(&mut self) {
        self.publication = Uuid::new_v4();
    }
    pub fn transition(&mut self, stage: RecipeStage) {
        self.republish();
        self.model_menu = false;
        self.stage = stage;
    }
    fn fail(&mut self, error: String) {
        self.transition(if self.stage == RecipeStage::Cancelling {
            RecipeStage::Cancelled
        } else {
            RecipeStage::Failed
        });
        self.error = Some(error);
    }
    fn admits_prepared(&self, selection: &WorkerRecipeSelection) -> bool {
        matches!(self.stage, RecipeStage::Preparing | RecipeStage::Cancelling)
            && self.key.package_id == selection.package_id
            && if self.updating {
                selection.replace_archive.as_deref() == Some(self.key.archive_sha256.as_str())
                    && selection.archive_sha256 != self.key.archive_sha256
            } else {
                selection.archive_sha256 == self.key.archive_sha256
                    && selection.replace_archive.is_none()
            }
    }
    pub fn prepared(
        &mut self,
        selection: WorkerRecipeSelection,
        review: Result<Box<WorkerRecipePlan>, String>,
    ) {
        if !self.admits_prepared(&selection)
            || review
                .as_ref()
                .is_ok_and(|plan| plan.selection != selection)
        {
            return;
        }
        if self.stage == RecipeStage::Cancelling {
            self.transition(RecipeStage::Cancelled);
            return;
        }
        self.transition(RecipeStage::Review);
        self.selection = Some(selection);
        match review {
            Ok(plan) => {
                self.plan = Some(plan);
                self.error = None;
            }
            Err(error) => {
                self.plan = None;
                self.error = Some(error);
            }
        }
    }
}

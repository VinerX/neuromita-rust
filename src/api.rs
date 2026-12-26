mod game;
pub use game::{GameApi, GameOutcome};
mod reminders;
mod speech;

use std::sync::Arc;

use tokio::sync::watch;

use crate::{
    character::{CharacterError, CharacterHandle, CharacterId},
    generation::{PresetCatalogError, PresetId, PresetRecord},
    interaction::UserInput,
    request::{
        DiagnosticScope, DiagnosticsAccess, GenerationCommand, InitiateRequest, ReactRequest,
        ReplyRequest, RequestDiscovery, RequestHandle, RequestId, SubmitError,
    },
    runtime::{self, ApiUnavailable},
    settings::{
        SectionSnapshot, SettingsApi, SettingsError, SettingsImportFormat, SettingsOwner,
        SettingsSection, SettingsSnapshot, SettingsTransfer, SettingsTransferError,
    },
    timeline::EventId,
};

pub struct CharacterApi;
impl CharacterApi {
    pub fn get(id: CharacterId) -> Result<CharacterHandle, CharacterError> {
        runtime::current()
            .ok()
            .and_then(|bindings| bindings.characters.get(id))
            .ok_or(CharacterError::Unavailable)
    }
}

pub struct PresetApi;

impl PresetApi {
    fn catalog() -> Result<Arc<crate::generation::PresetCatalog>, PresetCatalogError> {
        runtime::current()
            .map(|bindings| Arc::clone(&bindings.presets))
            .map_err(|_| PresetCatalogError::Unavailable)
    }

    pub fn select_active(
        expected: Option<u64>,
        active: Option<PresetId>,
    ) -> Result<u64, PresetCatalogError> {
        Self::catalog()?.select_active(expected, active)
    }

    pub fn save_profile(
        character: crate::identity::CharacterId,
        expected: u64,
        profile: crate::settings::CharacterSettings,
    ) -> Result<u64, PresetCatalogError> {
        Self::catalog()?.save_profile(character, Some(expected), profile)
    }

    pub fn list() -> Result<Vec<(PresetId, PresetRecord)>, PresetCatalogError> {
        Ok(Self::catalog()?.list())
    }

    pub fn create(record: PresetRecord) -> Result<PresetId, PresetCatalogError> {
        Self::catalog()?.create(record)
    }

    pub fn update(id: PresetId, record: PresetRecord) -> Result<(), PresetCatalogError> {
        Self::catalog()?.update(id, record)
    }

    pub fn delete(id: PresetId) -> Result<(), PresetCatalogError> {
        Self::catalog()?.delete(id)
    }
}

/// Explicit read-only entrypoint for user-initiated inspection of forgotten facts.
/// This action never submits a model generation request or restores memory.
pub struct HistoricalRecallApi;

#[derive(Debug, thiserror::Error)]
pub enum HistoricalRecallApiError {
    #[error("application is unavailable")]
    Unavailable,
    #[error("character is unavailable")]
    CharacterUnavailable,
    #[error(transparent)]
    Recall(#[from] crate::knowledge::historical_recall::ExplicitRecallError),
}

impl HistoricalRecallApi {
    /// Call only from an authenticated/locally trusted explicit user action.
    /// This entrypoint does not itself authenticate the caller.
    pub async fn inspect(
        character: CharacterId,
        selector: crate::knowledge::forgotten_recall::RecallSelector,
        query: &str,
    ) -> Result<Option<String>, HistoricalRecallApiError> {
        let bindings = runtime::current().map_err(|_| HistoricalRecallApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(character)
            .ok_or(HistoricalRecallApiError::CharacterUnavailable)?;
        let knowledge = bindings.knowledge.read().await.map_err(|error| {
            crate::knowledge::historical_recall::ExplicitRecallError::Retrieval(error.into())
        })?;
        crate::knowledge::historical_recall::recall_from_character(
            &knowledge, &owner, selector, query,
        )
        .await
        .map_err(Into::into)
    }
}

/// Local, explicit history inspection. This API does not authenticate remote clients.
/// It never passes retrieved history to ordinary generation.
pub struct HistorySearchApi;

#[derive(Debug, thiserror::Error)]
pub enum HistorySearchApiError {
    #[error("application is unavailable")]
    Unavailable,
    #[error("character is unavailable")]
    CharacterUnavailable,
    #[error(transparent)]
    Character(#[from] CharacterError),
    #[error(transparent)]
    Search(#[from] crate::knowledge::history_retrieval::HistorySearchError),
    #[error("history selection changed during inspection")]
    StaleSelection,
}

enum HistorySearchSelection {
    Keyword,
    Fts,
    Semantic {
        fusion: crate::knowledge::retrieval_fusion::FusionMode,
        minimum_cosine: Option<f64>,
    },
}

impl HistorySearchApi {
    /// Only invoke from an explicitly authorized local UI or equivalent boundary.
    pub async fn inspect(
        character: CharacterId,
        query: &str,
    ) -> Result<crate::knowledge::history_retrieval::HistorySearchResult, HistorySearchApiError>
    {
        Self::inspect_selected(character, query, HistorySearchSelection::Keyword).await
    }

    /// Explicit SQLite FTS5 history inspection over a single live Timeline
    /// projection. Missing FTS5 is an error, never a keyword fallback.
    pub async fn inspect_fts(
        character: CharacterId,
        query: &str,
    ) -> Result<crate::knowledge::history_retrieval::HistorySearchResult, HistorySearchApiError>
    {
        Self::inspect_selected(character, query, HistorySearchSelection::Fts).await
    }

    /// Explicit semantic History mode; requires the application's configured
    /// embedding provider. No lexical fallback if that provider is unavailable.
    /// This is a local trusted-user API, not an authenticated remote endpoint.
    pub async fn inspect_semantic(
        character: CharacterId,
        query: &str,
        fusion: crate::knowledge::retrieval_fusion::FusionMode,
        minimum_cosine: Option<f64>,
    ) -> Result<crate::knowledge::history_retrieval::HistorySearchResult, HistorySearchApiError>
    {
        Self::inspect_selected(
            character,
            query,
            HistorySearchSelection::Semantic {
                fusion,
                minimum_cosine,
            },
        )
        .await
    }

    async fn inspect_selected(
        character: CharacterId,
        query: &str,
        selection: HistorySearchSelection,
    ) -> Result<crate::knowledge::history_retrieval::HistorySearchResult, HistorySearchApiError>
    {
        let bindings = runtime::current().map_err(|_| HistorySearchApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(character)
            .ok_or(HistorySearchApiError::CharacterUnavailable)?;
        let captured = owner.memories().await?;
        let context = owner.get_context(captured.anchor()).await?;
        if context.view.character() != character
            || context.view.branch.0 != captured.anchor().branch_id
            || context.view.through != captured.anchor().through
        {
            return Err(HistorySearchApiError::StaleSelection);
        }
        let selected = match selection {
            HistorySearchSelection::Keyword => crate::knowledge::history_retrieval::search_history(
                character,
                &context.view,
                query,
                Default::default(),
            )?,
            HistorySearchSelection::Fts => crate::knowledge::history_retrieval::search_history_fts(
                character,
                &context.view,
                query,
                Default::default(),
            )?,
            HistorySearchSelection::Semantic {
                fusion,
                minimum_cosine,
            } => {
                bindings
                    .knowledge
                    .read()
                    .await
                    .map_err(crate::knowledge::history_retrieval::HistorySearchError::from)?
                    .search_history_semantic(
                        character,
                        &context.view,
                        query,
                        Default::default(),
                        fusion,
                        minimum_cosine,
                    )
                    .await?
            }
        };
        let fresh = owner.memories().await?;
        if captured.anchor() != fresh.anchor() || !captured.matches_version(&fresh) {
            return Err(HistorySearchApiError::StaleSelection);
        }
        Ok(selected)
    }
}

/// Trusted-local knowledge cache inspection and confirmed derived-data clear.
/// The API does not authenticate remote clients and must not be exported there.
pub struct KnowledgeCacheApi;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KnowledgeCacheApiError {
    #[error("application is unavailable")]
    Unavailable,
    #[error("semantic embedding cache is not configured")]
    BackendUnavailable,
    #[error(transparent)]
    Clear(#[from] crate::knowledge::KnowledgeCacheClearError),
}

impl KnowledgeCacheApi {
    /// A preview can be displayed to a local user without leaking vector content.
    pub fn preview()
    -> Result<crate::knowledge::semantic_memory::EmbeddingCachePreview, KnowledgeCacheApiError>
    {
        let bindings = runtime::current().map_err(|_| KnowledgeCacheApiError::Unavailable)?;
        bindings
            .knowledge
            .preview_cache()
            .ok_or(KnowledgeCacheApiError::BackendUnavailable)
    }

    /// Clear only after an explicit confirmation tied to the original preview.
    /// The canonical Timeline is never mutated by this operation.
    pub fn clear_confirmed(
        preview: &crate::knowledge::semantic_memory::EmbeddingCachePreview,
        confirmed: bool,
    ) -> Result<usize, KnowledgeCacheApiError> {
        let bindings = runtime::current().map_err(|_| KnowledgeCacheApiError::Unavailable)?;
        bindings
            .knowledge
            .try_read()
            .ok_or(KnowledgeCacheApiError::BackendUnavailable)?
            .clear_embedding_cache_confirmed(preview, confirmed)
            .map_err(Into::into)
    }
}

pub use crate::knowledge::actions::{GraphMaintenanceApiError, MemoryTransferApiError};

/// Explicit local graph maintenance against the canonical character memory owner.
/// The caller is responsible for local-user authorization; no remote route is exposed.
pub struct GraphMaintenanceApi;

impl GraphMaintenanceApi {
    pub fn reindex_available() -> Result<bool, GraphMaintenanceApiError> {
        let bindings = runtime::current().map_err(|_| GraphMaintenanceApiError::Unavailable)?;
        bindings.memory.reindex_available()
    }

    pub async fn preview(
        character: CharacterId,
        ids: &[crate::memory::MemoryId],
        as_of_unix_ms: u64,
        mode: crate::knowledge::maintenance::GraphMaintenanceMode,
    ) -> Result<crate::knowledge::maintenance::GraphMaintenancePreview, GraphMaintenanceApiError>
    {
        let bindings = runtime::current().map_err(|_| GraphMaintenanceApiError::Unavailable)?;
        bindings
            .memory
            .preview_graph(character, ids, as_of_unix_ms, mode)
            .await
    }

    pub async fn apply_confirmed(
        character: CharacterId,
        plan: crate::knowledge::maintenance::GraphMaintenancePreview,
        confirmed: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::character::MemoryEditResult, GraphMaintenanceApiError> {
        let bindings = runtime::current().map_err(|_| GraphMaintenanceApiError::Unavailable)?;
        bindings
            .memory
            .apply_graph(character, plan, confirmed, cancel)
            .await
    }
}

/// Trusted-local, bounded retained-memory-record transfer. This is not a
/// SessionArchive or a World.db export, and must not be exposed as an unauthenticated route.
pub struct MemoryTransferApi;

impl MemoryTransferApi {
    pub async fn export(character: CharacterId) -> Result<Vec<u8>, MemoryTransferApiError> {
        let bindings = runtime::current().map_err(|_| MemoryTransferApiError::Unavailable)?;
        bindings.memory.export(character).await
    }

    pub async fn preview_import(
        target: CharacterId,
        bytes: &[u8],
    ) -> Result<crate::knowledge::memory_transfer::MemoryImportPreview, MemoryTransferApiError>
    {
        let bindings = runtime::current().map_err(|_| MemoryTransferApiError::Unavailable)?;
        bindings.memory.preview_import(target, bytes).await
    }

    pub async fn apply_confirmed(
        target: CharacterId,
        preview: crate::knowledge::memory_transfer::MemoryImportPreview,
        confirmed: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::character::MemoryEditResult, MemoryTransferApiError> {
        let bindings = runtime::current().map_err(|_| MemoryTransferApiError::Unavailable)?;
        bindings
            .memory
            .apply_import(target, preview, confirmed, cancel)
            .await
    }
}

/// Trusted-local, explicitly confirmed transfer of user-defined character variables.
/// Computed state and Timeline history are not transferred.
pub struct PortableTransferApi;

#[derive(Debug, thiserror::Error)]
pub enum PortableTransferApiError {
    #[error("application is unavailable")]
    Unavailable,
    #[error("character is unavailable")]
    CharacterUnavailable,
    #[error("composite import preview belongs to another character")]
    ForeignPreview,
    #[error(transparent)]
    Character(#[from] CharacterError),
    #[error(transparent)]
    Transfer(#[from] crate::knowledge::portable_transfer::PortableTransferError),
}

impl PortableTransferApi {
    pub async fn export(character: CharacterId) -> Result<Vec<u8>, PortableTransferApiError> {
        let bindings = runtime::current().map_err(|_| PortableTransferApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(character)
            .ok_or(PortableTransferApiError::CharacterUnavailable)?;
        let snapshot = owner.portable_snapshot().await?;
        let bytes = crate::knowledge::portable_transfer::export_portable(&snapshot)?;
        let fresh = owner.portable_snapshot().await?;
        if snapshot.memory.anchor() != fresh.memory.anchor()
            || !snapshot.memory.matches_version(&fresh.memory)
            || snapshot.variables.values() != fresh.variables.values()
        {
            return Err(PortableTransferApiError::Transfer(
                crate::knowledge::portable_transfer::PortableTransferError::StalePreview,
            ));
        }
        Ok(bytes)
    }

    pub async fn preview_import(
        target: CharacterId,
        bytes: &[u8],
    ) -> Result<crate::knowledge::portable_transfer::PortableImportPreview, PortableTransferApiError>
    {
        let bindings = runtime::current().map_err(|_| PortableTransferApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(target)
            .ok_or(PortableTransferApiError::CharacterUnavailable)?;
        let snapshot = owner.portable_snapshot().await?;
        crate::knowledge::portable_transfer::preview_portable_import(snapshot, bytes)
            .map_err(Into::into)
    }

    pub async fn apply_confirmed(
        target: CharacterId,
        preview: crate::knowledge::portable_transfer::PortableImportPreview,
        confirmed: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::character::CharacterPortableResult, PortableTransferApiError> {
        if preview.target_character() != target {
            return Err(PortableTransferApiError::ForeignPreview);
        }
        let bindings = runtime::current().map_err(|_| PortableTransferApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(target)
            .ok_or(PortableTransferApiError::CharacterUnavailable)?;
        crate::knowledge::portable_transfer::apply_portable_import(
            &owner, preview, confirmed, cancel,
        )
        .await
        .map_err(Into::into)
    }
}

pub struct VariableTransferApi;

#[derive(Debug, thiserror::Error)]
pub enum VariableTransferApiError {
    #[error("application is unavailable")]
    Unavailable,
    #[error("character is unavailable")]
    CharacterUnavailable,
    #[error("variable transfer preview belongs to another character")]
    ForeignPreview,
    #[error(transparent)]
    Character(#[from] CharacterError),
    #[error(transparent)]
    Transfer(#[from] crate::knowledge::variable_transfer::VariableTransferError),
}

impl VariableTransferApi {
    pub async fn export(character: CharacterId) -> Result<Vec<u8>, VariableTransferApiError> {
        let bindings = runtime::current().map_err(|_| VariableTransferApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(character)
            .ok_or(VariableTransferApiError::CharacterUnavailable)?;
        let snapshot = owner.user_variables().await?;
        let bytes = crate::knowledge::variable_transfer::export_variables(&snapshot)?;
        let current = owner.user_variables().await?;
        if snapshot.anchor() != current.anchor() || snapshot.values() != current.values() {
            return Err(VariableTransferApiError::Transfer(
                crate::knowledge::variable_transfer::VariableTransferError::StalePreview,
            ));
        }
        Ok(bytes)
    }

    pub async fn preview_import(
        target: CharacterId,
        bytes: &[u8],
    ) -> Result<crate::knowledge::variable_transfer::VariableImportPreview, VariableTransferApiError>
    {
        let bindings = runtime::current().map_err(|_| VariableTransferApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(target)
            .ok_or(VariableTransferApiError::CharacterUnavailable)?;
        let snapshot = owner.user_variables().await?;
        crate::knowledge::variable_transfer::preview_variable_import(snapshot, bytes)
            .map_err(Into::into)
    }

    pub async fn apply_confirmed(
        target: CharacterId,
        preview: crate::knowledge::variable_transfer::VariableImportPreview,
        confirmed: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::character::CharacterVariablesSnapshot, VariableTransferApiError> {
        if preview.target_character() != target {
            return Err(VariableTransferApiError::ForeignPreview);
        }
        let bindings = runtime::current().map_err(|_| VariableTransferApiError::Unavailable)?;
        let owner = bindings
            .characters
            .get(target)
            .ok_or(VariableTransferApiError::CharacterUnavailable)?;
        crate::knowledge::variable_transfer::apply_variable_import(
            &owner, preview, confirmed, cancel,
        )
        .await
        .map_err(Into::into)
    }
}

pub struct ChatApi;

impl ChatApi {
    pub fn publish_conversation_message(
        message: crate::timeline::conversation::ConversationMessage,
    ) -> Result<crate::identity::EventId, SubmitError> {
        runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .publish_conversation_message(message)
    }

    pub fn publish_message(
        character: CharacterId,
        input: UserInput,
    ) -> Result<EventId, SubmitError> {
        runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .publish_message(character, input)
    }

    pub fn reply(request: ReplyRequest) -> Result<RequestHandle, SubmitError> {
        Self::submit(request)
    }
    pub fn react(request: ReactRequest) -> Result<RequestHandle, SubmitError> {
        Self::submit(request)
    }
    pub fn initiate(request: InitiateRequest) -> Result<RequestHandle, SubmitError> {
        Self::submit(request)
    }
    fn submit(request: impl GenerationCommand + 'static) -> Result<RequestHandle, SubmitError> {
        runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .send(request)
    }
    pub fn observe_requests() -> Result<RequestDiscovery, SubmitError> {
        runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .observe_requests()
    }
    pub fn active_request(id: RequestId) -> Result<Option<RequestHandle>, SubmitError> {
        runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .active_request(id)
    }
    pub fn trace(id: RequestId) -> Result<Option<Arc<crate::request::RequestTrace>>, SubmitError> {
        Ok(runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .registry
            .trace(id))
    }

    /// Read diagnostics for one character. Pass an owner scope when caller
    /// identity matters; a missing request is reported, never replaced by a
    /// different trace.
    pub fn diagnostics(character: CharacterId) -> Result<DiagnosticsAccess, SubmitError> {
        Self::diagnostics_for(DiagnosticScope::character(character))
    }

    pub fn diagnostics_for(scope: DiagnosticScope) -> Result<DiagnosticsAccess, SubmitError> {
        runtime::current()
            .map_err(SubmitError::from)?
            .chat
            .diagnostics(scope)
    }
}

impl From<ApiUnavailable> for SubmitError {
    fn from(error: ApiUnavailable) -> Self {
        match error {
            ApiUnavailable::Uninitialized => Self::Uninitialized,
            ApiUnavailable::Stopped => Self::Stopped,
        }
    }
}

impl SettingsApi {
    fn owner() -> Result<Arc<SettingsOwner>, SettingsError> {
        Ok(Arc::clone(
            &runtime::current().map_err(SettingsError::from)?.settings,
        ))
    }
    pub fn snapshot<T: SettingsSection>() -> Result<SectionSnapshot<T>, SettingsError> {
        Self::owner()?.snapshot()
    }
    /// Reject changes to T, including changes reverted since the caller's snapshot.
    pub fn check_unchanged<T: SettingsSection>(revision: u64) -> Result<(), SettingsError> {
        Self::owner()?.check_sections_since(revision, &[crate::settings::SectionKey::of::<T>()])
    }
    pub(crate) fn edit_at<T: SettingsSection>(
        revision: u64,
        edit: impl FnOnce(&mut T),
    ) -> Result<SectionSnapshot<T>, SettingsError> {
        Self::owner()?.edit_section(Some(revision), edit)
    }
    pub fn persistence_for(
        domain: crate::settings::SettingsDomain,
    ) -> Result<crate::settings::PersistenceState, SettingsError> {
        Self::owner()?.persistence_for(domain)
    }
    pub fn snapshot_all() -> Result<Arc<SettingsSnapshot>, SettingsError> {
        Self::owner()?.snapshot_all()
    }
    pub fn observe() -> Result<watch::Receiver<Arc<SettingsSnapshot>>, SettingsError> {
        Self::owner()?.observe()
    }
    /// Pure preparation, also available before the Core is started.
    pub fn prepare_import(
        format: SettingsImportFormat,
        bytes: &[u8],
    ) -> Result<SettingsTransfer, SettingsTransferError> {
        SettingsTransfer::prepare(format, bytes)
    }
    pub fn export() -> Result<SettingsTransfer, SettingsError> {
        Self::owner()?.export()
    }
    pub fn import(
        expected_revision: u64,
        transfer: SettingsTransfer,
    ) -> Result<Arc<SettingsSnapshot>, SettingsError> {
        Self::owner()?.import(expected_revision, transfer)
    }
    pub fn replace<T: SettingsSection>(
        expected_revision: u64,
        value: T,
    ) -> Result<SectionSnapshot<T>, SettingsError> {
        Self::owner()?.replace(expected_revision, value)
    }
    /// The edit must be short and must not block or re-enter SettingsApi.
    pub fn edit<T: SettingsSection>(
        edit: impl FnOnce(&mut T),
    ) -> Result<SectionSnapshot<T>, SettingsError> {
        Self::owner()?.edit(edit)
    }
    pub async fn flush() -> Result<(), SettingsError> {
        Self::owner()?.flush().await
    }
    pub fn retry_save() -> Result<(), SettingsError> {
        Self::owner()?.request_save()
    }
}

impl From<ApiUnavailable> for SettingsError {
    fn from(error: ApiUnavailable) -> Self {
        match error {
            ApiUnavailable::Uninitialized => Self::Uninitialized,
            ApiUnavailable::Stopped => Self::Stopped,
        }
    }
}

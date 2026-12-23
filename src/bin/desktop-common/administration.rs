#[cfg(not(feature = "rune-ui"))]
pub use super::contracts::AdministrationSnapshot;
use super::contracts::Command;
use neuromita::{
    presentation::{GuiPresenter, PresetSlot},
    settings::PersistenceState,
};

pub async fn edit_preset(
    api: &GuiPresenter,
    action: super::contracts::PresetEditorAction,
) -> Result<super::contracts::PresetEditorOutcome, String> {
    use super::contracts::{PresetEditorAction as Action, PresetEditorOutcome};
    let selected = match action {
        Action::Create => Some(
            api.presets
                .create_unconfigured()
                .map_err(|e| e.to_string())?
                .0,
        ),
        Action::Save(id, revision, edit) => {
            api.presets
                .update_connection_checked(id, revision, edit)
                .map_err(|e| e.to_string())?;
            Some(id)
        }
        Action::Delete(plan) => {
            api.settings.presets.delete_confirmed(plan).await?;
            None
        }
        Action::Move(id, step) => {
            execute(api, Command::MovePreset(id, step))?;
            None
        }
        Action::Vision(revision, id) => {
            if let Some(id) = id {
                api.presets
                    .require_configured(id)
                    .map_err(|e| e.to_string())?;
            }
            api.settings
                .presets
                .save_vision(revision, id)
                .map_err(|e| e.to_string())?;
            None
        }
        Action::Activate(id) => {
            api.presets
                .require_configured(id)
                .map_err(|e| e.to_string())?;
            api.settings
                .presets
                .save_active(id)
                .await
                .map_err(|e| e.to_string())?;
            None
        }
    };
    Ok(PresetEditorOutcome {
        selected,
        catalog: api.presets.snapshot(),
    })
}

pub async fn character_history_action(
    presenter: &neuromita::presentation::ConversationPresenter,
    character: neuromita::character::CharacterId,
    action: super::contracts::CharacterHistoryAction,
) -> Result<super::contracts::CharacterHistoryOutcome, String> {
    use super::contracts::{CharacterHistoryAction as Action, CharacterHistoryOutcome as Outcome};
    match action {
        Action::Preview(fence, operation) => presenter
            .preview_history_change(character, fence, operation)
            .await
            .map(|p| Outcome::Preview(Box::new(p)))
            .map_err(|e| e.to_string()),
        Action::Apply(plan) => {
            if plan.character() != character {
                return Err("History preview belongs to another character".into());
            }
            presenter.apply_change(*plan).map_err(|e| e.to_string())?;
            Ok(Outcome::Applied(
                presenter
                    .character_history_page(character, None, 0)
                    .await
                    .map(Box::new)
                    .map_err(|e| e.to_string()),
            ))
        }
        Action::Export(fence, path) => {
            let bytes = presenter
                .export_visible_history(character, fence)
                .await
                .map_err(|e| e.to_string())?;
            publish_export(path, bytes, 8 * 1024 * 1024)
                .await
                .map(Outcome::Exported)
        }
    }
}

pub async fn character_memory(
    api: &GuiPresenter,
    character: neuromita::character::CharacterId,
    action: super::contracts::CharacterMemoryAction,
    stop: &tokio_util::sync::CancellationToken,
) -> Result<super::contracts::CharacterMemoryOutcome, String> {
    use super::contracts::{
        CharacterMemoryAction as Action, CharacterMemoryOutcome as Outcome,
        MemoryMaintenancePlan as Plan, MemoryMaintenanceRequest as Request,
    };
    use neuromita::presentation::MemoryListPage;
    let snapshot = match action {
        Action::Read => api
            .characters
            .memories(character)
            .await
            .map_err(|e| e.to_string())?,
        Action::Edit(expected, command) => {
            api.characters
                .edit_memories(character, *expected, vec![command])
                .await
                .map_err(|e| e.to_string())?
                .snapshot
        }
        Action::PreviewImport(path) => {
            use neuromita::knowledge::memory_transfer::MAX_ARCHIVE_BYTES;
            use tokio::io::AsyncReadExt;
            let mut bytes = Vec::new();
            tokio::fs::File::open(path)
                .await
                .map_err(|e| e.to_string())?
                .take((MAX_ARCHIVE_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| e.to_string())?;
            return api
                .memory
                .preview_import(character, &bytes)
                .await
                .map(|p| Outcome::ImportPreview(Box::new(p)))
                .map_err(|e| e.to_string());
        }
        Action::ApplyImport(plan) => {
            api.memory
                .apply_import(character, *plan, true, stop)
                .await
                .map_err(|e| e.to_string())?
                .snapshot
        }
        Action::Export(path) => {
            let bytes = api
                .memory
                .export(character)
                .await
                .map_err(|e| e.to_string())?;
            return publish_export(
                path,
                bytes,
                neuromita::knowledge::memory_transfer::MAX_ARCHIVE_BYTES,
            )
            .await
            .map(Outcome::Exported);
        }
        Action::PreviewMaintenance(expected, request) => {
            use neuromita::knowledge::maintenance::{
                GraphMaintenanceMode, preview_graph_maintenance,
            };
            if expected.character() != character {
                return Err("Memory preview belongs to another character".into());
            }
            let plan = match request {
                Request::Capacity(limit) => Plan::Capacity(
                    neuromita::presentation::MemoryCapacityPreview::from_snapshot(*expected, limit)
                        .map_err(|e| e.to_string())?,
                ),
                Request::Graph(id, mode) => {
                    if mode == GraphMaintenanceMode::Reindex && !api.graph.reindex_available()? {
                        return Err("Graph Reindex backend is unavailable".into());
                    }
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                        .try_into()
                        .unwrap_or(u64::MAX);
                    Plan::Graph(
                        preview_graph_maintenance(*expected, &[id], now, mode)
                            .map_err(|e| e.to_string())?,
                    )
                }
            };
            return Ok(Outcome::MaintenancePreview(Box::new(plan)));
        }
        Action::ApplyMaintenance(plan) => match *plan {
            Plan::Capacity(plan) => {
                let expected = plan.snapshot().clone();
                api.characters
                    .apply_memory_capacity(character, plan)
                    .await
                    .map_err(|e| e.to_string())?
                    .map_or(expected, |r| r.snapshot)
            }
            Plan::Graph(plan) => {
                api.memory
                    .apply_graph(character, plan, true, stop)
                    .await
                    .map_err(|e| e.to_string())?
                    .snapshot
            }
        },
    };
    MemoryListPage::from_snapshot(snapshot, Default::default())
        .map(|page| Outcome::Page(Box::new(page)))
        .map_err(|e| e.to_string())
}

pub(super) async fn publish_export(
    path: std::path::PathBuf,
    bytes: Vec<u8>,
    limit: usize,
) -> Result<neuromita::export_publication::ExportPublication, String> {
    tokio::task::spawn_blocking(move || {
        neuromita::export_publication::publish(&path, &bytes, limit)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

pub(super) fn save_character_profile(
    api: &GuiPresenter,
    character: neuromita::character::CharacterId,
    revision: u64,
    edited: neuromita::settings::CharacterSettings,
) -> Result<u64, String> {
    api.settings
        .characters
        .save_profile_at(character, revision, edited)
        .map(|saved| saved.revision())
        .map_err(|error| error.to_string())
}

pub fn execute(api: &GuiPresenter, command: Command) -> Result<(), String> {
    match command {
        Command::SaveCharacterProfile(character, revision, edited) => {
            save_character_profile(api, character, revision, edited)?;
        }
        Command::RetryCharacterProfileSave(_character) => {
            if !matches!(
                api.settings
                    .snapshot()
                    .map_err(|error| error.to_string())?
                    .persistence,
                PersistenceState::Failed { .. }
            ) {
                return Err("There is no failed settings write to retry".into());
            }
            api.settings
                .retry_failed_save()
                .map_err(|error| error.to_string())?;
        }
        Command::SelectPromptSet(character, name) => {
            api.settings
                .characters
                .for_character(character)
                .prompt_set
                .set(Some(name))
                .map_err(|e| e.to_string())?;
        }
        Command::UpdatePreset(id, record) => api
            .presets
            .update_connection(id, record)
            .map_err(|e| e.to_string())?,
        Command::DeletePreset(id) => api.presets.delete(id).map_err(|e| e.to_string())?,
        Command::MovePreset(id, step) => api
            .presets
            .move_one(id, step)
            .map_err(|error| error.to_string())?,
        Command::ActivePreset(id) => {
            api.presets
                .require_configured(id)
                .map_err(|e| e.to_string())?;
            api.settings
                .presets
                .active
                .set(Some(id))
                .map_err(|e| e.to_string())?;
        }
        Command::AssignAllPresets(character, selection) => {
            api.settings
                .characters
                .for_character(character)
                .assignments
                .set(neuromita::settings::OperationPresets {
                    reply: selection,
                    react: selection,
                    initiate: selection,
                })
                .map_err(|e| e.to_string())?;
        }
        Command::AssignPreset(character, operation, selection) => {
            let settings = api.settings.characters.for_character(character);
            let target = match operation {
                PresetSlot::Reply => &settings.reply,
                PresetSlot::React => &settings.react,
                PresetSlot::Initiate => &settings.initiate,
            };
            target.set(selection).map_err(|e| e.to_string())?;
        }
        Command::SaveTts(value) => api
            .settings
            .tts
            .save_preferences(value)
            .map_err(|e| e.to_string())?,
        Command::SaveCharacterVoice(character, voice_id) => api
            .settings
            .tts
            .save_character_voice(character, voice_id)
            .map_err(|e| e.to_string())?,
        Command::SaveAsr(value, language) => {
            #[cfg(not(feature = "rune-ui"))]
            let value = {
                let current = api.settings.asr.preferences.get();
                let mut value = value;
                value.recognition_mode = current.recognition_mode;
                value.confirm_streamed_text = current.confirm_streamed_text;
                value
            };
            api.settings
                .asr
                .save_preferences(value, language, None)
                .map_err(|e| e.to_string())?;
        }
        Command::VoiceInLauncher(value) => api
            .settings
            .voice
            .in_launcher
            .set(value)
            .map_err(|e| e.to_string())?,
        Command::VoiceInGame(value) => api
            .settings
            .voice
            .in_game
            .set(value)
            .map_err(|e| e.to_string())?,
        Command::SectionVisibility(area, enabled) => api
            .settings
            .interface
            .set_visible(area, enabled)
            .map_err(|e| e.to_string())?,
        Command::HidePrivate(value) => api
            .settings
            .interface
            .hide_private
            .set(value)
            .map_err(|e| e.to_string())?,
        Command::StructuredDisplay(mode) => api
            .settings
            .interface
            .structured_display
            .set(mode)
            .map_err(|e| e.to_string())?,
        Command::SetToolOption(option, enabled) => api
            .settings
            .set_tool_option(option, enabled)
            .map_err(|e| e.to_string())?,
        Command::SetMemoryDedupEnabled(enabled) => api
            .settings
            .set_memory_dedup_enabled(enabled)
            .map_err(|e| e.to_string())?,
        Command::SetMemoryDedupThreshold(value) => api
            .settings
            .set_memory_dedup_threshold(value)
            .map_err(|e| e.to_string())?,
        Command::SetToolDepth(value) => api
            .settings
            .set_tool_depth(value)
            .map_err(|e| e.to_string())?,
        Command::VoiceName(value) => api
            .settings
            .voice
            .voice
            .set(value)
            .map_err(|e| e.to_string())?,
        _ => return Err("Unsupported administration command".into()),
    }
    Ok(())
}

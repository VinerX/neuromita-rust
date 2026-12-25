//! Offline preparation into an exclusively created disposable directory.
//! Only the migration coordinator can publish a reviewed result.
use super::PythonSchemaDirectoryReview;
use crate::{
    generation::{ApplicationPresetCredentials, JsonPresetRepository, PresetCatalog},
    settings::{
        AppSettings, PersistenceState, PythonFolderReview, SettingsSnapshot, SettingsTransfer,
        StoredSettings,
    },
};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc};

fn open(target: &Path) -> Result<Arc<PresetCatalog>, &'static str> {
    PresetCatalog::open(
        Default::default(),
        Arc::new(JsonPresetRepository::new(target.join("presets.json"))),
        Arc::new(ApplicationPresetCredentials::new(
            target.join("preset-credentials.json"),
        )),
    )
    .map(Arc::new)
    .map_err(|_| "catalog_open_failed")
}

pub fn stage_compatible_profile(source: &Path, target: &Path) -> Result<Value, &'static str> {
    if !source.is_absolute()
        || !target.is_absolute()
        || source
            .file_name()
            .is_none_or(|n| !n.eq_ignore_ascii_case("Settings"))
    {
        return Err("invalid_profile_paths");
    }
    let schemas = PythonSchemaDirectoryReview::inspect(&source.join("APIModelSchemas"))
        .map_err(|_| "invalid_schemas")?;
    schemas
        .require_representable()
        .map_err(|_| "unrepresented_schemas")?;
    fs::create_dir(target).map_err(|_| "target_not_new")?;
    let catalog = open(target)?;
    let mut review = catalog
        .python_review(source.to_owned())
        .map_err(|_| "catalog_review_failed")?;
    let active = review.active().ok_or("active_preset_unavailable")?;
    let skipped = review
        .skipped_ids()
        .iter()
        .map(|id| json!([id, review.skip_reason(*id)]))
        .collect::<Vec<_>>();
    let mut report = json!({
        "mapping":review.mapping(), "skipped":skipped, "notes":review.notes(),
        "skipped_routes":review.skipped_routes(), "active":active, "character_routes":review.assignments().len(),
        "removed_positions":review.removed_positions(), "primary_keys":review.keys()
    });
    let baseline = SettingsSnapshot {
        closed: false,
        revision: 0,
        persisted_revision: None,
        persistence: PersistenceState::Pending,
        values: AppSettings::initial_profile(),
    };
    let preferences = PythonFolderReview::inspect(source.to_owned(), &baseline)
        .map_err(|_| "preferences_review_failed")?;
    report["skipped_preferences"] = json!(preferences.skipped().len());
    report["selected_preferences"] = json!(
        preferences
            .imported()
            .iter()
            .enumerate()
            .filter(|(i, _)| preferences.selected(*i))
            .map(|(_, key)| key)
            .collect::<Vec<_>>()
    );
    let settings = if preferences.changed() {
        preferences
            .recheck(&baseline)
            .map_err(|_| "preferences_changed")?
    } else {
        baseline.values
    };
    let encoded = SettingsTransfer::new(StoredSettings {
        revision: 1,
        settings,
    })
    .and_then(|v| v.encode_store())
    .map_err(|_| "invalid_preferences")?;
    review.switch_active = true;
    review.assign_characters = true;
    catalog
        .python_apply(review)
        .map_err(|_| "catalog_apply_failed")?;
    drop(catalog);
    fs::write(target.join("settings.json"), encoded).map_err(|_| "settings_write_failed")?;
    let reopened = open(target)?;
    if reopened.observe().borrow().assignments.active != Some(active)
        || reopened.get(active).ok().flatten().is_none()
    {
        return Err("active_preset_reopen_failed");
    }
    let again = reopened
        .python_review(source.to_owned())
        .map_err(|_| "reopen_failed")?;
    if again.added() != 0 || json!(again.mapping()) != report["mapping"] {
        return Err("catalog_replay_changed");
    }
    schemas.verify_unchanged().map_err(|_| "schemas_changed")?;
    Ok(report)
}

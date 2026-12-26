//! Offline preparation into an exclusively created disposable directory.
//! Only the migration coordinator can publish a reviewed result.
use super::PythonSchemaDirectoryReview;
use crate::portable::{file_publication::write_new_private, space};
use crate::{
    generation::{ApplicationPresetCredentials, JsonPresetRepository, PresetCatalog},
    settings::{
        AppSettings, PersistenceState, PythonFolderReview, SettingsSnapshot, SettingsTransfer,
        StoredSettings,
    },
};
use serde_json::{Value, json};
use std::{fs, io, path::Path, sync::Arc};

fn space_error(error: io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::StorageFull {
        "insufficient_space"
    } else {
        "space_probe_failed"
    }
}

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
    stage_profile(source, target, space::require)
}

fn stage_profile(
    source: &Path,
    target: &Path,
    mut preflight: impl FnMut(&Path, u64) -> io::Result<()>,
) -> Result<Value, &'static str> {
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
    let parent = target.parent().ok_or("invalid_profile_paths")?;
    if parent
        .canonicalize()
        .map_err(|_| "invalid_profile_paths")?
        .starts_with(source.canonicalize().map_err(|_| "invalid_profile_paths")?)
    {
        return Err("invalid_profile_paths");
    }
    let stage = super::directory::Stage::create(target).map_err(|_| "target_not_new")?;
    let catalog = open(stage.path())?;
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
    let preferences = PythonFolderReview::inspect_with_catalog(source.to_owned(), &baseline)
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
    // The catalog owns conversion and serialization. Estimate from the reviewed
    // inputs, then check the exact remaining write after it publishes privately.
    let input_size = |name| {
        fs::metadata(source.join(name))
            .map(|meta| meta.len())
            .map_err(|_| "catalog_review_failed")
    };
    let settings_size = encoded.len() as u64;
    let estimated = space::total([
        input_size("api_presets.json")?,
        input_size("api_templates.json")?,
        settings_size,
    ])
    .map_err(space_error)?;
    preflight(stage.path(), estimated).map_err(space_error)?;
    catalog
        .python_apply(review)
        .map_err(|_| "catalog_apply_failed")?;
    drop(catalog);
    preflight(stage.path(), settings_size).map_err(space_error)?;
    let settings_path = stage.path().join("settings.json");
    write_new_private(&settings_path, &encoded).map_err(|_| "settings_write_failed")?;
    if fs::read(&settings_path).map_err(|_| "settings_read_failed")? != encoded {
        return Err("settings_reopen_failed");
    }
    let reopened = open(stage.path())?;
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
    drop(reopened);
    stage.publish().map_err(|error| match error {
        super::PythonPresetStageError::PublishedButNotSynced(_) => "profile_published_sync_failed",
        _ => "profile_publish_failed",
    })?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_transfer::fixtures::{Root, fixture_input};

    #[test]
    fn compatible_copy_cleans_unpublished_catalog_on_disk_full_and_retries() {
        let root = Root::new();
        let source = root.path().join("Settings");
        let target = root.path().join("copy");
        fs::create_dir(&source).unwrap();
        let (presets, templates) = fixture_input(18);
        let settings = br#"{"LAST_API_PRESET_ID":18}"#;
        fs::write(source.join("api_presets.json"), &presets).unwrap();
        fs::write(source.join("api_templates.json"), &templates).unwrap();
        fs::write(source.join("settings.json"), settings).unwrap();
        let mut probes = 0;
        let result = stage_profile(&source, &target, |dir, bytes| {
            probes += 1;
            assert!(!target.exists());
            if probes == 1 {
                assert!(bytes > (presets.len() + templates.len()) as u64);
                assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
                return Ok(());
            }
            assert!(dir.join("presets.json").is_file());
            assert!(dir.join("preset-credentials.json").is_file());
            assert!(!dir.join("settings.json").exists());
            space::check(bytes, 0)
        });
        assert_eq!(result, Err("insufficient_space"));
        assert_eq!(probes, 2);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        let report = stage_compatible_profile(&source, &target).unwrap();
        assert_eq!(report["selected_preferences"], json!([]));
        let saved = fs::read(target.join("settings.json")).unwrap();
        SettingsTransfer::decode_store(&saved).unwrap();
        assert_eq!(
            stage_compatible_profile(&source, &target),
            Err("target_not_new")
        );
        assert_eq!(fs::read(target.join("settings.json")).unwrap(), saved);
        assert_eq!(fs::read(source.join("api_presets.json")).unwrap(), presets);
        assert_eq!(
            fs::read(source.join("api_templates.json")).unwrap(),
            templates
        );
        assert_eq!(fs::read(source.join("settings.json")).unwrap(), settings);
    }

    #[test]
    fn valid_catalog_cannot_hide_invalid_preferences() {
        let root = Root::new();
        let source = root.path().join("Settings");
        let target = root.path().join("copy");
        fs::create_dir(&source).unwrap();
        let (presets, templates) = fixture_input(18);
        fs::write(source.join("api_presets.json"), presets).unwrap();
        fs::write(source.join("api_templates.json"), templates).unwrap();
        fs::write(
            source.join("settings.json"),
            br#"{"LAST_API_PRESET_ID":18,"LANGUAGE":"invalid"}"#,
        )
        .unwrap();
        assert_eq!(
            stage_compatible_profile(&source, &target),
            Err("preferences_review_failed")
        );
        assert!(!target.exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn directory_publication_preserves_a_racing_empty_destination() {
        let root = Root::new();
        let target = root.path().join("copy");
        let stage = crate::preset_transfer::directory::Stage::create(&target).unwrap();
        let private = stage.path().to_owned();
        write_new_private(&private.join("settings.json"), b"fixture").unwrap();
        fs::create_dir(&target).unwrap();
        assert!(stage.publish().is_err());
        assert!(!private.exists());
        assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    }
}

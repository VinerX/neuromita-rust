use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use crate::portable::sha256_hex;

pub use crate::generation::python_import::catalog::PythonPresetStagePreview;
use crate::{
    generation::{
        StoredPresets,
        python_import::catalog::{
            CatalogPlan, MAX_SOURCE_BYTES, normalize_python_preset_source, normalized_python_order,
            user_id,
        },
    },
    import_json::{InvalidInput, parse_unique_json},
};
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

use super::python_schemas::{PythonSchemaAuditError, PythonSchemaDirectoryReview};
impl From<InvalidInput> for PythonPresetStageError {
    fn from(value: InvalidInput) -> Self {
        Self::Invalid(value.0)
    }
}

#[derive(Debug, Error)]
pub enum PythonPresetStageError {
    #[error("invalid Python preset input: {0}")]
    Invalid(String),
    #[error("{0} Python preset(s) cannot be converted; nothing was written")]
    Blocked(usize),
    #[error("destination must be an absolute, new directory with a non-symlink parent")]
    UnsafeDestination,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Python schema directory audit: {0}")]
    SchemaAudit(#[from] PythonSchemaAuditError),
    #[error("output published, but durability sync failed: {0}")]
    PublishedButNotSynced(io::Error),
}

/// A verified review of Python-only preferences. It is deliberately not a
/// persisted Rust settings document or a request to activate a preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PythonPresetPreferencesReview {
    /// Python's LAST_API_PRESET_ID, if explicitly configured and valid.
    pub selected_user_id: Option<u32>,
    /// True when Python explicitly stored this key, even as JSON null.
    pub selection_explicit: bool,
    /// SHA-256 of the exact reviewed source bytes; rejects even value-only edits.
    pub source_settings_sha256: String,
    /// Complete Python user-preset display order after Python-style completion.
    pub user_order: Vec<u32>,
    pub order_explicit: bool,
    /// These preferences are not atomically installed with the two preset files.
    pub activation_not_performed: bool,
}

pub struct PythonPresetStage {
    pub preview: PythonPresetStagePreview,
    files: Vec<(&'static str, Vec<u8>)>,
}

impl PythonPresetStage {
    pub fn clean_display_order(source: &mut Value) -> usize {
        CatalogPlan::clean_display_order(source)
    }
    pub fn prepare(presets: &[u8], templates: &[u8]) -> Result<Self, PythonPresetStageError> {
        let CatalogPlan { preview, converted } = CatalogPlan::prepare(presets, templates)?;
        let files = if let Some(converted) = converted {
            vec![
                (
                    "presets.json",
                    serde_json::to_vec_pretty(&converted.catalog).map_err(|_| {
                        PythonPresetStageError::Invalid("cannot encode preset catalog".into())
                    })?,
                ),
                (
                    "preset-credentials.json",
                    serde_json::to_vec_pretty(&converted.credentials).map_err(|_| {
                        PythonPresetStageError::Invalid("cannot encode credential store".into())
                    })?,
                ),
                (
                    "python-template-import.json",
                    serde_json::to_vec_pretty(&converted.templates).map_err(|_| {
                        PythonPresetStageError::Invalid("cannot encode template descriptors".into())
                    })?,
                ),
                ("python-source-api-presets.json", presets.to_vec()),
                ("python-source-api-templates.json", templates.to_vec()),
            ]
        } else {
            Vec::new()
        };
        Ok(Self { preview, files })
    }

    /// Verify Python's last active *user* preset and explicit display order.
    /// This does not change Rust AppSettings or activate the selected preset.
    pub fn preview_preferences(
        &self,
        python_settings: &[u8],
    ) -> Result<PythonPresetPreferencesReview, PythonPresetStageError> {
        if self.preview.blocked_count() != 0 {
            return Err(PythonPresetStageError::Blocked(
                self.preview.blocked_count(),
            ));
        }
        if python_settings.len() > MAX_SOURCE_BYTES {
            return Err(PythonPresetStageError::Invalid(
                "Python settings exceed 8 MiB".into(),
            ));
        }
        let settings = parse_unique_json(python_settings)?;
        let document = settings.as_object().ok_or_else(|| {
            PythonPresetStageError::Invalid("Python settings must be an object".into())
        })?;
        if document.contains_key("revision") && document.contains_key("settings") {
            return Err(PythonPresetStageError::Invalid(
                "Rust settings envelope is not Python settings".into(),
            ));
        }
        let selection_explicit = document.contains_key("LAST_API_PRESET_ID");
        let selected_user_id = match document.get("LAST_API_PRESET_ID") {
            None | Some(Value::Null) => None,
            Some(value) => Some(user_id(value).ok_or_else(|| {
                PythonPresetStageError::Invalid(
                    "LAST_API_PRESET_ID must be a positive numeric user preset ID".into(),
                )
            })?),
        };
        let user_ids: BTreeSet<u32> = self.preview.converted_ids.iter().copied().collect();
        if selected_user_id.is_some_and(|id| !user_ids.contains(&id)) {
            return Err(PythonPresetStageError::Invalid(
                "selected Python preset is not a converted user preset".into(),
            ));
        }
        let source = self.file("python-source-api-presets.json")?;
        let original = parse_unique_json(source)?;
        let order_explicit = ["order", "custom_order"]
            .iter()
            .any(|key| original.get(*key).is_some_and(|value| !value.is_null()));
        let source = normalize_python_preset_source(&original)?;
        let source = source.as_object().ok_or_else(|| {
            PythonPresetStageError::Invalid("Python preset source must be an object".into())
        })?;
        let order = normalized_python_order(
            &Value::Object(source.clone()),
            &user_ids.into_iter().collect::<Vec<_>>(),
        )?;
        Ok(PythonPresetPreferencesReview {
            selected_user_id,
            selection_explicit,
            source_settings_sha256: sha256_hex(python_settings),
            user_order: order,
            order_explicit,
            activation_not_performed: true,
        })
    }

    /// Include the inspected Python settings source and non-secret preferences
    /// review in the *new* staging directory. No AppSettings is mutated.
    pub fn with_preferences(
        &self,
        python_settings: &[u8],
    ) -> Result<(Self, PythonPresetPreferencesReview), PythonPresetStageError> {
        if self
            .files
            .iter()
            .any(|(name, _)| *name == "python-source-settings.json")
        {
            return Err(PythonPresetStageError::Invalid(
                "Python preferences already reviewed".into(),
            ));
        }
        let review = self.preview_preferences(python_settings)?;
        let serialized = serde_json::to_vec_pretty(&review).map_err(|_| {
            PythonPresetStageError::Invalid("cannot encode Python preferences review".into())
        })?;
        let mut plan = Self {
            preview: self.preview.clone(),
            files: self.files.clone(),
        };
        plan.files
            .push(("python-source-settings.json", python_settings.to_vec()));
        plan.files
            .push(("python-preset-preferences-review.json", serialized));
        Ok((plan, review))
    }

    /// Merge into a new review directory, never into the running profile.
    /// Existing bytes are snapshots supplied by the stopped application's caller.
    pub fn merge_with_existing(
        &self,
        existing_catalog: Option<&[u8]>,
        existing_credentials: Option<&[u8]>,
    ) -> Result<Self, PythonPresetStageError> {
        if self.preview.blocked_count() != 0 {
            return Err(PythonPresetStageError::Blocked(
                self.preview.blocked_count(),
            ));
        }
        let staged_catalog = self.file("presets.json")?;
        let staged_credentials = self.file("preset-credentials.json")?;
        let imported: StoredPresets = serde_json::from_value(parse_unique_json(staged_catalog)?)
            .map_err(|_| PythonPresetStageError::Invalid("invalid staged preset catalog".into()))?;
        let existing: Option<StoredPresets> = existing_catalog
            .map(|bytes| {
                if bytes.len() > MAX_SOURCE_BYTES {
                    return Err(PythonPresetStageError::Invalid(
                        "existing catalog exceeds 8 MiB".into(),
                    ));
                }
                serde_json::from_value(parse_unique_json(bytes)?).map_err(|_| {
                    PythonPresetStageError::Invalid("invalid existing preset catalog".into())
                })
            })
            .transpose()?;
        let merged =
            StoredPresets::merge_for_import(existing.as_ref(), &imported).map_err(|_| {
                PythonPresetStageError::Invalid(
                    "preset IDs collide with existing or retired IDs".into(),
                )
            })?;
        let mut combined_secrets = parse_credentials(existing_credentials)?;
        let new_secrets = parse_credentials(Some(staged_credentials))?;
        for (name, secret) in new_secrets {
            if combined_secrets.insert(name.clone(), secret).is_some() {
                return Err(PythonPresetStageError::Invalid(
                    "imported credential name conflicts with an existing name".into(),
                ));
            }
        }
        if merged
            .local_credentials()
            .iter()
            .any(|name| !combined_secrets.contains_key(*name))
        {
            return Err(PythonPresetStageError::Invalid(
                "a preset references an unavailable local credential".into(),
            ));
        }
        let catalog_bytes = serde_json::to_vec_pretty(&merged).map_err(|_| {
            PythonPresetStageError::Invalid("cannot encode merged preset catalog".into())
        })?;
        let credential_bytes = serde_json::to_vec_pretty(&combined_secrets).map_err(|_| {
            PythonPresetStageError::Invalid("cannot encode merged credentials".into())
        })?;
        if credential_bytes.len() > 1_048_576 {
            return Err(PythonPresetStageError::Invalid(
                "merged credential store exceeds 1 MiB".into(),
            ));
        }
        let mut files = self.files.clone();
        for (name, bytes) in &mut files {
            match *name {
                "presets.json" => *bytes = catalog_bytes.clone(),
                "preset-credentials.json" => *bytes = credential_bytes.clone(),
                _ => {}
            }
        }
        if let Some(bytes) = existing_catalog {
            files.push(("existing-source-presets.json", bytes.to_vec()));
        }
        if let Some(bytes) = existing_credentials {
            files.push(("existing-source-preset-credentials.json", bytes.to_vec()));
        }
        let mut preview = self.preview.clone();
        preview.preserved_ids = existing
            .as_ref()
            .map_or_else(Vec::new, StoredPresets::id_values);
        Ok(Self { preview, files })
    }

    pub(crate) fn file(&self, name: &str) -> Result<&[u8], PythonPresetStageError> {
        self.files
            .iter()
            .find_map(|(path, bytes)| (*path == name).then_some(bytes.as_slice()))
            .ok_or_else(|| PythonPresetStageError::Invalid("staged file missing".into()))
    }

    /// Stage only after a read-only review of the original Python schema
    /// directory. The review is checked twice, including just before rename.
    pub fn stage_new_directory_with_schemas(
        &self,
        destination: &Path,
        schemas: &PythonSchemaDirectoryReview,
    ) -> Result<(), PythonPresetStageError> {
        schemas.require_representable()?;
        schemas.verify_unchanged()?;
        self.stage_new_directory_inner(destination, Some(schemas), crate::portable::space::require)
    }

    pub fn stage_new_directory(&self, destination: &Path) -> Result<(), PythonPresetStageError> {
        self.stage_new_directory_inner(destination, None, crate::portable::space::require)
    }

    fn stage_new_directory_inner(
        &self,
        destination: &Path,
        schema_review: Option<&PythonSchemaDirectoryReview>,
        preflight: impl FnOnce(&Path, u64) -> io::Result<()>,
    ) -> Result<(), PythonPresetStageError> {
        if self.preview.blocked_count() != 0 {
            return Err(PythonPresetStageError::Blocked(
                self.preview.blocked_count(),
            ));
        }
        if !destination.is_absolute()
            || destination.file_name().is_none()
            || symlink_or_exists(destination)
        {
            return Err(PythonPresetStageError::UnsafeDestination);
        }
        let parent = destination
            .parent()
            .ok_or(PythonPresetStageError::UnsafeDestination)?;
        let parent_meta =
            fs::symlink_metadata(parent).map_err(|_| PythonPresetStageError::UnsafeDestination)?;
        if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
            return Err(PythonPresetStageError::UnsafeDestination);
        }
        let inventory = schema_review
            .map(serde_json::to_vec_pretty)
            .transpose()
            .map_err(|_| {
                PythonPresetStageError::Invalid("cannot encode schema source inventory".into())
            })?;
        let required = crate::portable::space::total(
            self.files
                .iter()
                .map(|(_, bytes)| bytes.len() as u64)
                .chain(inventory.iter().map(|bytes| bytes.len() as u64)),
        )?;
        preflight(parent, required)?;
        let stage = super::directory::Stage::create(destination)?;
        for (name, bytes) in &self.files {
            crate::portable::file_publication::write_new_private(&stage.path().join(name), bytes)?;
        }
        if let Some(bytes) = inventory {
            crate::portable::file_publication::write_new_private(
                &stage.path().join("python-source-schema-inventory.json"),
                &bytes,
            )?;
        }
        if let Some(review) = schema_review {
            review.verify_unchanged()?;
        }
        stage.publish()
    }
}

pub(super) fn parse_credentials(
    bytes: Option<&[u8]>,
) -> Result<BTreeMap<String, String>, PythonPresetStageError> {
    let Some(bytes) = bytes else {
        return Ok(BTreeMap::new());
    };
    if bytes.len() > 1_048_576 {
        return Err(PythonPresetStageError::Invalid(
            "credential store exceeds 1 MiB".into(),
        ));
    }
    serde_json::from_value(parse_unique_json(bytes)?)
        .map_err(|_| PythonPresetStageError::Invalid("invalid credential store".into()))
}

fn symlink_or_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_transfer::fixtures::{Root, fixture_input};

    #[test]
    fn stage_preflight_includes_review_sources_and_schema_inventory() {
        let root = Root::new();
        let destination = root.path().join("review");
        let schemas =
            PythonSchemaDirectoryReview::inspect(&root.path().join("APIModelSchemas")).unwrap();
        let (presets, templates) = fixture_input(18);
        let (stage, _) = PythonPresetStage::prepare(&presets, &templates)
            .unwrap()
            .with_preferences(br#"{"LAST_API_PRESET_ID":18}"#)
            .unwrap();
        let inventory = serde_json::to_vec_pretty(&schemas).unwrap();
        let size = stage
            .files
            .iter()
            .map(|(_, bytes)| bytes.len())
            .sum::<usize>()
            + inventory.len();
        let result = stage.stage_new_directory_inner(&destination, Some(&schemas), |dir, bytes| {
            assert_eq!(dir, root.path());
            assert_eq!(bytes, size as u64);
            assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
            crate::portable::space::check(bytes, bytes - 1)
        });
        assert!(
            matches!(result, Err(PythonPresetStageError::Io(e)) if e.kind() == io::ErrorKind::StorageFull)
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        stage
            .stage_new_directory_with_schemas(&destination, &schemas)
            .unwrap();
        assert_eq!(
            fs::read(destination.join("python-source-schema-inventory.json")).unwrap(),
            inventory
        );
    }
}

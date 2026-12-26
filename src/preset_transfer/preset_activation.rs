//! Offline, recoverable activation of a reviewed Python preset snapshot.
use std::{fs, io, path::Path};

use crate::portable::{
    create_private_directory as create_private_dir,
    file_publication::write_new_private as write_private, space,
};

use thiserror::Error;

use super::python_presets::parse_credentials;
use super::{PythonPresetStage, PythonSchemaDirectoryReview};
use crate::generation::StoredPresets;
use crate::import_json::parse_unique_json;
use crate::portable::sha256_hex;
use crate::settings::{
    PresetId, PythonSettingsMigration, PythonSettingsPreview, PythonUnmappedPolicy,
    SettingsTransfer, StoredSettings,
};

const JOURNAL: &str = ".preset-activation-journal";
const STORAGE_LOCK: &str = ".preset-storage.lock";
const NAMES: [&str; 2] = ["presets.json", "preset-credentials.json"];
const SOURCES: [&str; 2] = [
    "existing-source-presets.json",
    "existing-source-preset-credentials.json",
];
const MAX_BYTES: [usize; 2] = [8 * 1024 * 1024, 1_048_576];
const FULL_NAMES: [&str; 3] = ["presets.json", "preset-credentials.json", "settings.json"];
const SETTINGS_LIMIT: usize = 8 * 1024 * 1024;
const SETTINGS_MARKER: &str = "includes-settings";
const SCHEMA_MANIFEST: &str = "python-source-schema-inventory.json";

fn target_names(with_settings: bool) -> &'static [&'static str] {
    if with_settings { &FULL_NAMES } else { &NAMES }
}

fn target_limit(index: usize) -> usize {
    if index < MAX_BYTES.len() {
        MAX_BYTES[index]
    } else {
        SETTINGS_LIMIT
    }
}

#[derive(Debug, Error)]
pub enum PresetActivationError {
    #[error("unsafe or missing preset activation directory")]
    UnsafePath,
    #[error("preset activation requires an explicit recovery before starting the app")]
    RecoveryRequired,
    #[error("preset storage is currently locked by another application or operation")]
    StorageBusy,
    #[error("preset activation snapshot is invalid or no longer matches the stopped profile")]
    SnapshotConflict,
    #[error(
        "activation already committed but cleanup was interrupted; verify installed files before retry"
    )]
    CommittedNeedsCleanup,
    #[error("preset activation I/O: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetRecovery {
    NoJournal,
    RolledBack,
    Committed,
    DiscardedUnprepared,
}

/// An exclusive OS lease retained by the persistent catalog's repository.
/// All participants must use the same stable lock file; foreign applications
/// that ignore the lease are not prevented from editing files.
pub struct PresetStorageLease {
    _file: PresetStorageLock,
}

/// Releases the OS lock before closing a potentially inherited descriptor.
struct PresetStorageLock {
    file: fs::File,
}

impl Drop for PresetStorageLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Public, non-secret receipt for a stopped-profile Python settings preview.
/// The digest covers every byte of the staged source, including unmapped values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonSettingsImportReview {
    pub source_sha256: String,
    pub target_settings_sha256: String,
    pub imported_keys: Vec<String>,
    pub skipped_keys: Vec<String>,
}

pub struct PresetActivation;

#[derive(Clone, Copy)]
enum SettingsActivationMode<'a> {
    PresetsOnly,
    WithSelection,
    ImportSupported(PythonUnmappedPolicy),
    ImportReviewed(&'a PythonSettingsImportReview),
}

fn imported_settings_preview(
    source: &[u8],
    baseline: &StoredSettings,
    baseline_bytes: &[u8],
) -> Result<(PythonSettingsPreview, PythonSettingsImportReview), PresetActivationError> {
    let mut preview = PythonSettingsMigration
        .preview(source, baseline)
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    // Selection is validated separately against the converted user catalog.
    preview
        .skipped_keys
        .retain(|key| key != "LAST_API_PRESET_ID");
    let review = PythonSettingsImportReview {
        source_sha256: sha256_hex(source),
        target_settings_sha256: sha256_hex(baseline_bytes),
        imported_keys: preview.imported_keys.clone(),
        skipped_keys: preview.skipped_keys.clone(),
    };
    Ok((preview, review))
}

/// Match the private stage inventory with an explicit, still-current source
/// review. A staged inventory cannot be silently ignored by old entrypoints.
/// An explicit source review cannot silently authorize a stage without one.
fn verify_staged_schemas(
    stage: &Path,
    schemas: Option<&PythonSchemaDirectoryReview>,
) -> Result<(), PresetActivationError> {
    let staged = read_file(&stage.join(SCHEMA_MANIFEST), SETTINGS_LIMIT)?;
    match (staged, schemas) {
        (None, None) => Ok(()),
        (Some(manifest), Some(schemas)) => {
            schemas
                .require_representable()
                .and_then(|()| schemas.verify_unchanged())
                .map_err(|_| PresetActivationError::SnapshotConflict)?;
            let expected = serde_json::to_vec_pretty(schemas)
                .map_err(|_| PresetActivationError::SnapshotConflict)?;
            if manifest == expected {
                Ok(())
            } else {
                Err(PresetActivationError::SnapshotConflict)
            }
        }
        _ => Err(PresetActivationError::SnapshotConflict),
    }
}

struct VerifiedStagedCatalog {
    incoming: Vec<Vec<u8>>,
    previous: Vec<Option<Vec<u8>>>,
    plan: PythonPresetStage,
}

fn verified_staged_catalog(
    review: &Path,
    active: &Path,
) -> Result<VerifiedStagedCatalog, PresetActivationError> {
    let mut new = Vec::with_capacity(2);
    let mut old = Vec::with_capacity(2);
    for i in 0..2 {
        let incoming = read_file(&review.join(NAMES[i]), MAX_BYTES[i])?
            .ok_or(PresetActivationError::SnapshotConflict)?;
        let previous = read_file(&active.join(NAMES[i]), MAX_BYTES[i])?;
        let expected = read_file(&review.join(SOURCES[i]), MAX_BYTES[i])?;
        if previous != expected {
            return Err(PresetActivationError::SnapshotConflict);
        }
        new.push(incoming);
        old.push(previous);
    }
    let python_presets = read_file(&review.join("python-source-api-presets.json"), MAX_BYTES[0])?
        .ok_or(PresetActivationError::SnapshotConflict)?;
    let python_templates = read_file(
        &review.join("python-source-api-templates.json"),
        MAX_BYTES[0],
    )?
    .ok_or(PresetActivationError::SnapshotConflict)?;
    let source_plan = PythonPresetStage::prepare(&python_presets, &python_templates)
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    let expected_plan = if old.iter().any(Option::is_some) {
        source_plan
            .merge_with_existing(old[0].as_deref(), old[1].as_deref())
            .map_err(|_| PresetActivationError::SnapshotConflict)?
    } else {
        source_plan
    };
    for (i, bytes) in new.iter().enumerate() {
        if expected_plan
            .file(NAMES[i])
            .map_err(|_| PresetActivationError::SnapshotConflict)?
            != bytes
        {
            return Err(PresetActivationError::SnapshotConflict);
        }
    }
    validate_pair(&new[0], &new[1])?;
    Ok(VerifiedStagedCatalog {
        incoming: new,
        previous: old,
        plan: expected_plan,
    })
}

fn verified_staged_settings(
    review: &Path,
    plan: &PythonPresetStage,
) -> Result<(Vec<u8>, u32), PresetActivationError> {
    let python_settings = read_file(&review.join("python-source-settings.json"), SETTINGS_LIMIT)?
        .ok_or(PresetActivationError::SnapshotConflict)?;
    let reviewed = read_file(
        &review.join("python-preset-preferences-review.json"),
        SETTINGS_LIMIT,
    )?
    .ok_or(PresetActivationError::SnapshotConflict)?;
    let expected_review = plan
        .preview_preferences(&python_settings)
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    let expected_bytes = serde_json::to_vec_pretty(&expected_review)
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    if reviewed != expected_bytes || !expected_review.selection_explicit {
        return Err(PresetActivationError::SnapshotConflict);
    }
    let selected = expected_review
        .selected_user_id
        .ok_or(PresetActivationError::SnapshotConflict)?;
    Ok((python_settings, selected))
}

impl PresetActivation {
    /// Acquire an exclusive lease for the full lifetime of a persistent catalog.
    /// Holding the lease over catalog.open() and its subsequent writes ensures
    /// an offline activator cannot run concurrently with a cooperating Core.
    pub fn runtime_lease(active: &Path) -> Result<PresetStorageLease, PresetActivationError> {
        check_dir(active)?;
        let file = lock_storage(active)?;
        Self::ensure_ready(active)?;
        Ok(PresetStorageLease { _file: file })
    }

    /// Call at the application composition root BEFORE opening either preset file.
    pub fn ensure_ready(active: &Path) -> Result<(), PresetActivationError> {
        match fs::symlink_metadata(active.join(JOURNAL)) {
            Ok(_) => Err(PresetActivationError::RecoveryRequired),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(PresetActivationError::Io(error)),
        }
    }

    /// Must only be called by an operator with both applications stopped.
    /// Never modifies the source review package, and never runs during startup.
    pub fn apply(review: &Path, active: &Path) -> Result<(), PresetActivationError> {
        Self::apply_inner(review, active, None, SettingsActivationMode::PresetsOnly)
    }

    /// Activate only a staged snapshot whose Python schema inventory still
    /// equals the explicitly inspected source directory (including absence).
    pub fn apply_with_schemas(
        review: &Path,
        active: &Path,
        schemas: &PythonSchemaDirectoryReview,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner_bound(
            review,
            active,
            None,
            SettingsActivationMode::PresetsOnly,
            Some(schemas),
        )
    }

    /// Activate the reviewed Python user selection in the same recoverable
    /// transaction as presets and credentials. A valid existing settings.json
    /// is required; no default profile is synthesized.
    /// This operation is only for an explicitly stopped app.
    pub fn apply_with_preferences(
        review: &Path,
        active: &Path,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner(review, active, None, SettingsActivationMode::WithSelection)
    }

    /// Three-file activation with exact Python schema-source attestation.
    pub fn apply_with_preferences_and_schemas(
        review: &Path,
        active: &Path,
        schemas: &PythonSchemaDirectoryReview,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner_bound(
            review,
            active,
            None,
            SettingsActivationMode::WithSelection,
            Some(schemas),
        )
    }

    /// Import supported Python settings alongside presets, credentials and the
    /// explicitly reviewed Python user-preset selection. This legacy entry
    /// point only permits Reject: SkipAfterReview fails closed because a
    /// boolean cannot attest the skipped names or source and target digests.
    /// Use apply_with_reviewed_settings for explicitly approved omissions.
    /// Only valid for an explicitly stopped Rust and Python application.
    pub fn apply_with_imported_settings(
        review: &Path,
        active: &Path,
        unmapped: PythonUnmappedPolicy,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner(
            review,
            active,
            None,
            SettingsActivationMode::ImportSupported(unmapped),
        )
    }

    /// Import supported settings with exact Python-schema-source attestation.
    pub fn apply_with_imported_settings_and_schemas(
        review: &Path,
        active: &Path,
        unmapped: PythonUnmappedPolicy,
        schemas: &PythonSchemaDirectoryReview,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner_bound(
            review,
            active,
            None,
            SettingsActivationMode::ImportSupported(unmapped),
            Some(schemas),
        )
    }

    /// Read-only review of the exact staged Python bytes and the current Rust profile.
    /// No journal or active settings data is modified by the preview.
    pub fn review_imported_settings(
        review: &Path,
        active: &Path,
    ) -> Result<PythonSettingsImportReview, PresetActivationError> {
        Self::review_imported_settings_bound(review, active, None)
    }

    /// Read-only settings approval also bound to the original Python schemas.
    pub fn review_imported_settings_with_schemas(
        review: &Path,
        active: &Path,
        schemas: &PythonSchemaDirectoryReview,
    ) -> Result<PythonSettingsImportReview, PresetActivationError> {
        Self::review_imported_settings_bound(review, active, Some(schemas))
    }

    fn review_imported_settings_bound(
        review: &Path,
        active: &Path,
        schemas: Option<&PythonSchemaDirectoryReview>,
    ) -> Result<PythonSettingsImportReview, PresetActivationError> {
        check_dir(review)?;
        check_dir(active)?;
        let _lock = lock_storage(active)?;
        let _settings_lock =
            crate::portable::file_publication::writer_lock(&active.join("settings.json"))
                .map_err(|_| PresetActivationError::StorageBusy)?;
        Self::ensure_ready(active)?;
        if fs::canonicalize(review)? == fs::canonicalize(active)? {
            return Err(PresetActivationError::UnsafePath);
        }
        verify_staged_schemas(review, schemas)?;
        let VerifiedStagedCatalog { plan, .. } = verified_staged_catalog(review, active)?;
        let (source, _) = verified_staged_settings(review, &plan)?;
        let current = read_file(&active.join("settings.json"), SETTINGS_LIMIT)?
            .ok_or(PresetActivationError::SnapshotConflict)?;
        let baseline = SettingsTransfer::decode_store(&current)
            .map_err(|_| PresetActivationError::SnapshotConflict)?
            .into_stored();
        let (_, review) = imported_settings_preview(&source, &baseline, &current)?;
        Ok(review)
    }

    /// Exact source and target digests plus an exact list of skipped key names
    /// authorizes selective loss. A stale receipt is rejected before journaling.
    pub fn apply_with_reviewed_settings(
        review: &Path,
        active: &Path,
        approved: &PythonSettingsImportReview,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner(
            review,
            active,
            None,
            SettingsActivationMode::ImportReviewed(approved),
        )
    }

    /// Exact staged inventory, current source directory, preset/credentials and
    /// settings receipts must all match before any target file is installed.
    pub fn apply_with_reviewed_settings_and_schemas(
        review: &Path,
        active: &Path,
        approved: &PythonSettingsImportReview,
        schemas: &PythonSchemaDirectoryReview,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner_bound(
            review,
            active,
            None,
            SettingsActivationMode::ImportReviewed(approved),
            Some(schemas),
        )
    }

    fn apply_inner(
        review: &Path,
        active: &Path,
        fail_after_install: Option<usize>,
        mode: SettingsActivationMode,
    ) -> Result<(), PresetActivationError> {
        Self::apply_inner_bound(review, active, fail_after_install, mode, None)
    }

    fn apply_inner_bound(
        review: &Path,
        active: &Path,
        fail_after_install: Option<usize>,
        mode: SettingsActivationMode,
        schemas: Option<&PythonSchemaDirectoryReview>,
    ) -> Result<(), PresetActivationError> {
        let with_settings = !matches!(mode, SettingsActivationMode::PresetsOnly);
        check_dir(review)?;
        check_dir(active)?;
        let _lock = lock_storage(active)?;
        // Prevent cooperating settings CLI writers from racing the third
        // document while the preset lease protects the catalog pair.
        let _settings_lock = if with_settings {
            Some(
                crate::portable::file_publication::writer_lock(&active.join("settings.json"))
                    .map_err(|_| PresetActivationError::StorageBusy)?,
            )
        } else {
            None
        };
        Self::ensure_ready(active)?;
        if fs::canonicalize(review)? == fs::canonicalize(active)? {
            return Err(PresetActivationError::UnsafePath);
        }
        verify_staged_schemas(review, schemas)?;
        let VerifiedStagedCatalog {
            incoming: mut new,
            previous: mut old,
            plan: expected_plan,
        } = verified_staged_catalog(review, active)?;
        if with_settings {
            let (python_settings, selected) = verified_staged_settings(review, &expected_plan)?;
            let settings_original = read_file(&active.join("settings.json"), SETTINGS_LIMIT)?
                .ok_or(PresetActivationError::SnapshotConflict)?;
            let baseline = SettingsTransfer::decode_store(&settings_original)
                .map_err(|_| PresetActivationError::SnapshotConflict)?
                .into_stored();
            let mut prompt_sets = Default::default();
            let mut stored = match mode {
                SettingsActivationMode::ImportSupported(PythonUnmappedPolicy::SkipAfterReview) => {
                    // A boolean approval cannot attest which exact keys or source
                    // bytes were inspected. Use apply_with_reviewed_settings.
                    return Err(PresetActivationError::SnapshotConflict);
                }
                SettingsActivationMode::ImportSupported(PythonUnmappedPolicy::Reject) => {
                    let (preview, expected) =
                        imported_settings_preview(&python_settings, &baseline, &settings_original)?;
                    if !expected.skipped_keys.is_empty() {
                        return Err(PresetActivationError::SnapshotConflict);
                    }
                    prompt_sets = preview.prompt_sets;
                    preview.transfer.into_stored()
                }
                SettingsActivationMode::ImportReviewed(approved) => {
                    let (preview, expected) =
                        imported_settings_preview(&python_settings, &baseline, &settings_original)?;
                    if expected != *approved {
                        return Err(PresetActivationError::SnapshotConflict);
                    }
                    prompt_sets = preview.prompt_sets;
                    preview.transfer.into_stored()
                }
                SettingsActivationMode::PresetsOnly | SettingsActivationMode::WithSelection => {
                    baseline
                }
            };
            stored.revision = stored
                .revision
                .checked_add(1)
                .ok_or(PresetActivationError::SnapshotConflict)?;
            new[0] = select_imported_preset(&new[0], PresetId(selected), prompt_sets)?;
            let encoded = SettingsTransfer::new(stored)
                .and_then(|value| value.encode_store())
                .map_err(|_| PresetActivationError::SnapshotConflict)?;
            if encoded.len() > SETTINGS_LIMIT {
                return Err(PresetActivationError::SnapshotConflict);
            }
            old.push(Some(settings_original));
            new.push(encoded);
        }
        validate_pair(&new[0], &new[1])?;
        if let Some(previous) = &old[0] {
            let credentials = old[1].as_deref().unwrap_or(b"{}");
            validate_pair(previous, credentials)?;
        } else if old[1].is_some() {
            parse_credentials(old[1].as_deref())
                .map_err(|_| PresetActivationError::SnapshotConflict)?;
        }
        // The last source scan is inside both cooperating Rust locks and
        // immediately before the first journal write.
        verify_staged_schemas(review, schemas)?;
        Self::publish_files(active, &old, &new, space::require, |index| {
            if fail_after_install == Some(index) {
                return Err(PresetActivationError::SnapshotConflict);
            }
            Ok(())
        })
    }

    fn publish_files(
        active: &Path,
        old: &[Option<Vec<u8>>],
        new: &[Vec<u8>],
        preflight: impl FnOnce(&Path, u64) -> io::Result<()>,
        mut after_install: impl FnMut(usize) -> Result<(), PresetActivationError>,
    ) -> Result<(), PresetActivationError> {
        let with_settings = new.len() == FULL_NAMES.len();
        let names = target_names(with_settings);
        if old.len() != names.len() || new.len() != names.len() {
            return Err(PresetActivationError::SnapshotConflict);
        }
        // Keep immutable evidence plus ready-to-rename copies in both directions.
        // Replaced targets stay on this volume until the journal is retired.
        let payload = space::total(
            new.iter()
                .chain(old.iter().flatten())
                .map(|bytes| bytes.len() as u64),
        )?;
        preflight(active, space::total([payload, payload])?)?;
        let journal = active.join(JOURNAL);
        create_private_dir(&journal)?;
        let prepared = (|| -> Result<(), PresetActivationError> {
            for (i, bytes) in new.iter().enumerate() {
                write_private(&journal.join(format!("new-{i}")), bytes)?;
                write_private(&journal.join(format!("install-{i}")), bytes)?;
                if let Some(old_bytes) = &old[i] {
                    write_private(&journal.join(format!("old-{i}")), old_bytes)?;
                    write_private(&journal.join(format!("restore-{i}")), old_bytes)?;
                    write_private(&journal.join(format!("present-{i}")), b"")?;
                }
            }
            sync_dir(&journal)?;
            if with_settings {
                write_private(&journal.join(SETTINGS_MARKER), b"")?;
                sync_dir(&journal)?;
            }
            write_private(&journal.join("prepared"), b"")?;
            sync_dir(&journal)?;
            sync_dir(active)?;
            Ok(())
        })();
        if let Err(error) = prepared {
            // No active file was touched before the durable `prepared` marker.
            return Err(match Self::recover_locked(active) {
                Ok(_) => error,
                Err(_) => PresetActivationError::RecoveryRequired,
            });
        }
        crash_test_checkpoint("prepared");
        let result = (|| -> Result<(), PresetActivationError> {
            // Refuse stale snapshots before the first mutation. This is not a
            // replacement for ensuring the application has been shut down.
            for (i, previous) in old.iter().enumerate() {
                if read_file(&active.join(names[i]), target_limit(i))? != *previous {
                    return Err(PresetActivationError::SnapshotConflict);
                }
            }
            for (i, name) in names.iter().enumerate() {
                install_staged(
                    &journal,
                    active,
                    name,
                    old[i].as_deref(),
                    &journal.join(format!("install-{i}")),
                )?;
                crash_test_checkpoint(match i {
                    0 => "installed-0",
                    1 => "installed-1",
                    _ => "installed-2",
                });
                after_install(i)?;
            }
            for (i, name) in names.iter().enumerate() {
                if read_file(&active.join(name), target_limit(i))?.as_ref() != Some(&new[i]) {
                    return Err(PresetActivationError::SnapshotConflict);
                }
            }
            sync_dir(active)?;
            write_private(&journal.join("committed"), b"")?;
            sync_dir(&journal)?;
            crash_test_checkpoint("committed");
            Ok(())
        })();
        if let Err(error) = result {
            return Err(match Self::recover_locked(active) {
                Ok(PresetRecovery::Committed) => PresetActivationError::CommittedNeedsCleanup,
                Ok(_) => error,
                Err(_) => PresetActivationError::RecoveryRequired,
            });
        }
        // The transaction is committed and durable; cleanup failure is not a rollback.
        finish_journal(active, &journal).map_err(|_| PresetActivationError::CommittedNeedsCleanup)
    }

    /// Explicit stopped-process recovery. A prepared but uncommitted transaction
    /// is rolled back; a committed transaction is left installed.
    pub fn recover(active: &Path) -> Result<PresetRecovery, PresetActivationError> {
        check_dir(active)?;
        let _lock = lock_storage(active)?;
        // Obtain the settings-writer lock whenever recovery could touch the
        // third document. Read is guarded by the already-held preset lease.
        let is_full = read_file(&active.join(JOURNAL).join(SETTINGS_MARKER), 0)?.is_some();
        let _settings_lock = if is_full {
            Some(
                crate::portable::file_publication::writer_lock(&active.join("settings.json"))
                    .map_err(|_| PresetActivationError::StorageBusy)?,
            )
        } else {
            None
        };
        Self::recover_locked(active)
    }

    fn recover_locked(active: &Path) -> Result<PresetRecovery, PresetActivationError> {
        Self::recover_with_space(active, space::require)
    }

    fn recover_with_space(
        active: &Path,
        preflight: impl FnOnce(&Path, u64) -> io::Result<()>,
    ) -> Result<PresetRecovery, PresetActivationError> {
        let journal = active.join(JOURNAL);
        match fs::symlink_metadata(&journal) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(PresetRecovery::NoJournal);
            }
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => return Err(PresetActivationError::UnsafePath),
        }
        let with_settings = read_file(&journal.join(SETTINGS_MARKER), 0)?.is_some();
        let names = target_names(with_settings);
        let committed = read_file(&journal.join("committed"), 0)?.is_some();
        let prepared = read_file(&journal.join("prepared"), 0)?.is_some();
        if prepared && !with_settings {
            for name in ["new-2", "old-2", "present-2", "restore-2", "install-2"] {
                if read_file(&journal.join(name), SETTINGS_LIMIT)?.is_some() {
                    return Err(PresetActivationError::RecoveryRequired);
                }
            }
        }
        if committed {
            if !prepared {
                return Err(PresetActivationError::RecoveryRequired);
            }
            for (i, name) in names.iter().enumerate() {
                let new = read_file(&journal.join(format!("new-{i}")), target_limit(i))?
                    .ok_or(PresetActivationError::RecoveryRequired)?;
                if read_file(&active.join(name), target_limit(i))?.as_deref()
                    != Some(new.as_slice())
                {
                    return Err(PresetActivationError::RecoveryRequired);
                }
            }
        } else if prepared {
            let mut restore = Vec::with_capacity(names.len());
            let mut missing = Vec::new();
            for (i, name) in names.iter().enumerate() {
                let limit = target_limit(i);
                let snapshot = read_file(&journal.join(format!("old-{i}")), limit)?;
                let present = read_file(&journal.join(format!("present-{i}")), 0)?.is_some();
                let staged = journal.join(format!("restore-{i}"));
                if snapshot.is_some() != present
                    || (!present && read_file(&staged, limit)?.is_some())
                {
                    return Err(PresetActivationError::RecoveryRequired);
                }
                let next = read_file(&journal.join(format!("new-{i}")), limit)?
                    .ok_or(PresetActivationError::RecoveryRequired)?;
                let current = read_file(&active.join(name), limit)?;
                if current == snapshot {
                    continue;
                }
                if let Some(current) = current.as_deref()
                    && current != next
                {
                    // An external writer changed the file after the crash.
                    // Refuse recovery rather than overwriting unrelated data.
                    return Err(PresetActivationError::SnapshotConflict);
                }
                if let Some(bytes) = snapshot {
                    match read_file(&staged, limit)? {
                        Some(copy) if copy != bytes => {
                            return Err(PresetActivationError::RecoveryRequired);
                        }
                        Some(_) => {}
                        None => missing.push((staged.clone(), bytes)),
                    }
                    restore.push((i, *name, current, Some(staged)));
                } else {
                    restore.push((i, *name, current, None));
                }
            }
            // Older journals have only the evidence copies. Stage all missing
            // payloads before moving even the first active file.
            if !missing.is_empty() {
                preflight(
                    &journal,
                    space::total(missing.iter().map(|(_, bytes)| bytes.len() as u64))?,
                )?;
                for (staged, bytes) in missing {
                    let temp =
                        journal.join(format!("restore-temp-{}", uuid::Uuid::new_v4().simple()));
                    write_private(&temp, &bytes)?;
                    super::directory::rename_new(&temp, &staged)?;
                }
                sync_dir(&journal)?;
            }
            for (i, name, current, previous) in restore {
                match previous.as_deref() {
                    Some(staged) => {
                        install_staged(&journal, active, name, current.as_deref(), staged)?
                    }
                    None => remove_target(&journal, active, name, current.as_deref())?,
                }
                if i == 0 {
                    crash_test_checkpoint("recovered-0");
                }
            }
            sync_dir(active)?;
        }
        let kind = if committed {
            PresetRecovery::Committed
        } else if prepared {
            PresetRecovery::RolledBack
        } else {
            PresetRecovery::DiscardedUnprepared
        };
        finish_journal(active, &journal)?;
        Ok(kind)
    }
}

fn select_imported_preset(
    bytes: &[u8],
    id: PresetId,
    prompt_sets: std::collections::BTreeMap<crate::identity::CharacterId, Option<String>>,
) -> Result<Vec<u8>, PresetActivationError> {
    let mut catalog: StoredPresets =
        serde_json::from_slice(bytes).map_err(|_| PresetActivationError::SnapshotConflict)?;
    catalog.assignments.active = Some(id);
    for (character, name) in prompt_sets {
        if let Some(name) = name {
            catalog.assignments.prompt_sets.insert(character, name);
        } else {
            catalog.assignments.prompt_sets.remove(&character);
        }
    }
    catalog
        .validate_for_activation()
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    serde_json::to_vec_pretty(&catalog).map_err(|_| PresetActivationError::SnapshotConflict)
}

fn validate_pair(catalog: &[u8], credentials: &[u8]) -> Result<(), PresetActivationError> {
    let parsed: StoredPresets = serde_json::from_value(
        parse_unique_json(catalog).map_err(|_| PresetActivationError::SnapshotConflict)?,
    )
    .map_err(|_| PresetActivationError::SnapshotConflict)?;
    parsed
        .validate_for_activation()
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    let secrets = parse_credentials(Some(credentials))
        .map_err(|_| PresetActivationError::SnapshotConflict)?;
    if parsed
        .local_credentials()
        .iter()
        .any(|name| !secrets.contains_key(*name))
    {
        return Err(PresetActivationError::SnapshotConflict);
    }
    Ok(())
}

fn lock_storage(active: &Path) -> Result<PresetStorageLock, PresetActivationError> {
    let path = active.join(STORAGE_LOCK);
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // The persistent file is deliberately never unlinked: replacing a lock
    // inode would allow independent processes to hold unrelated locks.
    let file = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            options.open(&path)?
        }
        Ok(_) => return Err(PresetActivationError::UnsafePath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match options.create_new(true).open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    options.create_new(false);
                    options.open(&path)?
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    };
    let named = fs::symlink_metadata(&path)?;
    if !named.is_file() || named.file_type().is_symlink() || !file.metadata()?.is_file() {
        return Err(PresetActivationError::UnsafePath);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        if opened.dev() != named.dev() || opened.ino() != named.ino() {
            return Err(PresetActivationError::UnsafePath);
        }
    }
    match file.try_lock() {
        Ok(()) => Ok(PresetStorageLock { file }),
        Err(std::fs::TryLockError::WouldBlock) => Err(PresetActivationError::StorageBusy),
        Err(std::fs::TryLockError::Error(error)) => Err(PresetActivationError::Io(error)),
    }
}

fn check_dir(path: &Path) -> Result<(), PresetActivationError> {
    if !path.is_absolute() {
        return Err(PresetActivationError::UnsafePath);
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| PresetActivationError::UnsafePath)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(PresetActivationError::UnsafePath);
    }
    Ok(())
}

fn read_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, PresetActivationError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(PresetActivationError::UnsafePath);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        _ => {}
    }
    if fs::metadata(path)?.len() > limit as u64 {
        return Err(PresetActivationError::SnapshotConflict);
    }
    let bytes = fs::read(path)?;
    if bytes.len() > limit {
        return Err(PresetActivationError::SnapshotConflict);
    }
    Ok(Some(bytes))
}

fn install_staged(
    journal: &Path,
    active: &Path,
    name: &str,
    expected: Option<&[u8]>,
    staged: &Path,
) -> Result<(), PresetActivationError> {
    remove_target(journal, active, name, expected)?;
    super::directory::rename_new(staged, &active.join(name))?;
    Ok(())
}

fn remove_target(
    journal: &Path,
    active: &Path,
    name: &str,
    expected: Option<&[u8]>,
) -> Result<(), PresetActivationError> {
    let target = active.join(name);
    let limit = match name {
        "presets.json" => MAX_BYTES[0],
        "preset-credentials.json" => MAX_BYTES[1],
        "settings.json" => SETTINGS_LIMIT,
        _ => return Err(PresetActivationError::UnsafePath),
    };
    if read_file(&target, limit)?.as_deref() != expected {
        return Err(PresetActivationError::SnapshotConflict);
    }
    if expected.is_some() {
        fs::rename(
            target,
            journal.join(format!("discard-{}", uuid::Uuid::new_v4().simple())),
        )?;
        #[cfg(test)]
        crash_test_checkpoint(&format!("removed-{name}"));
    }
    Ok(())
}

fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(path)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn finish_journal(active: &Path, journal: &Path) -> Result<(), PresetActivationError> {
    let finished = active.join(format!(
        ".preset-activation-finished-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::rename(journal, &finished)?;
    sync_dir(active)?;
    fs::remove_dir_all(&finished)?;
    sync_dir(active)?;
    Ok(())
}

// Crash points are compiled into unit tests only. Production builds have no
// environment-controlled termination path.
#[cfg(test)]
fn crash_test_checkpoint(point: &str) {
    if std::env::var("NEUROMITA_PRESET_TEST_ABORT_AT").as_deref() == Ok(point) {
        if let Some(path) = std::env::var_os("NEUROMITA_PRESET_TEST_ABORT_PROOF") {
            fs::write(path, point.as_bytes()).expect("record crash checkpoint before abort");
        }
        std::process::abort();
    }
}

#[cfg(not(test))]
#[inline(always)]
fn crash_test_checkpoint(_: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::preset_transfer::fixtures::{Root, fixture_input};

    #[test]
    fn runtime_lease_excludes_second_core_and_offline_operators() {
        let root = Root::new();
        let first = PresetActivation::runtime_lease(root.path()).unwrap();
        assert!(matches!(
            PresetActivation::runtime_lease(root.path()),
            Err(PresetActivationError::StorageBusy)
        ));
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::StorageBusy)
        ));
        assert_eq!(
            fs::metadata(root.path().join(STORAGE_LOCK)).unwrap().len(),
            0
        );
        drop(first);
        let second = PresetActivation::runtime_lease(root.path()).unwrap();
        drop(second);
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::NoJournal
        );
        assert!(root.path().join(STORAGE_LOCK).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn releasing_a_lease_unlocks_an_inherited_file_description() {
        let root = Root::new();
        let first = lock_storage(root.path()).unwrap();
        let inherited = first.file.try_clone().unwrap();
        drop(first);
        let second = lock_storage(root.path()).unwrap();
        drop(second);
        drop(inherited);
    }

    #[test]
    fn exclusive_operator_lease_rejects_core_start_and_other_recovery() {
        let root = Root::new();
        let exclusive = lock_storage(root.path()).unwrap();
        assert!(matches!(
            PresetActivation::runtime_lease(root.path()),
            Err(PresetActivationError::StorageBusy)
        ));
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::StorageBusy)
        ));
        drop(exclusive);
        let lease = PresetActivation::runtime_lease(root.path()).unwrap();
        drop(lease);
    }

    fn child_test_name(name: &str) -> String {
        let (_, module) = module_path!().split_once("::").unwrap();
        format!("{module}::{name}")
    }

    #[test]
    fn lock_is_cross_process_not_just_an_in_process_mutex() {
        let root = Root::new();
        let exclusive = lock_storage(root.path()).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(child_test_name("preset_lease_child_fixture"))
            .arg("--nocapture")
            .env("NEUROMITA_PRESET_LOCK_TEST_ROOT", root.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            fs::read(root.path().join(".test-lease-child.proof")).unwrap(),
            b"blocked"
        );
        drop(exclusive);
    }

    #[test]
    fn preset_lease_child_fixture() {
        if let Some(root) = std::env::var_os("NEUROMITA_PRESET_LOCK_TEST_ROOT") {
            assert!(matches!(
                PresetActivation::runtime_lease(Path::new(&root)),
                Err(PresetActivationError::StorageBusy)
            ));
            fs::write(Path::new(&root).join(".test-lease-child.proof"), b"blocked").unwrap();
        }
    }

    #[test]
    fn runtime_lease_enforces_pending_journal_guard_and_recovery_still_works() {
        let root = Root::new();
        create_private_dir(&root.path().join(JOURNAL)).unwrap();
        assert!(matches!(
            PresetActivation::runtime_lease(root.path()),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::DiscardedUnprepared
        );
        let lease = PresetActivation::runtime_lease(root.path()).unwrap();
        drop(lease);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_lock_file_is_rejected_without_following_target() {
        use std::os::unix::fs::symlink;
        let root = Root::new();
        let external = root.path().join("untouched");
        write_private(&external, b"unrelated").unwrap();
        symlink(&external, root.path().join(STORAGE_LOCK)).unwrap();
        assert!(matches!(
            PresetActivation::runtime_lease(root.path()),
            Err(PresetActivationError::UnsafePath)
        ));
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::UnsafePath)
        ));
        assert_eq!(fs::read(external).unwrap(), b"unrelated");
    }

    #[test]
    fn incomplete_prepared_journal_is_discarded_without_touching_targets() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        write_private(&journal.join("new-0"), b"private").unwrap();
        assert!(matches!(
            PresetActivation::ensure_ready(root.path()),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::DiscardedUnprepared
        );
        assert!(!journal.exists());
    }

    #[test]
    fn interruption_between_two_file_installs_restores_exact_old_bytes() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        let old = [b"old-records".as_slice(), b"old-keys".as_slice()];
        let next = [b"new-records".as_slice(), b"new-keys".as_slice()];
        for (i, name) in NAMES.iter().enumerate() {
            write_private(&root.path().join(name), old[i]).unwrap();
            write_private(&journal.join(format!("old-{i}")), old[i]).unwrap();
            write_private(&journal.join(format!("present-{i}")), b"").unwrap();
            write_private(&journal.join(format!("new-{i}")), next[i]).unwrap();
        }
        write_private(&journal.join("prepared"), b"").unwrap();
        let staged = journal.join("install-0");
        write_private(&staged, next[0]).unwrap();
        install_staged(&journal, root.path(), NAMES[0], Some(old[0]), &staged).unwrap();
        assert_eq!(fs::read(root.path().join(NAMES[0])).unwrap(), next[0]);
        assert!(matches!(
            PresetActivation::ensure_ready(root.path()),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::RolledBack
        );
        for (i, name) in NAMES.iter().enumerate() {
            assert_eq!(fs::read(root.path().join(name)).unwrap(), old[i]);
        }
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::NoJournal
        );
    }

    #[test]
    fn committed_transaction_is_never_rolled_back_and_can_be_cleaned() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for (i, name) in NAMES.iter().enumerate() {
            let bytes = format!("new-{i}");
            write_private(&root.path().join(name), bytes.as_bytes()).unwrap();
            write_private(&journal.join(format!("new-{i}")), bytes.as_bytes()).unwrap();
        }
        write_private(&journal.join("prepared"), b"").unwrap();
        write_private(&journal.join("committed"), b"").unwrap();
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::Committed
        );
        assert_eq!(fs::read(root.path().join(NAMES[0])).unwrap(), b"new-0");
        assert!(!journal.exists());
    }

    #[test]
    fn failed_first_install_rolls_back_and_retry_can_commit() {
        let root = Root::new();
        let active = root.path().join("UserData");
        fs::create_dir(&active).unwrap();
        let review = root.path().join("review");
        let templates = serde_json::json!({"templates":{"3":{"name":"Google","protocol_id":"google_gemini_default","url":"","default_model":"gemini-2.5-flash"}}});
        let presets = serde_json::json!({"presets":{"18":{
            "id":18,"name":"Offline test","base":3,"protocol_id":"","protocol_overrides":{},
            "url":"","default_model":"gemini-2.5-flash","key":"fixture-token",
            "model_settings":{"values":{"temperature":1.0,"max_tokens":3000,"thinking_level":"minimal"},
            "enabled":["max_tokens","thinking_level"]}
        }}});
        let prepared = PythonPresetStage::prepare(
            &serde_json::to_vec(&presets).unwrap(),
            &serde_json::to_vec(&templates).unwrap(),
        )
        .unwrap();
        prepared.stage_new_directory(&review).unwrap();
        assert!(matches!(
            PresetActivation::apply_inner(
                &review,
                &active,
                Some(0),
                SettingsActivationMode::PresetsOnly
            ),
            Err(PresetActivationError::SnapshotConflict)
        ));
        assert!(!active.join(NAMES[0]).exists());
        assert!(!active.join(NAMES[1]).exists());
        assert!(!active.join(JOURNAL).exists());
        PresetActivation::apply(&review, &active).unwrap();
        assert_eq!(
            fs::read(active.join(NAMES[0])).unwrap(),
            fs::read(review.join(NAMES[0])).unwrap()
        );
        assert_eq!(
            fs::read(active.join(NAMES[1])).unwrap(),
            fs::read(review.join(NAMES[1])).unwrap()
        );
    }

    #[test]
    fn missing_old_backup_is_never_interpreted_as_original_absence() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for i in 0..2 {
            write_private(&journal.join(format!("new-{i}")), b"replacement").unwrap();
        }
        write_private(&journal.join("present-0"), b"").unwrap();
        write_private(&journal.join("prepared"), b"").unwrap();
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert!(journal.exists());
    }

    #[test]
    fn a_committed_but_mismatched_snapshot_requires_operator_repair() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        write_private(&journal.join("committed"), b"").unwrap();
        write_private(&journal.join("new-0"), b"expected").unwrap();
        write_private(&journal.join("new-1"), b"secret").unwrap();
        write_private(&root.path().join(NAMES[0]), b"mismatch").unwrap();
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert!(journal.exists());
    }

    #[cfg(any(unix, windows))]
    fn crash_fixture(
        root: &Root,
    ) -> (
        std::path::PathBuf,
        std::path::PathBuf,
        [Vec<u8>; 2],
        [Vec<u8>; 2],
    ) {
        let active = root.path().join("UserData");
        fs::create_dir(&active).unwrap();
        let (old_presets, old_templates) = fixture_input(7);
        let old_stage = PythonPresetStage::prepare(&old_presets, &old_templates).unwrap();
        let old = [
            old_stage.file(NAMES[0]).unwrap().to_vec(),
            old_stage.file(NAMES[1]).unwrap().to_vec(),
        ];
        for (name, bytes) in NAMES.iter().zip(old.iter()) {
            write_private(&active.join(name), bytes).unwrap();
        }
        let (incoming, templates) = fixture_input(18);
        let next_stage = PythonPresetStage::prepare(&incoming, &templates)
            .unwrap()
            .merge_with_existing(Some(&old[0]), Some(&old[1]))
            .unwrap();
        let next = [
            next_stage.file(NAMES[0]).unwrap().to_vec(),
            next_stage.file(NAMES[1]).unwrap().to_vec(),
        ];
        let review = root.path().join("review с пробелами");
        next_stage.stage_new_directory(&review).unwrap();
        (review, active, old, next)
    }

    #[cfg(any(unix, windows))]
    fn three_file_crash_fixture(
        root: &Root,
    ) -> (
        std::path::PathBuf,
        std::path::PathBuf,
        [Vec<u8>; 3],
        [Vec<u8>; 3],
    ) {
        let (old_review, active, old_pair, _) = crash_fixture(root);
        let old_settings = SettingsTransfer::new(crate::settings::StoredSettings {
            revision: 6,
            settings: crate::settings::AppSettings::initial_profile(),
        })
        .unwrap()
        .encode_store()
        .unwrap();
        write_private(&active.join("settings.json"), &old_settings).unwrap();
        fs::remove_dir_all(old_review).unwrap();
        let (incoming, templates) = fixture_input(18);
        let plan = PythonPresetStage::prepare(&incoming, &templates)
            .unwrap()
            .merge_with_existing(Some(&old_pair[0]), Some(&old_pair[1]))
            .unwrap();
        let (plan, _) = plan
            .with_preferences(br#"{"LAST_API_PRESET_ID":18}"#)
            .unwrap();
        let review = root.path().join("three-files");
        plan.stage_new_directory(&review).unwrap();
        let mut updated = SettingsTransfer::decode_store(&old_settings)
            .unwrap()
            .into_stored();
        updated.revision += 1;

        let new_settings = SettingsTransfer::new(updated)
            .unwrap()
            .encode_store()
            .unwrap();
        let old = [old_pair[0].clone(), old_pair[1].clone(), old_settings];
        let next = [
            select_imported_preset(
                plan.file(NAMES[0]).unwrap(),
                PresetId(18),
                Default::default(),
            )
            .unwrap(),
            plan.file(NAMES[1]).unwrap().to_vec(),
            new_settings,
        ];
        (review, active, old, next)
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn activation_preflight_counts_evidence_and_both_directions_before_journaling() {
        let root = Root::new();
        let (_, active, old, next) = three_file_crash_fixture(&root);
        let required = old
            .iter()
            .chain(&next)
            .map(|v| v.len() as u64 * 2)
            .sum::<u64>();
        let previous = old.clone().map(Some);
        let result = PresetActivation::publish_files(
            &active,
            &previous,
            &next,
            |dir, bytes| {
                assert_eq!(dir, active);
                assert_eq!(bytes, required);
                assert!(!active.join(JOURNAL).exists());
                space::check(bytes, required - 1)
            },
            |_| panic!("unexpected installation"),
        );
        assert!(
            matches!(result, Err(PresetActivationError::Io(e)) if e.kind() == io::ErrorKind::StorageFull)
        );
        assert!(!active.join(JOURNAL).exists());
        for (name, original) in FULL_NAMES.iter().zip(old) {
            assert_eq!(fs::read(active.join(name)).unwrap(), original);
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn disk_full_after_each_install_restores_three_files_and_allows_retry() {
        let root = Root::new();
        let (review, active, old, next) = three_file_crash_fixture(&root);
        let previous = old.clone().map(Some);
        for interrupted in 0..FULL_NAMES.len() {
            let result = PresetActivation::publish_files(
                &active,
                &previous,
                &next,
                space::require,
                |index| {
                    if index == interrupted {
                        for (i, bytes) in old.iter().enumerate() {
                            assert_eq!(
                                fs::read(active.join(JOURNAL).join(format!("restore-{i}")))
                                    .unwrap(),
                                *bytes
                            );
                        }
                        return Err(io::Error::from(io::ErrorKind::StorageFull).into());
                    }
                    Ok(())
                },
            );
            assert!(
                matches!(result, Err(PresetActivationError::Io(e)) if e.kind() == io::ErrorKind::StorageFull)
            );
            for (name, bytes) in FULL_NAMES.iter().zip(&old) {
                assert_eq!(fs::read(active.join(name)).unwrap(), *bytes);
            }
            assert!(!active.join(JOURNAL).exists());
        }
        PresetActivation::apply_with_preferences(&review, &active).unwrap();
        for (name, bytes) in FULL_NAMES.iter().zip(next) {
            assert_eq!(fs::read(active.join(name)).unwrap(), bytes);
        }
    }

    #[test]
    fn prepared_recovery_uses_ready_copies_without_allocating_payloads() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for (i, name) in NAMES.iter().enumerate() {
            write_private(&root.path().join(name), b"new").unwrap();
            write_private(&journal.join(format!("old-{i}")), b"old").unwrap();
            write_private(&journal.join(format!("restore-{i}")), b"old").unwrap();
            write_private(&journal.join(format!("present-{i}")), b"").unwrap();
            write_private(&journal.join(format!("new-{i}")), b"new").unwrap();
        }
        write_private(&journal.join("prepared"), b"").unwrap();
        let recovered = PresetActivation::recover_with_space(root.path(), |_, _| {
            panic!("rollback should only move existing files")
        })
        .unwrap();
        assert_eq!(recovered, PresetRecovery::RolledBack);
        for name in NAMES {
            assert_eq!(fs::read(root.path().join(name)).unwrap(), b"old");
        }
        assert!(!journal.exists());
    }

    #[test]
    fn recovery_preflights_all_missing_copies_before_touching_either_target() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for (i, name) in NAMES.iter().enumerate() {
            write_private(&root.path().join(name), b"new").unwrap();
            write_private(&journal.join(format!("old-{i}")), b"previous").unwrap();
            write_private(&journal.join(format!("present-{i}")), b"").unwrap();
            write_private(&journal.join(format!("new-{i}")), b"new").unwrap();
        }
        write_private(&journal.join("prepared"), b"").unwrap();
        let recovery = PresetActivation::recover_with_space(root.path(), |dir, bytes| {
            assert_eq!(dir, journal);
            assert_eq!(bytes, 16);
            space::check(bytes, 15)
        });
        assert!(
            matches!(recovery, Err(PresetActivationError::Io(e)) if e.kind() == io::ErrorKind::StorageFull)
        );
        for (i, name) in NAMES.iter().enumerate() {
            assert_eq!(fs::read(root.path().join(name)).unwrap(), b"new");
            assert!(!journal.join(format!("restore-{i}")).exists());
        }
        assert_eq!(
            PresetActivation::recover(root.path()).unwrap(),
            PresetRecovery::RolledBack
        );
        for name in NAMES {
            assert_eq!(fs::read(root.path().join(name)).unwrap(), b"previous");
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn incomplete_publication_cannot_be_marked_committed() {
        let root = Root::new();
        let (_, active, old, next) = crash_fixture(&root);
        let previous = old.clone().map(Some);
        let result =
            PresetActivation::publish_files(&active, &previous, &next, space::require, |index| {
                if index == 1 {
                    fs::remove_file(active.join(NAMES[0]))?;
                }
                Ok(())
            });
        assert!(matches!(
            result,
            Err(PresetActivationError::SnapshotConflict)
        ));
        for (name, bytes) in NAMES.iter().zip(old) {
            assert_eq!(fs::read(active.join(name)).unwrap(), bytes);
        }
        assert!(!active.join(JOURNAL).exists());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn real_three_file_crashes_recover_every_boundary() {
        for marker in [
            "prepared",
            "removed-presets.json",
            "installed-0",
            "removed-preset-credentials.json",
            "installed-1",
            "removed-settings.json",
            "installed-2",
            "committed",
        ] {
            let root = Root::new();
            let (review, active, old, next) = three_file_crash_fixture(&root);
            abort_process_at(marker, &review, &active, true);
            assert!(matches!(
                PresetActivation::ensure_ready(&active),
                Err(PresetActivationError::RecoveryRequired)
            ));
            let recovered = PresetActivation::recover(&active).unwrap();
            let expected = if marker == "committed" {
                assert_eq!(recovered, PresetRecovery::Committed);
                &next
            } else {
                assert_eq!(recovered, PresetRecovery::RolledBack);
                &old
            };
            for (name, bytes) in FULL_NAMES.iter().zip(expected.iter()) {
                assert_eq!(
                    fs::read(active.join(name)).unwrap(),
                    *bytes,
                    "{marker} {name}"
                );
            }
            assert_eq!(
                PresetActivation::recover(&active).unwrap(),
                PresetRecovery::NoJournal
            );
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn interrupted_rollback_only_restores_the_missing_file_on_retry() {
        let root = Root::new();
        let (review, active, old, _) = three_file_crash_fixture(&root);
        abort_process_at("installed-1", &review, &active, true);
        abort_process_at("removed-preset-credentials.json", &review, &active, true);
        assert!(!active.join(FULL_NAMES[1]).exists());

        // The first file was already restored. The third was never installed.
        for i in [0, 2] {
            assert_eq!(fs::read(active.join(FULL_NAMES[i])).unwrap(), old[i]);
        }
        #[cfg(windows)]
        let _readers = [0, 2].map(|i| {
            use std::os::windows::fs::OpenOptionsExt;
            fs::File::options()
                .read(true)
                .share_mode(1)
                .open(active.join(FULL_NAMES[i]))
                .unwrap()
        });
        assert_eq!(
            PresetActivation::recover(&active).unwrap(),
            PresetRecovery::RolledBack
        );
        for (name, bytes) in FULL_NAMES.iter().zip(old.iter()) {
            assert_eq!(fs::read(active.join(name)).unwrap(), *bytes);
        }
        assert_eq!(
            PresetActivation::recover(&active).unwrap(),
            PresetRecovery::NoJournal
        );
    }

    #[test]
    fn three_file_recovery_refuses_foreign_settings_edit_without_touching_presets() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for (i, name) in FULL_NAMES.iter().enumerate() {
            let old = format!("old-{i}");
            let new = format!("new-{i}");
            write_private(&root.path().join(name), new.as_bytes()).unwrap();
            write_private(&journal.join(format!("old-{i}")), old.as_bytes()).unwrap();
            write_private(&journal.join(format!("new-{i}")), new.as_bytes()).unwrap();
            write_private(&journal.join(format!("present-{i}")), b"").unwrap();
        }
        write_private(&journal.join(SETTINGS_MARKER), b"").unwrap();
        write_private(&journal.join("prepared"), b"").unwrap();
        fs::write(root.path().join("settings.json"), b"foreign settings write").unwrap();
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::SnapshotConflict)
        ));
        assert_eq!(
            fs::read(root.path().join("presets.json")).unwrap(),
            b"new-0"
        );
        assert_eq!(
            fs::read(root.path().join("preset-credentials.json")).unwrap(),
            b"new-1"
        );
        assert_eq!(
            fs::read(root.path().join("settings.json")).unwrap(),
            b"foreign settings write"
        );
        assert!(journal.is_dir());
    }

    #[test]
    fn incomplete_three_file_journal_requires_manual_inspection() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for i in 0..2 {
            write_private(&journal.join(format!("old-{i}")), b"old").unwrap();
            write_private(&journal.join(format!("present-{i}")), b"").unwrap();
            write_private(&journal.join(format!("new-{i}")), b"new").unwrap();
        }
        write_private(&journal.join(SETTINGS_MARKER), b"").unwrap();
        write_private(&journal.join("prepared"), b"").unwrap();
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert!(journal.is_dir());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn abort_child_runner() {
        let Ok(marker) = std::env::var("NEUROMITA_PRESET_TEST_ABORT_AT") else {
            return;
        };
        let active = std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_ACTIVE").unwrap());
        if active.join(JOURNAL).is_dir() {
            PresetActivation::recover(&active).unwrap();
        } else {
            let review =
                std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_REVIEW").unwrap());
            if std::env::var_os("NEUROMITA_TEST_THREE_FILES").is_some() {
                PresetActivation::apply_with_preferences(&review, &active).unwrap();
            } else {
                PresetActivation::apply(&review, &active).unwrap();
            }
        }
        panic!("crash injection point {marker} was not reached");
    }

    #[cfg(any(unix, windows))]
    fn abort_process_at(marker: &str, review: &Path, active: &Path, with_settings: bool) {
        let proof = active.join(format!(".test-abort-{marker}.proof"));
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .arg("--exact")
            .arg(child_test_name("abort_child_runner"))
            .arg("--nocapture")
            .env("NEUROMITA_PRESET_TEST_ABORT_AT", marker)
            .env("NEUROMITA_PRESET_TEST_ABORT_PROOF", &proof)
            .env("NEUROMITA_TEST_REVIEW", review)
            .env("NEUROMITA_TEST_ACTIVE", active)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if with_settings {
            command.env("NEUROMITA_TEST_THREE_FILES", "1");
        }
        let status = command.status().unwrap();
        assert_eq!(
            fs::read(&proof).unwrap_or_default(),
            marker.as_bytes(),
            "{marker}: child did not reach the requested checkpoint"
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(6), "{marker}: {status}");
        }
        #[cfg(windows)]
        {
            assert!(!status.success(), "{marker}: child did not abort: {status}");
            assert_ne!(status.code(), Some(101), "{marker}: child panicked");
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn actual_subprocess_crashes_recover_both_files_at_every_commit_boundary() {
        for marker in ["prepared", "installed-0", "installed-1", "committed"] {
            let root = Root::new();
            let (review, active, old, next) = crash_fixture(&root);
            abort_process_at(marker, &review, &active, false);
            assert!(matches!(
                PresetActivation::ensure_ready(&active),
                Err(PresetActivationError::RecoveryRequired)
            ));
            let result = PresetActivation::recover(&active).unwrap();
            let expected = if marker == "committed" {
                assert_eq!(result, PresetRecovery::Committed);
                &next
            } else {
                assert_eq!(result, PresetRecovery::RolledBack);
                &old
            };
            for (name, bytes) in NAMES.iter().zip(expected.iter()) {
                assert_eq!(
                    fs::read(active.join(name)).unwrap(),
                    *bytes,
                    "{marker} {name}"
                );
            }
            assert_eq!(
                PresetActivation::recover(&active).unwrap(),
                PresetRecovery::NoJournal
            );
            PresetActivation::ensure_ready(&active).unwrap();
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn recovery_is_idempotent_after_a_second_real_process_crash() {
        let root = Root::new();
        let (review, active, old, _) = crash_fixture(&root);
        abort_process_at("installed-0", &review, &active, false);
        abort_process_at("recovered-0", &review, &active, false);
        assert!(matches!(
            PresetActivation::ensure_ready(&active),
            Err(PresetActivationError::RecoveryRequired)
        ));
        assert_eq!(
            PresetActivation::recover(&active).unwrap(),
            PresetRecovery::RolledBack
        );
        for (name, bytes) in NAMES.iter().zip(old.iter()) {
            assert_eq!(fs::read(active.join(name)).unwrap(), *bytes);
        }
        assert_eq!(
            PresetActivation::recover(&active).unwrap(),
            PresetRecovery::NoJournal
        );
    }

    #[test]
    fn recovery_refuses_external_mutation_before_replacing_either_file() {
        let root = Root::new();
        let journal = root.path().join(JOURNAL);
        create_private_dir(&journal).unwrap();
        for (i, name) in NAMES.iter().enumerate() {
            write_private(
                &journal.join(format!("old-{i}")),
                format!("old-{i}").as_bytes(),
            )
            .unwrap();
            write_private(
                &journal.join(format!("new-{i}")),
                format!("new-{i}").as_bytes(),
            )
            .unwrap();
            write_private(&journal.join(format!("present-{i}")), b"").unwrap();
            write_private(&root.path().join(name), format!("new-{i}").as_bytes()).unwrap();
        }
        write_private(&journal.join("prepared"), b"").unwrap();
        fs::write(root.path().join(NAMES[1]), b"outside writer data").unwrap();
        assert!(matches!(
            PresetActivation::recover(root.path()),
            Err(PresetActivationError::SnapshotConflict)
        ));
        assert_eq!(fs::read(root.path().join(NAMES[0])).unwrap(), b"new-0");
        assert_eq!(
            fs::read(root.path().join(NAMES[1])).unwrap(),
            b"outside writer data"
        );
        assert!(journal.exists());
    }
}

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};

use crate::portable::{
    PublicationDurability,
    file_publication::{atomic_replace, atomic_replace_report, writer_lock},
    space,
};

fn storage_error(error: std::io::Error) -> SettingsError {
    SettingsError::Storage(error.to_string())
}

use super::{
    AppSettings, PythonSettingsMigration, PythonSettingsPreview, SettingsError,
    SettingsImportFormat, SettingsInstanceLease, SettingsTransfer, SettingsTransferError,
};
use crate::portable::sha256_hex;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredSettings {
    pub revision: u64,
    pub settings: AppSettings,
}

pub trait SettingsRepository: Send + Sync + 'static {
    /// Validates the document before publishing settings; boundary normalization does not write it.
    fn migrate(&self) -> Result<(), SettingsError>;
    fn load(&self) -> Result<StoredSettings, SettingsError>;
    fn save(&self, settings: &StoredSettings) -> Result<(), SettingsError>;
    fn save_report(
        &self,
        settings: &StoredSettings,
    ) -> Result<PublicationDurability, SettingsError> {
        self.save(settings)?;
        Ok(PublicationDurability::PublishedDurabilityUnconfirmed(
            "settings repository does not report durability".into(),
        ))
    }
    fn lifecycle_root(&self) -> Option<&Path> {
        None
    }
    fn json_path_for_owned_lifecycle(&self) -> Option<&Path> {
        None
    }
}

pub struct MemorySettingsRepository {
    value: Mutex<Option<StoredSettings>>,
}
impl MemorySettingsRepository {
    pub fn new() -> Self {
        Self {
            value: Mutex::new(None),
        }
    }
}
impl Default for MemorySettingsRepository {
    fn default() -> Self {
        Self::new()
    }
}
impl SettingsRepository for MemorySettingsRepository {
    fn migrate(&self) -> Result<(), SettingsError> {
        SettingsTransfer::new(self.load()?)?;
        Ok(())
    }
    fn load(&self) -> Result<StoredSettings, SettingsError> {
        self.value
            .lock()
            .expect("settings storage poisoned")
            .clone()
            .ok_or_else(|| SettingsError::Storage("no stored settings".into()))
    }
    fn save(&self, settings: &StoredSettings) -> Result<(), SettingsError> {
        SettingsTransfer::new(settings.clone())?;
        *self.value.lock().expect("settings storage poisoned") = Some(settings.clone());
        Ok(())
    }
    fn save_report(
        &self,
        settings: &StoredSettings,
    ) -> Result<PublicationDurability, SettingsError> {
        self.save(settings)?;
        Ok(PublicationDurability::Durable)
    }
}

/// Offline Python import outcome: a complete Rust transfer, preview and optional backup.
/// Source bytes are read-only; the backup is the previous Rust settings document.
#[derive(Debug)]
pub struct PythonImportOutcome {
    pub preview: PythonSettingsPreview,
    pub backup_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PythonUnmappedPolicy {
    Reject,
    SkipAfterReview,
}

/// Exact, value-free receipt for a standalone, stopped-app Python settings import.
/// A missing Rust target is distinct from any present file, including an empty one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonSettingsFileReview {
    pub source_sha256: String,
    pub target_settings_sha256: Option<String>,
    pub imported_keys: Vec<String>,
    pub skipped_keys: Vec<String>,
}

struct PythonImportSnapshot {
    preview: PythonSettingsPreview,
    review: PythonSettingsFileReview,
    original: Option<Vec<u8>>,
}

pub struct JsonSettingsRepository {
    path: PathBuf,
}
impl JsonSettingsRepository {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn export_to(&self, destination: &Path) -> Result<SettingsTransfer, SettingsError> {
        self.export_profile(destination, false)
    }

    pub fn export_profile(
        &self,
        destination: &Path,
        include_requirements: bool,
    ) -> Result<SettingsTransfer, SettingsError> {
        if destination == self.path
            || (destination.exists()
                && std::fs::canonicalize(destination).map_err(storage_error)?
                    == std::fs::canonicalize(&self.path).map_err(storage_error)?)
        {
            return Err(SettingsError::Storage(
                "profile must not overwrite the live store".into(),
            ));
        }
        let stored = self.load()?;
        let transfer = if include_requirements {
            SettingsTransfer::with_requirements(stored)?
        } else {
            SettingsTransfer::portable(stored)?
        };
        atomic_write(destination, &transfer.encode()?)?;
        Ok(transfer)
    }

    /// Offline replacement; the application using this file must be stopped.
    pub fn import(&self, bytes: &[u8]) -> Result<SettingsTransfer, SettingsError> {
        self.import_from(SettingsImportFormat::Rust, bytes)
    }

    pub fn import_from(
        &self,
        format: SettingsImportFormat,
        bytes: &[u8],
    ) -> Result<SettingsTransfer, SettingsError> {
        if format == SettingsImportFormat::Python {
            return Err(SettingsTransferError::PythonNeedsTarget.into());
        }
        let imported = SettingsTransfer::prepare(format, bytes)?;
        let _maintenance = self.maintenance_lock()?;
        // A missing destination has the restrictive default; a corrupt
        // destination cannot establish its local policy and must not be overwritten.
        let mut local = match std::fs::read(&self.path) {
            Ok(local) => {
                SettingsTransfer::decode_store(&local)?
                    .into_stored()
                    .settings
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                AppSettings::initial_profile()
            }
            Err(error) => return Err(storage_error(error)),
        };
        imported.apply_preferences(&mut local);
        let transfer = SettingsTransfer::new(StoredSettings {
            revision: imported.stored().revision,
            settings: local,
        })?;
        atomic_write(&self.path, &transfer.encode_store()?)?;
        Ok(transfer)
    }

    /// Offline-only snapshot while no application instance owns the data root.
    /// Does not grant permission to delete AI layers or modify running selections.
    pub fn inspect_for_maintenance(&self) -> Result<SettingsMaintenanceSnapshot, SettingsError> {
        let lease = self.maintenance_lock()?;
        let stored = self.load()?;
        Ok(SettingsMaintenanceSnapshot {
            stored,
            _lease: lease,
        })
    }

    pub(crate) fn save_with_owner(
        &self,
        settings: &StoredSettings,
        lease: &SettingsInstanceLease,
    ) -> Result<(), SettingsError> {
        self.save_with_owner_report(settings, lease)
            .map(log_publication)
    }

    fn save_with_owner_report(
        &self,
        settings: &StoredSettings,
        lease: &SettingsInstanceLease,
    ) -> Result<PublicationDurability, SettingsError> {
        if !lease
            .matches_root(self.path.parent().ok_or_else(|| {
                SettingsError::Storage("settings path has no portable root".into())
            })?)
            .map_err(|error| SettingsError::Storage(error.to_string()))?
        {
            return Err(SettingsError::Storage(
                "settings writer does not own the destination data root".into(),
            ));
        }
        let transfer = SettingsTransfer::new(settings.clone())?;
        atomic_write_report(&self.path, &transfer.encode_store()?)
    }

    fn maintenance_lock(&self) -> Result<SettingsInstanceLease, SettingsError> {
        let root = self
            .path
            .parent()
            .ok_or_else(|| SettingsError::Storage("settings path has no portable root".into()))?;
        SettingsInstanceLease::acquire(root)
            .map_err(|error| SettingsError::Storage(error.to_string()))
    }

    pub fn preview_python(&self, bytes: &[u8]) -> Result<PythonSettingsPreview, SettingsError> {
        let mut preview =
            PythonSettingsMigration.preview(bytes, &self.python_import_baseline()?)?;
        preview.changed |= !self.path.exists();
        Ok(preview)
    }

    /// Reads a single target snapshot under the same writer lock as application.
    /// Does not create or modify either settings document.
    pub fn review_python(
        &self,
        bytes: &[u8],
    ) -> Result<(PythonSettingsPreview, PythonSettingsFileReview), SettingsError> {
        let _lock = writer_lock(&self.path).map_err(storage_error)?;
        let snapshot = self.python_review_snapshot(bytes)?;
        Ok((snapshot.preview, snapshot.review))
    }

    fn python_review_snapshot(&self, bytes: &[u8]) -> Result<PythonImportSnapshot, SettingsError> {
        let original = match std::fs::read(&self.path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(storage_error(error)),
        };
        let baseline = match &original {
            Some(raw) => SettingsTransfer::decode_store(raw)?.into_stored(),
            None => StoredSettings {
                revision: 0,
                settings: AppSettings::initial_profile(),
            },
        };
        let mut preview = PythonSettingsMigration.preview(bytes, &baseline)?;
        for character in preview.prompt_sets.keys() {
            let key = format!("PROMPT_SET_{character}");
            preview.imported_keys.retain(|field| field != &key);
            preview.skipped_keys.push(key);
        }
        preview.skipped_keys.sort();
        preview.changed |= original.is_none();
        let review = PythonSettingsFileReview {
            source_sha256: sha256_hex(bytes),
            target_settings_sha256: original.as_deref().map(sha256_hex),
            imported_keys: preview.imported_keys.clone(),
            skipped_keys: preview.skipped_keys.clone(),
        };
        Ok(PythonImportSnapshot {
            preview,
            review,
            original,
        })
    }

    /// Intended only for a stopped application. Uses the settings writer lock
    /// for read/prepare/backup/publish; repeated imports are no-ops.
    pub fn import_python(&self, bytes: &[u8]) -> Result<PythonImportOutcome, SettingsError> {
        self.import_python_with_policy(bytes, PythonUnmappedPolicy::Reject)
    }

    pub fn import_python_with_policy(
        &self,
        bytes: &[u8],
        policy: PythonUnmappedPolicy,
    ) -> Result<PythonImportOutcome, SettingsError> {
        if policy == PythonUnmappedPolicy::SkipAfterReview {
            return Err(SettingsError::Validation(
                "Python skipped-key approval requires an exact review receipt".into(),
            ));
        }
        self.import_python_internal(bytes, None, space::require_for_file)
    }

    /// Atomically revalidates the exact preview receipt before preparing a backup
    /// or changing the stopped profile. No one-bit permission can bypass it.
    pub fn import_python_reviewed(
        &self,
        bytes: &[u8],
        approved: &PythonSettingsFileReview,
    ) -> Result<PythonImportOutcome, SettingsError> {
        self.import_python_internal(bytes, Some(approved), space::require_for_file)
    }

    fn import_python_internal(
        &self,
        bytes: &[u8],
        approved: Option<&PythonSettingsFileReview>,
        preflight: impl FnOnce(&Path, [u64; 2]) -> std::io::Result<()>,
    ) -> Result<PythonImportOutcome, SettingsError> {
        let _instance = self.maintenance_lock()?;
        let _lock = writer_lock(&self.path).map_err(storage_error)?;
        let PythonImportSnapshot {
            mut preview,
            review: actual,
            original,
        } = self.python_review_snapshot(bytes)?;
        if let Some(approved) = approved {
            if actual != *approved {
                return Err(SettingsError::Validation(
                    "Python settings review no longer matches the source, target or skipped keys"
                        .into(),
                ));
            }
        } else if !preview.skipped_keys.is_empty() {
            return Err(SettingsTransferError::UnmappedPythonFields(preview.skipped_keys).into());
        }
        if !preview.changed {
            return Ok(PythonImportOutcome {
                preview,
                backup_path: None,
            });
        }
        let next_revision = preview
            .transfer
            .stored()
            .revision
            .checked_add(1)
            .ok_or_else(|| SettingsError::Validation("settings revision exhausted".into()))?;
        let mut updated = preview.transfer.stored().clone();
        updated.revision = next_revision;
        let transfer = SettingsTransfer::new(updated)?;
        let encoded = transfer.encode_store()?;
        let backup_size = original.as_ref().map_or(0, |bytes| bytes.len() as u64);
        preflight(&self.path, [encoded.len() as u64, backup_size]).map_err(storage_error)?;
        let backup_path = original
            .as_deref()
            .map(|bytes| self.backup_for_python_import(bytes))
            .transpose()?;
        atomic_replace(&self.path, &encoded).map_err(storage_error)?;
        preview.transfer = transfer;
        Ok(PythonImportOutcome {
            preview,
            backup_path,
        })
    }

    fn python_import_baseline(&self) -> Result<StoredSettings, SettingsError> {
        if self.path.exists() {
            self.load()
        } else {
            Ok(StoredSettings {
                revision: 0,
                settings: AppSettings::initial_profile(),
            })
        }
    }

    fn backup_for_python_import(&self, original: &[u8]) -> Result<PathBuf, SettingsError> {
        let name = self
            .path
            .file_name()
            .ok_or_else(|| SettingsError::Storage("settings path has no file name".into()))?;
        let mut name = name.to_os_string();
        name.push(format!(".pre-python-import-{}.bak", uuid::Uuid::new_v4()));
        let backup_path = self.path.with_file_name(name);
        crate::portable::file_publication::write_new_private(&backup_path, original)
            .map_err(storage_error)?;
        Ok(backup_path)
    }
}
/// Complete persisted settings are available only while an exclusive offline
/// ownership lease is held. This does not authorize destructive layer changes.
pub struct SettingsMaintenanceSnapshot {
    stored: StoredSettings,
    _lease: SettingsInstanceLease,
}

impl SettingsMaintenanceSnapshot {
    pub fn stored(&self) -> &StoredSettings {
        &self.stored
    }
}

impl SettingsRepository for JsonSettingsRepository {
    fn lifecycle_root(&self) -> Option<&Path> {
        self.path.parent()
    }
    fn json_path_for_owned_lifecycle(&self) -> Option<&Path> {
        Some(&self.path)
    }
    fn migrate(&self) -> Result<(), SettingsError> {
        self.load().map(|_| ())
    }
    fn load(&self) -> Result<StoredSettings, SettingsError> {
        let bytes =
            std::fs::read(&self.path).map_err(|error| SettingsError::Storage(error.to_string()))?;
        Ok(SettingsTransfer::decode_store(&bytes)?.into_stored())
    }
    fn save(&self, settings: &StoredSettings) -> Result<(), SettingsError> {
        self.save_report(settings).map(log_publication)
    }
    fn save_report(
        &self,
        settings: &StoredSettings,
    ) -> Result<PublicationDurability, SettingsError> {
        let _lease = self.maintenance_lock()?;
        let transfer = SettingsTransfer::new(settings.clone())?;
        atomic_write_report(&self.path, &transfer.encode_store()?)
    }
}

/// Application-only writer. Its explicit lease covers the entire operation and
/// cannot be recreated by a standalone JSON repository in another process.
pub(crate) struct LeasedJsonSettingsRepository {
    inner: JsonSettingsRepository,
    lease: Arc<SettingsInstanceLease>,
}

impl LeasedJsonSettingsRepository {
    pub(crate) fn new(path: PathBuf, lease: Arc<SettingsInstanceLease>) -> Self {
        Self {
            inner: JsonSettingsRepository::new(path),
            lease,
        }
    }
}

impl SettingsRepository for LeasedJsonSettingsRepository {
    fn lifecycle_root(&self) -> Option<&Path> {
        self.inner.lifecycle_root()
    }

    fn migrate(&self) -> Result<(), SettingsError> {
        self.inner.migrate()
    }

    fn load(&self) -> Result<StoredSettings, SettingsError> {
        self.inner.load()
    }

    fn save(&self, settings: &StoredSettings) -> Result<(), SettingsError> {
        self.inner.save_with_owner(settings, &self.lease)
    }

    fn save_report(
        &self,
        settings: &StoredSettings,
    ) -> Result<PublicationDurability, SettingsError> {
        self.inner.save_with_owner_report(settings, &self.lease)
    }
}

/// Serializes cooperating writers using a stable sidecar lock, then publishes
/// one complete file. A successful write acknowledges publication; the shared
/// writer attempts directory durability and logs an unconfirmed outcome.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), SettingsError> {
    let _lock = writer_lock(path).map_err(storage_error)?;
    space::require_for_file(path, [bytes.len() as u64]).map_err(storage_error)?;
    atomic_replace(path, bytes).map_err(storage_error)
}

fn atomic_write_report(path: &Path, bytes: &[u8]) -> Result<PublicationDurability, SettingsError> {
    let _lock = writer_lock(path).map_err(storage_error)?;
    atomic_replace_report(path, bytes).map_err(storage_error)
}

fn log_publication(report: PublicationDurability) {
    if let PublicationDurability::PublishedDurabilityUnconfirmed(reason) = report {
        tracing::warn!(%reason, "settings published; durability unconfirmed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_import_preflights_exact_backup_and_next_revision_before_writing() {
        let root = std::env::temp_dir().join(format!("nm-python-space-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let repo = JsonSettingsRepository::new(path.clone());
        let mut initial = StoredSettings {
            revision: 9,
            settings: AppSettings::initial_profile(),
        };
        initial.settings.interface.hide_private = true;
        let original = serde_json::to_vec(&initial).unwrap();
        std::fs::write(&path, &original).unwrap();
        let input = br#"{"HIDE_PRIVATE":false}"#;
        let (preview, review) = repo.review_python(input).unwrap();
        let mut next = preview.transfer.into_stored();
        next.revision = 10;
        let encoded = SettingsTransfer::new(next).unwrap().encode_store().unwrap();
        let result = repo.import_python_internal(input, Some(&review), |target, sizes| {
            assert_eq!(target, path);
            assert_eq!(sizes, [encoded.len() as u64, original.len() as u64]);
            let required = space::total(sizes)?;
            space::check(required, required - 1)
        });
        assert!(
            matches!(result, Err(SettingsError::Storage(message)) if message.contains("insufficient disk space"))
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!std::fs::read_dir(&root).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("bak" | "tmp")
            )
        }));

        let imported = repo.import_python_reviewed(input, &review).unwrap();
        assert_eq!(
            std::fs::read(imported.backup_path.unwrap()).unwrap(),
            original
        );
        assert_eq!(std::fs::read(&path).unwrap(), encoded);
        let repeated = repo
            .import_python_internal(input, None, |_, _| {
                panic!("unchanged import must not require free space")
            })
            .unwrap();
        assert!(!repeated.preview.changed);
        assert!(repeated.backup_path.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn first_python_import_checks_only_new_document_and_leaves_no_partial_target() {
        let root = std::env::temp_dir().join(format!("nm-python-first-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let repo = JsonSettingsRepository::new(path.clone());
        let input = br#"{"HIDE_PRIVATE":false}"#;
        let result = repo.import_python_internal(input, None, |target, [document, backup]| {
            assert_eq!(target, path);
            assert!(document > 0);
            assert_eq!(backup, 0);
            space::check(document, 0)
        });
        assert!(
            matches!(result, Err(SettingsError::Storage(message)) if message.contains("insufficient disk space"))
        );
        assert!(!path.exists());
        assert!(repo.import_python(input).unwrap().backup_path.is_none());
        assert_eq!(repo.load().unwrap().revision, 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_previous_dev_document_without_rewriting() {
        let path =
            std::env::temp_dir().join(format!("strict-settings-{}.json", uuid::Uuid::new_v4()));
        let original = serde_json::to_vec(&serde_json::json!({"schema_version":3,"revision":1,"settings":AppSettings::initial_profile()})).unwrap();
        std::fs::write(&path, &original).unwrap();
        let repo = JsonSettingsRepository::new(path.clone());
        assert!(repo.load().is_err());
        assert!(repo.migrate().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn direct_save_cannot_bypass_running_application_and_owned_writer_can_save() {
        let root = std::env::temp_dir().join(format!("nm-settings-write-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        let direct = JsonSettingsRepository::new(path.clone());
        let initial = StoredSettings {
            revision: 1,
            settings: AppSettings::initial_profile(),
        };
        direct.save(&initial).unwrap();
        let prior = std::fs::read(&path).unwrap();
        let lease = Arc::new(SettingsInstanceLease::acquire(&root).unwrap());
        let updated = StoredSettings {
            revision: 2,
            settings: AppSettings::initial_profile(),
        };
        assert!(direct.save(&updated).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), prior);
        let owned = LeasedJsonSettingsRepository::new(path.clone(), Arc::clone(&lease));
        owned.save(&updated).unwrap();
        assert_eq!(direct.load().unwrap(), updated);
        assert!(direct.save(&initial).is_err());
        drop(owned);
        drop(lease);
        direct.save(&initial).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn independent_process_cannot_save_directly_until_root_owner_exits() {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };

        let root =
            std::env::temp_dir().join(format!("nm-settings-writer-os-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let ready = root.join("owner-ready");
        let repository = JsonSettingsRepository::new(root.join("settings.json"));
        let initial = StoredSettings {
            revision: 1,
            settings: AppSettings::initial_profile(),
        };
        let later = StoredSettings {
            revision: 2,
            settings: AppSettings::initial_profile(),
        };
        repository.save(&initial).unwrap();
        let before = std::fs::read(root.join("settings.json")).unwrap();
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "settings::instance_lease::tests::subprocess_owner_fixture",
            ])
            .env("NM_SETTINGS_INSTANCE_CHILD_ROOT", &root)
            .env("NM_SETTINGS_INSTANCE_CHILD_READY", &ready)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "owner never acquired root lease");
            assert!(
                owner.try_wait().unwrap().is_none(),
                "owner exited before lock test"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(repository.save(&later).is_err());
        assert_eq!(std::fs::read(root.join("settings.json")).unwrap(), before);
        owner.kill().unwrap();
        owner.wait().unwrap();
        repository.save(&later).unwrap();
        assert_eq!(repository.load().unwrap(), later);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn owned_writer_refuses_foreign_data_root() {
        let root =
            std::env::temp_dir().join(format!("nm-settings-other-root-{}", uuid::Uuid::new_v4()));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let lease = Arc::new(SettingsInstanceLease::acquire(&first).unwrap());
        let foreign = LeasedJsonSettingsRepository::new(second.join("settings.json"), lease);
        let stored = StoredSettings {
            revision: 1,
            settings: AppSettings::initial_profile(),
        };
        assert!(foreign.save(&stored).is_err());
        assert!(!second.join("settings.json").exists());
        drop(foreign);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn offline_profile_import_preserves_local_mcp_policy_and_defaults_when_absent() {
        let root =
            std::env::temp_dir().join(format!("nm-settings-local-policy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let destination = root.join("settings.json");
        let repository = JsonSettingsRepository::new(destination.clone());
        let mut imported = StoredSettings {
            revision: 9,
            settings: AppSettings::initial_profile(),
        };
        imported.settings.mcp.endpoint = "http://127.0.0.1:8767/other".into();
        imported.settings.mcp.allow_content = true;
        let bytes = SettingsTransfer::new(imported.clone())
            .unwrap()
            .encode()
            .unwrap();
        let merged = repository.import(&bytes).unwrap();
        assert_eq!(
            merged.stored().settings.mcp,
            super::super::McpSettings::default()
        );
        let mut local = repository.load().unwrap();
        local.settings.mcp.endpoint = "http://127.0.0.1:8768/local".into();
        repository.save(&local).unwrap();
        assert_eq!(
            repository.import(&bytes).unwrap().stored().settings.mcp,
            local.settings.mcp
        );
        assert_eq!(repository.load().unwrap().settings.mcp, local.settings.mcp);
        std::fs::write(&destination, b"corrupt").unwrap();
        assert!(repository.import(&bytes).is_err());
        assert_eq!(std::fs::read(destination).unwrap(), b"corrupt");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn offline_import_and_maintenance_refuse_running_owner() {
        let root = std::env::temp_dir().join(format!("nm-settings-maint-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let repository = JsonSettingsRepository::new(root.join("settings.json"));
        let persisted = StoredSettings {
            revision: 13,
            settings: AppSettings::initial_profile(),
        };
        repository.save(&persisted).unwrap();
        let lease = SettingsInstanceLease::acquire(&root).unwrap();
        let bytes = SettingsTransfer::new(persisted.clone())
            .unwrap()
            .encode()
            .unwrap();
        assert!(repository.inspect_for_maintenance().is_err());
        assert!(repository.import(&bytes).is_err());
        drop(lease);
        let snapshot = repository.inspect_for_maintenance().unwrap();
        assert_eq!(snapshot.stored(), &persisted);
        assert!(repository.import(&bytes).is_err());
        drop(snapshot);
        assert_eq!(repository.import(&bytes).unwrap().stored(), &persisted);
        std::fs::remove_dir_all(root).unwrap();
    }
}

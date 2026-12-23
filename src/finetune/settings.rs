use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{FineTuneError, FineTuneStore, Retention, RetentionOutcome};
use crate::portable::file_publication::{atomic_create, atomic_replace, writer_lock};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FineTuneSettings {
    pub schema_version: u32,
    pub data_dir: PathBuf,
    pub enabled: bool,
    pub retention: Retention,
}

impl FineTuneSettings {
    pub fn new(
        data_dir: PathBuf,
        enabled: bool,
        retention: Retention,
    ) -> Result<Self, FineTuneError> {
        let settings = Self {
            schema_version: 1,
            data_dir,
            enabled,
            retention,
        };
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&self) -> Result<(), FineTuneError> {
        if self.schema_version != 1 {
            return Err(FineTuneError::SettingsInvalid(format!(
                "unsupported schema version {}",
                self.schema_version
            )));
        }
        if !self.data_dir.is_absolute() {
            return Err(FineTuneError::RelativeDirectory(self.data_dir.clone()));
        }
        if let Retention::Limited { max } = self.retention {
            Retention::limited(max)?;
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, FineTuneError> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(FineTuneError::SettingsNotFound(path.to_path_buf()));
            }
            Err(error) => return Err(io_error(path, error)),
        };
        let text = String::from_utf8(bytes).map_err(|error| {
            FineTuneError::SettingsCorrupt(format!("{}: {error}", path.display()))
        })?;
        let settings: Self = serde_json::from_str(&text).map_err(|error| {
            FineTuneError::SettingsCorrupt(format!("{}: {error}", path.display()))
        })?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn load_optional(path: &Path) -> Result<Option<Self>, FineTuneError> {
        match Self::load(path) {
            Ok(value) => Ok(Some(value)),
            Err(FineTuneError::SettingsNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn create_new(path: &Path, settings: &Self) -> Result<(), FineTuneError> {
        settings.save_if_current(path, None)
    }

    /// All cooperating writers validate and publish under the same sidecar lock.
    pub fn save_if_current(
        &self,
        path: &Path,
        expected: Option<&Self>,
    ) -> Result<(), FineTuneError> {
        let _lease = writer_lock(path).map_err(|error| io_error(path, error))?;
        self.save_locked(path, expected)
    }

    /// CLI retention is applied in the order configuration writes are committed.
    /// A failed retention operation does not roll back an already published file.
    pub(super) fn save_and_apply_retention_if_current(
        &self,
        path: &Path,
        expected: &Self,
    ) -> Result<Result<RetentionOutcome, FineTuneError>, FineTuneError> {
        let _lease = writer_lock(path).map_err(|error| io_error(path, error))?;
        self.save_locked(path, Some(expected))?;
        Ok(FineTuneStore::open(self.data_dir.clone())
            .and_then(|store| store.enforce_retention(self.retention)))
    }

    fn save_locked(&self, path: &Path, expected: Option<&Self>) -> Result<(), FineTuneError> {
        self.validate()?;
        if Self::load_optional(path)?.as_ref() != expected {
            return Err(FineTuneError::SettingsChanged);
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| {
            FineTuneError::SettingsInvalid(format!("cannot encode settings: {error}"))
        })?;
        if expected.is_some() {
            atomic_replace(path, &bytes)
        } else {
            atomic_create(path, &bytes)
        }
        .map_err(|error| io_error(path, error))
    }

    pub fn set_data_dir(&mut self, data_dir: PathBuf) -> Result<(), FineTuneError> {
        if !data_dir.is_absolute() {
            return Err(FineTuneError::RelativeDirectory(data_dir));
        }
        self.data_dir = data_dir;
        Ok(())
    }
}

fn io_error(path: &Path, source: io::Error) -> FineTuneError {
    FineTuneError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_configuration_saves_reject_the_stale_draft() {
        let root = std::env::temp_dir().join(format!("dataset-config-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let path = root.join("finetune.json");
        let initial =
            FineTuneSettings::new(root.join("records"), false, Retention::Unlimited).unwrap();
        FineTuneSettings::create_new(&path, &initial).unwrap();
        let mut desktop = initial.clone();
        desktop.enabled = true;
        let mut cli = initial.clone();
        cli.retention = Retention::limited(10).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let (left, right) = std::thread::scope(|scope| {
            let left = scope.spawn(|| {
                barrier.wait();
                desktop.save_if_current(&path, Some(&initial))
            });
            let right = scope.spawn(|| {
                barrier.wait();
                cli.save_if_current(&path, Some(&initial))
            });
            (left.join().unwrap(), right.join().unwrap())
        });
        let saved = FineTuneSettings::load(&path).unwrap();
        match (left, right) {
            (Ok(()), Err(FineTuneError::SettingsChanged)) => assert_eq!(saved, desktop),
            (Err(FineTuneError::SettingsChanged), Ok(())) => assert_eq!(saved, cli),
            result => panic!("expected one winner and one conflict: {result:?}"),
        }
        assert!(matches!(
            initial.save_if_current(&path, Some(&initial)),
            Err(FineTuneError::SettingsChanged)
        ));
        assert!(matches!(
            FineTuneSettings::create_new(&path, &initial),
            Err(FineTuneError::SettingsChanged)
        ));
        assert_eq!(FineTuneSettings::load(&path).unwrap(), saved);
        fs::write(&path, b"{broken").unwrap();
        assert!(matches!(
            initial.save_if_current(&path, Some(&saved)),
            Err(FineTuneError::SettingsCorrupt(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"{broken");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retention_and_absolute_directory_are_validated() {
        assert!(Retention::limited(0).is_err());
        assert!(Retention::limited(1_000_001).is_err());
        assert!(Retention::limited(50).is_ok());
        assert!(
            FineTuneSettings::new(PathBuf::from("relative"), false, Retention::Unlimited).is_err()
        );
        assert!(
            FineTuneSettings::new(
                std::env::temp_dir().join("neuromita-finetune-settings"),
                false,
                Retention::Unlimited,
            )
            .is_ok()
        );
    }
}

//! One current directory per publisher worker. Candidate and rollback are transient.
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use super::{
    native_https::NativeHttpsError,
    native_registry::{check_path, safe_relative},
    native_worker_package::WorkerPackage,
};

const DESCRIPTOR: &str = "package.json";
const MAX_DESCRIPTOR: u64 = 16 * 1024;

fn family(root: &Path, id: &str) -> Result<PathBuf, NativeHttpsError> {
    if !super::model_identity::valid_worker_id(id) || !safe_relative(id) {
        return Err(NativeHttpsError::Invalid("invalid worker family"));
    }
    let path = root.join(id);
    if path.try_exists()? {
        check_path(&path, true)?;
    }
    Ok(path)
}

fn staging(root: &Path, id: &str) -> Result<PathBuf, NativeHttpsError> {
    family(root, id)?;
    let base = root.join(".staging");
    if base.try_exists()? {
        check_path(&base, true)?;
    }
    let path = base.join(id);
    if path.try_exists()? {
        check_path(&path, true)?;
    }
    Ok(path)
}

pub(super) fn transfer_root(root: &Path, id: &str) -> Result<PathBuf, NativeHttpsError> {
    let path = staging(root, id)?;
    fs::create_dir_all(&path)?;
    check_path(&path, true)?;
    Ok(path)
}

pub(super) fn prune_empty_stage(root: &Path, id: &str) {
    if let Ok(path) = staging(root, id) {
        let _ = fs::remove_dir(path);
    }
}

pub(super) fn descriptor(directory: &Path) -> Result<Option<WorkerPackage>, NativeHttpsError> {
    if !directory.try_exists()? {
        return Ok(None);
    }
    check_path(directory, true)?;
    let path = directory.join(DESCRIPTOR);
    check_path(&path, false)?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_DESCRIPTOR + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DESCRIPTOR {
        return Err(NativeHttpsError::TooLarge);
    }
    let package: WorkerPackage = serde_json::from_slice(&bytes)?;
    package.validate()?;
    if !package.is_official() {
        return Err(NativeHttpsError::Invalid("unsupported worker family"));
    }
    Ok(Some(package))
}

pub(super) fn write_descriptor(
    directory: &Path,
    package: &WorkerPackage,
) -> Result<(), NativeHttpsError> {
    package.validate()?;
    let bytes = serde_json::to_vec(package)?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(directory.join(DESCRIPTOR))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn active_package(
    root: &Path,
    id: &str,
) -> Result<Option<WorkerPackage>, NativeHttpsError> {
    let package = descriptor(&family(root, id)?)?;
    if package.as_ref().is_some_and(|p| p.package_id != id) {
        return Err(NativeHttpsError::Integrity);
    }
    Ok(package)
}

pub(super) fn candidate(root: &Path, id: &str) -> Result<PathBuf, NativeHttpsError> {
    Ok(staging(root, id)?.join("candidate"))
}

pub(super) fn directory(root: &Path, package: &WorkerPackage) -> Result<PathBuf, NativeHttpsError> {
    match active_package(root, &package.package_id)? {
        Some(current) if current != *package => candidate(root, &package.package_id),
        _ => family(root, &package.package_id),
    }
}

pub(super) fn is_active(root: &Path, package: &WorkerPackage) -> Result<bool, NativeHttpsError> {
    Ok(active_package(root, &package.package_id)?.as_ref() == Some(package))
}

pub(super) fn installed(root: &Path, package: &WorkerPackage) -> Result<bool, NativeHttpsError> {
    Ok(descriptor(&directory(root, package)?)?.as_ref() == Some(package))
}

pub(super) fn model_directory(directory: &Path, model: &str) -> Result<PathBuf, NativeHttpsError> {
    if !safe_relative(model) || model.len() > 192 || model.split('/').any(|p| p.ends_with('.')) {
        return Err(NativeHttpsError::Invalid("invalid worker model ID"));
    }
    Ok(directory.join("resources").join(model.replace('/', "~")))
}

pub(super) fn discovery_archive(root: &Path, id: &str) -> Result<PathBuf, NativeHttpsError> {
    Ok(staging(root, id)?.join("discovery.zip"))
}

pub(super) fn offers(
    root: &Path,
    releases: Vec<WorkerPackage>,
) -> Result<(Vec<WorkerPackage>, std::collections::BTreeSet<String>), NativeHttpsError> {
    let active = active_packages(root)?;
    let updates = active
        .iter()
        .filter(|p| p.update_from(&releases).is_some())
        .map(|p| p.package_id.clone())
        .collect();
    let mut by_id = std::collections::BTreeMap::new();
    for package in releases.into_iter().chain(active) {
        by_id.insert(package.package_id.clone(), package);
    }
    Ok((by_id.into_values().collect(), updates))
}

pub(super) fn active_packages(root: &Path) -> Result<Vec<WorkerPackage>, NativeHttpsError> {
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    check_path(root, true)?;
    let mut packages = Vec::new();
    for entry in fs::read_dir(root)?.take(1024) {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            continue;
        };
        if !super::model_identity::valid_worker_id(id)
            || !entry.file_type()?.is_dir()
            || !safe_relative(id)
        {
            continue;
        }
        if let Some(package) = active_package(root, id)? {
            packages.push(package);
        }
    }
    packages.sort_by(|a, b| a.package_id.cmp(&b.package_id));
    Ok(packages)
}

/// The two renames are serialized by the native worker owner. The old directory
/// is exclusively a recovery record, never another selectable installation.
pub(super) fn replace(
    root: &Path,
    expected: &WorkerPackage,
    next: &WorkerPackage,
) -> Result<(), NativeHttpsError> {
    if expected.package_id != next.package_id
        || !expected.can_update_to(next)
        || !is_active(root, expected)?
    {
        return Err(NativeHttpsError::Invalid(
            "active worker changed during publication",
        ));
    }
    let active = family(root, &next.package_id)?;
    let stage = staging(root, &next.package_id)?;
    let candidate = stage.join("candidate");
    let previous = stage.join("previous");
    if descriptor(&candidate)?.as_ref() != Some(next) || previous.try_exists()? {
        return Err(NativeHttpsError::Invalid(
            "invalid worker replacement stage",
        ));
    }
    fs::rename(&active, &previous)?;
    if let Err(error) = fs::rename(&candidate, &active) {
        fs::rename(&previous, &active)?;
        return Err(error.into());
    }
    Ok(())
}

pub(super) fn remove(
    root: &Path,
    expected: &WorkerPackage,
    model_id: Option<&str>,
) -> Result<Option<String>, NativeHttpsError> {
    if !is_active(root, expected)? {
        return Err(NativeHttpsError::Invalid("installed worker changed"));
    }
    let worker = family(root, &expected.package_id)?;
    let source = if let Some(model_id) = model_id {
        let path = model_directory(&worker, model_id)?;
        check_path(path.parent().expect("resources parent"), true)?;
        check_path(&path, true)?;
        path
    } else {
        worker
    };
    let stage = transfer_root(root, &expected.package_id)?;
    if stage.join("previous").try_exists()? || stage.join("candidate").try_exists()? {
        return Err(NativeHttpsError::Invalid(
            "worker update must finish before removal",
        ));
    }
    let removed = stage.join(format!("removed-{}", uuid::Uuid::new_v4()));
    fs::rename(&source, &removed)?;
    let warning = fs::remove_dir_all(removed).err().map(|error| {
        format!(
            "Removal published, but reclaiming files failed. Cleanup will retry on startup: {error}"
        )
    });
    prune_empty_stage(root, &expected.package_id);
    Ok(warning)
}

pub(super) fn finish(root: &Path, id: &str) -> Result<(), NativeHttpsError> {
    let stage = staging(root, id)?;
    if stage.try_exists()? {
        if stage.join("previous").try_exists()? && active_package(root, id)?.is_none() {
            return Err(NativeHttpsError::Integrity);
        }
        fs::remove_dir_all(stage)?;
    }
    Ok(())
}

pub(super) struct StageCleanup {
    root: PathBuf,
    id: String,
}
impl StageCleanup {
    pub(super) fn new(root: PathBuf, id: String) -> Self {
        Self { root, id }
    }
}
impl Drop for StageCleanup {
    fn drop(&mut self) {
        if let Err(error) = finish(&self.root, &self.id) {
            tracing::warn!(%error, worker = %self.id, "worker stage cleanup failed");
        }
    }
}

/// On startup an existing canonical directory is the published installation;
/// an absent canonical directory with a previous directory is an interrupted rename.
pub(super) fn recover(root: &Path) -> Result<(), NativeHttpsError> {
    let stage = root.join(".staging");
    if !stage.try_exists()? {
        return Ok(());
    }
    check_path(&stage, true)?;
    for item in fs::read_dir(&stage)? {
        let item = item?;
        let name = item.file_name();
        let id = name
            .to_str()
            .ok_or(NativeHttpsError::Invalid("invalid staging worker ID"))?;
        let active = family(root, id)?;
        check_path(&item.path(), true)?;
        let previous = item.path().join("previous");
        if !active.try_exists()? && previous.try_exists()? {
            let package = descriptor(&previous)?.ok_or(NativeHttpsError::Integrity)?;
            if package.package_id != id {
                return Err(NativeHttpsError::Integrity);
            }
            fs::rename(previous, active)?;
        }
        finish(root, id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_checks_active_package_and_keeps_unrelated_resources() {
        let temp =
            super::super::native_https::DownloadStage::new(&std::env::temp_dir(), "worker-removal")
                .unwrap();
        let root = temp.package.join("WorkerPackages");
        let shared = temp.package.join("WorkerRuntimes");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("cuda.dll"), b"shared runtime").unwrap();
        let package = super::super::native_worker_package::bundled_index()
            .unwrap()
            .remove(0);
        let active = family(&root, &package.package_id).unwrap();
        let model_a = model_directory(&active, "first").unwrap();
        let model_b = model_directory(&active, "second").unwrap();
        fs::create_dir_all(&model_a).unwrap();
        fs::create_dir_all(&model_b).unwrap();
        write_descriptor(&active, &package).unwrap();
        let mut stale = package.clone();
        stale.archive.sha256 = "b".repeat(64);
        assert!(remove(&root, &stale, None).is_err());
        assert!(model_a.exists());
        assert_eq!(remove(&root, &package, Some("first")).unwrap(), None);
        assert!(!model_a.exists());
        assert!(model_b.exists());
        assert_eq!(
            active_package(&root, &package.package_id).unwrap(),
            Some(package.clone())
        );
        assert_eq!(remove(&root, &package, None).unwrap(), None);
        recover(&root).unwrap();
        assert!(!active.exists());
        assert_eq!(
            fs::read(shared.join("cuda.dll")).unwrap(),
            b"shared runtime"
        );
    }

    #[test]
    fn replacement_keeps_one_current_worker_and_recovers_interrupted_rename() {
        let temp =
            super::super::native_https::DownloadStage::new(&std::env::temp_dir(), "worker-store")
                .unwrap();
        let root = &temp.package;
        let old = super::super::native_worker_package::bundled_index()
            .unwrap()
            .remove(0);
        let mut next = old.clone();
        next.package_version = "999.0.0".into();
        next.archive.sha256 = "a".repeat(64);
        next.archive.path = format!(
            "{}_v{}_win_x86_64.zip",
            next.package_id, next.package_version
        );
        let active = directory(root, &old).unwrap();
        fs::create_dir_all(&active).unwrap();
        write_descriptor(&active, &old).unwrap();
        let candidate = directory(root, &next).unwrap();
        fs::create_dir_all(&candidate).unwrap();
        write_descriptor(&candidate, &next).unwrap();
        assert_eq!(active_packages(root).unwrap(), vec![old.clone()]);
        let (visible, updates) = offers(root, vec![next.clone()]).unwrap();
        assert_eq!(visible, vec![old.clone()]);
        assert!(updates.contains(&old.package_id));
        fs::rename(&active, candidate.parent().unwrap().join("previous")).unwrap();
        recover(root).unwrap();
        assert_eq!(active_packages(root).unwrap(), vec![old.clone()]);
        fs::create_dir_all(&candidate).unwrap();
        write_descriptor(&candidate, &next).unwrap();
        replace(root, &old, &next).unwrap();
        assert_eq!(directory(root, &next).unwrap(), active);
        let (visible, updates) = offers(root, vec![next.clone()]).unwrap();
        assert_eq!(visible, vec![next.clone()]);
        assert!(updates.is_empty());
        assert_eq!(active_packages(root).unwrap(), vec![next.clone()]);
        recover(root).unwrap();
        assert!(!candidate.parent().unwrap().exists());
        assert_eq!(active_packages(root).unwrap(), vec![next.clone()]);
        let weights = active.join("resources/v5_ru/weights");
        fs::create_dir_all(&weights).unwrap();
        fs::write(weights.join("checkpoint.pt"), b"unchanged resource").unwrap();
        let mut current = next;
        for version in ["1000.0.0", "1001.0.0", "1002.0.0"] {
            let mut next = current.clone();
            next.package_version = version.into();
            next.archive.sha256 = if current.archive.sha256.starts_with('a') {
                "b".repeat(64)
            } else {
                "a".repeat(64)
            };
            next.archive.path = format!("{}_v{}_win_x86_64.zip", next.package_id, version);
            let staged = directory(root, &next).unwrap();
            let staged_weights = staged.join("resources/v5_ru/weights");
            fs::create_dir_all(&staged_weights).unwrap();
            write_descriptor(&staged, &next).unwrap();
            fs::hard_link(
                weights.join("checkpoint.pt"),
                staged_weights.join("checkpoint.pt"),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                assert_eq!(
                    fs::metadata(weights.join("checkpoint.pt")).unwrap().ino(),
                    fs::metadata(staged_weights.join("checkpoint.pt"))
                        .unwrap()
                        .ino()
                );
            }
            replace(root, &current, &next).unwrap();
            finish(root, &next.package_id).unwrap();
            assert_eq!(active_packages(root).unwrap(), vec![next.clone()]);
            assert_eq!(
                fs::read(weights.join("checkpoint.pt")).unwrap(),
                b"unchanged resource"
            );
            assert!(!staged.parent().unwrap().exists());
            current = next;
        }
        let transfer = transfer_root(root, &current.package_id).unwrap();
        let orphan = transfer.join(".native-download-interrupted");
        fs::create_dir_all(&orphan).unwrap();
        fs::write(orphan.join("partial.zip"), b"partial transfer").unwrap();
        recover(root).unwrap();
        assert!(!transfer.exists());
        assert_eq!(active_packages(root).unwrap(), vec![current.clone()]);
        let cancelled = super::candidate(root, &current.package_id).unwrap();
        fs::create_dir_all(&cancelled).unwrap();
        {
            let _cleanup = StageCleanup::new(root.clone(), current.package_id.clone());
        }
        assert!(!cancelled.exists());
        assert_eq!(active_packages(root).unwrap(), vec![current]);
    }
}

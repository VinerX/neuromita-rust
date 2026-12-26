//! Explicit offline maintenance. The operator supplies the complete set of
//! external retention roots; this is not a live or automatic garbage collector.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use super::{
    ArchivedBranch, PinnedExternalArchive, SessionArchiveError, SqliteTimelineRepository,
    TimelineAssetRef, TimelineAssetStore, archive_sha256, collect_references, prepare_import,
    validate_receipts,
};
use crate::settings::SettingsInstanceLease;
use crate::timeline::domain::TimelineError;

#[derive(Debug, Clone)]
pub struct PinnedTimelineBackup {
    pub path: PathBuf,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ImageCleanupPlan {
    pub revision: u64,
    pub retained_objects: usize,
    pub archive_count: usize,
    pub backup_count: usize,
    pub skipped_objects: usize,
    pub images: Vec<TimelineAssetRef>,
    pub bytes: u128,
    pub confirmation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ImageCleanupReceipt {
    pub removed: usize,
    pub bytes: u128,
    /// A failed unlink or directory sync can leave a partially completed sweep.
    /// Inspect again before retrying. All previously removed objects were unretained.
    pub failure: Option<String>,
}

fn invalid(reason: &'static str) -> SessionArchiveError {
    SessionArchiveError::Invalid(reason)
}

fn check_regular(path: &Path) -> Result<(), SessionArchiveError> {
    if !path.is_absolute() || !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid(
            "maintenance requires an existing absolute regular file",
        ));
    }
    Ok(())
}

fn merge(
    roots: &mut BTreeMap<String, TimelineAssetRef>,
    reference: TimelineAssetRef,
) -> Result<(), SessionArchiveError> {
    if roots
        .insert(reference.digest.clone(), reference.clone())
        .is_some_and(|old| old != reference)
    {
        return Err(invalid("inconsistent retained asset identity"));
    }
    Ok(())
}

fn retained_refs(
    store: &crate::timeline::domain::TimelineStore,
) -> Result<BTreeMap<String, TimelineAssetRef>, SessionArchiveError> {
    let branches = store
        .persisted_branches()
        .into_iter()
        .map(ArchivedBranch::from_branch)
        .collect::<Vec<_>>();
    for branch in &branches {
        validate_receipts(branch)?;
    }
    collect_references(&branches)
}

fn with_plan<T>(
    profile: &Path,
    archives: &[PinnedExternalArchive],
    backups: &[PinnedTimelineBackup],
    action: impl FnOnce(&TimelineAssetStore, ImageCleanupPlan) -> Result<T, SessionArchiveError>,
) -> Result<T, SessionArchiveError> {
    if !profile.is_absolute() || !profile.is_dir() {
        return Err(invalid(
            "maintenance requires an existing absolute profile directory",
        ));
    }
    let profile = profile.canonicalize()?;
    // Same OS lease held by the persistent ApplicationLifecycle. Standalone
    // offline tools and external writers must also be stopped by the operator.
    let _lease = SettingsInstanceLease::acquire(&profile)?;
    let database = profile.join("timeline.sqlite3");
    check_regular(&database)?;
    let directory = profile.join("TimelineAssets");
    if !fs::symlink_metadata(&directory)?.is_dir() {
        return Err(invalid(
            "maintenance requires the existing TimelineAssets directory",
        ));
    }
    let assets = TimelineAssetStore::new(&directory, 8 * 1024 * 1024)?;
    SqliteTimelineRepository::with_asset_maintenance_snapshot(&database, |store, revision| {
        let mut required = retained_refs(store)?;
        let mut backup_pins = BTreeMap::new();
        for backup in backups {
            check_regular(&backup.path)?;
            let path = backup.path.canonicalize()?;
            if path == database
                || path.starts_with(&directory)
                || backup_pins
                    .insert(path.clone(), backup.fingerprint.clone())
                    .is_some()
            {
                return Err(invalid(
                    "duplicate backup root or root inside active database/asset storage",
                ));
            }
            let before = SqliteTimelineRepository::inspect_verified_snapshot(&path)?;
            if before.source_fingerprint != backup.fingerprint {
                return Err(TimelineError::ConcurrentWrite.into());
            }
            let snapshot = SqliteTimelineRepository::read_asset_maintenance_snapshot(&path)?;
            for reference in retained_refs(&snapshot)?.into_values() {
                merge(&mut required, reference)?;
            }
            let after = SqliteTimelineRepository::inspect_verified_snapshot(&path)?;
            if before != after {
                return Err(TimelineError::ConcurrentWrite.into());
            }
        }
        // SQLite snapshots do not contain binary bytes; all their references
        // must be present in this store. Native SessionArchives are self-contained.
        let inventory = assets.inventory(&required.values().cloned().collect::<Vec<_>>())?;
        let mut archive_pins = BTreeMap::new();
        for pin in archives {
            let bytes = pin.read_checked()?;
            let binaries = prepare_import(&bytes)?.binaries;
            let path = pin.path.canonicalize()?;
            if path.starts_with(&directory)
                || archive_pins.insert(path, pin.sha256.clone()).is_some()
            {
                return Err(invalid(
                    "duplicate external archive root or root inside asset storage",
                ));
            }
            for (reference, _) in binaries {
                merge(&mut required, reference)?;
            }
        }
        let mut images = Vec::new();
        let mut skipped = 0;
        for candidate in &inventory.orphan_candidates {
            if let Some(reference) = required.get(&candidate.digest) {
                // The pinned archive can stand alone, but verify any local copy.
                assets.verify(reference)?;
                continue;
            }
            match assets.identify_orphan_image(candidate)? {
                Some(reference) => images.push(reference),
                None => skipped += 1,
            }
        }
        // The confirmation binds profile, revision, exact roots/pins and every
        // proposed image (digest includes MIME and bytes), not merely a count.
        let confirmation = archive_sha256(
            &serde_json::to_vec(&(
                "timeline-image-cleanup-v1",
                &profile,
                revision,
                &required,
                &archive_pins,
                &backup_pins,
                &images,
            ))
            .map_err(|error| SessionArchiveError::Encoding(error.to_string()))?,
        );
        let plan = ImageCleanupPlan {
            revision,
            retained_objects: required.len(),
            archive_count: archive_pins.len(),
            backup_count: backup_pins.len(),
            skipped_objects: skipped,
            bytes: images
                .iter()
                .map(|reference| u128::from(reference.size))
                .sum(),
            images,
            confirmation,
        };
        for pin in archives {
            pin.read_checked()?;
        }
        for (path, fingerprint) in &backup_pins {
            if SqliteTimelineRepository::inspect_verified_snapshot(path)?.source_fingerprint
                != *fingerprint
            {
                return Err(TimelineError::ConcurrentWrite.into());
            }
        }
        action(&assets, plan)
    })
}

/// Preview the exact images eligible for offline deletion. The operator must
/// explicitly account for every retained external archive/backup, including
/// any incomplete legacy recovery roots; unsupported roots must block cleanup.
/// No binary objects are modified by inspection.
pub fn inspect_profile_images(
    profile: &Path,
    archives: &[PinnedExternalArchive],
    backups: &[PinnedTimelineBackup],
) -> Result<ImageCleanupPlan, SessionArchiveError> {
    with_plan(profile, archives, backups, |_, plan| Ok(plan))
}

/// Apply a previously reviewed plan only if recomputation under the same
/// exclusive profile and SQLite writer lease yields exactly the same token.
/// This assumes a trusted offline operator and no uncoordinated filesystem writers.
pub fn cleanup_profile_images(
    profile: &Path,
    archives: &[PinnedExternalArchive],
    backups: &[PinnedTimelineBackup],
    confirmation: &str,
) -> Result<ImageCleanupReceipt, SessionArchiveError> {
    with_plan(profile, archives, backups, |assets, plan| {
        if plan.confirmation != confirmation {
            return Err(TimelineError::ConcurrentWrite.into());
        }
        let mut receipt = ImageCleanupReceipt {
            removed: 0,
            bytes: 0,
            failure: None,
        };
        for image in &plan.images {
            match assets.remove_confirmed_image(image) {
                Ok(sync_failure) => {
                    receipt.removed += 1;
                    receipt.bytes += u128::from(image.size);
                    if let Some(error) = sync_failure {
                        receipt.failure = Some(format!(
                            "{} was unlinked, but directory sync failed: {error}; inspect again before retrying",
                            image.digest
                        ));
                        break;
                    }
                }
                Err(error) => {
                    receipt.failure = Some(format!(
                        "{}: {error}; inspect again before retrying",
                        image.digest
                    ));
                    break;
                }
            }
        }
        Ok(receipt)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        identity::CharacterId,
        timeline::domain::{
            BranchId, EventDraft, EventKind, SessionId, TimelineRepository, TimelineStore,
        },
    };
    use serde_json::json;
    use uuid::Uuid;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("nm-image-cleanup-{}", Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn assets(&self) -> TimelineAssetStore {
            TimelineAssetStore::new(self.0.join("TimelineAssets"), 8 * 1024 * 1024).unwrap()
        }
        fn repository(&self) -> SqliteTimelineRepository {
            SqliteTimelineRepository::open(self.0.join("timeline.sqlite3")).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn image(assets: &TimelineAssetStore, name: &str) -> TimelineAssetRef {
        assets.import("image/jpeg", name.as_bytes()).unwrap()
    }
    fn append(repo: &mut dyn TimelineRepository, branch: BranchId, draft: EventDraft) {
        let head = repo.branch(branch).unwrap().head_sequence;
        repo.append(
            branch,
            head,
            &format!("cleanup:{head}"),
            json!({}),
            vec![draft],
        )
        .unwrap();
    }
    fn message(asset: &TimelineAssetRef) -> EventDraft {
        let mut draft = EventDraft::new(EventKind::PlayerMessage);
        draft.actor = Some("player".into());
        draft.observers.insert(CharacterId::Crazy);
        draft
            .payload
            .insert("content".into(), json!([{"type":"image","asset":asset}]));
        draft
    }
    fn session(
        repo: &mut dyn TimelineRepository,
        asset: &TimelineAssetRef,
    ) -> (SessionId, BranchId, EventDraft) {
        let sid = SessionId::new();
        let root = BranchId::new();
        repo.create_session(sid, root).unwrap();
        let first = message(asset);
        append(repo, root, first.clone());
        (sid, root, first)
    }
    fn path_for(profile: &Fixture, reference: &TimelineAssetRef) -> PathBuf {
        profile
            .0
            .join("TimelineAssets/objects")
            .join(&reference.digest[..2])
            .join(&reference.digest)
    }

    #[test]
    fn image_cleanup_retains_all_history_archives_and_backup_only_assets() {
        let profile = Fixture::new();
        let assets = profile.assets();
        let mut repo = profile.repository();
        let first = image(&assets, "original");
        let (_, root, original) = session(&mut repo, &first);
        let mut checkpoint = EventDraft::new(EventKind::Checkpoint);
        checkpoint.payload.insert("snapshot".into(), json!({}));
        let anchor = checkpoint.id;
        append(&mut repo, root, checkpoint);
        let fork = BranchId::new();
        repo.fork(root, anchor, fork).unwrap();
        let branch_image = image(&assets, "branch-only");
        append(&mut repo, fork, message(&branch_image));
        let revised = image(&assets, "revised");
        let mut edit = EventDraft::new(EventKind::MessageRevised);
        edit.observers.insert(CharacterId::Crazy);
        edit.payload
            .insert("event_id".into(), json!(original.id.0.to_string()));
        edit.payload.insert(
            "message".into(),
            json!({"content":[{"type":"image","asset":revised}]}),
        );
        append(&mut repo, root, edit);
        let mut hidden = EventDraft::new(EventKind::MessageHidden);
        hidden.observers.insert(CharacterId::Crazy);
        hidden
            .payload
            .insert("event_ids".into(), json!([original.id.0.to_string()]));
        append(&mut repo, root, hidden);

        let backup_only = image(&assets, "backup-only");
        let mut backup_source =
            SqliteTimelineRepository::open(profile.0.join("old.sqlite")).unwrap();
        session(&mut backup_source, &backup_only);
        let backup_path = profile.0.join("old-backup.sqlite");
        let proof = SqliteTimelineRepository::create_verified_backup(
            profile.0.join("old.sqlite"),
            &backup_path,
        )
        .unwrap();
        let backup = PinnedTimelineBackup {
            path: backup_path,
            fingerprint: proof.source_fingerprint,
        };
        let external = image(&assets, "archive-only");
        let external_only = image(&assets, "self-contained archive without local copy");
        let mut external_repo = TimelineStore::new();
        let (sid, branch, _) = session(&mut external_repo, &external);
        append(&mut external_repo, branch, message(&external_only));
        let bytes = super::super::export_memory(&external_repo, sid, &assets).unwrap();
        let archive_path = profile.0.join("archive.json");
        fs::write(&archive_path, &bytes).unwrap();
        let archive = PinnedExternalArchive::for_export(&archive_path, &bytes).unwrap();
        fs::remove_file(path_for(&profile, &external_only)).unwrap();
        let orphan = image(&assets, "orphan");
        let png = assets
            .import("image/png", b"orphan png".as_slice())
            .unwrap();
        let text = assets
            .import("text/plain", b"not an image".as_slice())
            .unwrap();
        let unknown = assets
            .import("image/tiff", b"unknown image format".as_slice())
            .unwrap();
        let corrupt = image(&assets, "corrupt bytes");
        fs::write(path_for(&profile, &corrupt), b"corrupt bytEs").unwrap();
        let roots = [archive];
        let backups = [backup];
        let embedded_archive = assets.import("image/jpeg", bytes.as_slice()).unwrap();
        let embedded_path = path_for(&profile, &embedded_archive);
        let embedded_pin = PinnedExternalArchive::for_export(&embedded_path, &bytes).unwrap();
        assert!(inspect_profile_images(&profile.0, &[embedded_pin], &backups).is_err());
        fs::remove_file(embedded_path).unwrap();
        let plan = inspect_profile_images(&profile.0, &roots, &backups).unwrap();
        assert_eq!(plan.images.len(), 2);
        assert!(plan.images.contains(&orphan) && plan.images.contains(&png));
        assert_eq!(
            (
                plan.retained_objects,
                plan.archive_count,
                plan.backup_count,
                plan.skipped_objects
            ),
            (6, 1, 1, 3)
        );
        assert!(cleanup_profile_images(&profile.0, &[], &backups, &plan.confirmation).is_err());
        assert!(cleanup_profile_images(&profile.0, &roots, &[], &plan.confirmation).is_err());
        assert!(assets.verify(&orphan).is_ok());
        let receipt =
            cleanup_profile_images(&profile.0, &roots, &backups, &plan.confirmation).unwrap();
        assert_eq!(
            (receipt.removed, receipt.bytes, receipt.failure),
            (2, plan.bytes, None)
        );
        for retained in [
            &first,
            &branch_image,
            &revised,
            &backup_only,
            &external,
            &text,
            &unknown,
        ] {
            assets.verify(retained).unwrap();
        }
        for removed in [&orphan, &png] {
            assert!(!path_for(&profile, removed).exists());
        }
        assert!(path_for(&profile, &corrupt).exists());
        assert!(cleanup_profile_images(&profile.0, &roots, &backups, &plan.confirmation).is_err());
        let empty = inspect_profile_images(&profile.0, &roots, &backups).unwrap();
        assert!(empty.images.is_empty());
        assert_eq!(empty.revision, plan.revision);
        // Both existing history and standalone archive are still restorable.
        let rebuilt = profile.repository();
        assert_eq!(rebuilt.branch(root).unwrap().head_sequence, 4);
        let restored_path = profile.0.join("old-restored.sqlite");
        SqliteTimelineRepository::restore_verified_backup_into_new_database(
            &backups[0].path,
            &restored_path,
            &backups[0].fingerprint,
        )
        .unwrap();
        let restored = SqliteTimelineRepository::open(&restored_path).unwrap();
        assert_eq!(
            super::super::retention_manifest_sqlite(&restored, &[]).unwrap(),
            vec![backup_only]
        );
        let mut restored_archive = TimelineStore::new();
        super::super::import_memory(&mut restored_archive, &bytes, &assets).unwrap();
        assets.verify(&external_only).unwrap();
    }

    #[test]
    fn image_cleanup_fails_closed_on_stale_plan_pins_missing_assets_and_running_profile() {
        let profile = Fixture::new();
        let assets = profile.assets();
        let mut repo = profile.repository();
        let referenced = image(&assets, "retained");
        let (_, root, _) = session(&mut repo, &referenced);
        let orphan = image(&assets, "candidate");
        let plan = inspect_profile_images(&profile.0, &[], &[]).unwrap();
        let lease = SettingsInstanceLease::acquire(&profile.0).unwrap();
        assert!(cleanup_profile_images(&profile.0, &[], &[], &plan.confirmation).is_err());
        drop(lease);
        append(&mut repo, root, message(&orphan));
        assert!(cleanup_profile_images(&profile.0, &[], &[], &plan.confirmation).is_err());
        assets.verify(&orphan).unwrap();
        let candidate = image(&assets, "still candidate");
        let plan = inspect_profile_images(&profile.0, &[], &[]).unwrap();
        let missing =
            PinnedExternalArchive::new(profile.0.join("missing.json"), "0".repeat(64)).unwrap();
        assert!(inspect_profile_images(&profile.0, &[missing], &[]).is_err());
        let archive = profile.0.join("malformed.json");
        fs::write(&archive, b"not an archive").unwrap();
        let pinned = PinnedExternalArchive::for_export(&archive, b"not an archive").unwrap();
        assert!(inspect_profile_images(&profile.0, std::slice::from_ref(&pinned), &[]).is_err());
        fs::write(&archive, b"changed archive").unwrap();
        assert!(matches!(
            inspect_profile_images(&profile.0, &[pinned], &[]),
            Err(SessionArchiveError::PinnedArchiveChanged)
        ));
        fs::remove_file(path_for(&profile, &referenced)).unwrap();
        assert!(cleanup_profile_images(&profile.0, &[], &[], &plan.confirmation).is_err());
        assets.verify(&candidate).unwrap();
        assets.import("image/jpeg", b"retained".as_slice()).unwrap();
        fs::write(path_for(&profile, &candidate), b"stale candidate bytes").unwrap();
        assert!(cleanup_profile_images(&profile.0, &[], &[], &plan.confirmation).is_err());
        assert!(path_for(&profile, &candidate).exists());
    }

    #[cfg(unix)]
    #[test]
    fn image_cleanup_rejects_unsafe_object_layout() {
        let profile = Fixture::new();
        let assets = profile.assets();
        profile.repository();
        let candidate = image(&assets, "eligible");
        let plan = inspect_profile_images(&profile.0, &[], &[]).unwrap();
        let path = path_for(&profile, &candidate);
        let outside = profile.0.join("outside");
        fs::rename(&path, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(cleanup_profile_images(&profile.0, &[], &[], &plan.confirmation).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"eligible");
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
    }
}

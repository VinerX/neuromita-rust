//! Native GUI release activation orchestration. No generic archive or cross-product fallback.

use std::{ffi::OsStr, io};

use thiserror::Error;
use tokio_util::sync::CancellationToken;

use super::{
    CheckedRelease, GithubUpdateCatalog, UpdateAsset, UpdateError, UpdateStager,
    activation::{ActivationError, SingleFileActivator},
    check::{
        NativeDownloadResult, NativeUpdateResult, assess_native_release, latest_native_release,
        native_asset_name,
    },
    handoff::{self, HandoffError},
};
use crate::portable::PortableDataRoot;

#[derive(Debug, Error)]
pub enum NativeInstallError {
    #[error("native update may only be prepared by the installed GUI executable")]
    NotInstalledGui,
    #[error("application installation path is invalid")]
    InvalidInstallation,
    #[error("reviewed update no longer matches the publisher metadata; check and download again")]
    ReviewChanged,
    #[error("native update I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("native update metadata or staging failed: {0}")]
    Update(#[from] UpdateError),
    #[error("native update preparation failed: {0}")]
    Activation(#[from] ActivationError),
    #[error("native updater helper is unavailable: {0}")]
    Handoff(#[from] HandoffError),
    #[error(
        "updater handoff failed ({handoff}); prepared transaction could not be discarded ({cleanup})"
    )]
    PendingTransaction {
        handoff: HandoffError,
        cleanup: ActivationError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeInstallOutcome {
    NotEligible(NativeUpdateResult),
    Prepared { tag: String, asset_name: String },
}

fn running_gui_activator(
    data_root: &PortableDataRoot,
) -> Result<SingleFileActivator, NativeInstallError> {
    let executable = std::env::current_exe()?;
    let expected_name = if cfg!(windows) {
        "neuromita.exe"
    } else {
        "neuromita"
    };
    if executable.file_name() != Some(OsStr::new(expected_name)) {
        return Err(NativeInstallError::NotInstalledGui);
    }
    let directory = executable
        .parent()
        .ok_or(NativeInstallError::InvalidInstallation)?;
    let activator = SingleFileActivator::new(directory, data_root, expected_name)?;
    Ok(activator)
}

/// Explicit installation request; stages the latest release and prepares a fully verified
/// transaction. Only the GUI event-loop owner may perform the later helper handoff.
pub async fn prepare_latest_native_update(
    repository: &str,
    data_root: &PortableDataRoot,
    cancel: &CancellationToken,
) -> Result<NativeInstallOutcome, NativeInstallError> {
    let Some(expected_asset) = native_asset_name(std::env::consts::OS, std::env::consts::ARCH)
    else {
        return Ok(NativeInstallOutcome::NotEligible(
            NativeUpdateResult::UnsupportedPlatform,
        ));
    };
    let activator = running_gui_activator(data_root)?;
    handoff::validate_handoff_environment(&activator)?;
    if cancel.is_cancelled() {
        return Err(UpdateError::Cancelled.into());
    }
    let Some(release) = latest_native_release(repository).await? else {
        return Ok(NativeInstallOutcome::NotEligible(
            NativeUpdateResult::NotPublished,
        ));
    };
    let assessment = assess_native_release(crate::version::VERSION, expected_asset, &release);
    let NativeUpdateResult::Available { tag, asset_name } = assessment else {
        return Ok(NativeInstallOutcome::NotEligible(assessment));
    };
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name() == expected_asset)
        .ok_or_else(|| UpdateError::Metadata("native asset changed after validation".into()))?;
    let artifact = UpdateStager::new(data_root)?.stage(asset, cancel).await?;
    if cancel.is_cancelled() {
        return Err(UpdateError::Cancelled.into());
    }
    activator.prepare_native_gui(asset, &artifact)?;
    Ok(NativeInstallOutcome::Prepared { tag, asset_name })
}

/// An unapplied transaction owned by the originating installation operation.
/// Dropping an unconsumed completion (including GUI shutdown) discards the candidate.
pub struct PreparedNativeUpdate {
    activator: Option<SingleFileActivator>,
}

impl PreparedNativeUpdate {
    pub(super) fn discard(mut self) -> Result<(), NativeInstallError> {
        self.activator
            .take()
            .expect("owned prepared transaction")
            .discard_prepared()?;
        Ok(())
    }

    pub fn schedule(mut self) -> Result<u32, NativeInstallError> {
        schedule_activator(&self.activator.take().expect("owned prepared transaction"))
    }
}

impl Drop for PreparedNativeUpdate {
    fn drop(&mut self) {
        if let Some(activator) = self.activator.take() {
            if let Err(error) = activator.discard_prepared() {
                tracing::error!(%error, "unable to discard unconsumed native update preparation");
            }
        }
    }
}

fn reviewed_asset<'a>(
    installed: &str,
    expected: &str,
    review: &NativeDownloadResult,
    release: &'a CheckedRelease,
) -> Result<&'a UpdateAsset, NativeInstallError> {
    let NativeDownloadResult::Verified {
        tag,
        asset_name,
        sha256,
        size,
        ..
    } = review
    else {
        return Err(NativeInstallError::ReviewChanged);
    };
    if release.tag != *tag
        || asset_name != expected
        || !matches!(
            assess_native_release(installed, expected, release),
            NativeUpdateResult::Available { .. }
        )
    {
        return Err(NativeInstallError::ReviewChanged);
    }
    release
        .assets
        .iter()
        .find(|asset| {
            asset.name() == expected && asset.size() == *size && asset.sha256() == *sha256
        })
        .ok_or(NativeInstallError::ReviewChanged)
}

/// Revalidate the exact previously downloaded release, never substitute latest or
/// download a missing candidate implicitly. Activation is still a separate GUI decision.
pub async fn prepare_reviewed_native_update(
    repository: &str,
    data_root: &PortableDataRoot,
    review: &NativeDownloadResult,
    cancel: &CancellationToken,
) -> Result<PreparedNativeUpdate, NativeInstallError> {
    let NativeDownloadResult::Verified { tag, .. } = review else {
        return Err(NativeInstallError::ReviewChanged);
    };
    let expected = native_asset_name(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or(NativeInstallError::ReviewChanged)?;
    let activator = running_gui_activator(data_root)?;
    handoff::validate_handoff_environment(&activator)?;
    let catalog = GithubUpdateCatalog::new(repository)?;
    let release = tokio::select! {
        _ = cancel.cancelled() => return Err(UpdateError::Cancelled.into()),
        result = catalog.release_assets(tag) => result?,
    };
    let asset = reviewed_asset(crate::version::VERSION, expected, review, &release)?;
    prepare_cached_candidate(data_root, activator, asset, cancel).await
}

async fn prepare_cached_candidate(
    data_root: &PortableDataRoot,
    activator: SingleFileActivator,
    asset: &UpdateAsset,
    cancel: &CancellationToken,
) -> Result<PreparedNativeUpdate, NativeInstallError> {
    let artifact = UpdateStager::new(data_root)?
        .reuse_verified(asset, cancel)
        .await?;
    if cancel.is_cancelled() {
        return Err(UpdateError::Cancelled.into());
    }
    activator.prepare_native_gui(asset, &artifact)?;
    let prepared = PreparedNativeUpdate {
        activator: Some(activator),
    };
    if cancel.is_cancelled() {
        return Err(UpdateError::Cancelled.into());
    }
    Ok(prepared)
}

/// Called only on the real GUI thread after preparation and explicit user consent.
/// The helper waits for the exact GUI process identity to exit before replacing its EXE.
pub fn schedule_prepared_native_update(
    data_root: &PortableDataRoot,
) -> Result<u32, NativeInstallError> {
    let activator = running_gui_activator(data_root)?;
    schedule_activator(&activator)
}

fn schedule_activator(activator: &SingleFileActivator) -> Result<u32, NativeInstallError> {
    match handoff::schedule_after_shutdown(activator) {
        Ok(pid) => Ok(pid),
        Err(handoff) => match activator.recover() {
            Ok(super::activation::RecoveryOutcome::NoTransaction) => Err(handoff.into()),
            Ok(super::activation::RecoveryOutcome::Prepared) => {
                match activator.discard_prepared() {
                    Ok(()) => Err(handoff.into()),
                    Err(cleanup) => {
                        Err(NativeInstallError::PendingTransaction { handoff, cleanup })
                    }
                }
            }
            Ok(_) => Err(NativeInstallError::PendingTransaction {
                handoff,
                cleanup: ActivationError::ExistingTransaction,
            }),
            Err(cleanup) => Err(NativeInstallError::PendingTransaction { handoff, cleanup }),
        },
    }
}

/// The originating installed GUI may abandon an already scheduled update
/// before it exits. This is a verified cancellation, not an update or rollback.
/// It refuses a different GUI process or any transaction already being applied.
pub fn cancel_scheduled_native_update(
    data_root: &PortableDataRoot,
) -> Result<(), NativeInstallError> {
    let activator = running_gui_activator(data_root)?;
    handoff::cancel_scheduled_before_exit(&activator)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::{CheckedRelease, UpdateAsset};

    #[test]
    fn reviewed_release_requires_exact_identity_and_newer_version() {
        let asset_name = native_asset_name("linux", "x86_64").unwrap();
        let asset = UpdateAsset::new(
            asset_name,
            "https://example.invalid/release",
            3,
            &format!("sha256:{}", "a".repeat(64)),
        )
        .unwrap();
        let receipt = NativeDownloadResult::Verified {
            tag: "v2.0.0".into(),
            asset_name: asset_name.into(),
            size: asset.size(),
            sha256: asset.sha256(),
            reused: true,
        };
        let release = CheckedRelease {
            tag: "v2.0.0".into(),
            assets: vec![asset.clone()],
        };
        assert!(reviewed_asset("1.0.0", asset_name, &receipt, &release).is_ok());
        assert!(reviewed_asset("2.0.0", asset_name, &receipt, &release).is_err());
        assert!(reviewed_asset("1.0.0", "other", &receipt, &release).is_err());
        let changed = CheckedRelease {
            tag: "v2.1.0".into(),
            assets: vec![asset],
        };
        assert!(reviewed_asset("1.0.0", asset_name, &receipt, &changed).is_err());
        for (size, digest) in [(4, "a"), (3, "b")] {
            let changed = CheckedRelease {
                tag: release.tag.clone(),
                assets: vec![
                    UpdateAsset::new(
                        asset_name,
                        "https://example.invalid/release",
                        size,
                        &format!("sha256:{}", digest.repeat(64)),
                    )
                    .unwrap(),
                ],
            };
            assert!(reviewed_asset("1.0.0", asset_name, &receipt, &changed).is_err());
        }
        assert!(
            reviewed_asset(
                "1.0.0",
                asset_name,
                &NativeDownloadResult::NotEligible(NativeUpdateResult::NotPublished),
                &release
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn reviewed_candidate_rechecks_cache_and_unconsumed_preparation_is_discarded() {
        use super::super::activation::RecoveryOutcome;
        use std::{fs, path::PathBuf};
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let scratch =
            Scratch(std::env::temp_dir().join(format!("nm-reviewed-{}", uuid::Uuid::new_v4())));
        let data_dir = scratch.0.join("UserData");
        fs::create_dir_all(&data_dir).unwrap();
        let data = PortableDataRoot::resolve(Some(&data_dir)).unwrap();
        let target = if cfg!(windows) {
            "neuromita.exe"
        } else {
            "neuromita"
        };
        fs::write(scratch.0.join(target), b"old app").unwrap();
        fs::write(data_dir.join("settings.json"), b"private settings").unwrap();
        let make_activator = || SingleFileActivator::new(&scratch.0, &data, target).unwrap();
        let asset_name = native_asset_name(std::env::consts::OS, std::env::consts::ARCH).unwrap();
        let digest = super::super::hex_digest(
            ring::digest::digest(&ring::digest::SHA256, b"new app").as_ref(),
        );
        let asset = UpdateAsset::new(
            asset_name,
            "https://example.invalid/no-download",
            7,
            &format!("sha256:{digest}"),
        )
        .unwrap();
        let token = CancellationToken::new();
        assert!(matches!(
            prepare_cached_candidate(&data, make_activator(), &asset, &token).await,
            Err(NativeInstallError::Update(UpdateError::CorruptStage(_)))
        ));
        let stage = data_dir
            .join("updates/staged")
            .join(format!("sha256-{digest}.artifact"));
        fs::write(&stage, b"bad app").unwrap();
        assert!(matches!(
            prepare_cached_candidate(&data, make_activator(), &asset, &token).await,
            Err(NativeInstallError::Update(UpdateError::CorruptStage(_)))
        ));
        fs::write(&stage, b"new app").unwrap();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            prepare_cached_candidate(&data, make_activator(), &asset, &cancelled).await,
            Err(NativeInstallError::Update(UpdateError::Cancelled))
        ));
        let prepared = prepare_cached_candidate(&data, make_activator(), &asset, &token)
            .await
            .unwrap();
        assert_eq!(
            make_activator().recover().unwrap(),
            RecoveryOutcome::Prepared
        );
        assert_eq!(fs::read(scratch.0.join(target)).unwrap(), b"old app");
        drop(prepared);
        assert_eq!(
            make_activator().recover().unwrap(),
            RecoveryOutcome::NoTransaction
        );
        assert_eq!(fs::read(&stage).unwrap(), b"new app");
        assert_eq!(
            fs::read(data_dir.join("settings.json")).unwrap(),
            b"private settings"
        );
        use super::super::application::{ApplicationUpdateError, ApplicationUpdater};
        let owner =
            ApplicationUpdater::new(data.clone(), "fixture".into(), CancellationToken::new());
        let caller = CancellationToken::new();
        let admission = owner.admit(&caller).unwrap();
        let prepared = prepare_cached_candidate(&data, make_activator(), &asset, &token)
            .await
            .unwrap();
        let stale = owner
            .register_prepared(prepared, &caller, admission)
            .unwrap();
        assert!(matches!(
            owner.admit(&caller),
            Err(ApplicationUpdateError::Busy)
        ));
        owner.shutdown().await.unwrap();
        assert_eq!(
            make_activator().recover().unwrap(),
            RecoveryOutcome::NoTransaction
        );
        let replacement =
            ApplicationUpdater::new(data.clone(), "fixture".into(), CancellationToken::new());
        let admission = replacement.admit(&caller).unwrap();
        let prepared = prepare_cached_candidate(&data, make_activator(), &asset, &token)
            .await
            .unwrap();
        let fresh = replacement
            .register_prepared(prepared, &caller, admission)
            .unwrap();
        assert!(matches!(
            stale.schedule(),
            Err(ApplicationUpdateError::Stopped)
        ));
        assert_eq!(
            make_activator().recover().unwrap(),
            RecoveryOutcome::Prepared
        );
        drop(fresh);
        assert_eq!(
            make_activator().recover().unwrap(),
            RecoveryOutcome::NoTransaction
        );
        assert_eq!(fs::read(scratch.0.join(target)).unwrap(), b"old app");
    }

    #[test]
    fn release_without_native_asset_cannot_be_prepared() {
        let release = CheckedRelease {
            tag: "v2.0.0".into(),
            assets: vec![
                UpdateAsset::new(
                    "UnityBuild.zip",
                    "https://example.org/unity.zip",
                    1024,
                    &format!("sha256:{}", "a".repeat(64)),
                )
                .unwrap(),
            ],
        };
        let result = assess_native_release(
            "0.1.0",
            native_asset_name("windows", "x86_64").unwrap(),
            &release,
        );
        assert!(matches!(
            result,
            NativeUpdateResult::NoCompatibleArtifact { .. }
        ));
    }

    #[test]
    fn installer_never_prepares_a_different_running_binary() {
        let temp = std::env::temp_dir();
        let root = PortableDataRoot::resolve(Some(&temp)).unwrap();
        assert!(matches!(
            running_gui_activator(&root),
            Err(NativeInstallError::NotInstalledGui)
        ));
    }
}

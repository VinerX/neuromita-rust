//! Artifact plans from verified worker archives and atomic publication of model weights.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use reqwest::{Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

use super::{
    native_https::{
        DownloadSize, DownloadStage, NativeHttpsError, NativeHttpsPackageTransfer,
        NativeTransferPhase, NativeTransferProgress, ensure_not_cancelled,
    },
    native_package_install::NativePackageInstallResult,
    native_registry::{NativeFileRef, check_path, parse_sha256, safe_relative, verify_file},
    native_vendor_release::{WORKER_RELEASE_TAG, asset_url},
    native_worker_runtime::TensorRtRuntime,
};

const MAX_MODEL_BYTES: u64 = 128 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerModelRequest {
    pub package_id: String,
    pub archive_sha256: String,
    pub model_id: String,
    #[serde(default)]
    pub local_artifacts: BTreeMap<String, LocalWorkerArtifact>,
    pub tensorrt: Option<TensorRtRuntime>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalWorkerArtifact {
    pub(super) file: NativeFileRef,
    pub(super) source: Option<PathBuf>,
    #[serde(skip)]
    pub(super) retained: bool,
}

impl LocalWorkerArtifact {
    pub(super) async fn fingerprint(
        source: PathBuf,
        folder: Option<&str>,
        max_size: u64,
        stop: &CancellationToken,
    ) -> Result<Self, NativeHttpsError> {
        check_path(&source, false)?;
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(NativeHttpsError::Invalid("invalid local artifact filename"))?;
        let path = folder.map_or_else(|| name.to_owned(), |folder| format!("{folder}/{name}"));
        if !safe_relative(&path) || name.ends_with('.') {
            return Err(NativeHttpsError::Invalid("invalid local artifact filename"));
        }
        let mut input = tokio::fs::File::open(&source).await?;
        let expected = input.metadata().await?.len();
        if !(1..=max_size).contains(&expected) {
            return Err(NativeHttpsError::TooLarge);
        }
        let mut bytes = 0;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            let read = tokio::select! {
                biased;
                _ = stop.cancelled() => return Err(NativeHttpsError::Canceled),
                read = input.read(&mut buffer) => read?,
            };
            if read == 0 {
                break;
            }
            bytes += read as u64;
            if bytes > expected {
                return Err(NativeHttpsError::Integrity);
            }
            digest.update(&buffer[..read]);
        }
        if bytes != expected {
            return Err(NativeHttpsError::Integrity);
        }
        let sha256 = digest
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Self {
            file: NativeFileRef {
                path,
                size_bytes: bytes,
                sha256,
            },
            source: Some(source),
            retained: false,
        })
    }
}

pub(super) async fn prepare_sources(
    paths: BTreeMap<String, PathBuf>,
    stop: &CancellationToken,
) -> Result<BTreeMap<String, LocalWorkerArtifact>, NativeHttpsError> {
    if paths.len() > 128 {
        return Err(NativeHttpsError::Invalid("too many local model artifacts"));
    }
    let mut artifacts = BTreeMap::new();
    let mut remaining = MAX_MODEL_BYTES;
    for (argument, source) in paths {
        let folder = argument
            .strip_prefix("--")
            .filter(|name| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            })
            .ok_or(NativeHttpsError::Invalid("invalid local artifact role"))?;
        let artifact =
            LocalWorkerArtifact::fingerprint(source, Some(folder), remaining, stop).await?;
        remaining -= artifact.file.size_bytes;
        artifacts.insert(argument, artifact);
    }
    Ok(artifacts)
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ModelArtifact {
    pub(super) role: String,
    pub(super) argument: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) url: Option<String>,
    #[serde(flatten)]
    pub(super) file: NativeFileRef,
}

#[derive(Debug, Deserialize)]
pub(super) struct PublishedModel {
    pub(super) model_id: String,
    pub(super) service: String,
    pub(super) source_revision: String,
    pub(super) launch_arguments: Vec<String>,
    pub(super) downloads: Vec<ModelArtifact>,
    #[serde(default)]
    pub(super) compatible_local: BTreeMap<String, Vec<ArtifactPin>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ArtifactPin {
    pub(super) size_bytes: u64,
    pub(super) sha256: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct PublishedModelPlans {
    pub(super) schema_version: u32,
    pub(super) models: Vec<PublishedModel>,
}

#[derive(Debug, Serialize)]
pub struct WorkerWeightsPlan {
    pub(super) model_id: String,
    pub(super) source_revision: String,
    pub(super) launch_arguments: Vec<String>,
    pub(super) downloads: Vec<ModelArtifact>,
}

impl WorkerWeightsPlan {
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn size_bytes(&self) -> u64 {
        self.downloads.iter().map(|item| item.file.size_bytes).sum()
    }

    pub(super) fn download_size_bytes(
        &self,
        sources: &BTreeMap<String, LocalWorkerArtifact>,
    ) -> u64 {
        self.downloads
            .iter()
            .filter(|item| !sources.contains_key(&item.argument))
            .map(|item| item.file.size_bytes)
            .sum()
    }

    pub(super) fn validate_sources(
        &self,
        sources: &BTreeMap<String, LocalWorkerArtifact>,
    ) -> Result<(), NativeHttpsError> {
        for (argument, source) in sources {
            let expected = self
                .downloads
                .iter()
                .find(|item| &item.argument == argument)
                .ok_or(NativeHttpsError::Invalid(
                    "local artifact is not in the model plan",
                ))?;
            if expected.file.size_bytes != source.file.size_bytes
                || parse_sha256(&expected.file.sha256)? != parse_sha256(&source.file.sha256)?
            {
                return Err(NativeHttpsError::Invalid(
                    "local artifact does not match the published model plan",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn validate(
        &self,
        required: &[String],
        optional: &[&str],
    ) -> Result<(), NativeHttpsError> {
        if self.model_id.len() > 192
            || !safe_relative(&self.model_id)
            || self.source_revision.len() != 40
            || !self.source_revision.bytes().all(|b| b.is_ascii_hexdigit())
            || self.downloads.is_empty()
            || self.downloads.len() > 128
        {
            return Err(NativeHttpsError::Invalid(
                "invalid worker model plan identity",
            ));
        }
        let mut paths = HashSet::new();
        let mut flags = HashSet::new();
        let mut total = 0_u64;
        for item in &self.downloads {
            if let Some(url) = &item.url {
                let url = Url::parse(url)
                    .map_err(|_| NativeHttpsError::Invalid("invalid model artifact URL"))?;
                if !allowed_url(&url, None) {
                    return Err(NativeHttpsError::Invalid("invalid model artifact URL"));
                }
            }
            if !safe_relative(&item.file.path)
                || item.file.path.split('/').any(|part| part.ends_with('.'))
                || !paths.insert(item.file.path.to_ascii_lowercase())
                || !item.argument.starts_with("--")
                || !flags.insert(item.argument.as_str())
                || !(required.contains(&item.argument)
                    || optional.contains(&item.argument.as_str()))
                || item.file.size_bytes == 0
            {
                return Err(NativeHttpsError::Invalid("invalid worker model artifact"));
            }
            parse_sha256(&item.file.sha256)?;
            total = total
                .checked_add(item.file.size_bytes)
                .filter(|bytes| *bytes <= MAX_MODEL_BYTES)
                .ok_or(NativeHttpsError::TooLarge)?;
        }
        if required.iter().any(|flag| !flags.contains(flag.as_str())) {
            return Err(NativeHttpsError::Invalid(
                "published model plan is missing required artifacts",
            ));
        }
        Ok(())
    }

    pub(super) fn digest(&self) -> Result<[u8; 32], NativeHttpsError> {
        let bytes = serde_json::to_vec(self)?;
        Ok(ring::digest::digest(&ring::digest::SHA256, &bytes)
            .as_ref()
            .try_into()
            .expect("SHA-256 digest length"))
    }

    pub(super) fn directory(&self, root: &Path) -> Result<PathBuf, NativeHttpsError> {
        Ok(super::native_worker_store::model_directory(root, &self.model_id)?.join("weights"))
    }

    /// Local replacements may differ from publisher weights in both size and content.
    pub(super) fn check_presence(&self, directory: &Path) -> Result<(), NativeHttpsError> {
        check_path(directory, true)?;
        for download in &self.downloads {
            let path = directory.join(&download.file.path);
            check_path(&path, false)?;
            if std::fs::symlink_metadata(&path)?.len() == 0 {
                return Err(NativeHttpsError::Invalid("Empty model artifact"));
            }
        }
        Ok(())
    }

    pub(super) fn verify_installed(&self, directory: &Path) -> Result<(), NativeHttpsError> {
        check_path(directory, true)?;
        for download in &self.downloads {
            verify_file(directory, &download.file)?;
        }
        Ok(())
    }

    pub(super) async fn install(
        self,
        root: &Path,
        staging: &Path,
        sources: &BTreeMap<String, LocalWorkerArtifact>,
        stop: &CancellationToken,
        progress: &mpsc::UnboundedSender<NativeTransferProgress>,
    ) -> Result<NativePackageInstallResult, NativeHttpsError> {
        let digest = self.digest()?;
        let destination = self.directory(root)?;
        let reused = destination.try_exists()?;
        if reused {
            let plan = self;
            return tokio::task::spawn_blocking(move || {
                plan.verify_installed(&destination)?;
                Ok(NativePackageInstallResult {
                    model_id: plan.model_id,
                    manifest_sha256: digest,
                    reused_package: true,
                    new_runtime_files: 0,
                })
            })
            .await
            .map_err(|_| NativeHttpsError::InstallerTask)?;
        }
        let stage = DownloadStage::new(staging, "weights")?;
        let redirect = Policy::custom(|attempt| {
            if attempt.previous().len() < 5
                && allowed_url(attempt.url(), attempt.previous().first())
            {
                attempt.follow()
            } else {
                attempt.error("unexpected model artifact redirect")
            }
        });
        let client =
            NativeHttpsPackageTransfer::with_redirect_policy(Duration::from_secs(3600), redirect)?;
        let mut transferred = 0;
        let total = self.download_size_bytes(sources);
        for item in &self.downloads {
            let dest = stage.package.join(&item.file.path);
            tokio::fs::create_dir_all(dest.parent().expect("verified model artifact path")).await?;
            if let Some(input) = sources.get(&item.argument) {
                let source = input.source.as_deref().ok_or(NativeHttpsError::Invalid(
                    "missing local model artifact source",
                ))?;
                if input.retained {
                    if !link_retained(source, &stage.package, &item.file, stop).await? {
                        return Err(NativeHttpsError::Invalid(
                            "cannot retain unchanged resource without copying",
                        ));
                    }
                } else {
                    copy_local(source, &dest, &item.file, stop).await?;
                }
            } else if let Some(url) = &item.url {
                let url = Url::parse(url)
                    .map_err(|_| NativeHttpsError::Invalid("invalid model artifact URL"))?;
                client
                    .fetch_verified(
                        url,
                        &dest,
                        &parse_sha256(&item.file.sha256)?,
                        DownloadSize::exact(item.file.size_bytes),
                        stop,
                        Some((progress, transferred, total)),
                    )
                    .await?;
                transferred += item.file.size_bytes;
                let _ = progress.send(NativeTransferProgress {
                    phase: NativeTransferPhase::Downloading,
                    transferred_bytes: transferred,
                    planned_bytes: Some(total),
                });
            } else {
                return Err(NativeHttpsError::Invalid(
                    "missing local model artifact source",
                ));
            }
        }
        ensure_not_cancelled(stop)?;
        let _ = progress.send(NativeTransferProgress {
            phase: NativeTransferPhase::Publishing,
            transferred_bytes: total,
            planned_bytes: Some(total),
        });
        let parent = destination.parent().expect("model directory");
        std::fs::create_dir_all(parent)?;
        check_path(parent, true)?;
        std::fs::rename(&stage.package, destination)?;
        Ok(NativePackageInstallResult {
            model_id: self.model_id,
            manifest_sha256: digest,
            reused_package: false,
            new_runtime_files: 0,
        })
    }
}

async fn link_retained(
    source: &Path,
    directory: &Path,
    file: &NativeFileRef,
    stop: &CancellationToken,
) -> Result<bool, NativeHttpsError> {
    ensure_not_cancelled(stop)?;
    check_path(source, false)?;
    if tokio::fs::hard_link(source, directory.join(&file.path))
        .await
        .is_err()
    {
        return Ok(false);
    }
    let directory = directory.to_owned();
    let file = file.clone();
    tokio::task::spawn_blocking(move || verify_file(&directory, &file))
        .await
        .map_err(|_| NativeHttpsError::InstallerTask)??;
    ensure_not_cancelled(stop)?;
    Ok(true)
}

pub(super) async fn copy_local(
    source: &Path,
    destination: &Path,
    descriptor: &NativeFileRef,
    stop: &CancellationToken,
) -> Result<(), NativeHttpsError> {
    check_path(source, false)?;
    let mut input = tokio::fs::File::open(source).await?;
    if input.metadata().await?.len() != descriptor.size_bytes {
        return Err(NativeHttpsError::Integrity);
    }
    let mut output = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .await?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut bytes = 0_u64;
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let read = tokio::select! {
            biased;
            _ = stop.cancelled() => return Err(NativeHttpsError::Canceled),
            read = input.read(&mut buffer) => read?,
        };
        if read == 0 {
            break;
        }
        bytes += read as u64;
        if bytes > descriptor.size_bytes {
            return Err(NativeHttpsError::Integrity);
        }
        digest.update(&buffer[..read]);
        output.write_all(&buffer[..read]).await?;
    }
    if bytes != descriptor.size_bytes
        || digest.finish().as_ref() != parse_sha256(&descriptor.sha256)?
    {
        return Err(NativeHttpsError::Integrity);
    }
    output.sync_all().await?;
    Ok(())
}

fn is_worker_model_release_asset(url: &Url) -> bool {
    url.as_str()
        .strip_prefix(&asset_url(WORKER_RELEASE_TAG, ""))
        .is_some_and(|name| {
            name.contains("-model-")
                && (name.ends_with(".safetensors") || name.ends_with(".json"))
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        })
}

fn allowed_url(url: &Url, redirect_from: Option<&Url>) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && match url.host_str() {
            Some("huggingface.co" | "models.silero.ai" | "cloud.cp.jku.at") => true,
            Some("cdn.chatwm.opensmodel.sberdevices.ru") => {
                url.path().starts_with("/GigaAM/") && url.query().is_none()
            }
            Some("github.com") => is_worker_model_release_asset(url),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => {
                redirect_from.is_some_and(is_worker_model_release_asset)
            }
            Some(
                "cas-bridge.xethub.hf.co"
                | "cdn-lfs.huggingface.co"
                | "cdn-lfs.hf.co"
                | "cdn-lfs-us-1.hf.co"
                | "cdn-lfs-eu-1.hf.co"
                | "us.aws.cdn.hf.co",
            ) => redirect_from.is_some(),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_weights_are_usable_but_cannot_be_reused_as_official_files() {
        let stage = DownloadStage::new(&std::env::temp_dir(), "inventory").unwrap();
        let root = &stage.package;
        let stop = CancellationToken::new();
        let file = root.join("weights.bin");
        std::fs::write(&file, b"good").unwrap();
        let artifact = LocalWorkerArtifact::fingerprint(file, None, 1024, &stop)
            .await
            .unwrap();
        let plan = WorkerWeightsPlan {
            model_id: "fixture".into(),
            source_revision: "a".repeat(40),
            launch_arguments: Vec::new(),
            downloads: vec![ModelArtifact {
                argument: "--weights".into(),
                role: "weights".into(),
                file: artifact.file,
                url: None,
            }],
        };
        let dir = plan.directory(root).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(&plan.downloads[0].file.path);
        assert!(plan.check_presence(&dir).is_err());
        std::fs::write(&path, b"").unwrap();
        assert!(plan.check_presence(&dir).is_err());
        std::fs::write(&path, b"good").unwrap();
        plan.check_presence(&dir).unwrap();
        plan.verify_installed(&dir).unwrap();
        for local in ["edit", "alternative"] {
            std::fs::write(&path, local).unwrap();
            plan.check_presence(&dir).unwrap();
            assert!(plan.verify_installed(&dir).is_err());
        }
        let (progress, _) = mpsc::unbounded_channel();
        assert!(
            plan.install(root, &stage.root, &Default::default(), &stop, &progress)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"alternative");
    }

    #[tokio::test]
    async fn retained_weights_publish_without_a_download() {
        let stage = DownloadStage::new(&std::env::temp_dir(), "fixture").unwrap();
        let root = &stage.package;
        let source = root.join("old.safetensors");
        std::fs::write(&source, b"verified weights").unwrap();
        let stop = CancellationToken::new();
        let mut artifact = LocalWorkerArtifact::fingerprint(source, None, 1024, &stop)
            .await
            .unwrap();
        artifact.retained = true;
        let mut file = artifact.file.clone();
        file.path = "new/model.safetensors".into();
        let argument = "--weights".to_owned();
        let plan = WorkerWeightsPlan {
            model_id: "fixture".into(),
            source_revision: "a".repeat(40),
            launch_arguments: Vec::new(),
            downloads: vec![ModelArtifact {
                argument: argument.clone(),
                role: "weights".into(),
                file,
                url: None,
            }],
        };
        let sources = BTreeMap::from([(argument, artifact)]);
        let destination = plan.directory(root).unwrap();
        assert_eq!(plan.download_size_bytes(&sources), 0);
        let (progress, mut events) = mpsc::unbounded_channel();
        plan.install(root, &stage.root, &sources, &stop, &progress)
            .await
            .unwrap();
        let event = events.try_recv().unwrap();
        assert!(matches!(event.phase, NativeTransferPhase::Publishing));
        assert_eq!(event.planned_bytes, Some(0));
        assert!(events.try_recv().is_err());
        assert_eq!(
            std::fs::read(destination.join("new/model.safetensors")).unwrap(),
            b"verified weights"
        );
    }

    #[test]
    fn gigaam_download_origin_requires_official_https_path() {
        let official =
            Url::parse("https://cdn.chatwm.opensmodel.sberdevices.ru/GigaAM/v3_ctc.ckpt").unwrap();
        assert!(allowed_url(&official, None));
        for invalid in [
            "http://cdn.chatwm.opensmodel.sberdevices.ru/GigaAM/v3_ctc.ckpt",
            "https://cdn.chatwm.opensmodel.sberdevices.ru/Other/file",
            "https://cdn.chatwm.opensmodel.sberdevices.ru/GigaAM/file?token=1",
            "https://cdn.chatwm.opensmodel.sberdevices.ru.evil.example/GigaAM/file",
        ] {
            let url = Url::parse(invalid).unwrap();
            assert!(!allowed_url(&url, None));
            assert!(!allowed_url(&url, Some(&official)));
        }
    }

    #[test]
    fn worker_model_assets_can_redirect_only_from_the_pinned_release() {
        let asset = Url::parse("https://github.com/Atm4x/Vendor-for-burn/releases/download/native-workers-v1.0.0/fish-speech-1.5-model-0123456789abcdef-semantic-weights.safetensors").unwrap();
        let cdn = Url::parse("https://release-assets.githubusercontent.com/asset?signature=test")
            .unwrap();
        let other = Url::parse("https://huggingface.co/example/model").unwrap();
        assert!(allowed_url(&asset, None));
        assert!(allowed_url(&cdn, Some(&asset)));
        assert!(!allowed_url(&cdn, None));
        assert!(!allowed_url(&cdn, Some(&other)));
        assert!(!allowed_url(
            &asset.join("subdir/example.json").unwrap(),
            None
        ));
    }
}

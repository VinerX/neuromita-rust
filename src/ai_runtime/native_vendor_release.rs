//! Application-configured releases of native workers from Vendor-for-burn.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::RwLock,
    time::Duration,
};

use reqwest::{Client, Url, redirect::Policy};
use serde::Deserialize;
use tokio::{io::AsyncReadExt, process::Command, sync::mpsc};
use tokio_util::sync::CancellationToken;

use super::{
    native_https::{
        DownloadSize, DownloadStage, NativeHttpsError, NativeHttpsPackageTransfer,
        NativeInstallComponent, NativeInstallComponentRole, NativeInstallPlan, NativeTransferPhase,
        NativeTransferProgress, ensure_not_cancelled, install_manifest,
    },
    native_model::NativeBackend,
    native_package_install::NativePackageInstallResult,
    native_registry::{NativeFileRef, NativeRuntimeFile, parse_sha256},
    native_revisions::NativeRevisionStore,
};

use crate::download_sources::{GithubReleaseSource, WORKER_REPOSITORY};

pub(super) use crate::download_sources::WORKER_RELEASE_TAG;
const GITHUB: &str = "https://github.com";
const MODEL: &str = "beat_this_small1";
const PREFIX: &str = "beat-this-small1-v";
const SUFFIX: &str = "-windows-x64-flex.install-plan.json";
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Weights {
    role: String,
    file: NativeFileRef,
    url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasePlan {
    schema_version: u32,
    model_id: String,
    display_name: String,
    description: String,
    version: String,
    variant: String,
    source_revision: String,
    worker_protocol: u32,
    beats_contract_version: u32,
    package: NativeFileRef,
    binary: NativeFileRef,
    manifest: NativeFileRef,
    weights: Weights,
    runtime: Vec<NativeRuntimeFile>,
}

#[derive(Clone, Debug)]
pub(super) struct VendorRelease {
    plan: ReleasePlan,
    source: GithubReleaseSource,
    digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorReleaseMetadata {
    pub display_name: String,
    pub description: String,
    pub package_version: String,
    pub download_url: String,
}

#[derive(Debug)]
pub(super) struct VendorReleaseCatalog {
    repository: String,
    releases: RwLock<Vec<VendorRelease>>,
    refresh: tokio::sync::Mutex<()>,
}

impl VendorReleaseCatalog {
    pub(super) fn new(repository: String) -> Self {
        Self {
            repository,
            releases: RwLock::default(),
            refresh: tokio::sync::Mutex::default(),
        }
    }

    pub(super) fn releases(&self) -> Vec<VendorRelease> {
        self.releases.read().expect("vendor catalog lock").clone()
    }

    pub(super) fn find(&self, model_id: &str, digest: &[u8; 32]) -> Option<VendorRelease> {
        self.releases
            .read()
            .expect("vendor catalog lock")
            .iter()
            .find(|release| release.model_id() == model_id && release.digest() == *digest)
            .cloned()
    }

    pub(super) async fn refresh(&self, stop: &CancellationToken) -> Result<(), NativeHttpsError> {
        if supported() {
            let _refresh = self.refresh.lock().await;
            let incoming = discover(&self.repository, stop).await?;
            let mut previous = self.releases.write().expect("vendor catalog lock");
            if incoming.iter().any(|release| {
                previous.iter().any(|old| {
                    release.plan.model_id == old.plan.model_id
                        && release.plan.version == old.plan.version
                        && release.plan != old.plan
                })
            }) {
                return Err(NativeHttpsError::Invalid(
                    "published release plan changed without a version bump",
                ));
            }
            *previous = incoming;
        }
        Ok(())
    }
}

pub(super) fn supported() -> bool {
    cfg!(all(windows, target_arch = "x86_64"))
}

fn github_page(url: &Url, release_path: &str) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().starts_with(release_path)
}

pub(super) fn redirects(repository: &str, allow_assets: bool) -> Policy {
    let release_path = format!("/{repository}/releases/");
    Policy::custom(move |attempt| {
        let asset = allow_assets
            && attempt.url().scheme() == "https"
            && attempt.url().host_str() == Some("release-assets.githubusercontent.com")
            && attempt.url().port().is_none()
            && attempt.url().username().is_empty()
            && attempt.url().password().is_none();
        if attempt.previous().len() < 4 && (github_page(attempt.url(), &release_path) || asset) {
            attempt.follow()
        } else {
            attempt.error("unexpected Vendor-for-burn redirect")
        }
    })
}

pub(super) async fn get_document(
    client: &Client,
    url: &str,
    limit: usize,
) -> Result<(Url, Vec<u8>), NativeHttpsError> {
    let mut response = client.get(url).send().await?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(NativeHttpsError::HttpStatus);
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(NativeHttpsError::TooLarge);
    }
    let resolved = response.url().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(NativeHttpsError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((resolved, bytes))
}

pub(super) fn version_key(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for output in &mut numbers {
        let part = parts.next()?;
        *output = part.parse::<u32>().ok()?;
        if output.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(numbers)
}

fn asset_versions(assets: &str, source: &GithubReleaseSource) -> Vec<([u32; 3], String)> {
    let url = source.asset_url(PREFIX);
    let path = &url[GITHUB.len()..];
    let mut versions = assets
        .split('"')
        .filter_map(|url| {
            let version = url.strip_prefix(path)?.strip_suffix(SUFFIX)?;
            Some((version_key(version)?, version.to_owned()))
        })
        .collect::<Vec<_>>();
    versions.sort_unstable_by(|left, right| right.cmp(left));
    versions.dedup();
    versions
}

async fn discover(
    repository: &str,
    stop: &CancellationToken,
) -> Result<Vec<VendorRelease>, NativeHttpsError> {
    let pull = async {
        let pages = Client::builder()
            .redirect(redirects(repository, false))
            .timeout(Duration::from_secs(15))
            .build()?;
        let documents = Client::builder()
            .redirect(redirects(repository, true))
            .timeout(Duration::from_secs(15))
            .build()?;
        let release_path = format!("/{repository}/releases/");
        let latest = format!("{GITHUB}{release_path}latest");
        let (resolved, _) = get_document(&pages, &latest, 4 * 1024 * 1024).await?;
        let tag_prefix = format!("{release_path}tag/");
        let tag = resolved
            .path()
            .strip_prefix(&tag_prefix)
            .filter(|tag| {
                !tag.is_empty()
                    && tag.len() < 128
                    && tag
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                    && *tag != "."
                    && *tag != ".."
            })
            .ok_or(NativeHttpsError::Invalid("unexpected latest release URL"))?;
        let source = GithubReleaseSource {
            repository: repository.into(),
            tag: tag.into(),
        };
        let expanded = format!("{GITHUB}{release_path}expanded_assets/{tag}");
        let (_, assets) = get_document(&pages, &expanded, 1024 * 1024).await?;
        let assets = std::str::from_utf8(&assets)
            .map_err(|_| NativeHttpsError::Invalid("invalid GitHub release assets"))?;
        let mut releases = Vec::new();
        for (_, version) in asset_versions(assets, &source).into_iter().take(12) {
            let url = source.asset_url(&format!("{PREFIX}{version}{SUFFIX}"));
            let (_, bytes) = get_document(&documents, &url, 16 * 1024).await?;
            releases.push(VendorRelease::parse(&bytes, source.clone(), &version)?);
        }
        Ok(releases)
    };
    tokio::select! {
        _ = stop.cancelled() => Err(NativeHttpsError::Canceled),
        result = tokio::time::timeout(Duration::from_secs(30), pull) => {
            result.map_err(|_| NativeHttpsError::Timeout)?
        },
    }
}

pub(super) fn asset_url(tag: &str, name: &str) -> String {
    format!("{GITHUB}/{WORKER_REPOSITORY}/releases/download/{tag}/{name}")
}

impl VendorRelease {
    fn parse(
        bytes: &[u8],
        source: GithubReleaseSource,
        version: &str,
    ) -> Result<Self, NativeHttpsError> {
        let plan: ReleasePlan = serde_json::from_slice(bytes)?;
        let prefix = format!("{PREFIX}{version}-windows-x64-flex");
        let weights = Url::parse(&plan.weights.url)
            .map_err(|_| NativeHttpsError::Invalid("invalid checkpoint URL"))?;
        if plan.schema_version != 1
            || plan.model_id != MODEL
            || plan.version != version
            || plan.variant != "burn_flex_cpu_fp32"
            || plan.worker_protocol != 1
            || plan.beats_contract_version != 1
            || plan.source_revision.len() != 40
            || !plan.source_revision.bytes().all(|b| b.is_ascii_hexdigit())
            || plan.display_name.trim().is_empty()
            || plan.display_name.len() > 128
            || plan.description.trim().is_empty()
            || plan.description.len() > 512
            || plan.package.path != format!("{prefix}.zip")
            || plan.binary.path != format!("{prefix}.exe")
            || plan.manifest.path != format!("{prefix}.native-model.json")
            || plan.weights.role != "checkpoint"
            || plan.weights.file.path != "small1.ckpt"
            || weights.scheme() != "https"
            || weights.host_str() != Some("cloud.cp.jku.at")
            || weights.port().is_some()
            || !weights.username().is_empty()
            || weights.password().is_some()
            || weights.query().is_some()
            || weights.fragment().is_some()
            || !weights.path().starts_with("/public.php/dav/files/")
            || !weights.path().ends_with("/small1.ckpt")
            || plan.runtime.len() != 1
            || plan.runtime[0].backends != [NativeBackend::Cpu]
        {
            return Err(NativeHttpsError::Invalid(
                "unexpected Beat This release metadata",
            ));
        }
        let runtime = &plan.runtime[0].file;
        let runtime_version = runtime
            .path
            .strip_prefix("soxr/")
            .and_then(|path| path.strip_suffix("/soxr.dll"));
        if runtime_version.and_then(version_key).is_none() {
            return Err(NativeHttpsError::Invalid("unexpected SoXR layout"));
        }
        for file in [
            &plan.package,
            &plan.binary,
            &plan.manifest,
            &plan.weights.file,
            runtime,
        ] {
            if file.size_bytes == 0 || file.size_bytes > MAX_FILE_BYTES {
                return Err(NativeHttpsError::TooLarge);
            }
            parse_sha256(&file.sha256)?;
        }
        if plan.manifest.size_bytes > 128 * 1024 {
            return Err(NativeHttpsError::TooLarge);
        }
        Ok(Self {
            digest: parse_sha256(&plan.manifest.sha256)?,
            source,
            plan,
        })
    }

    pub(super) fn model_id(&self) -> &str {
        &self.plan.model_id
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(super) fn repository(&self) -> &str {
        &self.source.repository
    }

    pub(super) fn metadata(&self) -> VendorReleaseMetadata {
        VendorReleaseMetadata {
            display_name: self.plan.display_name.clone(),
            description: self.plan.description.clone(),
            package_version: self.plan.version.clone(),
            download_url: self.source.asset_url(&self.plan.binary.path),
        }
    }

    pub(super) fn preview(
        &self,
        backend: NativeBackend,
    ) -> Result<NativeInstallPlan, NativeHttpsError> {
        if backend != NativeBackend::Cpu {
            return Err(NativeHttpsError::Invalid(
                "Beat This Flex requires the CPU backend",
            ));
        }
        let package_url = self.source.asset_url(&self.plan.package.path);
        Ok(NativeInstallPlan {
            model_id: self.plan.model_id.clone(),
            display_name: self.plan.display_name.clone(),
            package_version: self.plan.version.clone(),
            manifest_sha256: self.plan.manifest.sha256.clone(),
            backend,
            components: vec![
                NativeInstallComponent {
                    role: NativeInstallComponentRole::Archive,
                    file: self.plan.package.clone(),
                    url: package_url.clone(),
                },
                NativeInstallComponent {
                    role: NativeInstallComponentRole::Worker,
                    file: self.plan.binary.clone(),
                    url: self.metadata().download_url,
                },
                NativeInstallComponent {
                    role: NativeInstallComponentRole::ModelAsset,
                    file: self.plan.weights.file.clone(),
                    url: self.plan.weights.url.clone(),
                },
                NativeInstallComponent {
                    role: NativeInstallComponentRole::RuntimeLibrary,
                    file: self.plan.runtime[0].file.clone(),
                    url: package_url,
                },
            ],
        })
    }

    pub(super) async fn install(
        &self,
        revisions: NativeRevisionStore,
        staging_root: PathBuf,
        backend: NativeBackend,
        cancellation: CancellationToken,
        progress: mpsc::UnboundedSender<NativeTransferProgress>,
    ) -> Result<NativePackageInstallResult, NativeHttpsError> {
        self.preview(backend)?;
        ensure_not_cancelled(&cancellation)?;
        revisions.verify_download_staging_root(&staging_root)?;
        let stage = DownloadStage::new(&staging_root, self.model_id())?;
        let fetcher = NativeHttpsPackageTransfer::with_redirect_policy(
            Duration::from_secs(180),
            redirects(&self.source.repository, true),
        )?;
        let archive = stage.root.join("release.zip");
        let package = &self.plan.package;
        let weights = &self.plan.weights.file;
        let total = package.size_bytes + weights.size_bytes;
        fetcher
            .fetch_verified(
                to_url(&self.source.asset_url(&package.path))?,
                &archive,
                &parse_sha256(&package.sha256)?,
                DownloadSize::exact(package.size_bytes),
                &cancellation,
                Some((&progress, 0, total)),
            )
            .await?;

        let manifest_bytes = archive_member(
            &archive,
            "model/native-model.json",
            &self.plan.manifest,
            &cancellation,
        )
        .await?;
        let manifest = install_manifest(&manifest_bytes, self.model_id(), backend)?;
        if manifest.package_version != self.plan.version
            || manifest.executable.path != "beat-this-rs.exe"
            || manifest.executable.sha256 != self.plan.binary.sha256
            || manifest.executable.size_bytes != self.plan.binary.size_bytes
            || manifest.assets.as_slice() != [weights.clone()]
            || manifest.runtime_files != self.plan.runtime
            || !manifest.speech_capabilities.is_empty()
        {
            return Err(NativeHttpsError::Integrity);
        }
        tokio::fs::write(stage.package.join("native-model.json"), manifest_bytes).await?;
        let executable = archive_member(
            &archive,
            "model/beat-this-rs.exe",
            &manifest.executable,
            &cancellation,
        )
        .await?;
        tokio::fs::write(stage.package.join(&manifest.executable.path), executable).await?;
        let runtime = &self.plan.runtime[0].file;
        let library = archive_member(
            &archive,
            &format!("runtime/{}", runtime.path),
            runtime,
            &cancellation,
        )
        .await?;
        let target = stage.runtime.join(&runtime.path);
        tokio::fs::create_dir_all(target.parent().expect("validated runtime path")).await?;
        tokio::fs::write(target, library).await?;
        fetcher
            .fetch_verified(
                to_url(&self.plan.weights.url)?,
                &stage.package.join(&weights.path),
                &parse_sha256(&weights.sha256)?,
                DownloadSize::exact(weights.size_bytes),
                &cancellation,
                Some((&progress, package.size_bytes, total)),
            )
            .await?;
        let _ = progress.send(NativeTransferProgress {
            phase: NativeTransferPhase::Publishing,
            transferred_bytes: total,
            planned_bytes: Some(total),
        });
        let model = self.model_id().to_owned();
        let digest = self.digest;
        tokio::task::spawn_blocking(move || {
            ensure_not_cancelled(&cancellation)?;
            revisions
                .install_local(
                    &stage.packages_root,
                    &stage.runtime,
                    &model,
                    digest,
                    backend,
                )
                .map_err(Into::into)
        })
        .await
        .map_err(|_| NativeHttpsError::InstallerTask)?
    }
}

fn to_url(url: &str) -> Result<Url, NativeHttpsError> {
    Url::parse(url).map_err(|_| NativeHttpsError::Invalid("invalid release component URL"))
}

pub(super) async fn archive_member(
    archive: &Path,
    member: &str,
    file: &NativeFileRef,
    stop: &CancellationToken,
) -> Result<Vec<u8>, NativeHttpsError> {
    let bytes = bounded_archive_member(archive, member, file.size_bytes, stop).await?;
    if bytes.len() as u64 != file.size_bytes
        || ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref()
            != parse_sha256(&file.sha256)?
    {
        return Err(NativeHttpsError::Integrity);
    }
    Ok(bytes)
}

pub(super) async fn bounded_archive_member(
    archive: &Path,
    member: &str,
    limit: u64,
    stop: &CancellationToken,
) -> Result<Vec<u8>, NativeHttpsError> {
    let system_root = std::env::var_os("SystemRoot").ok_or(NativeHttpsError::Invalid(
        "Windows system directory is unavailable",
    ))?;
    let tar = PathBuf::from(system_root).join("System32/tar.exe");
    if !tar.is_absolute() {
        return Err(NativeHttpsError::Invalid(
            "invalid Windows system directory",
        ));
    }
    let read = async {
        let mut command = Command::new(tar);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = command
            .arg("-xOf")
            .arg(archive)
            .arg("--")
            .arg(member)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .expect("archive stdout")
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 > limit || !child.wait().await?.success() {
            return Err(NativeHttpsError::Integrity);
        }
        Ok(bytes)
    };
    tokio::select! {
        _ = stop.cancelled() => Err(NativeHttpsError::Canceled),
        result = tokio::time::timeout(Duration::from_secs(30), read) => {
            result.map_err(|_| NativeHttpsError::Timeout)?
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioned_assets_belong_to_the_exact_release_and_use_numeric_ordering() {
        let assets = [
            asset_url(
                "future",
                "beat-this-small1-v1.99.0-windows-x64-flex.install-plan.json",
            ),
            asset_url(
                "latest",
                "beat-this-small1-v1.2.0-windows-x64-flex.install-plan.json",
            ),
            asset_url(
                "latest",
                "beat-this-small1-v1.10.0-windows-x64-flex.install-plan.json",
            ),
            asset_url(
                "latest",
                "beat-this-small1-v1.01.0-windows-x64-flex.install-plan.json",
            ),
        ]
        .into_iter()
        .map(|url| format!(r#"<a href="{}">"#, &url[GITHUB.len()..]))
        .collect::<String>();
        let versions = asset_versions(
            &assets,
            &GithubReleaseSource {
                repository: WORKER_REPOSITORY.into(),
                tag: "latest".into(),
            },
        )
        .into_iter()
        .map(|(_, v)| v)
        .collect::<Vec<_>>();
        assert_eq!(versions, ["1.10.0", "1.2.0"]);
    }
}

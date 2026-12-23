//! Versioned CUDA libraries for Windows native workers. The NVIDIA driver is system-owned.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use reqwest::Url;
use serde::Serialize;
use tokio::{io::AsyncWriteExt, sync::mpsc};
use tokio_util::sync::CancellationToken;

use super::{
    native_https::{
        DownloadSize, DownloadStage, NativeHttpsError, NativeHttpsPackageTransfer,
        NativeTransferPhase, NativeTransferProgress, ensure_not_cancelled,
    },
    native_package_install::NativePackageInstallResult,
    native_registry::{NativeFileRef, check_path, parse_sha256, verify_file},
    native_vendor_release::{archive_member, supported},
};

const SOURCE: &str = "https://developer.download.nvidia.com/compute/cuda/redist";
const VERSION: &str = "12.8.1";
const DIRECTORY: &str = "cuda-12.8.1";
const TENSORRT_VERSION: &str = "1.7.1.116";
pub(super) const TENSORRT_REVISION: &str =
    "28defeb3aca647646308d00f9fe32e91da37920fb1b121f1c5adbd774cd52358";
pub const TENSORRT_LICENSE_URL: &str =
    "https://docs.nvidia.com/deeplearning/tensorrt-rtx/latest/reference/sla.html";
pub(super) const REVISION: &str =
    "a63302a077f0248a743a1a7caa7dbd80d0fac56c6cfa9c41fa05fac9b7e5eda5";
const LICENSE_HASH: &str = "e2c71babfd18a8e69542dd7e9ca018f9caa438094001a58e6bc4d8c999bf0d07";

pub use crate::ai_contract::TensorRtRuntime;

impl TensorRtRuntime {
    fn directory(&self, root: &Path) -> Result<PathBuf, NativeHttpsError> {
        Ok(root
            .join("tensorrt-rtx")
            .join(self.revision().map_err(|error| match error {
                crate::ai_contract::TensorRtReferenceError::Invalid(detail) => {
                    NativeHttpsError::Invalid(detail)
                }
                crate::ai_contract::TensorRtReferenceError::Digest(detail) => {
                    NativeHttpsError::Registry(
                        super::native_registry::NativeRegistryError::Invalid(detail),
                    )
                }
                crate::ai_contract::TensorRtReferenceError::Json(error) => {
                    NativeHttpsError::Json(error)
                }
            })?))
    }

    fn verify(&self, directory: &Path) -> Result<(), NativeHttpsError> {
        verify_file(directory, &self.library)?;
        verify_file(directory, &self.cuda_runtime)?;
        Ok(())
    }

    pub(super) fn arguments(&self, root: &Path) -> Result<Vec<OsString>, NativeHttpsError> {
        let directory = self.directory(root)?;
        self.verify(&directory)?;
        Ok(vec![
            "--backend-path".into(),
            directory.as_os_str().into(),
            "--trt-dll".into(),
            directory.join(&self.library.path).into_os_string(),
            "--cuda-runtime-dll".into(),
            directory.join(&self.cuda_runtime.path).into_os_string(),
        ])
    }
}

#[derive(Clone, Copy, Serialize)]
struct RuntimeFile {
    member: &'static str,
    path: &'static str,
    size_bytes: u64,
    sha256: &'static str,
}

impl RuntimeFile {
    fn reference(self) -> NativeFileRef {
        NativeFileRef {
            path: self.path.into(),
            size_bytes: self.size_bytes,
            sha256: self.sha256.into(),
        }
    }
}

struct Component {
    id: &'static str,
    stem: &'static str,
    size_bytes: u64,
    sha256: &'static str,
    files: &'static [RuntimeFile],
}

impl Component {
    fn url(&self) -> String {
        format!("{SOURCE}/{}/windows-x86_64/{}.zip", self.id, self.stem)
    }
}

const COMPONENTS: &[Component] = &[
    Component {
        id: "cuda_cudart",
        stem: "cuda_cudart-windows-x86_64-12.8.90-archive",
        size_bytes: 3_037_735,
        sha256: "4a39058fd8519444a81cfc7ae055d136f48d1a31ffa41ae255b35b2edd61e13b",
        files: &[
            RuntimeFile {
                member: "bin/cudart64_12.dll",
                path: "bin/cudart64_12.dll",
                size_bytes: 573_952,
                sha256: "c2c9a9c22a9bcba90e261825968836787b331038047a26770cffb7a583c28344",
            },
            RuntimeFile {
                member: "LICENSE",
                path: "cudart-license.txt",
                size_bytes: 63_021,
                sha256: LICENSE_HASH,
            },
        ],
    },
    Component {
        id: "cuda_nvrtc",
        stem: "cuda_nvrtc-windows-x86_64-12.8.93-archive",
        size_bytes: 305_588_898,
        sha256: REVISION,
        files: &[
            RuntimeFile {
                member: "bin/nvrtc64_120_0.dll",
                path: "bin/nvrtc64_120_0.dll",
                size_bytes: 86_728_192,
                sha256: "02d2d7ef4690bf1a55dda1d3ac94c86ce8d16920071c87bcd3e70e94ef346e93",
            },
            RuntimeFile {
                member: "bin/nvrtc-builtins64_128.dll",
                path: "bin/nvrtc-builtins64_128.dll",
                size_bytes: 6_356_480,
                sha256: "a7afa2a40cbd3f922a33d8bf71c13cb26ca707c7016a9bc5fcde36759ba668f5",
            },
            RuntimeFile {
                member: "LICENSE",
                path: "nvrtc-license.txt",
                size_bytes: 63_021,
                sha256: LICENSE_HASH,
            },
        ],
    },
];

fn tensorrt_archives() -> [RuntimeArchive; 2] {
    [
        RuntimeArchive {
            url: concat!(
                "https://files.pythonhosted.org/packages/84/29/",
                "9b841a9a244444b39ea93e6f7575c4f90a0035b8eb486ff92a0eca653efc/",
                "tensorrt_rtx_cu12_libs-1.7.1.116-py3-none-win_amd64.whl"
            )
            .into(),
            size_bytes: 87_871_590,
            sha256: TENSORRT_REVISION,
            member_prefix: "",
            files: &[
                RuntimeFile {
                    member: "tensorrt_rtx_libs/tensorrt_rtx_1_7.dll",
                    path: "tensorrt_rtx_1_7.dll",
                    size_bytes: 219_122_800,
                    sha256: "76fa47b594074bc5626244be1f4b6157f7d93474adb2192c7d4b91bd30b6e135",
                },
                RuntimeFile {
                    member: "tensorrt_rtx_cu12_libs-1.7.1.116.dist-info/LICENSE.txt",
                    path: "tensorrt-license.txt",
                    size_bytes: 47_141,
                    sha256: "c86915fd95bbefbdda3135aace3e6ad6b4612846dcbdbc5d2f5a38b139dd88b4",
                },
            ],
        },
        RuntimeArchive {
            url: concat!(
                "https://files.pythonhosted.org/packages/59/df/",
                "e7c3a360be4f7b93cee39271b792669baeb3846c58a4df6dfcf187a7ffab/",
                "nvidia_cuda_runtime_cu12-12.9.79-py3-none-win_amd64.whl"
            )
            .into(),
            size_bytes: 3_591_604,
            sha256: "8e018af8fa02363876860388bd10ccb89eb9ab8fb0aa749aaf58430a9f7c4891",
            member_prefix: "",
            files: &[
                RuntimeFile {
                    member: "nvidia/cuda_runtime/bin/cudart64_12.dll",
                    path: "cudart64_12.dll",
                    size_bytes: 583_680,
                    sha256: "760c38928bbe5759f7b31ed6692599eb7ec83cedd5702e84c2b72028a89837e1",
                },
                RuntimeFile {
                    member: "nvidia_cuda_runtime_cu12-12.9.79.dist-info/licenses/License.txt",
                    path: "cudart-license.txt",
                    size_bytes: 59_262,
                    sha256: "ad6f5853fba0ca0d159d0f58d49ae49830c2f8c93f7a92648b9ce90adb4c6ccd",
                },
            ],
        },
    ]
}

fn official_tensorrt() -> TensorRtRuntime {
    let [library, cuda] = tensorrt_archives();
    TensorRtRuntime {
        library: library.files[0].reference(),
        cuda_runtime: cuda.files[0].reference(),
    }
}

pub(super) fn installed_tensorrt(root: &Path) -> Option<TensorRtRuntime> {
    let runtime = official_tensorrt();
    runtime.arguments(root).ok()?;
    Some(runtime)
}

#[derive(Serialize)]
pub struct TensorRtRuntimePlan {
    pub version: &'static str,
    pub revision: &'static str,
    pub size_bytes: u64,
    pub installed: bool,
    pub runtime: Option<TensorRtRuntime>,
    pub vc_runtime_installed: bool,
    pub license_url: &'static str,
}

impl TensorRtRuntimePlan {
    pub fn download_size_bytes() -> u64 {
        tensorrt_archives()
            .iter()
            .map(|archive| archive.size_bytes)
            .sum()
    }
}

pub(super) fn tensorrt_plan(root: &Path) -> TensorRtRuntimePlan {
    let runtime = installed_tensorrt(root);
    TensorRtRuntimePlan {
        version: TENSORRT_VERSION,
        revision: TENSORRT_REVISION,
        size_bytes: TensorRtRuntimePlan::download_size_bytes(),
        installed: runtime.is_some(),
        runtime,
        vc_runtime_installed: vc_runtime_installed(),
        license_url: TENSORRT_LICENSE_URL,
    }
}

#[cfg(windows)]
pub(super) fn vc_runtime_installed() -> bool {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    let key: Vec<u16> = r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<u16> = "Installed".encode_utf16().chain([0]).collect();
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // Both names are NUL terminated and the output pointers are valid for this call.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    result == 0 && size == size_of::<u32>() as u32 && value == 1
}

#[cfg(not(windows))]
pub(super) fn vc_runtime_installed() -> bool {
    false
}

pub(super) fn cuda_arguments(root: &Path) -> Result<Vec<OsString>, NativeHttpsError> {
    let dlls = verified_cuda_dlls(root, COMPONENTS.iter())?;
    let bin = dlls
        .first()
        .and_then(|path| path.parent())
        .ok_or(NativeHttpsError::Integrity)?;
    let mut arguments = vec!["--backend-path".into(), bin.as_os_str().into()];
    arguments.extend(dll_launch_arguments(dlls));
    Ok(arguments)
}

pub(super) fn nvrtc_arguments(root: &Path) -> Result<Vec<OsString>, NativeHttpsError> {
    let components = COMPONENTS
        .iter()
        .filter(|component| component.id == "cuda_nvrtc");
    Ok(dll_launch_arguments(verified_cuda_dlls(root, components)?).collect())
}

fn dll_launch_arguments(paths: Vec<PathBuf>) -> impl Iterator<Item = OsString> {
    paths
        .into_iter()
        .flat_map(|path| ["--runtime-dll".into(), path.into_os_string()])
}

fn verified_cuda_dlls<'a>(
    root: &Path,
    components: impl Iterator<Item = &'a Component>,
) -> Result<Vec<PathBuf>, NativeHttpsError> {
    let bundled = root.join(DIRECTORY);
    let system_paths = ["CUDA_PATH_V12_8", "CUDA_PATH"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .collect::<Vec<_>>();
    components
        .flat_map(|component| component.files)
        .filter(|file| file.path.ends_with(".dll"))
        .map(|file| {
            let reference = file.reference();
            match verify_file(&bundled, &reference) {
                Ok(()) => Ok(bundled.join(file.path)),
                Err(error) => system_paths
                    .iter()
                    .find(|directory| verify_file(directory, &reference).is_ok())
                    .map(|directory| directory.join(file.path))
                    .ok_or_else(|| error.into()),
            }
        })
        .collect()
}

#[derive(Serialize)]
struct RuntimeArchive {
    url: String,
    size_bytes: u64,
    sha256: &'static str,
    #[serde(skip)]
    member_prefix: &'static str,
    files: &'static [RuntimeFile],
}

#[derive(Serialize)]
pub struct CudaRuntimePlan {
    pub version: &'static str,
    pub revision: &'static str,
    supported: bool,
    published: bool,
    system_driver_required: bool,
    archives: Vec<RuntimeArchive>,
}

impl CudaRuntimePlan {
    pub fn download_size_bytes() -> u64 {
        COMPONENTS.iter().map(|archive| archive.size_bytes).sum()
    }
}

fn cuda_archives() -> Vec<RuntimeArchive> {
    COMPONENTS
        .iter()
        .map(|component| RuntimeArchive {
            url: component.url(),
            size_bytes: component.size_bytes,
            sha256: component.sha256,
            member_prefix: component.stem,
            files: component.files,
        })
        .collect()
}

pub(super) fn plan(root: &Path) -> CudaRuntimePlan {
    CudaRuntimePlan {
        version: VERSION,
        revision: REVISION,
        supported: supported(),
        published: cuda_arguments(root).is_ok(),
        system_driver_required: true,
        archives: cuda_archives(),
    }
}

pub(super) async fn install(
    root: &Path,
    stop: &CancellationToken,
    progress: &mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<NativePackageInstallResult, NativeHttpsError> {
    install_archives(
        root,
        &root.join(DIRECTORY),
        "cuda",
        REVISION,
        &cuda_archives(),
        stop,
        progress,
    )
    .await
}

pub(super) async fn install_tensorrt(
    root: &Path,
    stop: &CancellationToken,
    progress: &mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<NativePackageInstallResult, NativeHttpsError> {
    let family = root.join("tensorrt-rtx");
    match tokio::fs::create_dir(&family).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    check_path(&family, true)?;
    install_archives(
        &family,
        &official_tensorrt().directory(root)?,
        "tensorrt-rtx",
        TENSORRT_REVISION,
        &tensorrt_archives(),
        stop,
        progress,
    )
    .await
}

async fn install_archives(
    root: &Path,
    target: &Path,
    name: &str,
    revision: &str,
    archives: &[RuntimeArchive],
    stop: &CancellationToken,
    progress: &mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<NativePackageInstallResult, NativeHttpsError> {
    if !supported() {
        return Err(NativeHttpsError::Invalid(
            "GPU runtime requires Windows x64",
        ));
    }
    let mut result = NativePackageInstallResult {
        model_id: name.into(),
        manifest_sha256: parse_sha256(revision)?,
        reused_package: false,
        new_runtime_files: archives.iter().map(|archive| archive.files.len()).sum(),
    };
    if target.try_exists()? {
        check_path(target, true)?;
        for file in archives.iter().flat_map(|archive| archive.files) {
            ensure_not_cancelled(stop)?;
            verify_file(target, &file.reference())?;
        }
        result.reused_package = true;
        result.new_runtime_files = 0;
        return Ok(result);
    }
    let staging = DownloadStage::new(root, name)?;
    let client = NativeHttpsPackageTransfer::with_idle_timeout(Duration::from_secs(30))?;
    let total = archives.iter().map(|archive| archive.size_bytes).sum();
    let mut transferred = 0;
    for (index, component) in archives.iter().enumerate() {
        let archive = staging.root.join(format!("{index}.zip"));
        let url = Url::parse(&component.url)
            .map_err(|_| NativeHttpsError::Invalid("invalid NVIDIA redistributable URL"))?;
        client
            .fetch_verified(
                url,
                &archive,
                &parse_sha256(component.sha256)?,
                DownloadSize::exact(component.size_bytes),
                stop,
                Some((progress, transferred, total)),
            )
            .await?;
        transferred += component.size_bytes;
        for file in component.files {
            let member = if component.member_prefix.is_empty() {
                file.member.to_owned()
            } else {
                format!("{}/{}", component.member_prefix, file.member)
            };
            let bytes = archive_member(&archive, &member, &file.reference(), stop).await?;
            let destination = staging.package.join(file.path);
            if let Some(parent) = destination.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let mut output = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
                .await?;
            output.write_all(&bytes).await?;
            output.sync_all().await?;
        }
    }
    ensure_not_cancelled(stop)?;
    let _ = progress.send(NativeTransferProgress {
        phase: NativeTransferPhase::Publishing,
        transferred_bytes: transferred,
        planned_bytes: Some(total),
    });
    std::fs::rename(&staging.package, target)?;
    Ok(result)
}

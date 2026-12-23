//! Read-only speech catalog projection shared by GUI adapters and executable tests.

use crate::ai_runtime::AiService;
use std::collections::HashMap;
mod profile;
pub use profile::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpeechHubResourceState {
    Discovered,
    PackageOnly,
    AssetsOnly,
    PackageAndAssets,
}

impl SpeechHubResourceState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Discovered => "discovered",
            Self::PackageOnly => "package-only",
            Self::AssetsOnly => "assets-only",
            Self::PackageAndAssets => "package-assets",
        }
    }
}

/// An installed speech resource is identified by its owning worker and model ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledSpeechChoice {
    pub identity: crate::settings::SpeechModelReference,
    pub title: String,
    pub backend: Option<crate::ai_runtime::native_model::NativeBackend>,
    pub selectable: bool,
}

pub fn indexed_speech_choices(
    indexed: &crate::ai_runtime::native_worker_package::IndexedCatalog,
    service: AiService,
) -> Vec<InstalledSpeechChoice> {
    let mut choices = Vec::new();
    for plan in &indexed.packages {
        if !plan.package_verified {
            continue;
        }
        for receipt in &plan.service_installations {
            if receipt.service != service {
                continue;
            }
            let Some(model) = plan
                .models
                .iter()
                .find(|model| model.model_id == receipt.model_id)
            else {
                continue;
            };
            if !receipt.weights_ready {
                continue;
            }
            let readiness = plan.receipt_readiness(model, receipt);
            let backend = plan
                .saved_execution
                .get(&model.model_id)
                .map(|execution| execution.backend)
                .or_else(|| {
                    plan.suggested_speech_execution()
                        .map(|(choice, _)| choice.backend)
                });
            choices.push(InstalledSpeechChoice {
                identity: crate::settings::SpeechModelReference::rust(
                    &receipt.model_id,
                    &receipt.package_id,
                ),
                title: model.catalog_title(),
                backend,
                selectable: readiness.selectable,
            });
        }
    }
    choices.sort_by(|a, b| {
        a.title
            .cmp(&b.title)
            .then(a.identity.model_id.cmp(&b.identity.model_id))
            .then(a.identity.source.cmp(&b.identity.source))
    });
    choices.dedup_by(|a, b| a.identity == b.identity);
    choices
}

/// Service-scoped, implementation-aware read model. The display name and the
/// model id are never sufficient to resolve a user operation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UnifiedHubEntry {
    pub service: String,
    #[serde(serialize_with = "serialize_catalog_identity")]
    pub identity: crate::ai_runtime::model_identity::AiModelIdentity,
    pub title: String,
    pub description: String,
    pub state: SpeechHubResourceState,
    pub indexed_key: Option<PublishedWorkerPackageKey>,
    pub selected: bool,
    pub worker_ready: bool,
    pub installations: Vec<IndexedInstallationView>,
    pub dependency: Option<String>,
}

fn serialize_catalog_identity<S: serde::Serializer>(
    identity: &crate::ai_contract::model_identity::AiModelIdentity,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut fields = serializer.serialize_struct("AiModelIdentity", 3)?;
    fields.serialize_field("model_id", &identity.model_id)?;
    fields.serialize_field("implementation", &identity.implementation)?;
    fields.serialize_field("source", &identity.source)?;
    fields.end()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PublishedWorkerPackageKey {
    pub package_id: String,
    pub archive_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IndexedInstallationView {
    pub model: crate::settings::InstalledWorkerReference,
    pub service: AiService,
    pub readiness: crate::ai_runtime::native_worker_package::IndexedModelReadiness,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PendingWorkerPackage {
    pub package_id: String,
    pub archive_sha256: String,
    pub package_version: String,
    pub category: String,
    pub metadata_error: String,
}

impl PendingWorkerPackage {
    fn category(package: &str) -> Option<&'static str> {
        match package {
            "f5-tts" | "fish-speech-1.5" | "omnivoice" | "silero-tts" => Some("tts"),
            "gigaam-v3" | "whisper" => Some("asr"),
            "semantic" => Some("rag"),
            "beat-this" | "rvc-v2" => Some("else"),
            _ => None,
        }
    }
}

pub fn worker_label(package: &str) -> (&str, &str) {
    match package {
        "f5-tts" => (
            "F5-TTS",
            "Синтез речи по короткому WAV-образцу с расшифровкой. Выберите русскую модель или Cross-Lingual для переноса тембра между языками.",
        ),
        "fish-speech-1.5" => (
            "Fish Speech 1.5",
            "Генерирует речь по записи голоса и её расшифровке. Работает с длинным образцом из VoiceSet.",
        ),
        "omnivoice" => (
            "OmniVoice",
            "Генерирует речь на разных языках с тембром из короткого образца VoiceSet.",
        ),
        "silero-tts" => (
            "Silero TTS",
            "Озвучивает русский или английский текст на CPU. Встроенный голос служит исходником для преобразования RVC.",
        ),
        "gigaam-v3" => (
            "GigaAM",
            "Распознаёт русскую речь. Внутри пакета доступны варианты GigaAM с декодерами CTC и RNNT.",
        ),
        "whisper" => (
            "Whisper",
            "Распознаёт речь на разных языках. Large v3 Turbo ускоряет обработку, Large v3 использует полный декодер.",
        ),
        "semantic" => (
            "Semantic",
            "Создаёт векторы для поиска по памяти и уточняет порядок результатов. Embedding и Reranker выбираются отдельно.",
        ),
        "beat-this" => (
            "Beat This!",
            "Находит удары и первые доли тактов в аудио. Доступны два варианта весов модели.",
        ),
        "rvc-v2" => (
            "RVC v2",
            "Преобразует уже синтезированное аудио в голос персонажа из VoiceSet и сохраняет текст и ритм исходной речи.",
        ),
        _ => (package, ""),
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct UnifiedHubCatalog {
    pub entries: Vec<UnifiedHubEntry>,
    pub pending_packages: Vec<PendingWorkerPackage>,
    pub category_counts: [i32; 5],
    pub discovery_error_count: usize,
}

impl UnifiedHubCatalog {
    /// Active Rust-only catalog, shared by the desktop and MCP.
    pub fn from_indexed(
        indexed: &crate::ai_runtime::native_worker_package::IndexedCatalog,
    ) -> Self {
        Self::default().include_indexed(indexed)
    }

    pub fn include_indexed(
        mut self,
        indexed: &crate::ai_runtime::native_worker_package::IndexedCatalog,
    ) -> Self {
        use crate::ai_runtime::{
            model_identity::{AiModelIdentity, WorkerImplementation},
            native_worker_package::WorkerPurpose,
        };
        for package in &indexed.discovered {
            let Some(category) = PendingWorkerPackage::category(&package.package_id) else {
                continue;
            };
            let (title, description) = worker_label(&package.package_id);
            self.entries.push(UnifiedHubEntry {
                service: category.into(),
                identity: AiModelIdentity {
                    model_id: package.package_id.clone(),
                    implementation: WorkerImplementation::Rust,
                    source: None,
                },
                title: title.into(),
                description: description.into(),
                state: SpeechHubResourceState::Discovered,
                indexed_key: Some(PublishedWorkerPackageKey {
                    package_id: package.package_id.clone(),
                    archive_sha256: package.archive.sha256.clone(),
                }),
                selected: false,
                worker_ready: false,
                installations: Vec::new(),
                dependency: None,
            });
        }
        for plan in &indexed.packages {
            let Some(category) = PendingWorkerPackage::category(&plan.package.package_id) else {
                continue;
            };
            let mut installations = Vec::new();
            for model in &plan.models {
                let service = WorkerPurpose::from_declaration(
                    &plan.package.package_id,
                    model.service.as_deref(),
                )
                .and_then(WorkerPurpose::service);
                installations.extend(
                    plan.service_installations
                        .iter()
                        .filter(|receipt| {
                            receipt.model_id == model.model_id && Some(receipt.service) == service
                        })
                        .map(|receipt| IndexedInstallationView {
                            model: crate::settings::InstalledWorkerReference {
                                model_id: receipt.model_id.clone(),
                                package_id: receipt.package_id.clone(),
                            },
                            service: receipt.service,
                            readiness: plan.receipt_readiness(model, receipt),
                        }),
                );
            }
            let (title, summary) = worker_label(&plan.package.package_id);
            let weights_ready = installations.iter().any(|row| row.readiness.weights_ready);
            self.entries.push(UnifiedHubEntry {
                service: category.into(),
                identity: AiModelIdentity {
                    model_id: plan.package.package_id.clone(),
                    implementation: WorkerImplementation::Rust,
                    source: None,
                },
                title: title.into(),
                description: format!("{summary} Версия {}.", plan.package.package_version),
                state: match (plan.package_verified, weights_ready) {
                    (true, true) => SpeechHubResourceState::PackageAndAssets,
                    (true, false) => SpeechHubResourceState::PackageOnly,
                    (false, true) => SpeechHubResourceState::AssetsOnly,
                    (false, false) => SpeechHubResourceState::Discovered,
                },
                indexed_key: Some(PublishedWorkerPackageKey {
                    package_id: plan.package.package_id.clone(),
                    archive_sha256: plan.package.archive.sha256.clone(),
                }),
                selected: installations.iter().any(|row| row.readiness.selected),
                worker_ready: installations.iter().any(|row| row.readiness.worker_ready),
                installations,
                dependency: None,
            });
        }
        for (id, title, ready) in [
            ("cuda-runtime", "CUDA Runtime", indexed.cuda_ready),
            ("tensorrt-rtx", "TensorRT-RTX", indexed.tensorrt_ready),
        ] {
            self.entries.push(UnifiedHubEntry {
                service: "core".into(),
                identity: AiModelIdentity {
                    model_id: id.into(),
                    implementation: WorkerImplementation::Rust,
                    source: None,
                },
                title: title.into(),
                description: "Общая зависимость нативных моделей".into(),
                state: if ready {
                    SpeechHubResourceState::PackageAndAssets
                } else {
                    SpeechHubResourceState::Discovered
                },
                indexed_key: None,
                installations: Vec::new(),
                selected: false,
                worker_ready: false,
                dependency: Some(id.into()),
            });
        }
        self.pending_packages
            .extend(indexed.issues.iter().filter_map(|issue| {
                Some(PendingWorkerPackage {
                    package_id: issue.package.package_id.clone(),
                    archive_sha256: issue.package.archive.sha256.clone(),
                    package_version: issue.package.package_version.clone(),
                    category: PendingWorkerPackage::category(&issue.package.package_id)?.into(),
                    metadata_error: issue.error.clone(),
                })
            }));
        self.pending_packages
            .sort_by(|a, b| a.package_id.cmp(&b.package_id));
        self.discovery_error_count += indexed.issues.len();
        self.category_counts = ["tts", "asr", "core", "rag", "else"].map(|category| {
            i32::try_from(
                self.entries
                    .iter()
                    .filter(|entry| entry.service == category)
                    .count()
                    + self
                        .pending_packages
                        .iter()
                        .filter(|package| package.category == category)
                        .count(),
            )
            .unwrap_or(i32::MAX)
        });
        self
    }

    /// A signed release with no installed manifest has no trusted service
    /// metadata; keep it in Else until an installed manifest can be read.
    pub fn project(
        releases: &[crate::presentation::native_release_catalog::NativeReleaseRow],
    ) -> Self {
        use crate::ai_runtime::{
            model_identity::{AiModelIdentity, WorkerImplementation},
            native_speech::NativeSpeechKind,
        };
        let mut entries = Vec::new();
        for release in releases {
            let services = if release.speech_services.is_empty() {
                vec!["else"]
            } else {
                release
                    .speech_services
                    .iter()
                    .map(|service| match service {
                        NativeSpeechKind::Tts => "tts",
                        NativeSpeechKind::Asr => "asr",
                    })
                    .collect::<Vec<_>>()
            };
            for service in services {
                entries.push(UnifiedHubEntry {
                    service: service.into(),
                    identity: AiModelIdentity {
                        model_id: release.model_id.clone(),
                        implementation: WorkerImplementation::Rust,
                        source: Some(
                            crate::ai_runtime::model_identity::NativeModelSource::from_key(
                                release.manifest_sha256.clone(),
                            ),
                        ),
                    },
                    title: release
                        .display_name
                        .clone()
                        .unwrap_or_else(|| release.model_id.clone()),
                    description: if let Some(vendor) = &release.vendor {
                        format!(
                            "{}, {}, {}",
                            vendor.description, release.publisher_id, vendor.package_version
                        )
                    } else if release.installed {
                        format!(
                            "Manifest обнаружен, файлы не проверены, издатель {}, {}",
                            release.publisher_id,
                            release
                                .package_version
                                .as_deref()
                                .unwrap_or("версия не указана")
                        )
                    } else {
                        format!(
                            "Подписанный релиз, издатель {}, пакет не установлен",
                            release.publisher_id
                        )
                    },
                    indexed_key: None,
                    installations: Vec::new(),
                    selected: false,
                    worker_ready: false,
                    dependency: None,
                    state: if release.installed {
                        SpeechHubResourceState::PackageOnly
                    } else {
                        SpeechHubResourceState::Discovered
                    },
                });
            }
        }
        entries.sort_by(|a, b| {
            a.service
                .cmp(&b.service)
                .then(a.title.cmp(&b.title))
                .then(a.identity.model_id.cmp(&b.identity.model_id))
                .then(a.identity.implementation.cmp(&b.identity.implementation))
                .then(a.identity.source.cmp(&b.identity.source))
        });
        // Duplicate immutable identities are rejected, not silently mapped to
        // the first matching row (which could install a different revision).
        let mut occurrences = HashMap::new();
        for entry in &entries {
            *occurrences
                .entry((entry.service.clone(), entry.identity.clone()))
                .or_insert(0usize) += 1;
        }
        let original_len = entries.len();
        entries.retain(|entry| occurrences[&(entry.service.clone(), entry.identity.clone())] == 1);
        let rejected = original_len - entries.len();
        let counts = ["tts", "asr", "core", "rag", "else"].map(|service| {
            i32::try_from(
                entries
                    .iter()
                    .filter(|entry| entry.service == service)
                    .count(),
            )
            .unwrap_or(i32::MAX)
        });
        Self {
            entries,
            category_counts: counts,
            discovery_error_count: rejected,
            pending_packages: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_runtime::{
        model_identity::WorkerImplementation, native_speech::NativeSpeechKind,
    };
    use crate::presentation::native_release_catalog::NativeReleaseRow;

    fn native_voice(digest: &str, installed: bool) -> NativeReleaseRow {
        NativeReleaseRow {
            model_id: "shared".into(),
            publisher_id: "publisher".into(),
            manifest_sha256: digest.into(),
            installed,
            display_name: installed.then(|| "Shared Voice".into()),
            package_version: installed.then(|| "1.0.0".into()),
            speech_services: if installed {
                vec![NativeSpeechKind::Tts]
            } else {
                vec![]
            },
            vendor: None,
        }
    }

    #[test]
    fn catalog_identity_keeps_explicit_null_for_unresolved_source() {
        let mut catalog = UnifiedHubCatalog::project(&[native_voice(&"a".repeat(64), true)]);
        catalog.entries[0].identity.source = None;
        let encoded = serde_json::to_value(&catalog.entries[0]).unwrap();
        assert_eq!(
            encoded["identity"].get("source"),
            Some(&serde_json::Value::Null)
        );
    }

    #[test]
    fn native_revisions_have_distinct_exact_identities() {
        let approved = vec![
            native_voice(&"a".repeat(64), true),
            native_voice(&"b".repeat(64), true),
        ];
        let catalog = UnifiedHubCatalog::project(&approved);
        assert_eq!(catalog.category_counts, [2, 0, 0, 0, 0]);
        assert!(
            catalog
                .entries
                .iter()
                .all(|entry| entry.identity.implementation == WorkerImplementation::Rust)
        );
        assert_ne!(catalog.entries[0].identity, catalog.entries[1].identity);
    }

    #[test]
    fn uninstalled_release_cannot_claim_a_service_without_installed_manifest() {
        let catalog = UnifiedHubCatalog::project(&[native_voice(&"a".repeat(64), false)]);
        assert_eq!(catalog.category_counts, [0, 0, 0, 0, 1]);
        assert_eq!(catalog.entries[0].service, "else");
        assert_eq!(catalog.entries[0].state, SpeechHubResourceState::Discovered);
    }

    #[test]
    fn two_services_may_share_one_manifest_without_collapsing_catalog_rows() {
        let mut native = native_voice(&"a".repeat(64), true);
        native.speech_services = vec![NativeSpeechKind::Tts, NativeSpeechKind::Asr];
        let catalog = UnifiedHubCatalog::project(&[native]);
        assert_eq!(catalog.category_counts, [1, 1, 0, 0, 0]);
        assert_ne!(catalog.entries[0].service, catalog.entries[1].service);
    }

    #[test]
    fn conflicting_release_rows_are_all_rejected_in_either_discovery_order() {
        let first = native_voice(&"a".repeat(64), true);
        let mut conflicting = first.clone();
        conflicting.display_name = Some("Different title".into());
        for releases in [
            vec![first.clone(), conflicting.clone()],
            vec![conflicting, first],
        ] {
            let catalog = UnifiedHubCatalog::project(&releases);
            assert!(catalog.entries.is_empty());
            assert_eq!(catalog.category_counts, [0; 5]);
            assert_eq!(catalog.discovery_error_count, 2);
        }
    }
}

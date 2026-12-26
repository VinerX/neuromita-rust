use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    ai_contract::{NativeBackend, PciAddress, TensorRtRuntime},
    retrieval_contract::{FusionMode, RerankPolicy},
};

use super::SettingsError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerGpuIdentity {
    pub pci_address: PciAddress,
    pub vendor_id: u32,
    pub device_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerExecutionPreference {
    pub backend: NativeBackend,
    pub gpu: Option<WorkerGpuIdentity>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TensorRtSettings(pub Option<TensorRtRuntime>);

impl TensorRtSettings {
    pub(super) fn validate(&self) -> Result<(), SettingsError> {
        if let Some(runtime) = &self.0 {
            runtime
                .revision()
                .map_err(|error| SettingsError::Validation(error.to_string()))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledWorkerReference {
    pub model_id: String,
    pub package_id: String,
}

impl InstalledWorkerReference {
    pub(super) fn validate(&self) -> bool {
        crate::ai_contract::model_identity::valid_worker_id(&self.package_id)
            && valid_model_id(&self.model_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeRerankerSelection {
    pub model: InstalledWorkerReference,
    pub weight_per_mille: u16,
    pub limit: usize,
}

impl NativeRerankerSelection {
    pub(crate) fn policy(&self) -> RerankPolicy {
        RerankPolicy {
            alpha: f64::from(self.weight_per_mille) / 1000.0,
            limit: self.limit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeKnowledgeSelection {
    pub embedding: InstalledWorkerReference,
    pub cache_entries: usize,
    pub fusion: FusionMode,
    pub reranker: Option<NativeRerankerSelection>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NativeKnowledgeSettings(pub Option<NativeKnowledgeSelection>);

impl NativeKnowledgeSettings {
    pub(crate) fn validate(&self) -> Result<(), SettingsError> {
        if self.0.as_ref().is_some_and(|selection| {
            !selection.embedding.validate()
                || !(1..=32768).contains(&selection.cache_entries)
                || selection.reranker.as_ref().is_some_and(|reranker| {
                    !reranker.model.validate() || reranker.policy().validate().is_err()
                })
        }) {
            return Err(SettingsError::Validation(
                "invalid native knowledge settings".into(),
            ));
        }
        Ok(())
    }
}

fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 192
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/'))
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NativeWorkerSettings(
    pub(super) BTreeMap<String, BTreeMap<String, WorkerExecutionPreference>>,
);

impl NativeWorkerSettings {
    pub fn for_package(
        &self,
        package: &str,
    ) -> Option<&BTreeMap<String, WorkerExecutionPreference>> {
        self.0.get(package)
    }

    pub(crate) fn set(
        &mut self,
        package: String,
        model: String,
        choice: WorkerExecutionPreference,
    ) {
        self.0.entry(package).or_default().insert(model, choice);
    }

    pub(super) fn validate(&self) -> Result<(), SettingsError> {
        if self.0.len() > 128
            || self.0.iter().any(|(package, models)| {
                !valid_model_id(package)
                    || package.contains('/')
                    || models.len() > 256
                    || models.iter().any(|(model, choice)| {
                        !valid_model_id(model)
                            || choice.gpu.is_some_and(|gpu| {
                                !matches!(
                                    choice.backend,
                                    NativeBackend::Cuda | NativeBackend::Wgpu | NativeBackend::Trt
                                ) || gpu.pci_address.device > 31
                                    || gpu.pci_address.function > 7
                                    || gpu.vendor_id > 0xffff
                                    || gpu.device_id > 0xffff
                            })
                    })
            })
        {
            return Err(SettingsError::Validation(
                "invalid native worker execution preferences".into(),
            ));
        }
        Ok(())
    }
}

//! Canonical settings choices projected from the shared catalog read model.
use super::{ModelCatalog, Receipt};
use neuromita::{
    ai_runtime::{AiService, voice_set::VoiceSetReference},
    settings::{InstalledWorkerReference, SpeechModelReference},
};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Choice<R> {
    pub key: String,
    pub title: String,
    pub reference: R,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SpeechChoice {
    pub model: Choice<SpeechModelReference>,
    pub badge: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SpeechPickerProjection {
    pub choices: Vec<SpeechChoice>,
    pub observed: Option<SpeechModelReference>,
    pub pending: Option<SpeechModelReference>,
    pub selected_available: bool,
    pub loading: bool,
    pub unavailable: bool,
}

impl SpeechPickerProjection {
    pub fn current(&self) -> Option<&SpeechModelReference> {
        self.pending.as_ref().or(self.observed.as_ref())
    }

    pub fn admitted_reference(&self, key: &str) -> Option<&SpeechModelReference> {
        if self.loading || self.pending.is_some() {
            return None;
        }
        self.choices
            .iter()
            .find(|choice| choice.model.key == key)
            .map(|choice| &choice.model.reference)
    }
}

impl ModelCatalog {
    pub(crate) fn speech_picker(
        &self,
        service: AiService,
        observed: Option<SpeechModelReference>,
        pending: Option<SpeechModelReference>,
        loading: bool,
    ) -> SpeechPickerProjection {
        let choices = self.speech_choices(service);
        let unavailable = !loading
            && pending.is_none()
            && choices.is_empty()
            && self.catalog_observation.error().is_some();
        let selected_available = observed
            .as_ref()
            .is_some_and(|selected| self.speech_available(service, selected));
        SpeechPickerProjection {
            choices,
            observed,
            pending,
            selected_available,
            loading,
            unavailable,
        }
    }

    pub(crate) fn speech_choices(&self, service: AiService) -> Vec<SpeechChoice> {
        let mut seen = HashSet::new();
        let mut choices = Vec::new();
        for model in self.packages.iter().flat_map(|p| &p.models) {
            for receipt in model
                .receipts
                .iter()
                .filter(|r| r.service == service && r.selectable)
            {
                let reference = SpeechModelReference::rust(
                    &receipt.reference.model_id,
                    &receipt.reference.package_id,
                );
                let key = reference.variant_key();
                if seen.insert(key.clone()) {
                    choices.push(SpeechChoice {
                        model: Choice {
                            key,
                            title: model.title.clone(),
                            reference,
                        },
                        badge: model
                            .execution
                            .as_ref()
                            .map(|(backend, _, _)| backend.as_str().to_uppercase()),
                    });
                }
            }
        }
        choices
    }

    pub(crate) fn has_selectable_models(&self, service: AiService) -> bool {
        self.packages
            .iter()
            .flat_map(|p| &p.models)
            .flat_map(|m| &m.receipts)
            .any(|r| r.service == service && r.selectable)
    }

    pub(crate) fn speech_available(
        &self,
        service: AiService,
        selected: &SpeechModelReference,
    ) -> bool {
        self.packages
            .iter()
            .flat_map(|p| &p.models)
            .flat_map(|m| &m.receipts)
            .any(|r| {
                r.service == service
                    && r.selectable
                    && r.reference.model_id == selected.model_id
                    && selected.source_key() == Some(r.reference.package_id.as_str())
            })
    }

    pub(crate) fn selectable_receipt(
        &self,
        service: AiService,
        reference: &InstalledWorkerReference,
    ) -> Option<&Receipt> {
        self.packages
            .iter()
            .flat_map(|p| &p.models)
            .flat_map(|m| &m.receipts)
            .find(|r| r.service == service && r.selectable && &r.reference == reference)
    }

    pub(crate) fn knowledge_choices(
        &self,
        service: AiService,
    ) -> Vec<Choice<InstalledWorkerReference>> {
        let mut seen = HashSet::new();
        let mut choices = Vec::new();
        for model in self.packages.iter().flat_map(|p| &p.models) {
            for receipt in model
                .receipts
                .iter()
                .filter(|r| r.service == service && r.selectable)
            {
                let key = format!(
                    "{}:{}",
                    receipt.reference.package_id, receipt.reference.model_id
                );
                if seen.insert(key.clone()) {
                    choices.push(Choice {
                        key,
                        title: model.title.clone(),
                        reference: receipt.reference.clone(),
                    });
                }
            }
        }
        choices
    }

    pub(crate) fn has_voice_choices(&self) -> bool {
        self.voice_inventory
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .is_some_and(|inventory| !inventory.installed.is_empty())
    }

    pub(crate) fn voice_choices(&self) -> Vec<Choice<VoiceSetReference>> {
        self.voice_inventory
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|inventory| {
                inventory
                    .installed
                    .iter()
                    .map(|r| Choice {
                        key: format!("{}@{}", r.identity.id, r.identity.revision),
                        title: format!("{}, {}, {}", r.name, r.locale, r.version),
                        reference: r.identity.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn available_backends(&self) -> BTreeMap<&'static str, bool> {
        let mut available = BTreeMap::new();
        for backend in self
            .packages
            .iter()
            .flat_map(|p| &p.backends)
            .filter(|b| b.available)
        {
            available
                .entry(backend.title())
                .and_modify(|ready| *ready |= backend.missing.is_none())
                .or_insert(backend.missing.is_none());
        }
        available
    }
}

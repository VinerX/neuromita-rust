use crate::{
    ai_runtime::native_worker_package::IndexedCatalog,
    settings::{ModelRequirement, ProfileRequirements},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ComponentStatus {
    Installed,
    MissingWorker,
    MissingWeights,
    MissingVoiceSet,
    UnsupportedModel,
    IncompatibleBackend,
    MissingRuntime,
    InventoryError,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct ProfileReview {
    pub models: Vec<(ModelRequirement, ComponentStatus)>,
    pub voice_set: Option<(String, ComponentStatus)>,
}

impl ProfileReview {
    pub fn inspect(requirements: &ProfileRequirements, catalog: &IndexedCatalog) -> Self {
        let models = requirements
            .models
            .iter()
            .map(|item| (item.clone(), model_status(item, catalog)))
            .collect();
        let voice_set = requirements.voice_set.as_ref().map(|id| {
            let status = if catalog.voice_sets.iter().any(|set| set.identity.id == *id) {
                ComponentStatus::Installed
            } else if catalog.voice_set_issues.is_empty() {
                ComponentStatus::MissingVoiceSet
            } else {
                ComponentStatus::InventoryError
            };
            (id.clone(), status)
        });
        Self { models, voice_set }
    }
}

fn model_status(item: &ModelRequirement, catalog: &IndexedCatalog) -> ComponentStatus {
    use ComponentStatus::*;
    let Some(plan) = catalog
        .packages
        .iter()
        .find(|p| p.package.package_id == item.worker)
    else {
        return if catalog
            .issues
            .iter()
            .any(|issue| issue.package.package_id == item.worker)
        {
            InventoryError
        } else {
            MissingWorker
        };
    };
    if !plan.package_verified {
        return MissingWorker;
    }
    if !plan.models.iter().any(|m| m.model_id == item.model) {
        return UnsupportedModel;
    }
    if !plan
        .service_installations
        .iter()
        .any(|r| r.package_id == item.worker && r.model_id == item.model && r.weights_ready)
    {
        return MissingWeights;
    }
    let Some(backend) = item.backend.or_else(|| plan.installation_backend()) else {
        return IncompatibleBackend;
    };
    match plan.profile_backend_ready(backend) {
        (false, _) => IncompatibleBackend,
        (true, false) => MissingRuntime,
        (true, true) => Installed,
    }
}

#[test]
fn empty_inventory_reports_missing_components_without_installing() {
    let list = ProfileRequirements {
        models: vec![ModelRequirement {
            worker: "f5-tts".into(),
            model: "f5_tts_ru".into(),
            backend: None,
        }],
        voice_set: Some("ru".into()),
    };
    let review = ProfileReview::inspect(&list, &IndexedCatalog::default());
    assert_eq!(review.models[0].1, ComponentStatus::MissingWorker);
    assert_eq!(
        review.voice_set.unwrap().1,
        ComponentStatus::MissingVoiceSet
    );
}

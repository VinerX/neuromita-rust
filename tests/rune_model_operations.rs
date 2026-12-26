//! Actual GUI operation owner, exercised without a renderer or a transport.
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/model_operations/mod.rs"]
mod model_operations;

use model_operations::{
    HubOperations, ModelOrigin, Pending, PendingOperation, RecipeApply, RecipeResume, RecipeStage,
    WorkerCompletion,
};
use neuromita::{
    ai_runtime::{
        native_worker_recipe::{WorkerRecipePlan, WorkerRecipeSelection},
        native_worker_weights::WorkerModelRequest,
    },
    presentation::ai_hub_catalog::PublishedWorkerPackageKey as Key,
};
use uuid::Uuid;

fn key(id: &str, digest: char) -> Key {
    Key {
        package_id: id.into(),
        archive_sha256: digest.to_string().repeat(64),
    }
}
fn request(key: &Key, id: &str) -> WorkerModelRequest {
    WorkerModelRequest {
        package_id: key.package_id.clone(),
        archive_sha256: key.archive_sha256.clone(),
        model_id: id.into(),
        local_artifacts: Default::default(),
        tensorrt: None,
    }
}
fn selection(key: &Key, replaced: Option<&Key>) -> WorkerRecipeSelection {
    WorkerRecipeSelection {
        package_id: key.package_id.clone(),
        archive_sha256: key.archive_sha256.clone(),
        model_ids: vec!["model".into()],
        include_rvc: false,
        replace_archive: replaced.map(|k| k.archive_sha256.clone()),
    }
}
fn plan(selection: WorkerRecipeSelection) -> Box<WorkerRecipePlan> {
    Box::new(WorkerRecipePlan {
        selection,
        entries: vec![],
        runtimes: vec![],
        pending_rvc: None,
        settings_revision: None,
        inventory_revision: 1,
    })
}
fn begin(owner: &mut HubOperations, kind: Pending, origin: Option<ModelOrigin>) -> Uuid {
    let ticket = Uuid::new_v4();
    assert!(owner.begin(PendingOperation::new(kind, ticket, origin).unwrap()));
    ticket
}

#[test]
fn receipts_are_single_use_and_match_the_admitted_operation_class() {
    let mut owner = HubOperations::default();
    assert!(PendingOperation::new(Pending::Inference, Uuid::new_v4(), None).is_none());
    let ticket = begin(&mut owner, Pending::Refresh, None);
    assert!(!owner.begin(PendingOperation::new(Pending::Stop, Uuid::new_v4(), None).unwrap()));
    assert!(
        owner
            .take_worker(Uuid::new_v4(), WorkerCompletion::Kind(Pending::Refresh))
            .is_none()
    );
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Kind(Pending::Stop))
            .is_none()
    );
    assert!(!owner.take_matching(Pending::Refresh, ticket));
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Kind(Pending::Refresh))
            .is_some()
    );
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Kind(Pending::Refresh))
            .is_none()
    );
    let next = begin(&mut owner, Pending::SpeechSelection, None);
    assert!(owner.take_worker(next, WorkerCompletion::Failed).is_none());
    assert!(!owner.take_matching(Pending::RvcSelection, next));
    assert!(owner.take_matching(Pending::SpeechSelection, next));
    assert!(!owner.take_matching(Pending::SpeechSelection, next));
}

#[test]
fn execution_receipt_uses_admitted_origin_not_the_current_model_browser() {
    let first = key("first", 'a');
    let second = key("second", 'a');
    let mut owner = HubOperations::default();
    let ticket = begin(
        &mut owner,
        Pending::Inference,
        Some(ModelOrigin::from_request(&request(&first, "shared"))),
    );
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Configuration(&first, "other"))
            .is_none()
    );
    let receipt = owner
        .take_worker(ticket, WorkerCompletion::Configuration(&first, "shared"))
        .unwrap();
    let origin = receipt.origin().unwrap();
    assert_eq!(origin.key(), &first);
    assert!(origin.matches_selection(Some(&first), Some("shared")));
    assert!(!origin.matches_selection(Some(&second), Some("shared")));
    assert!(!origin.matches_selection(Some(&key("first", 'b')), Some("shared")));
}

#[test]
fn configuration_and_weight_review_require_exact_archive_and_request() {
    let first = key("first", 'a');
    let stale = key("first", 'b');
    let mut owner = HubOperations::default();
    let origin = ModelOrigin::from_request(&request(&first, "model"));
    let ticket = begin(&mut owner, Pending::Inference, Some(origin.clone()));
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Configuration(&stale, "model"))
            .is_none()
    );
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Configuration(&first, "model"))
            .is_some()
    );
    let ticket = begin(&mut owner, Pending::Review, Some(origin));
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::WeightsReview(&request(&stale, "model"))
            )
            .is_none()
    );
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::WeightsReview(&request(&first, "other"))
            )
            .is_none()
    );
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::WeightsReview(&request(&key("second", 'a'), "model"))
            )
            .is_none()
    );
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::WeightsReview(&request(&first, "model"))
            )
            .is_some()
    );
}

#[test]
fn replacement_recipe_survives_surface_dismissal_and_verifies_new_digest() {
    let old = key("first", 'a');
    let new = key("first", 'b');
    let mut owner = HubOperations::default();
    assert!(owner.start_recipe(old.clone(), None, true));
    let ticket = begin(&mut owner, Pending::RecipePrepare, None);
    owner.dismiss_recipe_presentation(None);
    assert_eq!(owner.pending_ticket(), Some(ticket));
    assert!(owner.recipe_reserved());
    assert!(!owner.recipe().unwrap().review_auto_open);
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::RecipePrepared(&selection(&new, None))
            )
            .is_none()
    );
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::RecipePrepared(&selection(&old, Some(&old)))
            )
            .is_none()
    );
    let selected = selection(&new, Some(&old));
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::RecipePrepared(&selected))
            .is_some()
    );
    let review = plan(selected.clone());
    let expected_revision = review.revision().unwrap();
    assert!(
        owner
            .prepared_recipe(selected.clone(), Ok(review), false)
            .is_none()
    );
    assert_eq!(owner.resume_recipe(&old), Some(RecipeResume::Apply));
    match owner.apply_recipe().unwrap() {
        RecipeApply::Install {
            selection,
            revision,
            license_accepted,
        } => {
            assert_eq!(selection, selected);
            assert_eq!(revision, expected_revision);
            assert!(!license_accepted);
        }
        _ => panic!("expected install"),
    }
    let ticket = begin(&mut owner, Pending::RecipeInstall, None);
    assert_eq!(owner.cancel_ticket(&old), Some(ticket));
    owner.mark_cancelling(&old, ticket);
    assert_eq!(owner.recipe().unwrap().stage, RecipeStage::Cancelling);
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Installed)
            .is_some()
    );
    assert_eq!(
        owner.complete_recipe(Some("warning".into())),
        Some(old.clone())
    );
    assert_eq!(owner.recipe().unwrap().stage, RecipeStage::Complete);
    assert_eq!(owner.recipe().unwrap().error.as_deref(), Some("warning"));
    assert!(owner.verifying_install(&old));
    assert!(!owner.start_recipe(new.clone(), None, false));
    assert_eq!(
        owner.take_verifying().get(&new.package_id),
        Some(&new.archive_sha256)
    );
    assert!(!owner.verifying_install(&old));
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Installed)
            .is_none()
    );
}

#[test]
fn cancelled_preparation_cannot_complete_a_replacement_session() {
    let first = key("first", 'a');
    let second = key("second", 'b');
    let mut owner = HubOperations::default();
    assert!(owner.start_recipe(first.clone(), None, false));
    let ticket = begin(&mut owner, Pending::RecipePrepare, None);
    owner.mark_cancelling(&first, ticket);
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Failed)
            .is_some()
    );
    owner.recipe_failed(Pending::RecipePrepare, "cancelled".into(), false);
    assert_eq!(owner.recipe().unwrap().stage, RecipeStage::Cancelled);
    assert!(owner.start_recipe(second.clone(), None, false));
    let next = begin(&mut owner, Pending::RecipePrepare, None);
    assert!(
        owner
            .take_worker(
                ticket,
                WorkerCompletion::RecipePrepared(&selection(&first, None))
            )
            .is_none()
    );
    assert!(
        owner
            .take_worker(
                next,
                WorkerCompletion::RecipePrepared(&selection(&first, None))
            )
            .is_none()
    );
    let selected = selection(&second, None);
    assert!(
        owner
            .take_worker(next, WorkerCompletion::RecipePrepared(&selected))
            .is_some()
    );
    assert_eq!(
        owner.prepared_recipe(selected.clone(), Ok(plan(selected)), true),
        Some(second.clone())
    );
    assert!(owner.recipe().is_none());
    assert_eq!(
        owner.take_verifying().get(&second.package_id),
        Some(&second.archive_sha256)
    );
}

#[test]
fn edited_recipe_requires_a_review_of_the_current_selection() {
    let key = key("first", 'a');
    let mut owner = HubOperations::default();
    assert!(owner.start_recipe(key.clone(), None, false));
    let ticket = begin(&mut owner, Pending::RecipePrepare, None);
    let selected = selection(&key, None);
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::RecipePrepared(&selected))
            .is_some()
    );
    owner.prepared_recipe(selected.clone(), Ok(plan(selected.clone())), false);
    owner.open_model_menu(&key);
    assert!(!owner.toggle_model("another"));
    assert!(owner.finish_models());
    assert!(matches!(owner.apply_recipe(), Some(RecipeApply::Review)));
    let current = owner.review_recipe().unwrap();
    assert_ne!(selected, current);
    let ticket = begin(&mut owner, Pending::RecipeReview, None);
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::RecipePlan(&selected))
            .is_none()
    );
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::RecipePlan(&current))
            .is_some()
    );
    owner.receive_recipe_plan(plan(current));
    assert!(owner.recipe().unwrap().plan.is_some());
    assert!(owner.defer_recipe());
}

#[test]
fn removal_and_install_receipts_carry_the_admitted_target_and_presentation() {
    let first = key("first", 'a');
    let second = key("second", 'a');
    let mut owner = HubOperations::default();
    let ticket = Uuid::new_v4();
    assert!(PendingOperation::new(Pending::Remove, ticket, None).is_none());
    assert!(PendingOperation::new(Pending::Weights, ticket, None).is_none());
    assert!(
        owner.begin(
            PendingOperation::remove(ticket, first.clone(), Some("model".into()))
                .with_presentation_revision(7)
        )
    );
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::Kind(Pending::Stop))
            .is_none()
    );
    let receipt = owner
        .take_worker(ticket, WorkerCompletion::Kind(Pending::Remove))
        .unwrap();
    let origin = receipt.removal_origin().unwrap();
    assert!(origin.matches_selection(Some(&first), Some("model")));
    assert!(!origin.matches_selection(Some(&first), Some("another")));
    assert!(!origin.matches_selection(Some(&second), Some("model")));
    assert_eq!(receipt.presentation_revision(), Some(7));
    let ticket = Uuid::new_v4();
    assert!(
        owner.begin(
            PendingOperation::new(
                Pending::Weights,
                ticket,
                Some(ModelOrigin::from_request(&request(&first, "model")))
            )
            .unwrap()
            .with_presentation_revision(8)
        )
    );
    let receipt = owner
        .take_worker(ticket, WorkerCompletion::Installed)
        .unwrap();
    assert_eq!(receipt.presentation_revision(), Some(8));
    assert!(
        receipt
            .origin()
            .unwrap()
            .matches_selection(Some(&first), Some("model"))
    );
}

#[test]
fn recipe_publication_revokes_menu_and_plan_aba() {
    let key = key("first", 'a');
    let mut owner = HubOperations::default();
    assert!(owner.start_recipe(key.clone(), None, false));
    let ticket = begin(&mut owner, Pending::RecipePrepare, None);
    let selected = selection(&key, None);
    assert!(
        owner
            .take_worker(ticket, WorkerCompletion::RecipePrepared(&selected))
            .is_some()
    );
    owner.prepared_recipe(selected.clone(), Ok(plan(selected.clone())), false);
    let initial = owner.recipe_publication();
    owner.open_model_menu(&key);
    let menu = owner.recipe_publication();
    assert_ne!(initial, menu);
    assert!(owner.apply_recipe().is_none());
    assert!(!owner.toggle_model("another"));
    assert!(!owner.toggle_model("another"));
    assert_ne!(owner.recipe_publication(), menu);
    assert!(!owner.finish_models());
    let closed = owner.recipe_publication();
    assert_ne!(closed, initial);
    let mut new_plan = plan(selected);
    new_plan.inventory_revision = 2;
    owner.receive_recipe_plan(new_plan);
    assert_ne!(owner.recipe_publication(), closed);
}

//! The real browser owner with Rune's TextEdit, without constructing a window.
#![cfg(feature = "rune-ui")]
#![allow(dead_code, unused_imports)]

#[path = "../src/bin/neuromita-rune/model_catalog/mod.rs"]
pub(crate) mod model_catalog;
mod desktop {
    pub(crate) use crate::model_catalog;
}
#[path = "../src/bin/neuromita-rune/features/model_browser/mod.rs"]
mod model_browser;
#[path = "../src/bin/neuromita-rune/features/model_operations/mod.rs"]
mod model_operations;

use model_browser::{Category, Confirm, DetailMenu, DetailTab, HubBrowser};
use model_catalog::{Backend, Key, Model, ModelCatalog, Package};
use model_operations::{HubOperations, ModelOrigin, Pending, PendingOperation, WorkerCompletion};
use neuromita::{
    ai_runtime::{native_model::NativeBackend, native_worker_package::IndexedModelReadiness},
    character::CharacterId,
    settings::InferenceParameter,
};
use uuid::Uuid;

fn package(id: &str, digest: char, model: &str) -> Package {
    Package {
        key: Key {
            package_id: id.into(),
            archive_sha256: digest.to_string().repeat(64),
        },
        title: id.into(),
        version: "1".into(),
        verified: true,
        supported: true,
        bytes: 42,
        rvc_available: false,
        allows_recipe_model_selection: false,
        preferred_model: Some(model.into()),
        preferred_backend: Some(NativeBackend::Cpu),
        models: vec![Model {
            id: model.into(),
            title: model.into(),
            language: "ru".into(),
            readiness: IndexedModelReadiness {
                available: true,
                package_installed: true,
                weights_ready: true,
                execution_configured: true,
                execution_suggested: false,
                dependencies_ready: true,
                selectable: true,
                selected: false,
                worker_ready: true,
                diagnostics: vec![],
            },
            receipts: vec![],
            execution: Some((NativeBackend::Cpu, None, true)),
            inference: Default::default(),
            artifacts: vec![("weights".into(), true)],
            automatic_download: true,
        }],
        backends: vec![Backend {
            id: NativeBackend::Cpu,
            gpu: false,
            available: true,
            adapters: vec![],
            missing: None,
            errors: vec![],
        }],
    }
}

fn catalog() -> ModelCatalog {
    ModelCatalog::fixture(
        vec![],
        vec![
            package("f5-tts", 'a', "shared"),
            package("omnivoice", 'a', "shared"),
            package("silero-tts", 'a', "v5_ru"),
        ],
    )
}

#[test]
fn same_model_reselection_never_revives_retired_parameter_lens() {
    let catalog = catalog();
    let first = catalog.packages()[0].key.clone();
    let other = catalog.packages()[1].key.clone();
    let mut browser = HubBrowser::default();
    browser.select_package(&catalog, first.clone());
    let original = browser.detail_scope();
    browser
        .parameter_edit(false, &original, InferenceParameter::Steps)
        .unwrap()
        .replace_text("12");
    assert!(browser.has_draft_changes(&catalog));
    assert!(
        browser
            .parameter_edit(true, &original, InferenceParameter::Steps)
            .is_none()
    );
    browser.select_package(&catalog, other);
    assert!(
        browser
            .parameter_edit(false, &original, InferenceParameter::Steps)
            .is_none()
    );
    browser.select_package(&catalog, first.clone());
    assert!(
        browser
            .parameter_edit(false, &original, InferenceParameter::Steps)
            .is_none()
    );
    let current = browser.detail_scope();
    assert_eq!(browser.parameters()[&InferenceParameter::Steps].text, "32");
    assert!(
        browser
            .parameter_edit(false, &current, InferenceParameter::TokenLimit)
            .is_none()
    );
    assert!(
        !browser
            .parameters()
            .contains_key(&InferenceParameter::TokenLimit)
    );
    browser.select_package(&catalog, first);
    assert!(
        browser
            .parameter_edit(false, &current, InferenceParameter::Steps)
            .is_none()
    );
}

#[test]
fn tab_menu_modal_and_surface_aba_do_not_revive_callbacks() {
    let catalog = catalog();
    let mut browser = HubBrowser::default();
    browser.select_package(&catalog, catalog.packages()[0].key.clone());
    let initial = browser.detail_scope();
    browser.set_detail_tab(DetailTab::Resources);
    browser.set_detail_tab(DetailTab::Parameters);
    assert!(!browser.admits_detail(false, &initial));
    let before_menu = browser.detail_scope();
    browser.set_detail_menu(Some(DetailMenu::Backend));
    let menu = browser.detail_scope();
    browser.set_detail_menu(None);
    browser.set_detail_menu(Some(DetailMenu::Backend));
    assert!(!browser.admits_detail(false, &menu));
    assert!(!browser.admits_detail(false, &before_menu));
    let before_modal = browser.detail_scope();
    browser.set_confirmation(Some(Confirm::Execution));
    let modal = browser.detail_scope();
    assert!(matches!(
        browser.take_confirmation(),
        Some(Confirm::Execution)
    ));
    browser.set_confirmation(Some(Confirm::Execution));
    assert!(!browser.matches_detail(&modal));
    assert!(!browser.matches_detail(&before_modal));
    let before_leave = browser.detail_scope();
    browser.dismiss_surface();
    assert!(browser.confirmation().is_none());
    assert!(browser.detail_menu().is_none());
    assert!(!browser.matches_detail(&before_leave));
    assert_eq!(browser.selected(), Some(&catalog.packages()[0].key));
}

#[test]
fn artifact_edits_invalidate_review_and_same_path_aba() {
    let catalog = catalog();
    let key = catalog.packages()[0].key.clone();
    let mut browser = HubBrowser::default();
    browser.select_package(&catalog, key.clone());
    browser.set_detail_tab(DetailTab::Resources);
    browser.set_review(Some((browser.request(&catalog).unwrap(), 10)));
    assert!(browser.reviewed(&catalog));
    let foreign = catalog.packages()[1].key.clone();
    browser.change_artifact(
        false,
        &foreign,
        "shared",
        "weights".into(),
        Some("wrong".into()),
    );
    assert!(browser.reviewed(&catalog));
    let scope = browser.detail_scope();
    browser.change_artifact(
        false,
        &key,
        "shared",
        "weights".into(),
        Some("local".into()),
    );
    browser.change_artifact(false, &key, "shared", "weights".into(), None);
    assert!(browser.paths().is_empty());
    assert!(!browser.reviewed(&catalog));
    assert!(!browser.admits_detail(false, &scope));
}

#[test]
fn catalog_reconciliation_preserves_drafts_until_the_actual_revision_changes() {
    let mut catalog = catalog();
    let first = catalog.packages()[0].key.clone();
    let mut browser = HubBrowser::default();
    browser.select_package(&catalog, first.clone());
    let scope = browser.detail_scope();
    browser
        .parameter_edit(false, &scope, InferenceParameter::Steps)
        .unwrap()
        .replace_text("17");
    assert!(!browser.reconcile_catalog(&catalog));
    assert!(browser.matches_detail(&scope));
    assert_eq!(browser.parameters()[&InferenceParameter::Steps].text, "17");
    browser.set_confirmation(Some(Confirm::Execution));
    catalog.fixture_packages_mut()[0].key.archive_sha256 = "b".repeat(64);
    assert!(browser.reconcile_catalog(&catalog));
    assert!(browser.confirmation().is_none());
    assert_ne!(browser.selected(), Some(&first));
    assert_eq!(browser.selected(), Some(&catalog.packages()[0].key));
    assert_eq!(browser.parameters()[&InferenceParameter::Steps].text, "32");
    assert!(!browser.matches_detail(&scope));
    catalog.fixture_packages_mut().remove(0);
    browser.reconcile_catalog(&catalog);
    assert!(browser.selected().is_none());
    assert!(browser.parameters().is_empty());
}

#[test]
fn voice_pitch_edit_is_scoped_to_silero_character_and_tab() {
    let catalog = catalog();
    let mut browser = HubBrowser::default();
    browser.select_package(&catalog, catalog.packages()[0].key.clone());
    assert!(
        browser
            .pitch_edit(&catalog, false, &browser.detail_scope())
            .is_none()
    );
    browser.select_package(&catalog, catalog.packages()[2].key.clone());
    let scope = browser.detail_scope();
    browser
        .pitch_edit(&catalog, false, &scope)
        .unwrap()
        .replace_text("5");
    browser.change_voice_character(&catalog, CharacterId::Kind);
    assert!(matches!(
        browser.take_confirmation(),
        Some(Confirm::Character(CharacterId::Kind))
    ));
    browser.reset_voice_character(&catalog, CharacterId::Kind);
    assert!(browser.pitch_edit(&catalog, false, &scope).is_none());
    assert_eq!(browser.voice_pitch().text, "0");
    let current = browser.detail_scope();
    assert!(browser.pitch_edit(&catalog, true, &current).is_none());
    assert!(browser.pitch_edit(&catalog, false, &current).is_some());
}

#[test]
fn dismissal_retires_presentation_but_not_admitted_operation() {
    let catalog = catalog();
    let mut browser = HubBrowser::default();
    let key = catalog.packages()[0].key.clone();
    browser.select_package(&catalog, key.clone());
    let mut operations = HubOperations::default();
    let ticket = Uuid::new_v4();
    let operation = PendingOperation::new(
        Pending::Review,
        ticket,
        Some(ModelOrigin::from_request(
            &browser.request(&catalog).unwrap(),
        )),
    )
    .unwrap()
    .with_presentation_revision(browser.presentation_revision());
    assert!(operations.begin(operation));
    browser.dismiss_surface();
    browser.select_package(&catalog, key);
    let request = browser.request(&catalog).unwrap();
    let receipt = operations
        .take_worker(ticket, WorkerCompletion::WeightsReview(&request))
        .unwrap();
    assert!(
        receipt
            .origin()
            .unwrap()
            .matches_selection(browser.selected(), browser.model_id())
    );
    assert_ne!(
        receipt.presentation_revision(),
        Some(browser.presentation_revision())
    );
    assert!(operations.pending_ticket().is_none());
    assert!(
        operations
            .take_worker(ticket, WorkerCompletion::WeightsReview(&request))
            .is_none()
    );
}

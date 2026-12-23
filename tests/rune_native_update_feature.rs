//! Actual GUI update admission ledger, independent of renderer and desktop transport.
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/native_update.rs"]
mod native_update;

use native_update::{NativeUpdateUi, Operation};
use neuromita::updater::check::{NativeDownloadResult as Download, NativeUpdateResult as Check};
use uuid::Uuid;

fn receipt() -> Download {
    Download::Verified {
        tag: "v9.0.0".into(),
        asset_name: "fixture.zip".into(),
        sha256: "a".repeat(64),
        size: 1234,
        reused: true,
    }
}
fn downloaded(ui: &mut NativeUpdateUi) {
    let check = Uuid::new_v4();
    assert!(ui.begin_check(check));
    assert!(ui.observe_checked(
        check,
        Ok(Check::Available {
            tag: "v9.0.0".into(),
            asset_name: "fixture.zip".into()
        })
    ));
    let download = Uuid::new_v4();
    assert!(ui.begin_download(download));
    assert!(ui.observe_downloaded(download, Ok(receipt())));
}

#[test]
fn exact_phase_and_single_flight() {
    let mut ui = NativeUpdateUi::default();
    let check = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    assert!(!ui.begin_download(foreign));
    assert!(!ui.begin_prepare(foreign));
    assert!(ui.begin_check(check));
    let epoch = ui.epoch();
    assert!(!ui.begin_check(foreign));
    assert!(!ui.observe_downloaded(check, Ok(receipt())));
    assert!(!ui.observe_checked(foreign, Ok(Check::NotPublished)));
    assert!(ui.admits(epoch));
    assert_eq!(ui.pending(), Some(Operation::Check(check)));
    assert!(ui.observe_checked(
        check,
        Ok(Check::Available {
            tag: "v9.0.0".into(),
            asset_name: "fixture.zip".into()
        })
    ));
    assert!(!ui.admits(epoch));
    assert!(ui.can_download());
    assert!(!ui.observe_checked(check, Ok(Check::NotPublished)));
    assert!(ui.begin_download(foreign));
    assert!(!ui.observe_checked(foreign, Ok(Check::NotPublished)));
    assert!(!ui.begin_download(check));
    assert!(ui.observe_downloaded(foreign, Ok(receipt())));
    assert!(ui.can_install());
}

#[test]
fn review_generation_is_not_receipt_equality() {
    let mut ui = NativeUpdateUi::default();
    downloaded(&mut ui);
    let before = ui.epoch();
    ui.open_review();
    let first = ui.epoch();
    assert!(!ui.admits(before));
    assert_eq!(ui.reviewed(), Some(&receipt()));
    ui.close_review();
    assert!(!ui.admits(first));
    ui.open_review();
    assert!(!ui.admits(first));
    assert_eq!(ui.reviewed(), Some(&receipt()));
    let confirm = ui.epoch();
    let ticket = Uuid::new_v4();
    assert!(ui.begin_prepare(ticket));
    assert!(!ui.admits(confirm));
    assert!(!ui.begin_prepare(Uuid::new_v4()));
    assert!(!ui.finish_prepare(Uuid::new_v4()));
    ui.close_review(); // Navigation retires local actions, not the admitted preparation.
    assert_eq!(ui.pending(), Some(Operation::Prepare(ticket)));
    assert!(ui.finish_prepare(ticket));
    assert!(!ui.finish_prepare(ticket));
}

#[test]
fn interruption_does_not_accept_old_completion_or_review() {
    let mut ui = NativeUpdateUi::default();
    downloaded(&mut ui);
    ui.open_review();
    let scope = ui.epoch();
    let prepare = Uuid::new_v4();
    assert!(ui.begin_prepare(prepare));
    ui.interrupted("lost connection");
    assert_eq!(ui.error(), Some("lost connection"));
    assert!(!ui.admits(scope));
    assert!(ui.review().is_none());
    assert!(!ui.finish_prepare(prepare));
    let retry = Uuid::new_v4();
    assert!(ui.begin_check(retry));
    assert!(!ui.finish_prepare(prepare));
    assert_eq!(ui.pending(), Some(Operation::Check(retry)));
    ui.interrupted("retry interrupted");
    assert!(matches!(ui.checked(), Some(Err(error)) if error == "retry interrupted"));
    assert!(!ui.observe_checked(retry, Ok(Check::NotPublished)));
}

#[test]
fn admitted_manual_check_satisfies_startup_and_only_matching_results_change_notice() {
    let mut ui = NativeUpdateUi::default();
    assert!(ui.startup_due());
    let manual = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    assert!(ui.begin_check(manual));
    assert!(!ui.startup_due());
    let available = Ok(Check::Available {
        tag: "v9.0.0".into(),
        asset_name: "fixture.zip".into(),
    });
    assert!(!ui.home_notice_changed(foreign, &available));
    assert!(ui.home_notice_changed(manual, &available));
    assert!(ui.observe_checked(manual, available.clone()));
    assert_eq!(ui.available_version(), Some("v9.0.0"));
    let refresh = Uuid::new_v4();
    assert!(ui.begin_check(refresh));
    assert!(!ui.home_notice_changed(refresh, &available));
    assert!(ui.home_notice_changed(refresh, &Ok(Check::NotPublished)));
    ui.interrupted("lost connection");
    assert!(ui.available_version().is_none());
    assert!(!ui.startup_due());
    assert!(!ui.observe_checked(refresh, available));
    assert!(NativeUpdateUi::default().startup_due());
}

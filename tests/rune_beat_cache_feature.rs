//! Actual GUI Beat Cache admission and folder lease, without renderer or transport.
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/beat_cache.rs"]
mod beat_cache;

use beat_cache::{BeatCacheUi, ProgressChange};
use neuromita::{music::batch::BatchSummary, settings::BeatSettings};
use uuid::Uuid;

#[test]
fn operation_kind_ticket_and_live_progress_are_independent() {
    let mut ui = BeatCacheUi::default();
    let refresh = Uuid::new_v4();
    let index = Uuid::new_v4();
    let first = BatchSummary {
        scanned: 1,
        ..Default::default()
    };
    let second = BatchSummary {
        scanned: 2,
        generated: 1,
        ..Default::default()
    };
    assert!(ui.begin(refresh, false));
    assert!(!ui.begin(index, true));
    assert_eq!(
        ui.observe_progress(refresh, first),
        ProgressChange::Unchanged
    );
    assert!(!ui.finish(refresh, Some(Ok(first)), Err("wrong kind".into())));
    assert!(ui.finish(refresh, None, Err("fixture".into())));
    assert!(ui.begin(index, true));
    let epoch = ui.epoch();
    assert_eq!(
        ui.observe_progress(refresh, first),
        ProgressChange::Unchanged
    );
    assert_eq!(
        ui.observe_progress(index, first),
        ProgressChange::Structural
    );
    assert_eq!(ui.observe_progress(index, first), ProgressChange::Unchanged);
    assert_eq!(ui.observe_progress(index, second), ProgressChange::Live);
    assert_eq!(ui.epoch(), epoch);
    assert!(!ui.finish(index, None, Err("wrong kind".into())));
    assert!(ui.finish(index, Some(Ok(second)), Err("fixture".into())));
    assert_ne!(ui.epoch(), epoch);
    assert_eq!(ui.summary(), Some(second));
    assert!(matches!(ui.result(), Some(Ok(summary)) if *summary == second));
    assert_eq!(ui.observe_progress(index, first), ProgressChange::Unchanged);
}

#[test]
fn cancel_belongs_to_admitted_index_not_current_ui_action() {
    let mut ui = BeatCacheUi::default();
    let first = Uuid::new_v4();
    let next = Uuid::new_v4();
    assert!(ui.begin(first, true));
    assert!(!ui.cancellation_requested(next));
    assert!(ui.cancellation_requested(first));
    assert!(ui.cancelling());
    assert!(!ui.cancellation_requested(first));
    ui.retire_surface();
    assert_eq!(ui.ticket(), Some(first));
    assert!(ui.finish(first, Some(Err("cancelled".into())), Err("fixture".into())));
    assert!(ui.begin(next, true));
    assert!(!ui.cancellation_requested(first));
    assert!(!ui.finish(first, Some(Ok(Default::default())), Err("late".into())));
    assert!(ui.can_cancel(next));
    ui.interrupt();
    assert!(!ui.can_cancel(next));
    assert!(!ui.finish(next, Some(Err("late".into())), Err("late".into())));
}

#[test]
fn folder_lease_survives_cache_receipts_but_not_surface_retirement() {
    let mut ui = BeatCacheUi::default();
    let first = Uuid::new_v4();
    let next = Uuid::new_v4();
    let refresh = Uuid::new_v4();
    let expected = BeatSettings::default();
    let scope = ui.folder_epoch();
    assert!(ui.begin_folder(first, expected.clone()));
    assert!(!ui.begin_folder(next, expected.clone()));
    assert!(ui.begin(refresh, false));
    assert!(ui.finish(refresh, None, Err("fixture".into())));
    assert_eq!(ui.folder_epoch(), scope);
    assert!(ui.folder_pending());
    ui.retire_surface();
    assert_ne!(ui.folder_epoch(), scope);
    assert!(!ui.folder_pending());
    assert!(ui.begin_folder(next, expected.clone()));
    assert!(ui.finish_folder(first).is_none());
    assert!(ui.folder_pending());
    assert_eq!(ui.finish_folder(next), Some(expected));
    assert!(ui.finish_folder(next).is_none());
}

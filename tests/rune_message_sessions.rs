//! Production message session and per-row disclosure admission without renderer codegen.
#![allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/chat/disclosure.rs"]
mod disclosure;
#[path = "../src/bin/neuromita-rune/features/chat/message_session.rs"]
mod message_session;
#[path = "../src/bin/neuromita-rune/features/session.rs"]
mod session;
use message_session::RowDisclosures;
use neuromita::timeline::EventId;
use session::SessionSlot;
use uuid::Uuid;

#[test]
fn identical_menu_reopening_has_a_distinct_session() {
    let mut slot = SessionSlot::default();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let event = EventId::new();
    let anchor = (event, 0, [10, 20]);
    slot.open(first, anchor);
    assert!(slot.close(first));
    slot.open(second, anchor);
    assert!(!slot.close(first));
    assert!(slot.at_mut(first).is_none());
    assert_eq!(slot.read(), Some((second, &anchor)));
}

#[test]
fn editor_receipt_rebind_preserves_draft_and_retires_old_lenses() {
    let mut slot = SessionSlot::default();
    let editor = Uuid::new_v4();
    let receipt = Uuid::new_v4();
    slot.open(editor, String::from("draft"));
    assert!(slot.rebind(editor, receipt));
    assert!(slot.at_mut(editor).is_none());
    assert!(!slot.rebind(editor, Uuid::new_v4()));
    assert!(!slot.close(editor));
    assert_eq!(slot.at(receipt).unwrap(), "draft");
    slot.at_mut(receipt).unwrap().push_str(" after abort");
    let retry = Uuid::new_v4();
    assert!(slot.rebind(receipt, retry));
    assert!(!slot.close(receipt));
    assert_eq!(slot.at(retry).unwrap(), "draft after abort");
    assert!(slot.close(retry));
    assert!(slot.is_none());
}

#[test]
fn image_session_replacement_and_observation_retire_receipts() {
    let mut slot = SessionSlot::default();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let event = EventId::new();
    slot.open(first, (event, None::<String>));
    slot.open(second, (event, None));
    assert!(slot.at_mut(first).is_none());
    assert!(!slot.close(first));
    slot.at_mut(second).unwrap().1 = Some("decoded".into());
    slot.retain(|(id, _)| *id == event);
    assert_eq!(slot.at(second).unwrap().1.as_deref(), Some("decoded"));
    slot.retain(|_| false);
    assert!(slot.at_mut(second).is_none());
}

#[test]
fn row_disclosure_rejects_duplicate_and_close_open_aba() {
    let mut rows = RowDisclosures::default();
    let event = EventId::new();
    let initial = rows.publication(event);
    assert!(!initial.value());
    assert!(rows.toggle(event, initial));
    let open = rows.publication(event);
    assert!(open.value());
    assert!(!rows.toggle(event, initial));
    assert!(rows.toggle(event, open));
    let closed = rows.publication(event);
    assert!(!closed.value());
    assert_ne!(closed.generation(), initial.generation());
    assert!(!rows.toggle(event, initial));
    assert!(rows.toggle(event, closed));
    assert!(!rows.toggle(event, open));
}

#[test]
fn independent_rows_and_disclosure_kinds_do_not_invalidate_each_other() {
    let mut structured = RowDisclosures::default();
    let mut media = RowDisclosures::default();
    let (a, b) = (EventId::new(), EventId::new());
    let initial_b = structured.publication(b);
    let initial_media_a = media.publication(a);
    assert!(structured.toggle(a, structured.publication(a)));
    assert_eq!(structured.publication(b), initial_b);
    assert_eq!(media.publication(a), initial_media_a);
    assert!(media.toggle(a, initial_media_a));
    structured.retain(|id| id != a);
    assert!(!structured.publication(a).value());
    assert!(media.publication(a).value());
}

#[test]
fn native_picker_single_flight_and_exact_completion() {
    let mut slot = SessionSlot::default();
    let first = slot.try_open("import").unwrap();
    assert!(slot.try_open("export").is_none());
    assert_eq!(slot.take(Uuid::new_v4()), None);
    assert_eq!(slot.take(first), Some("import"));
    assert_eq!(slot.take(first), None);
    assert!(slot.is_none());
}

#[test]
fn native_picker_retirement_and_owner_recreation_reject_old_result() {
    let mut slot = SessionSlot::default();
    let old = slot.try_open("same").unwrap();
    slot.clear();
    let next = slot.try_open("same").unwrap();
    assert_ne!(old, next);
    assert_eq!(slot.take(old), None);
    let mut new_owner = SessionSlot::default();
    let current = new_owner.try_open("same").unwrap();
    assert_eq!(new_owner.take(next), None);
    assert_eq!(new_owner.take(current), Some("same"));
}

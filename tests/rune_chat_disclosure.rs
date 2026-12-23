//! Execute the production disclosure and roster models without Rune renderer codegen.
#![allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/chat/disclosure.rs"]
mod disclosure;
use disclosure::{Disclosure, InspectorTab, InspectorView, RosterMenu};
use neuromita::{character::CharacterId, presentation::ChatRoster};

#[test]
fn inspector_rejects_close_open_and_tab_aba() {
    let mut model = Disclosure::<InspectorView>::default();
    let initial = model.publication();
    let debug = InspectorView {
        open: true,
        tab: InspectorTab::Debug,
    };
    assert!(model.set(debug));
    let first = model.publication();
    assert!(!model.admits(initial));
    assert!(!model.set(debug));
    assert!(model.admits(first));
    model.set(InspectorView {
        open: false,
        ..debug
    });
    model.set(debug);
    assert!(!model.admits(first));
    let second = model.publication();
    model.set(InspectorView {
        tab: InspectorTab::Session,
        ..debug
    });
    model.set(debug);
    assert!(!model.admits(second));
    assert!(model.admits(model.publication()));
}

#[test]
fn attachment_disclosure_retires_even_on_identical_visible_value() {
    let mut model = Disclosure::<bool>::default();
    model.set(true);
    let open = model.publication();
    model.set(false);
    model.set(true);
    assert!(!model.admits(open));
    let current = model.publication();
    model.retire();
    assert!(model.view());
    assert!(!model.admits(current));
}

#[test]
fn roster_rejects_stale_membership_and_finish_preserves_newer_draft() {
    let mut model = RosterMenu::default();
    let roster = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();
    assert!(model.begin(model.publication(), roster));
    let first = model.publication();
    assert!(model.toggle_member(first, CharacterId::Kind, true));
    assert!(!model.toggle_member(first, CharacterId::Kind, false));
    assert_eq!(model.finish(first, CharacterId::Crazy), None);
    assert!(model.open());
    assert!(!model.toggle_member(model.publication(), CharacterId::Crazy, true));
    assert!(model.toggle_member(model.publication(), CharacterId::Cappie, false));
    assert_eq!(
        model.finish(model.publication(), CharacterId::Crazy),
        Some(ChatRoster::new([CharacterId::Crazy, CharacterId::Cappie]).unwrap())
    );
    assert!(!model.open());
    assert!(model.draft().is_none());
}

#[test]
fn roster_reopen_and_mode_changes_retire_old_actions() {
    let mut model = RosterMenu::default();
    let single = ChatRoster::single(CharacterId::Crazy);
    let closed = model.publication();
    assert!(model.begin(closed, single));
    let open = model.publication();
    assert!(model.toggle_group(open, false, single));
    assert_eq!(model.select(open, CharacterId::Kind), None);
    assert_eq!(model.select(model.publication(), CharacterId::Kind), None);
    assert!(model.toggle_member(model.publication(), CharacterId::Kind, false));
    let old_group = model.publication();
    model.dismiss();
    assert!(model.draft().is_none());
    assert!(!model.begin(closed, single));
    assert!(model.begin(model.publication(), single));
    assert_eq!(model.finish(old_group, CharacterId::Crazy), None);
    assert_eq!(
        model.select(model.publication(), CharacterId::Kind),
        Some(ChatRoster::single(CharacterId::Kind))
    );
}

//! Execute the production shell projection and PTT transport lease without native renderer codegen.
#![allow(dead_code)]
#[path = "../src/bin/neuromita-rune/ptt_hold.rs"]
mod ptt_hold;
#[path = "../src/bin/neuromita-rune/shell_route.rs"]
mod shell_route;
use neuromita::settings::SettingsArea;
use ptt_hold::{Hold, Source};
use shell_route::{Mount, Page, Tab};
use tokio::sync::mpsc;

#[derive(Debug, PartialEq, Eq)]
enum Msg {
    Press,
    Release,
    Other,
}

#[test]
fn overlay_precedence_and_exact_settings_mount() {
    let tab = Tab::Section(SettingsArea::Asr);
    assert_eq!(
        Mount::project(Page::Settings, tab, true, true),
        Mount::Consent
    );
    assert_eq!(
        Mount::project(Page::Settings, tab, false, true),
        Mount::Guide
    );
    assert_eq!(Mount::Guide.page(), None);
    assert_eq!(Mount::Guide.settings(), None);
    assert_eq!(
        Mount::project(Page::Settings, tab, false, false).settings(),
        Some(tab)
    );
    assert_eq!(
        Mount::project(Page::Home, tab, false, false),
        Mount::Page(Page::Home)
    );
}

#[test]
fn direct_transition_and_noop() {
    let old = Mount::Page(Page::Home);
    let target = Mount::Settings(Tab::Section(SettingsArea::Asr));
    let plan = old.transition(target).unwrap();
    assert_eq!(plan.leaving, old);
    assert_eq!(plan.entering, target);
    assert!(target.transition(target).is_none());
    assert_eq!(target.transition(Mount::Guide).unwrap().leaving, target);
    assert_eq!(Mount::Guide.transition(target).unwrap().entering, target);
}

#[test]
fn release_survives_saturated_queue() {
    let (tx, mut rx) = mpsc::channel(2);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Pointer, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert_eq!(rx.try_recv().unwrap(), Msg::Press);
    tx.try_send(Msg::Other).unwrap();
    assert!(tx.try_send(Msg::Other).is_err());
    assert!(hold.finish(0, Some(Source::Pointer), |_| true));
    assert_eq!(rx.try_recv().unwrap(), Msg::Other);
    assert_eq!(rx.try_recv().unwrap(), Msg::Release);
    assert!(rx.try_recv().is_err());
}

#[test]
fn hold_is_atomic_when_capacity_insufficient() {
    let (tx, mut rx) = mpsc::channel(1);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Keyboard, (), &tx, Msg::Press, Msg::Release)
            .is_err()
    );
    assert!(rx.try_recv().is_err());
    assert_eq!(tx.capacity(), 1);
    assert!(!hold.cancel());
}

#[test]
fn atomic_begin_and_release_are_ordered() {
    let (tx, mut rx) = mpsc::channel(2);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Keyboard, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert!(hold.finish(0, None, |_| true));
    assert_eq!(rx.try_recv().unwrap(), Msg::Press);
    assert_eq!(rx.try_recv().unwrap(), Msg::Release);
}

#[test]
fn duplicate_and_foreign_input_do_not_release() {
    let (tx, mut rx) = mpsc::channel(4);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Pointer, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert!(
        !hold
            .begin(0, Source::Keyboard, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert!(!hold.finish(0, Some(Source::Keyboard), |_| true));
    assert_eq!(rx.try_recv().unwrap(), Msg::Press);
    assert!(rx.try_recv().is_err());
    assert!(hold.finish(0, None, |_| true));
    assert!(!hold.finish(0, None, |_| true));
    assert_eq!(rx.try_recv().unwrap(), Msg::Release);
}

#[test]
fn retired_binding_cannot_start_or_release_new_hold() {
    let (tx, mut rx) = mpsc::channel(4);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Pointer, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    hold.retire();
    let next = hold.epoch();
    assert!(
        !hold
            .begin(0, Source::Pointer, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert!(
        hold.begin(next, Source::Pointer, (), &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert!(!hold.finish(0, Some(Source::Pointer), |_| true));
    assert!(hold.finish(next, Some(Source::Pointer), |_| true));
    for value in [Msg::Press, Msg::Release, Msg::Press, Msg::Release] {
        assert_eq!(rx.try_recv().unwrap(), value);
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn drop_publishes_reserved_release() {
    let (tx, mut rx) = mpsc::channel(2);
    {
        let mut hold = Hold::default();
        hold.begin(0, Source::Keyboard, (), &tx, Msg::Press, Msg::Release)
            .unwrap();
    }
    assert_eq!(rx.try_recv().unwrap(), Msg::Press);
    assert_eq!(rx.try_recv().unwrap(), Msg::Release);
}

#[test]
fn disconnected_receiver_rejects_press() {
    let (tx, rx) = mpsc::channel(3);
    drop(rx);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Keyboard, (), &tx, Msg::Press, Msg::Release)
            .is_err()
    );
    assert!(!hold.cancel());
}

#[test]
fn mount_lease_rejects_wrong_surface_and_retired_epoch() {
    use shell_route::MountLease;
    let home = Mount::Page(Page::Home);
    let gallery = Mount::Page(Page::Gallery);
    let asr = Mount::Settings(Tab::Section(SettingsArea::Asr));
    let general = Mount::Settings(Tab::General);
    for wrong in [home, Mount::Guide, Mount::Consent, asr] {
        assert!(MountLease::capture(wrong, gallery, 1).is_none());
    }
    assert!(MountLease::capture(asr, general, 1).is_none());
    let lease = MountLease::capture(gallery, gallery, 1).unwrap();
    assert_eq!(lease.epoch(), 1);
    assert!(lease.admits(gallery, 1));
    assert!(!lease.admits(home, 1));
    assert!(!lease.admits(gallery, 3));
    assert!(
        MountLease::capture(gallery, gallery, 3)
            .unwrap()
            .admits(gallery, 3)
    );
}

#[test]
fn section_lease_rejects_closed_open_aba_and_navigation() {
    use shell_route::{MountLease, SectionLease};
    let mount = Mount::Settings(Tab::General);
    let lease = SectionLease::new(
        MountLease::capture(mount, mount, 3).unwrap(),
        "chat",
        true,
        5,
        true,
    );
    assert!(lease.admits(mount, 3, 5, true));
    assert!(!lease.admits(mount, 3, 6, false));
    assert!(!lease.admits(mount, 3, 7, true));
    assert!(!lease.admits(mount, 4, 5, true));
    assert!(!lease.admits(Mount::Consent, 3, 5, true));
}

#[path = "../src/bin/neuromita-rune/features/guide.rs"]
mod guide;
#[path = "../src/bin/neuromita-rune/components/scoped_scroll.rs"]
mod scoped_scroll;

#[test]
fn guide_publication_retires_on_local_and_durable_changes() {
    use neuromita::{onboarding::GuideChange, settings::GuideLevel};
    let mut model = guide::GuideModel::default();
    let onboarding = model.onboarding_binding(1).unwrap();
    assert_ne!(model.onboarding_binding(2), Some(onboarding));
    model.open();
    assert!(model.onboarding_binding(1).is_none());
    let first = model.manual_binding().unwrap();
    model.select_manual_page(1);
    model.select_manual_page(0);
    let second = model.manual_binding().unwrap();
    assert_eq!(first.manual_generation(), second.manual_generation());
    assert_ne!(first, second);
    model.set_language(Some(true));
    assert_ne!(model.manual_binding(), Some(second));
    let current = model.manual_binding().unwrap();
    let ticket = model.begin(GuideChange::Level(GuideLevel::Full)).unwrap();
    assert_ne!(model.manual_binding(), Some(current));
    assert!(model.begin(GuideChange::Complete).is_none());
    model.invalidate(); // connection changes revoke UI publications, not the offline-capable persistence ticket
    assert!(model.pending());
    assert!(!model.finish_saved(ticket, &GuideChange::Complete));
    assert!(model.finish_saved(ticket, &GuideChange::Level(GuideLevel::Full)));
    assert!(!model.finish_failure(ticket, true));
    assert!(model.close());
    model.open();
    assert_ne!(
        model.manual_binding().unwrap().manual_generation(),
        first.manual_generation()
    );
    assert_eq!(model.manual_page(), Some(0));
    assert!(model.language().is_none());
}

#[test]
fn retired_scroll_callbacks_cannot_touch_the_next_publication() {
    let mut owner = scoped_scroll::ScrollOwner::<(u32, u32)>::default();
    let old = owner.lease();
    old.set((12, 100));
    owner.retire();
    let next = owner.lease();
    assert_eq!(next.read(), Some((12, 100)));
    assert_ne!(next.identity(), old.identity());
    assert!(old.read().is_none());
    old.set((99, 100));
    assert!(old.read().is_none());
    assert_eq!(owner.read(), (12, 100));
    next.set((15, 100));
    assert_eq!(owner.read(), (15, 100));
    drop(owner);
    assert!(next.read().is_none());
}

#[test]
fn static_page_registration_checks_required_routes_and_duplicates() {
    use shell_route::validate_page_registration;
    assert_eq!(validate_page_registration(&Page::ALL, &Page::ALL), Ok(()));
    let mut extended = Page::ALL.to_vec();
    extended.push(Page::ExtensionProbe);
    assert_eq!(validate_page_registration(&extended, &Page::ALL), Ok(()));
    assert_eq!(
        validate_page_registration(&extended, &[Page::ExtensionProbe]),
        Ok(())
    );
    extended.push(Page::Home);
    assert_eq!(
        validate_page_registration(&extended, &Page::ALL),
        Err("duplicate page registration: home".into())
    );
    let missing = Page::ALL
        .into_iter()
        .filter(|page| *page != Page::Settings)
        .collect::<Vec<_>>();
    assert_eq!(
        validate_page_registration(&missing, &Page::ALL),
        Err("missing required page registration: settings".into())
    );
}

#[test]
fn release_binding_cannot_cross_idle_to_listening_hold_replacement() {
    let (tx, mut rx) = mpsc::channel(4);
    let mut hold = Hold::default();
    assert!(
        hold.begin(0, Source::Pointer, 1, &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    let current = 2;
    assert!(
        hold.finish(0, Some(Source::Pointer), |admitted| *admitted == 1
            || current == 1)
    );
    assert!(
        hold.begin(0, Source::Pointer, current, &tx, Msg::Press, Msg::Release)
            .unwrap()
    );
    assert!(
        !hold.finish(0, Some(Source::Pointer), |admitted| *admitted == 1
            || current == 1)
    );
    assert!(hold.finish(0, Some(Source::Pointer), |admitted| *admitted == current));
    for value in [Msg::Press, Msg::Release, Msg::Press, Msg::Release] {
        assert_eq!(rx.try_recv().unwrap(), value);
    }
}

#[test]
fn failed_guide_save_can_only_be_retried_with_matching_receipt() {
    use neuromita::onboarding::GuideChange;
    let mut model = guide::GuideModel::default();
    let original = model.begin(GuideChange::Complete).unwrap();
    assert!(model.finish_failure(original, true));
    assert!(model.retry_required());
    assert!(model.begin(GuideChange::Complete).is_none());
    let retry = model.begin_retry().unwrap();
    assert!(!model.finish_saved(original, &GuideChange::Complete));
    assert!(model.finish_failure(retry, true));
    let retry = model.begin_retry().unwrap();
    assert!(model.finish_saved(retry, &GuideChange::Complete));
    assert!(!model.retry_required());
    assert!(!model.finish_failure(retry, true));
}

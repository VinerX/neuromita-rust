//! Actual pure resource owners and filesystem cursor, without a renderer or root State.
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/gallery.rs"]
mod gallery;
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/logs.rs"]
pub mod logs;
mod features {
    pub use crate::logs;
}
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/log_reader.rs"]
mod log_reader;
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/releases.rs"]
mod releases;

use gallery::{Action, Gallery, Photo};
use logs::{LogDelta, Logs, MAX_BYTES, MAX_LINES, Projection, ReadPlan};
use neuromita::{
    presentation::{ReleaseLoadState, ReleasesSnapshot},
    releases::ReleaseRecord,
};
use releases::{ReleaseUi, Surface};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use uuid::Uuid;

fn photo(i: usize) -> Photo {
    Photo {
        path: PathBuf::from(format!("photo-{i}.png")),
        modified: SystemTime::UNIX_EPOCH,
        bytes: i as u64,
    }
}

#[test]
fn gallery_page_selection_and_aba_callbacks() {
    let mut g = Gallery::default();
    g.replace(Ok((0..40).map(photo).collect()));
    assert_eq!(
        g.visible_indices().collect::<Vec<_>>(),
        (0..16).collect::<Vec<_>>()
    );
    let first = g.epoch();
    assert!(g.act(first, Action::Page(1)));
    assert!(!g.act(first, Action::Reverse));
    let second = g.epoch();
    assert!(!g.select(second, &photo(0)));
    assert!(g.select(second, &photo(17)));
    assert!(!g.select(second, &photo(18)));
    let original = g.epoch();
    assert_eq!(
        g.open_path(original, &photo(17)),
        Some(photo(17).path.as_path())
    );
    assert!(g.act(original, Action::Step(1)));
    assert!(!g.act(original, Action::Close));
    assert!(g.act(g.epoch(), Action::Step(-1)));
    assert_eq!(g.selected(), Some(17));
    assert!(g.open_path(original, &photo(17)).is_none());
    assert!(g.act(g.epoch(), Action::Close));
    assert!(g.act(g.epoch(), Action::Reverse));
    assert_eq!(
        g.visible_indices().collect::<Vec<_>>(),
        (24..40).rev().collect::<Vec<_>>()
    );
    assert!(g.act(g.epoch(), Action::Page(2)));
    g.replace(Ok(vec![photo(0)]));
    assert_eq!(g.page(), 0);
    assert_eq!(g.visible_indices().collect::<Vec<_>>(), vec![0]);
}

#[test]
fn gallery_scan_ticket_follows_exact_source_not_path_equality() {
    let mut g = Gallery::default();
    let a = PathBuf::from("a");
    let b = PathBuf::from("b");
    assert!(g.bind(a.clone()));
    let old = Uuid::new_v4();
    let new = Uuid::new_v4();
    assert_eq!(g.begin_scan(old), Some(a.clone()));
    assert!(g.begin_scan(new).is_none());
    assert!(!g.bind(a.clone()));
    assert!(g.loading());
    assert!(g.bind(b));
    assert!(g.bind(a.clone()));
    assert_eq!(g.begin_scan(new), Some(a));
    assert!(!g.complete_scan(old, Ok(vec![photo(1)])));
    assert!(g.loading());
    g.leave();
    assert!(
        g.complete_scan(new, Ok(vec![photo(2)])),
        "authorized read may finish while hidden"
    );
    assert!(!g.loading());
    assert_eq!(g.photo(0), Some(&photo(2)));
    assert!(!g.complete_scan(new, Err("duplicate".into())));
}

#[test]
fn log_join_source_aba_and_page_scoped_cadence() {
    let mut l = Logs::default();
    let a = PathBuf::from("a.log");
    let b = PathBuf::from("b.log");
    let old = Uuid::new_v4();
    let new = Uuid::new_v4();
    assert!(l.bind(a.clone()));
    let source = l.source_epoch();
    assert!(matches!(l.begin_read(old, false), ReadPlan::Start(p) if p == a));
    assert!(matches!(l.begin_read(new, true), ReadPlan::Joined));
    assert!(l.loading());
    assert!(matches!(l.begin_read(new, true), ReadPlan::Unchanged));
    assert!(!l.bind(a.clone()));
    assert_eq!(l.source_epoch(), source);
    assert!(l.bind(b));
    assert!(l.bind(a));
    assert_ne!(source, l.source_epoch());
    assert!(matches!(l.begin_read(new, true), ReadPlan::Start(_)));
    assert_eq!(l.finish_read(old), None);
    assert!(l.loading());
    assert_eq!(l.finish_read(new), Some(true));
    assert!(!l.loading());
    assert_eq!(l.finish_read(new), None);
    assert_eq!(l.tick(false, 0.), (false, None));
    assert_eq!(l.tick(true, 0.), (false, Some(Duration::from_secs(2))));
    assert_eq!(l.tick(true, 9.), (true, Some(Duration::from_secs(2))));
    assert_eq!(l.tick(true, 9.), (false, Some(Duration::from_secs(2))));
    assert_eq!(l.tick(false, 10.), (false, None));
    assert_eq!(l.tick(true, 30.), (false, Some(Duration::from_secs(2))));
}

#[test]
fn log_bounded_projection_matches_raw_tail_exactly() {
    use std::collections::VecDeque;
    let mut l = Logs::default();
    let mut projected = VecDeque::new();
    let mut apply = |delta: Result<LogDelta, String>, l: &mut Logs| {
        let changed = l.observe(delta, |change| match change {
            Projection::Reset => projected.clear(),
            Projection::Append { line, retained } => {
                projected.push_back(line.to_owned());
                while projected.len() > retained {
                    projected.pop_front();
                }
            }
        });
        assert_eq!(
            l.copy_text(),
            projected.iter().cloned().collect::<Vec<_>>().join("\n")
        );
        assert!(projected.len() <= MAX_LINES);
        assert!(l.raw_bytes() <= MAX_BYTES);
        changed
    };
    let input = (0..600)
        .map(|i| format!("INFO {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(apply(Ok(LogDelta::fixture(true, &input)), &mut l));
    assert_eq!(l.copy_text().lines().next(), Some("INFO 100"));
    let epoch = l.epoch();
    assert!(!apply(Ok(LogDelta::fixture(false, "")), &mut l));
    for _ in 0..10 {
        assert!(apply(
            Ok(LogDelta::fixture(false, &"x".repeat(8000))),
            &mut l
        ));
    }
    assert_eq!(l.copy_text().lines().count(), 8);
    assert_eq!(l.epoch(), epoch);
    assert!(apply(Err("read failure".into()), &mut l));
    assert!(!apply(Err("read failure".into()), &mut l));
    assert!(apply(Ok(LogDelta::fixture(false, "")), &mut l));
    assert!(l.error().is_none());
    assert!(apply(
        Ok(LogDelta::fixture(true, "INFO \x1b[2Kliteral")),
        &mut l
    ));
    assert_eq!(l.epoch(), epoch + 1);
    assert_eq!(l.copy_text(), "INFO \x1b[2Kliteral");
    assert!(apply(
        Ok(LogDelta::fixture(false, &"z".repeat(MAX_BYTES))),
        &mut l
    ));
    assert!(l.is_empty());
}

fn records() -> Vec<ReleaseRecord> {
    (0..5)
        .map(|i| ReleaseRecord {
            id: format!("release-{i}"),
            title: format!("title-{i}"),
            date: "2026-12-15".into(),
            summary: format!("summary-{i}"),
            details: format!("details-{i}"),
            url: format!("https://example.invalid/{i}"),
            prerelease: false,
        })
        .collect()
}
fn feed(records: &[ReleaseRecord], state: ReleaseLoadState, closed: bool) -> Arc<ReleasesSnapshot> {
    Arc::new(ReleasesSnapshot {
        closed,
        state,
        records: Arc::from(records.to_vec()),
    })
}

#[test]
fn release_surface_projection_preserves_latest_url_and_hidden_details() {
    let mut r = ReleaseUi::default();
    let mut rows = records();
    r.observe(feed(&rows, ReleaseLoadState::Ready, false));
    let old_epoch = r.details_epoch();
    rows[0].url = "https://example.invalid/fresh".into();
    rows[0].details = "hidden details".into();
    let next = feed(&rows, ReleaseLoadState::Ready, false);
    for surface in [Surface::Home, Surface::Updates, Surface::Full] {
        assert!(!r.visible_change(&next, surface));
    }
    r.observe(next);
    assert_eq!(r.details_epoch(), old_epoch);
    assert_eq!(
        r.url(Surface::Home, "release-0"),
        Some("https://example.invalid/fresh")
    );
    assert_eq!(r.url(Surface::Updates, "release-4"), None);
    assert!(r.toggle(old_epoch, "release-0"));
    rows[0].details = "visible details".into();
    rows[4].title = "hidden in compact surfaces".into();
    let next = feed(&rows, ReleaseLoadState::Ready, false);
    assert!(!r.visible_change(&next, Surface::Home));
    assert!(!r.visible_change(&next, Surface::Updates));
    assert!(r.visible_change(&next, Surface::Full));
    r.observe(next);
    assert!(!r.toggle(old_epoch, "release-0"));
}

#[test]
fn release_detail_epoch_rejects_repeated_toggle_and_remove_readd() {
    let mut r = ReleaseUi::default();
    let rows = records();
    r.observe(feed(&rows, ReleaseLoadState::Ready, false));
    let first = r.details_epoch();
    assert!(r.toggle(first, "release-4"));
    assert!(!r.toggle(first, "release-4"));
    let expanded = r.details_epoch();
    r.observe(feed(&rows[..3], ReleaseLoadState::Ready, false));
    assert_eq!(r.expanded(), None);
    r.observe(feed(&rows, ReleaseLoadState::Ready, false));
    assert!(!r.toggle(expanded, "release-4"));
    let closed = feed(&rows, ReleaseLoadState::Ready, true);
    assert!(r.visible_change(&closed, Surface::Updates));
    assert!(r.visible_change(&closed, Surface::Full));
    r.observe(closed);
    assert!(!r.can_refresh());
}

#[test]
fn folder_failure_is_not_a_scan_or_read_failure() {
    let mut gallery = Gallery::default();
    let path = PathBuf::from("gallery");
    gallery.bind(path.clone());
    gallery.replace(Ok(vec![photo(0)]));
    let ticket = Uuid::new_v4();
    gallery.begin_scan(ticket).unwrap();
    assert!(gallery.set_folder_error(Some("shell failed".into())));
    assert!(!gallery.set_folder_error(Some("shell failed".into())));
    assert!(gallery.loading());
    assert!(gallery.photos().is_ok());
    assert!(gallery.complete_scan(ticket, Ok(vec![photo(1)])));
    assert_eq!(gallery.folder_error(), Some("shell failed"));
    assert_eq!(gallery.photo(0), Some(&photo(1)));
    gallery.bind(path.join("new"));
    assert!(gallery.folder_error().is_none());

    let mut log = Logs::default();
    log.bind(PathBuf::from("session.log"));
    log.observe(Ok(LogDelta::fixture(true, "INFO retained")), |_| {});
    assert!(log.set_folder_error(Some("shell failed".into())));
    assert!(log.error().is_none());
    assert_eq!(log.copy_text(), "INFO retained");
    assert!(!log.observe(Ok(LogDelta::fixture(false, "")), |_| {}));
    assert_eq!(log.folder_error(), Some("shell failed"));
    log.bind(PathBuf::from("other.log"));
    assert!(log.folder_error().is_none());
}

#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/wiki.rs"]
mod wiki_feature;

#[test]
fn wiki_history_revision_retires_aba_article_callbacks() {
    use neuromita::onboarding::wiki::article;
    let mut model = wiki_feature::WikiUi::default();
    let start = model.revision();
    assert_eq!(model.current().id, "index.md");
    assert!(!model.back());
    assert_eq!(model.revision(), start);
    model.select(article("getting-started.md").unwrap(), None);
    let first = model.revision();
    assert_ne!(first, start);
    model.select(article("getting-started.md").unwrap(), None);
    assert_eq!(model.revision(), first);
    model.select(
        article("memory-data-ai-hub-and-debugging.md").unwrap(),
        None,
    );
    model.set_error(Some("fixture".into()));
    assert!(model.back());
    assert_eq!(model.current().id, "getting-started.md");
    assert_ne!(model.revision(), first);
    assert!(model.error().is_none());
    assert!(model.back());
    assert_eq!(model.current().id, "index.md");
    assert_ne!(model.revision(), start);
    assert!(!model.can_back());
}

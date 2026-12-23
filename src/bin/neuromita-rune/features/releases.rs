//! UI projection of the Presenter-owned release feed.
use neuromita::{
    presentation::{ReleaseLoadState, ReleasesSnapshot},
    releases::ReleaseRecord,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Home,
    Updates,
    Full,
}

impl Surface {
    pub fn limit(self) -> usize {
        match self {
            Self::Home | Self::Updates => 3,
            Self::Full => usize::MAX,
        }
    }
}

#[derive(Default)]
pub struct ReleaseUi {
    snapshot: Arc<ReleasesSnapshot>,
    expanded: Option<String>,
    details_epoch: u64,
}

impl ReleaseUi {
    pub fn snapshot(&self) -> &Arc<ReleasesSnapshot> {
        &self.snapshot
    }
    pub fn expanded(&self) -> Option<&str> {
        self.expanded.as_deref()
    }

    pub fn visible_change(&self, next: &ReleasesSnapshot, surface: Surface) -> bool {
        let current = &self.snapshot;
        let limit = surface.limit();
        let records = |snapshot: &ReleasesSnapshot| snapshot.records.len().min(limit);
        if records(current) != records(next) {
            return true;
        }
        if current
            .records
            .iter()
            .zip(next.records.iter())
            .take(limit)
            .any(|(a, b)| {
                a.id != b.id
                    || a.title != b.title
                    || a.date != b.date
                    || (surface == Surface::Full
                        && (a.prerelease != b.prerelease
                            || if self.expanded() == Some(a.id.as_str()) {
                                a.details != b.details
                            } else {
                                a.summary != b.summary
                            }))
            })
        {
            return true;
        }
        let loading = |s: &ReleaseLoadState| matches!(s, ReleaseLoadState::Loading);
        let failed = |s: &ReleaseLoadState| matches!(s, ReleaseLoadState::Failed(_));
        if surface == Surface::Home {
            return next.records.is_empty()
                && (loading(&current.state) != loading(&next.state)
                    || failed(&current.state) != failed(&next.state));
        }
        let error = |a: &ReleaseLoadState, b: &ReleaseLoadState| match (a, b) {
            (ReleaseLoadState::Failed(a), ReleaseLoadState::Failed(b)) => a != b,
            _ => failed(a) != failed(b),
        };
        current.closed != next.closed
            || loading(&current.state) != loading(&next.state)
            || error(&current.state, &next.state)
    }

    pub fn observe(&mut self, next: Arc<ReleasesSnapshot>) -> bool {
        if Arc::ptr_eq(&self.snapshot, &next) {
            return false;
        }
        if self.visible_change(&next, Surface::Full) {
            self.advance_details();
        }
        if self
            .expanded
            .as_ref()
            .is_some_and(|id| !next.records.iter().any(|r| &r.id == id))
        {
            self.expanded = None;
        }
        self.snapshot = next;
        true
    }

    fn advance_details(&mut self) {
        self.details_epoch = self
            .details_epoch
            .checked_add(1)
            .expect("release details epoch exhausted");
    }
    pub fn details_epoch(&self) -> u64 {
        self.details_epoch
    }
    pub fn toggle(&mut self, epoch: u64, id: &str) -> bool {
        if self.details_epoch != epoch || self.record(id, Surface::Full.limit()).is_none() {
            return false;
        }
        self.expanded = (self.expanded.as_deref() != Some(id)).then(|| id.to_owned());
        self.advance_details();
        true
    }
    pub fn url(&self, surface: Surface, id: &str) -> Option<&str> {
        self.record(id, surface.limit()).map(|r| r.url.as_str())
    }
    pub fn can_refresh(&self) -> bool {
        !self.snapshot.closed && !matches!(self.snapshot.state, ReleaseLoadState::Loading)
    }

    fn record(&self, id: &str, limit: usize) -> Option<&ReleaseRecord> {
        self.snapshot
            .records
            .iter()
            .take(limit)
            .find(|r| r.id == id)
    }
}

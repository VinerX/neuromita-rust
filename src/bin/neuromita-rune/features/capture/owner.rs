use crate::desktop_common::contracts::{ChatOrigin, capture::View};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum Observation {
    Unchanged,
    Changed { preview_changed: bool },
}

/// The shared UI projection and in-flight command identity, not the capture service.
#[derive(Default)]
pub(in crate::desktop) struct CaptureFeature {
    view: Option<View>,
    pending: Option<(Uuid, ChatOrigin)>,
    action_revision: u64,
}

impl CaptureFeature {
    pub fn view(&self) -> Option<&View> {
        self.view.as_ref()
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.view().is_some_and(|v| v.busy)
    }
    pub fn has_preview(&self) -> bool {
        self.view().is_some_and(|v| v.preview_id.is_some())
    }
    pub fn action_revision(&self) -> u64 {
        self.action_revision
    }

    fn advance_action(&mut self) {
        self.action_revision = self
            .action_revision
            .checked_add(1)
            .expect("capture action revision exhausted");
    }

    pub fn observe(&mut self, next: View, origin: Option<ChatOrigin>) -> Observation {
        if next.preview_origin.is_some() && next.preview_origin != origin {
            return Observation::Unchanged;
        }
        if self.view().is_some_and(|old| {
            old.available == next.available
                && old.cameras == next.cameras
                && old.camera_ids == next.camera_ids
                && old.camera_inventory == next.camera_inventory
                && old.busy == next.busy
                && old.preview_id == next.preview_id
                && old.preview_origin == next.preview_origin
                && old.status == next.status
                && (Arc::ptr_eq(&old.frames, &next.frames)
                    || (old.frames.is_empty() && next.frames.is_empty()))
        }) {
            return Observation::Unchanged;
        }
        let preview_changed = self.view().and_then(|v| v.preview_id) != next.preview_id;
        let action_changed = preview_changed
            || self.view().is_none_or(|old| {
                old.busy != next.busy || old.preview_origin != next.preview_origin
            });
        self.view = Some(next);
        if action_changed {
            self.advance_action();
        }
        Observation::Changed { preview_changed }
    }

    /// Call only after transport admission; discard may supersede an earlier capture ticket.
    pub fn record_dispatch(&mut self, ticket: Uuid, origin: ChatOrigin) {
        self.pending = Some((ticket, origin));
        self.advance_action();
    }

    pub fn finish(&mut self, ticket: Uuid, origin: ChatOrigin) -> bool {
        if self.pending != Some((ticket, origin)) {
            return false;
        }
        self.pending = None;
        self.advance_action();
        true
    }

    pub fn selection_changed(&mut self) {
        self.pending = None;
        if self
            .view()
            .is_some_and(|v| v.busy || v.preview_id.is_some())
        {
            self.view = None;
        }
        self.advance_action();
    }

    pub fn interrupted(&mut self) {
        self.selection_changed();
        self.view = None;
    }
}

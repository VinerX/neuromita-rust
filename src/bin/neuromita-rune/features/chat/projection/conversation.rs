//! One UI owner for the accepted conversation snapshot and its derived indexes.
use super::{
    HistoryRows,
    requests::{RequestProjection, RequestVisual},
};
use neuromita::{
    presentation::{ConversationSnapshot, GroupAttemptId, RequestView},
    request::RequestId,
};
use std::sync::Arc;

#[derive(Default)]
pub(in crate::desktop) struct ConversationUi {
    snapshot: Option<Box<ConversationSnapshot>>,
    history: HistoryRows,
    request: RequestProjection,
    group_error: Option<String>,
}

pub(in crate::desktop) struct Observation {
    pub changed: bool,
    pub animate: bool,
    pub reset: bool,
    pub timeline_changed: bool,
    pub stream_text_only: bool,
}

impl ConversationUi {
    pub fn snapshot(&self) -> Option<&ConversationSnapshot> {
        self.snapshot.as_deref()
    }
    pub fn group_turn(&self) -> Option<&neuromita::presentation::GroupTurn> {
        self.snapshot()?.group.as_ref()?.turn.as_ref()
    }
    pub fn group_error(&self) -> Option<&str> {
        self.group_error.as_deref()
    }
    pub fn clear_group_error(&mut self) {
        self.group_error = None;
    }
    pub fn observe_group_error(&mut self, attempt: GroupAttemptId, error: String) -> bool {
        if self.group_turn().is_none_or(|turn| turn.attempt != attempt)
            || self.group_error.as_deref() == Some(error.as_str())
        {
            return false;
        }
        self.group_error = Some(error);
        true
    }
    pub fn history(&self) -> &HistoryRows {
        &self.history
    }
    pub fn request_visual(&self) -> Option<&RequestVisual> {
        self.request.visual.as_ref()
    }
    pub fn game_requests(&self, all: bool) -> impl DoubleEndedIterator<Item = &RequestVisual> {
        let selected = self.snapshot().map(|snapshot| snapshot.character);
        self.request
            .game_requests()
            .iter()
            .filter(move |r| all || selected == Some(r.character))
    }
    pub fn active_request(&self) -> Option<&RequestView> {
        self.request.active(self.snapshot()?)
    }
    pub fn streaming_content(&self) -> Option<(RequestId, &str)> {
        self.request.streaming_content()
    }

    /// Admit the immutable Presenter observation and all dependent indexes atomically.
    /// A snapshot can change without changing any mounted presentation (e.g. another
    /// character's request). Never discard the newer authoritative observation.
    pub fn observe(&mut self, next: Box<ConversationSnapshot>) -> Observation {
        let old = self.snapshot.as_deref();
        if old.is_none_or(|old| !same_group(old, &next)) {
            self.group_error = None;
        }
        let before = self.request.streaming_content();
        let reset = self.history.observe_transition(old, &next);
        let request = RequestProjection::from_snapshot(&next, &self.history);
        let timeline_changed =
            old.is_none_or(|old| old.at != next.at || old.selection != next.selection);
        let other_changed = reset
            || timeline_changed
            || old.is_none_or(|old| {
                // The launcher history and accepted effects are immutable at a ContextAnchor.
                // Actionability is scoped by character/roster at that same anchor. Neither
                // settings nor diagnostics are rendered from the conversation's ChatModel.
                old.read_only != next.read_only
                    || old.hardcore != next.hardcore
                    || old.character != next.character
                    || !same_group(old, &next)
                    || old.state != next.state
                    || old.preset_name != next.preset_name
                    || old.model.as_ref().ok() != next.model.as_ref().ok()
                    || old.preset_setup_required != next.preset_setup_required
            });
        let changed = other_changed || !self.request.same_view(&request);
        // The narrow invalidation is valid only for a proven immutable history and
        // an already-mounted partial label. A different payload must take the root path.
        let same_payload = old.is_some_and(|old| {
            Arc::ptr_eq(&old.messages, &next.messages)
                && Arc::ptr_eq(&old.actionable_messages, &next.actionable_messages)
                && Arc::ptr_eq(&old.participants, &next.participants)
                && Arc::ptr_eq(&old.accepted_replies, &next.accepted_replies)
        });
        let stream_text_only =
            !other_changed && same_payload && self.request.text_only_change(&request);
        let animate = old.is_some_and(|old| {
            if old.selection != next.selection {
                return false;
            }
            let roster_changed = old.character != next.character
                || old.group.as_ref().map(|g| g.roster) != next.group.as_ref().map(|g| g.roster);
            let after = request.streaming_content();
            let latest =
                |r: Option<&RequestView>| r.map(|r| (r.metadata.id, r.snapshot.is_resolved()));
            (roster_changed && !old.messages.is_empty())
                || (after.is_some() && before != after)
                || old.messages.last().map(|m| m.event_id)
                    != next.messages.last().map(|m| m.event_id)
                || latest(self.request.latest(old)) != latest(request.latest(&next))
        });
        self.snapshot = Some(next);
        self.request = request;
        Observation {
            changed,
            animate,
            reset,
            timeline_changed,
            stream_text_only,
        }
    }

    /// Fixtures may inject synthetic history at the same anchor. Production has
    /// no mutable access to a snapshot; fixture changes must rebuild both indexes.
    #[cfg(test)]
    pub fn edit_snapshot(&mut self, edit: impl FnOnce(&mut ConversationSnapshot)) {
        let snapshot = self.snapshot.as_mut().expect("fixture snapshot");
        let group = snapshot.group.as_ref().map(|g| (g.roster, g.turn.clone()));
        edit(snapshot);
        if group != snapshot.group.as_ref().map(|g| (g.roster, g.turn.clone())) {
            self.group_error = None;
        }
        self.history.observe(snapshot);
        self.request = RequestProjection::from_snapshot(snapshot, &self.history);
    }
}

fn same_group(a: &ConversationSnapshot, b: &ConversationSnapshot) -> bool {
    match (&a.group, &b.group) {
        (None, None) => true,
        (Some(a), Some(b)) => a.roster == b.roster && a.turn == b.turn,
        _ => false,
    }
}

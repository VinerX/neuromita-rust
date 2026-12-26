//! Ranked, selection-scoped row projection. Rune owns the mounted viewport.
use neuromita::{
    character::CharacterId,
    presentation::{ConversationSnapshot, ParticipantHistory},
    radix_index::{Measure, MeasuredRadixIndex},
    request::RequestId,
    timeline::conversation::ConversationSpeaker,
    timeline::{
        EventId, MessageHistory,
        domain::{MessageRole, ProjectedMessage},
        selection::TimelineSelection,
    },
};
use std::{
    collections::{BTreeSet, HashMap},
    ops::Bound::{Excluded, Unbounded},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum HistoryRowKind {
    Participants,
    Message,
}

#[derive(Debug)]
pub(in crate::desktop) struct HistoryRow<'a> {
    pub kind: HistoryRowKind,
    pub message: usize,
    pub event: EventId,
    pub key: &'a str,
}

#[derive(Clone)]
struct Entry {
    event: EventId,
    system: bool,
    selected: bool,
    message_key: Box<str>,
    marker_key: Option<Box<str>>,
}
impl Entry {
    fn new(message: &ProjectedMessage, marker: bool, selected: bool, old: Option<&Self>) -> Self {
        let event = message.event_id;
        let same = old.filter(|old| old.event == event);
        Self {
            event,
            selected,
            system: message.role == MessageRole::System,
            message_key: same
                .map_or_else(|| event.0.to_string().into(), |old| old.message_key.clone()),
            marker_key: marker.then(|| {
                same.and_then(|old| old.marker_key.clone())
                    .unwrap_or_else(|| format!("sandbox-participants-{}", event.0).into())
            }),
        }
    }
    fn accepted_request(message: &ProjectedMessage) -> Option<RequestId> {
        (message.role == MessageRole::Assistant)
            .then_some(message.request_id)
            .flatten()
    }
    fn same_structure(&self, message: &ProjectedMessage, marker: bool) -> bool {
        self.event == message.event_id
            && self.system == (message.role == MessageRole::System)
            && self.marker_key.is_some() == marker
    }
    fn key(&self, show: bool, kind: HistoryRowKind) -> Option<&str> {
        match kind {
            HistoryRowKind::Participants => self.marker_key.as_deref(),
            HistoryRowKind::Message => (show || !self.system).then_some(self.message_key.as_ref()),
        }
    }
}

#[derive(Clone, Default)]
struct RowMeasure {
    counts: [usize; 2],
    selected: [usize; 2],
    markers: usize,
}
impl RowMeasure {
    fn count(&self, show: bool, selected: bool) -> usize {
        if selected {
            self.selected[show as usize]
        } else {
            self.counts[show as usize]
        }
    }
}
impl Measure<Entry> for RowMeasure {
    fn leaf(entry: &Entry) -> Self {
        let marker = usize::from(entry.marker_key.is_some());
        let counts = [usize::from(!entry.system) + marker, 1 + marker];
        Self {
            counts,
            selected: if entry.selected { counts } else { [0; 2] },
            markers: marker,
        }
    }
    fn combine(left: Self, right: Self) -> Self {
        Self {
            counts: [
                left.counts[0] + right.counts[0],
                left.counts[1] + right.counts[1],
            ],
            selected: std::array::from_fn(|i| left.selected[i] + right.selected[i]),
            markers: left.markers + right.markers,
        }
    }
}
type Rows = MeasuredRadixIndex<u64, Entry, RowMeasure>;

#[derive(Default)]
pub(in crate::desktop) struct HistoryRows {
    timeline: Option<TimelineSelection>,
    character: Option<CharacterId>,
    rows: Rows,
    // All marker occurrences, including suppressed equal sets.
    markers: BTreeSet<u64>,
    by_event: HashMap<EventId, u64>,
    accepted_requests: HashMap<RequestId, usize>,
    versions: [u64; 2],
    pub last_marker: Option<EventId>,
}
impl HistoryRows {
    // A group conversation belongs to each participant. Legacy replies may only carry a speaker.
    pub(in crate::desktop) fn includes(
        &self,
        message: &ProjectedMessage,
        participants: &ParticipantHistory,
    ) -> bool {
        let Some(id) = self.character else {
            return true;
        };
        if let Some(set) = participants.get(&message.event_id) {
            return set.contains(&ConversationSpeaker::Character(id));
        }
        message
            .speaker
            .as_deref()
            .and_then(CharacterId::parse)
            .is_none_or(|speaker| speaker == id)
    }
    pub fn observe_transition(
        &mut self,
        old: Option<&ConversationSnapshot>,
        new: &ConversationSnapshot,
    ) -> bool {
        let character = new.hardcore.then_some(new.character);
        if self.character != character {
            self.character = character;
            self.timeline = None;
        }
        if let Some(old) =
            old.filter(|old| old.selection == new.selection && self.timeline == Some(new.selection))
        {
            if Arc::ptr_eq(&old.messages, &new.messages)
                && Arc::ptr_eq(&old.participants, &new.participants)
            {
                return false;
            }
            if !new.messages.is_empty() || old.messages.is_empty() {
                self.update(
                    &old.messages,
                    &old.participants,
                    &new.messages,
                    &new.participants,
                );
                return false;
            }
        }
        self.reconcile(new.selection, &new.messages, &new.participants)
    }
    #[cfg(test)]
    pub fn observe(&mut self, snapshot: &ConversationSnapshot) -> bool {
        self.reconcile(
            snapshot.selection,
            &snapshot.messages,
            &snapshot.participants,
        )
    }
    fn add_identity(&mut self, pos: u64, message: &ProjectedMessage) {
        assert!(
            self.by_event.insert(message.event_id, pos).is_none(),
            "duplicate visible Timeline event"
        );
        if let Some(id) = Entry::accepted_request(message) {
            *self.accepted_requests.entry(id).or_default() += 1;
        }
    }
    fn remove_identity(&mut self, event: EventId, accepted: Option<RequestId>) {
        self.by_event
            .remove(&event)
            .expect("indexed Timeline event");
        if let Some(id) = accepted {
            let count = self
                .accepted_requests
                .get_mut(&id)
                .expect("indexed accepted request");
            *count -= 1;
            if *count == 0 {
                self.accepted_requests.remove(&id);
            }
        }
    }
    fn successor(&self, pos: u64) -> Option<u64> {
        self.markers
            .range((Excluded(pos), Unbounded))
            .next()
            .copied()
    }
    fn marker_at(
        &self,
        pos: u64,
        messages: &MessageHistory,
        participants: &ParticipantHistory,
    ) -> bool {
        let Some(message) = messages.at_position(pos) else {
            return false;
        };
        let Some(set) = participants.get(&message.event_id) else {
            return false;
        };
        let previous = self
            .markers
            .range(..pos)
            .next_back()
            .and_then(|pos| messages.at_position(*pos))
            .and_then(|message| participants.get(&message.event_id));
        previous != Some(set)
    }
    /// Storage positions are stable in canonical snapshots, not message ranks.
    /// Independently reconstructed histories can change many positions.
    fn update(
        &mut self,
        old: &MessageHistory,
        old_participants: &ParticipantHistory,
        new: &MessageHistory,
        participants: &ParticipantHistory,
    ) {
        let mut changed = Vec::new();
        old.structural_changes(new, |pos| changed.push(pos));
        // A genuinely large positional delta is cheaper to build as one
        // ordered stream than to mutate most existing leaves independently.
        if changed.len() >= 64 && changed.len() >= old.len().max(new.len()).div_ceil(2) {
            self.reconcile(self.timeline.expect("indexed selection"), new, participants);
            return;
        }
        let mut touched: BTreeSet<_> = changed.iter().copied().collect();
        // Remove all former identities first, including rekeyed fixtures.
        for &pos in &changed {
            if let Some(message) = old.at_position(pos) {
                self.remove_identity(message.event_id, Entry::accepted_request(message));
            }
        }
        for &pos in &changed {
            if let Some(message) = new.at_position(pos) {
                self.add_identity(pos, message);
            }
        }
        old_participants.changed(participants, |event| {
            if let Some(&pos) = self.by_event.get(&event) {
                touched.insert(pos);
            }
        });
        if touched.is_empty() {
            return;
        }
        let mut affected = touched.clone();
        // Old/new successors cover adjacent batches and removed occurrences.
        affected.extend(touched.iter().filter_map(|&pos| self.successor(pos)));
        for &pos in &touched {
            if new
                .at_position(pos)
                .is_some_and(|m| participants.contains_key(&m.event_id))
            {
                self.markers.insert(pos);
            } else {
                self.markers.remove(&pos);
            }
        }
        affected.extend(touched.iter().filter_map(|&pos| self.successor(pos)));
        let ends = [self.last_position(false), self.last_position(true)];
        let mut prefix = [true; 2];
        for pos in affected {
            let old = self.rows.get(&pos);
            let message = new.at_position(pos);
            let marker = self.marker_at(pos, new, participants);
            let selected = message.is_some_and(|m| self.includes(m, participants));
            if let (Some(old), Some(message)) = (old, message)
                && old.selected == selected
                && old.same_structure(message, marker)
            {
                continue;
            }
            if message.is_some() && old.is_some_and(|entry| entry.selected != selected) {
                prefix = [false; 2];
            }
            let next = message.map(|message| Entry::new(message, marker, selected, old));
            // Old rows must survive at the same slots; new rows must follow
            // the prior final visible row. This certifies the exact key prefix.
            for show in [false, true] {
                for (ordinal, kind) in [
                    (0, HistoryRowKind::Participants),
                    (1, HistoryRowKind::Message),
                ] {
                    let a = old.and_then(|entry| entry.key(show, kind));
                    let b = next.as_ref().and_then(|entry| entry.key(show, kind));
                    if a != b
                        && (a.is_some()
                            || ends[show as usize].is_some_and(|end| (pos, ordinal) <= end))
                    {
                        prefix[show as usize] = false;
                    }
                }
            }
            if let Some(next) = next {
                self.rows.insert(pos, next);
            } else {
                self.rows.remove(&pos);
            }
        }
        for show in [false, true] {
            if !prefix[show as usize] {
                self.bump(show);
            }
        }
        self.last_marker = self.last_marker_event();
        debug_assert_eq!(self.rows.len(), new.len());
    }
    fn bump(&mut self, show: bool) {
        let version = &mut self.versions[show as usize];
        *version = version.checked_add(1).expect("history version exhausted");
    }
    fn reconcile(
        &mut self,
        timeline: TimelineSelection,
        messages: &MessageHistory,
        participants: &ParticipantHistory,
    ) -> bool {
        let reset = self.timeline != Some(timeline) || messages.is_empty();
        let mut next = Self {
            timeline: Some(timeline),
            character: self.character,
            versions: self.versions,
            ..Self::default()
        };
        let mut previous = None;
        next.rows = Rows::from_sorted(messages.positioned().map(|(pos, message)| {
            next.add_identity(pos, message);
            let marker = if let Some(set) = participants.get(&message.event_id) {
                next.markers.insert(pos);
                let changed = previous != Some(set);
                previous = Some(set);
                changed
            } else {
                false
            };
            (
                pos,
                Entry::new(message, marker, self.includes(message, participants), None),
            )
        }));
        for show in [false, true] {
            if reset
                || (self.character.is_some()
                    && self
                        .rows
                        .iter()
                        .zip(next.rows.iter())
                        .any(|((_, a), (_, b))| a.selected != b.selected))
                || self.len(show) > next.len(show)
                || !self.keys(show).zip(next.keys(show)).all(|(a, b)| a == b)
            {
                next.bump(show);
            }
        }
        next.last_marker = next.last_marker_event();
        *self = next;
        reset
    }
    fn keys(&self, show: bool) -> impl Iterator<Item = &str> {
        self.rows.iter().flat_map(move |(_, entry)| {
            [
                entry.key(show, HistoryRowKind::Participants),
                entry.key(show, HistoryRowKind::Message),
            ]
            .into_iter()
            .flatten()
        })
    }
    fn last_marker_event(&self) -> Option<EventId> {
        let i = self.rows.measure().markers.checked_sub(1)?;
        self.rows
            .at_weighted_rank(i, |m| m.markers)
            .map(|(_, entry, _, _)| entry.event)
    }
    fn last_position(&self, show: bool) -> Option<(u64, u8)> {
        let i = self.len(show).checked_sub(1)?;
        let (pos, entry, _, offset) = self.rows.at_weighted_rank(i, |m| m.counts[show as usize])?;
        Some((*pos, u8::from(entry.marker_key.is_none() || offset != 0)))
    }
    pub fn row_count_through(
        &self,
        show_system: bool,
        messages: &MessageHistory,
        through: u64,
        selected: bool,
    ) -> usize {
        let mut start = 0;
        let mut end = self.visible_len(show_system, selected);
        while start < end {
            let middle = start + (end - start) / 2;
            let row = self.visible_row(show_system, selected, middle);
            if messages[row.message].sequence <= through {
                start = middle + 1;
            } else {
                end = middle;
            }
        }
        start
    }

    pub fn len(&self, show_system: bool) -> usize {
        self.rows.measure().counts[show_system as usize]
    }
    pub fn version(&self, show_system: bool) -> (bool, u64) {
        (show_system, self.versions[show_system as usize])
    }
    pub fn visible_len(&self, show: bool, selected: bool) -> usize {
        self.rows.measure().count(show, selected)
    }
    #[cfg(test)]
    pub fn row(&self, show: bool, index: usize) -> HistoryRow<'_> {
        self.visible_row(show, false, index)
    }
    pub fn visible_row(&self, show: bool, selected: bool, index: usize) -> HistoryRow<'_> {
        let (_, entry, message, offset) = self
            .rows
            .at_weighted_rank(index, |m| m.count(show, selected))
            .expect("history row rank");
        let kind = if entry.marker_key.is_some() && offset == 0 {
            HistoryRowKind::Participants
        } else {
            HistoryRowKind::Message
        };
        HistoryRow {
            kind,
            message,
            event: entry.event,
            key: entry.key(show, kind).expect("visible row"),
        }
    }
    pub fn message_index(&self, event: EventId) -> Option<usize> {
        self.rows.rank(*self.by_event.get(&event)?)
    }
    pub fn message<'a>(
        &self,
        snapshot: &'a ConversationSnapshot,
        event: EventId,
    ) -> Option<&'a ProjectedMessage> {
        let pos = *self.by_event.get(&event)?;
        snapshot
            .messages
            .at_position(pos)
            .filter(|m| m.event_id == event)
            .map(Arc::as_ref)
    }
    pub fn accepted(&self, request: RequestId) -> bool {
        self.accepted_requests.contains_key(&request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::{
        character::CharacterId,
        timeline::{
            conversation::ConversationSpeaker,
            domain::{BranchId, EventKind},
        },
    };

    fn message(id: u128, role: MessageRole) -> Arc<ProjectedMessage> {
        Arc::new(ProjectedMessage {
            event_id: EventId(uuid::Uuid::from_u128(id)),
            request_id: None,
            diagnostic_request_id: None,
            kind: EventKind::PlayerMessage,
            message_id: id.to_string(),
            external_message_id: None,
            sequence: id as u64,
            learned_at: 0,
            occurred_at_unix_ms: 0,
            role,
            speaker: None,
            content: "fixture".into(),
            fields: Default::default(),
        })
    }

    fn edit(
        history: &MessageHistory,
        rank: usize,
        update: impl FnOnce(&mut ProjectedMessage),
    ) -> MessageHistory {
        let mut rows: Vec<_> = history.iter().cloned().collect();
        update(Arc::make_mut(&mut rows[rank]));
        rows.into_iter().collect()
    }

    fn selection(generation: u64) -> TimelineSelection {
        TimelineSelection {
            branch_id: BranchId(uuid::Uuid::nil()),
            generation,
        }
    }

    #[test]
    fn selected_rows_keep_group_turns_and_follow_participant_changes() {
        let messages: MessageHistory = [
            message(1, MessageRole::User),
            message(2, MessageRole::Assistant),
            message(3, MessageRole::System),
        ]
        .into_iter()
        .collect();
        let kind = ConversationSpeaker::Character(CharacterId::Kind);
        let crazy = ConversationSpeaker::Character(CharacterId::Crazy);
        let mut sets = ParticipantHistory::default();
        sets.insert(messages[0].event_id, [kind, crazy].into_iter().collect());
        sets.insert(messages[1].event_id, [crazy].into_iter().collect());
        let mut rows = HistoryRows {
            character: Some(CharacterId::Kind),
            ..Default::default()
        };
        rows.reconcile(selection(1), &messages, &sets);
        assert_eq!(rows.visible_len(false, true), 2);
        assert_eq!(rows.visible_len(true, true), 3);
        assert_eq!(rows.visible_row(true, true, 2).message, 2);
        let mut next = sets.clone();
        next.insert(messages[1].event_id, [kind].into_iter().collect());
        rows.update(&messages, &sets, &messages, &next);
        assert_eq!(rows.visible_len(false, true), 4);
        assert_eq!(rows.visible_row(false, true, 3).message, 1);
        assert_eq!(rows.visible_len(false, false), 4);
    }

    #[test]
    fn markers_keep_chronology_even_when_system_messages_are_filtered() {
        let messages: MessageHistory = [
            message(1, MessageRole::User),
            message(2, MessageRole::System),
            message(3, MessageRole::Assistant),
            message(4, MessageRole::User),
        ]
        .into_iter()
        .collect();
        let first = [
            ConversationSpeaker::Player,
            ConversationSpeaker::Character(CharacterId::Crazy),
        ]
        .into_iter()
        .collect();
        let second = [
            ConversationSpeaker::Player,
            ConversationSpeaker::Character(CharacterId::Kind),
        ]
        .into_iter()
        .collect();
        let participants = [
            (messages[0].event_id, first),
            (messages[1].event_id, second),
        ]
        .into_iter()
        .collect();
        let mut rows = HistoryRows::default();
        assert!(rows.reconcile(selection(1), &messages, &participants));
        let indices = |show| {
            (0..rows.len(show))
                .map(|i| (rows.row(show, i).kind, rows.row(show, i).message))
                .collect::<Vec<_>>()
        };
        use HistoryRowKind::*;
        assert_eq!(
            indices(true),
            [
                (Participants, 0),
                (Message, 0),
                (Participants, 1),
                (Message, 1),
                (Message, 2),
                (Message, 3)
            ]
        );
        assert_eq!(
            indices(false),
            [
                (Participants, 0),
                (Message, 0),
                (Participants, 1),
                (Message, 2),
                (Message, 3)
            ]
        );
        assert_eq!(rows.last_marker, Some(messages[1].event_id));
        assert_eq!(rows.message_index(messages[2].event_id), Some(2));
        assert_ne!(rows.version(true), rows.version(false));
    }

    #[test]
    fn versions_admit_only_exact_prefix_growth_and_fence_branch_changes() {
        let mut rows = HistoryRows::default();
        let mut messages: MessageHistory =
            [message(1, MessageRole::User), message(2, MessageRole::User)]
                .into_iter()
                .collect();
        let participants = ParticipantHistory::new();
        rows.reconcile(selection(1), &messages, &participants);
        let version = rows.version(true);
        messages.push(message(3, MessageRole::User));
        assert!(!rows.reconcile(selection(1), &messages, &participants));
        assert_eq!(version, rows.version(true));
        messages = edit(&messages, 1, |row| row.content = "edit".into());
        rows.reconcile(selection(1), &messages, &participants);
        assert_eq!(version, rows.version(true));
        messages = edit(&messages, 1, |row| {
            row.event_id = EventId(uuid::Uuid::from_u128(4))
        });
        messages.push(message(5, MessageRole::User));
        rows.reconcile(selection(1), &messages, &participants);
        assert_ne!(version, rows.version(true));
        let version = rows.version(true);
        assert!(rows.reconcile(selection(2), &messages, &participants));
        assert_ne!(version, rows.version(true));
        assert!(rows.reconcile(selection(2), &MessageHistory::default(), &participants));
        assert_eq!(rows.len(true), 0);
    }

    #[test]
    fn prefix_proof_reuses_keys_and_rejects_participant_or_request_mutation() {
        let mut rows = HistoryRows::default();
        let old: MessageHistory = [
            message(1, MessageRole::User),
            message(2, MessageRole::System),
        ]
        .into_iter()
        .collect();
        let mut participants = ParticipantHistory::new();
        let set = [
            ConversationSpeaker::Player,
            ConversationSpeaker::Character(CharacterId::Crazy),
        ]
        .into_iter()
        .collect();
        participants.insert(old[0].event_id, set);
        rows.reconcile(selection(1), &old, &participants);
        let version = rows.version(true);
        let key_allocation = rows.row(true, 1).key.as_ptr();
        let mut new = old.clone();
        let request = RequestId(uuid::Uuid::from_u128(17));
        let mut reply = message(3, MessageRole::Assistant);
        Arc::make_mut(&mut reply).request_id = Some(request);
        new.push(reply);
        let mut next_participants = participants.clone();
        next_participants.insert(new[2].event_id, participants[&old[0].event_id].clone());
        rows.update(&old, &participants, &new, &next_participants);
        assert_eq!(rows.row(true, 1).key.as_ptr(), key_allocation);
        assert_eq!(rows.version(true), version);
        assert_eq!(rows.len(true), 4);
        assert_eq!(rows.len(false), 3);
        assert!(rows.accepted(request));
        assert_eq!(rows.last_marker, Some(old[0].event_id));
        let mut changed = edit(&new, 2, |row| row.request_id = None);
        rows.update(&new, &next_participants, &changed, &next_participants);
        assert!(!rows.accepted(request));
        rows.update(&changed, &next_participants, &new, &next_participants);
        assert!(rows.accepted(request));
        changed = new.clone();
        let mut changed_participants = next_participants.clone();
        changed_participants.remove(&old[0].event_id);
        rows.update(&new, &next_participants, &changed, &changed_participants);
        assert_ne!(rows.version(true), version);
        assert_eq!(rows.last_marker, Some(new[2].event_id));
    }

    #[test]
    fn prefix_with_changed_marker_value_or_hidden_marker_matches_full_reconcile() {
        let old: MessageHistory = (0..1000)
            .map(|i| {
                message(
                    i + 1,
                    if i % 3 == 0 {
                        MessageRole::System
                    } else {
                        MessageRole::User
                    },
                )
            })
            .collect();
        let mut participants = ParticipantHistory::new();
        let first = old[0].event_id;
        let set = [
            ConversationSpeaker::Player,
            ConversationSpeaker::Character(CharacterId::Crazy),
        ]
        .into_iter()
        .collect();
        participants.insert(first, set);
        let mut rows = HistoryRows::default();
        rows.reconcile(selection(1), &old, &participants);
        let mut new = old.clone();
        new.push(message(1001, MessageRole::Assistant));
        let mut next = participants.clone();
        let hidden = EventId(uuid::Uuid::from_u128(2000));
        next.insert(hidden, participants[&first].clone());
        next.insert(new[1000].event_id, participants[&first].clone());
        // Equal value with distinct allocation is unchanged; hidden marker is irrelevant.
        next.insert(first, participants[&first].clone());
        rows.update(&old, &participants, &new, &next);
        let mut expected = HistoryRows::default();
        expected.reconcile(selection(1), &new, &next);
        for show in [false, true] {
            assert_eq!(rows.len(show), expected.len(show));
            for i in 0..rows.len(show) {
                let a = rows.row(show, i);
                let b = expected.row(show, i);
                assert_eq!(
                    (&a.key, a.message, a.event, a.kind),
                    (&b.key, b.message, b.event, b.kind)
                );
            }
        }
        let previous = next.clone();
        next.insert(
            first,
            [
                ConversationSpeaker::Player,
                ConversationSpeaker::Character(CharacterId::Kind),
            ]
            .into_iter()
            .collect(),
        );
        rows.update(&new, &previous, &new, &next);
        let mut missing = next.clone();
        missing.remove(&new[1000].event_id);
        rows.update(&new, &next, &new, &missing);
        let changed = edit(&new, 200, |row| row.role = MessageRole::Assistant);
        rows.update(&new, &missing, &changed, &next);
    }

    fn flat_oracle(
        messages: &MessageHistory,
        participants: &ParticipantHistory,
        show: bool,
    ) -> Vec<(String, usize, EventId, HistoryRowKind)> {
        let mut expected = Vec::new();
        let mut previous = None;
        for (rank, message) in messages.iter().enumerate() {
            if let Some(set) = participants.get(&message.event_id) {
                if previous != Some(set) {
                    expected.push((
                        format!("sandbox-participants-{}", message.event_id.0),
                        rank,
                        message.event_id,
                        HistoryRowKind::Participants,
                    ));
                }
                previous = Some(set);
            }
            if show || message.role != MessageRole::System {
                expected.push((
                    message.event_id.0.to_string(),
                    rank,
                    message.event_id,
                    HistoryRowKind::Message,
                ));
            }
        }
        expected
    }

    fn assert_oracle(
        rows: &HistoryRows,
        messages: &MessageHistory,
        participants: &ParticipantHistory,
    ) {
        for show in [false, true] {
            let expected = flat_oracle(messages, participants, show);
            assert_eq!(rows.len(show), expected.len());
            for (i, (key, rank, event, kind)) in expected.iter().enumerate() {
                let actual = rows.row(show, i);
                assert_eq!(
                    (actual.key, actual.message, actual.event, actual.kind),
                    (key.as_str(), *rank, *event, *kind)
                );
            }
        }
        let expected = flat_oracle(messages, participants, true);
        assert_eq!(
            rows.last_marker,
            expected
                .iter()
                .rev()
                .find(|row| row.3 == HistoryRowKind::Participants)
                .map(|row| row.2)
        );
        for (rank, message) in messages.iter().enumerate() {
            assert_eq!(rows.message_index(message.event_id), Some(rank));
        }
        for id in 0..7 {
            let request = RequestId(uuid::Uuid::from_u128(id));
            assert_eq!(
                rows.accepted(request),
                messages
                    .iter()
                    .any(|m| m.role == MessageRole::Assistant && m.request_id == Some(request))
            );
        }
    }

    #[test]
    fn shared_sparse_mutations_match_flat_oracle_and_preserve_filtered_prefix_contract() {
        fn next(seed: &mut u64) -> u64 {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed
        }
        let full: MessageHistory = (0..180)
            .map(|i| {
                let mut row = message(
                    i + 1,
                    match i % 3 {
                        0 => MessageRole::System,
                        1 => MessageRole::User,
                        _ => MessageRole::Assistant,
                    },
                );
                Arc::make_mut(&mut row).request_id = Some(RequestId(uuid::Uuid::from_u128(i % 7)));
                row
            })
            .collect();
        let sets: [std::collections::BTreeSet<_>; 3] = [
            [
                ConversationSpeaker::Player,
                ConversationSpeaker::Character(CharacterId::Crazy),
            ]
            .into_iter()
            .collect(),
            [
                ConversationSpeaker::Player,
                ConversationSpeaker::Character(CharacterId::Kind),
            ]
            .into_iter()
            .collect(),
            Default::default(),
        ];
        let mut seed = 0x4347139faab3u64;
        let mut visible = vec![true; full.len()];
        let mut old = full.clone();
        let mut participants = ParticipantHistory::new();
        let mut rows = HistoryRows::default();
        rows.reconcile(selection(1), &old, &participants);
        for step in 0..700 {
            let mut next_participants = participants.clone();
            for _ in 0..1 + step % 7 {
                let slot = (next(&mut seed) % full.len() as u64) as usize;
                match next(&mut seed) % 5 {
                    0 => visible[slot] = !visible[slot],
                    1 => next_participants.remove(&full[slot].event_id),
                    x => next_participants
                        .insert(full[slot].event_id, sets[(x - 2) as usize].clone()),
                }
            }
            let mut new = full.clone();
            for (rank, present) in visible.iter().enumerate().rev() {
                if !present {
                    new.remove(rank);
                }
            }
            let before = [
                flat_oracle(&old, &participants, false),
                flat_oracle(&old, &participants, true),
            ];
            let versions = [rows.version(false), rows.version(true)];
            rows.update(&old, &participants, &new, &next_participants);
            assert_oracle(&rows, &new, &next_participants);
            for (rank, present) in visible.iter().enumerate() {
                if !present {
                    assert!(rows.message_index(full[rank].event_id).is_none());
                }
            }
            for show in [false, true] {
                let expected = flat_oracle(&new, &next_participants, show);
                let old = &before[show as usize];
                let prefix = old.len() <= expected.len()
                    && old.iter().zip(&expected).all(|(a, b)| a.0 == b.0);
                assert_eq!(
                    rows.version(show) == versions[show as usize],
                    prefix,
                    "step={step},show={show}"
                );
            }
            old = new;
            participants = next_participants;
        }
    }

    #[test]
    fn independent_rekey_role_revisions_and_duplicate_request_counts() {
        let request = RequestId(uuid::Uuid::from_u128(4));
        let old: MessageHistory = (1..=12)
            .map(|id| {
                let mut row = message(
                    id,
                    if id % 2 == 0 {
                        MessageRole::Assistant
                    } else {
                        MessageRole::User
                    },
                );
                Arc::make_mut(&mut row).request_id = Some(request);
                row
            })
            .collect();
        let participants: ParticipantHistory = old
            .iter()
            .map(|m| {
                (
                    m.event_id,
                    [ConversationSpeaker::Player].into_iter().collect(),
                )
            })
            .collect();
        let mut rows = HistoryRows::default();
        rows.reconcile(selection(1), &old, &participants);
        let mut new = old.clone();
        new.remove(1);
        new.remove(2);
        rows.update(&old, &participants, &new, &participants);
        assert!(rows.accepted(request));
        assert_oracle(&rows, &new, &participants);
        let reordered: MessageHistory = new.iter().rev().cloned().collect();
        rows.update(&new, &participants, &reordered, &participants);
        assert_oracle(&rows, &reordered, &participants);
        let users: MessageHistory = reordered
            .iter()
            .map(|m| {
                let mut m = m.clone();
                Arc::make_mut(&mut m).role = MessageRole::System;
                m
            })
            .collect();
        let all_version = rows.version(true);
        let filtered = rows.version(false);
        rows.update(&reordered, &participants, &users, &participants);
        assert!(!rows.accepted(request));
        assert_oracle(&rows, &users, &participants);
        assert_eq!(rows.version(true), all_version);
        assert_ne!(rows.version(false), filtered);
        assert_eq!(rows.len(false), 1);
        assert!(rows.reconcile(selection(2), &users, &participants));
        assert_ne!(rows.version(true), all_version);
    }

    #[test]
    fn bulk_independent_rekey_uses_same_row_index_and_exact_prefix() {
        let full: MessageHistory = (0..240)
            .map(|id| {
                message(
                    id + 1,
                    if id % 4 == 0 {
                        MessageRole::System
                    } else {
                        MessageRole::User
                    },
                )
            })
            .collect();
        let markers: ParticipantHistory = full
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 3 == 0)
            .map(|(i, m)| {
                (
                    m.event_id,
                    [ConversationSpeaker::Character(if i % 2 == 0 {
                        CharacterId::Crazy
                    } else {
                        CharacterId::Kind
                    })]
                    .into_iter()
                    .collect(),
                )
            })
            .collect();
        let mut rows = HistoryRows::default();
        rows.reconcile(selection(1), &full, &markers);
        let independent: MessageHistory = full.iter().rev().take(180).cloned().collect();
        let version = rows.version(true);
        rows.update(&full, &markers, &independent, &markers);
        assert_ne!(rows.version(true), version);
        assert_oracle(&rows, &independent, &markers);
        let mut appended = independent.clone();
        for i in 300..600 {
            appended.push(message(i, MessageRole::User));
        }
        let version = rows.version(true);
        rows.update(&independent, &markers, &appended, &markers);
        assert_eq!(rows.version(true), version);
        assert_oracle(&rows, &appended, &markers);
    }
}

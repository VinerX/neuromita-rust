//! Disposable, selection-scoped presentation of accepted Timeline messages.
use super::features::chat::media::image_reference;
use super::features::chat::{
    HistoryRows, disclosure::Publication, message_session::RowDisclosures,
};
use super::features::session::SessionSlot;
use super::state::ChatSurfaceStamp;
use neuromita::{
    timeline::{
        EventId,
        domain::{MessageRole, ProjectedMessage, TimelineAssetRef},
    },
    turn::ResponseSegment,
};
use rune::{Image, PointerPress, TextEdit};
use uuid::Uuid;

/// A virtual row's callbacks belong to one mounted conversation, not just an
/// event ID. The same selection can survive a trip to another page.
#[derive(Clone, Copy)]
pub(super) struct MessageScope {
    surface: ChatSurfaceStamp,
    selection: neuromita::timeline::selection::TimelineSelection,
    epoch: u64,
    system_epoch: u64,
}

impl MessageScope {
    pub fn new(
        s: &super::state::State,
        snapshot: &neuromita::presentation::ConversationSnapshot,
    ) -> Self {
        Self {
            surface: s.chat_surface_stamp(),
            selection: snapshot.selection,
            epoch: s.message_epoch(),
            system_epoch: s.system_message_epoch(),
        }
    }

    pub fn current(self, s: &super::state::State) -> bool {
        s.chat_surface_current(self.surface)
            && s.message_epoch() == self.epoch
            && s.chat()
                .conversation()
                .snapshot()
                .is_some_and(|v| v.selection == self.selection)
    }

    pub fn canonical_message(
        self,
        s: &super::state::State,
        id: EventId,
    ) -> Option<&ProjectedMessage> {
        if !self.current(s) {
            return None;
        }
        let snapshot = s.chat().conversation().snapshot()?;
        let message = s.chat().conversation().history().message(snapshot, id)?;
        (message.role != MessageRole::System || s.system_message_epoch() == self.system_epoch)
            .then_some(message)
    }

    pub fn message(self, s: &super::state::State, id: EventId) -> Option<&ProjectedMessage> {
        let message = self.canonical_message(s, id)?;
        if s.hidden_chat_through()
            .is_some_and(|through| message.sequence <= through)
        {
            return None;
        }
        (message.role != MessageRole::System
            || s.settings
                .as_ref()
                .is_none_or(|v| v.values.interface.chat_presentation.show_system_messages))
        .then_some(message)
    }
}

#[derive(Default)]
pub(super) struct MessageUi {
    epoch: u64,
    system_epoch: u64,
    hidden_through: Option<u64>,
    expanded: RowDisclosures,
    expanded_series: RowDisclosures,
    pub replies: std::collections::HashMap<EventId, ReplyRead>,
    pub thumbnails: super::sandbox_thumbnails::Thumbnails,
    pub menu: SessionSlot<(EventId, usize, PointerPress)>,
    pub record: SessionSlot<EventId>,
    pub edit: SessionSlot<MessageEdit>,
    pub image: SessionSlot<MessageImage>,
}

pub(super) struct ReplyRead {
    pub mode: neuromita::settings::StructuredDisplayMode,
    pub ticket: Uuid,
    pub scope: MessageScope,
    pub request: neuromita::request::RequestId,
    pub expansion: Publication<bool>,
    pub result: Option<Option<String>>,
}

pub(super) struct MessageEdit {
    pub event: EventId,
    pub fence: neuromita::request::TimelineFence,
    pub original: String,
    pub text: TextEdit,
}

pub(super) struct MessageImage {
    pub event: EventId,
    pub part: usize,
    pub asset: TimelineAssetRef,
    pub result: Option<Result<Image, String>>,
}

/// Keep canonical timestamps in UTC; only the UI projection applies host time zone rules.
pub(super) fn format_timestamp(
    unix_ms: u64,
    zone: Option<chrono_tz::Tz>,
) -> Option<(String, String)> {
    let time = chrono::DateTime::from_timestamp_millis(i64::try_from(unix_ms).ok()?)?;
    if let Some(zone) = zone {
        let local = time.with_timezone(&zone);
        Some((
            local.format("%H:%M").to_string(),
            format!("{} · {zone}", local.format("%Y-%m-%d %H:%M:%S %:z")),
        ))
    } else {
        Some((
            time.format("%H:%M").to_string(),
            format!("{} UTC", time.format("%Y-%m-%d %H:%M:%S")),
        ))
    }
}

impl MessageUi {
    pub fn selection_changed(&mut self) {
        self.replies.clear();
        self.hidden_through = None;
        self.retire_epoch();
        self.clear_dialogs();
        self.thumbnails.selection_changed();
    }

    pub fn hidden_through(&self) -> Option<u64> {
        self.hidden_through
    }

    pub fn set_hidden_through(&mut self, through: Option<u64>) {
        if self.hidden_through == through {
            return;
        }
        self.selection_changed();
        self.hidden_through = through;
    }

    pub fn clear_dialogs(&mut self) {
        self.menu.clear();
        self.record.clear();
        self.edit.clear();
        self.image.clear();
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn system_epoch(&self) -> u64 {
        self.system_epoch
    }

    pub fn observe_system_visibility(&mut self, show: bool, is_system: impl Fn(EventId) -> bool) {
        self.system_epoch = self
            .system_epoch
            .checked_add(1)
            .expect("system message filter epoch exhausted");
        if !show {
            self.record.retain(|id| !is_system(*id));
            self.menu.retain(|(id, ..)| !is_system(*id));
            self.image.retain(|image| !is_system(image.event));
            self.thumbnails.hide_events(is_system);
        }
    }
    fn retire_epoch(&mut self) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("message surface epoch exhausted");
    }

    pub fn set_structured_default(&mut self, expanded: bool) {
        self.expanded.set_default(expanded);
    }

    pub fn expansion(&self, id: EventId, series: bool) -> Publication<bool> {
        let map = if series {
            &self.expanded_series
        } else {
            &self.expanded
        };
        map.publication(id)
    }

    #[cfg(test)]
    pub fn expanded(&self, id: EventId) -> bool {
        self.expansion(id, false).value()
    }
    #[cfg(test)]
    pub fn series_expanded(&self, id: EventId) -> bool {
        self.expansion(id, true).value()
    }

    pub fn toggle_at(&mut self, id: EventId, series: bool, expected: Publication<bool>) -> bool {
        let map = if series {
            &mut self.expanded_series
        } else {
            &mut self.expanded
        };
        if !map.toggle(id, expected) {
            return false;
        }
        if series && expected.value() {
            self.thumbnails.hide_series(id);
        }
        true
    }

    pub fn observe(
        &mut self,
        snapshot: &neuromita::presentation::ConversationSnapshot,
        history: &HistoryRows,
        reset: bool,
        fence: neuromita::request::TimelineFence,
    ) {
        if reset {
            self.retire_epoch();
            let mut expanded = std::mem::take(&mut self.expanded);
            expanded.clear_overrides();
            *self = Self {
                epoch: self.epoch,
                system_epoch: self.system_epoch,
                expanded,
                ..Self::default()
            };
        }
        let lookup = |id| history.message(snapshot, id);
        self.thumbnails.observe(fence, lookup);
        self.replies.retain(|id, entry| {
            lookup(*id).is_some_and(|m| m.diagnostic_request() == Some(entry.request))
        });
        self.expanded.retain(|id| lookup(id).is_some());
        self.expanded_series.retain(|id| lookup(id).is_some());
        self.menu
            .retain(|(id, index, _)| lookup(*id).is_some_and(|m| bubble_text(m, *index).is_some()));
        self.record.retain(|id| lookup(*id).is_some());
        self.edit.retain(|edit| lookup(edit.event).is_some());
        self.image.retain(|image| {
            lookup(image.event)
                .and_then(|m| image_reference(m, image.part))
                .as_ref()
                == Some(&image.asset)
        });
    }
}

#[derive(Clone, Copy)]
pub(super) struct MessageDialogBinding {
    pub scope: MessageScope,
    pub ticket: Uuid,
}

#[derive(Clone, Copy)]
pub(super) struct MessageMenuBinding {
    pub dialog: MessageDialogBinding,
    pub fence: neuromita::request::TimelineFence,
}

pub(super) struct MessageMenuRead {
    pub binding: MessageMenuBinding,
    pub event: EventId,
    pub index: usize,
    pub point: PointerPress,
    pub copy_text: String,
    pub can_edit: bool,
    pub can_hide: bool,
    pub diagnostic_request: Option<neuromita::request::RequestId>,
}

pub(super) enum MessageMenuIntent {
    Close,
    Copy(String),
    Record,
    Edit,
    Hide,
    Diagnostics(
        neuromita::request::RequestId,
        super::sandbox_diagnostics::Section,
    ),
}

pub(super) struct MessageEditRead<'a> {
    pub binding: MessageDialogBinding,
    pub text: &'a TextEdit,
    pub can_save: bool,
}

pub(super) struct MessageImageRead<'a> {
    pub binding: MessageDialogBinding,
    pub result: &'a Option<Result<Image, String>>,
}

pub(super) fn bubble_text(message: &ProjectedMessage, index: usize) -> Option<(String, bool)> {
    let groups = segments(message)
        .as_deref()
        .map(speech_groups)
        .unwrap_or_default();
    if groups.len() > 1 {
        groups
            .get(index)
            .map(|group| (group.text.clone(), index + 1 == groups.len()))
    } else {
        (index == 0).then(|| (message.content.clone(), true))
    }
}

pub(super) fn segments(message: &ProjectedMessage) -> Option<Vec<ResponseSegment>> {
    if message.role != MessageRole::Assistant {
        return None;
    }
    let content = message.fields.get("content")?;
    if !content.is_array() {
        return None;
    }
    let segments: Vec<ResponseSegment> = serde_json::from_value(content.clone()).ok()?;
    (!segments.is_empty()).then_some(segments)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SpeechGroup {
    pub target: String,
    pub text: String,
}

pub(super) fn speech_groups(segments: &[ResponseSegment]) -> Vec<SpeechGroup> {
    let mut groups: Vec<SpeechGroup> = Vec::new();
    for segment in segments {
        let text = segment.text.trim();
        if text.is_empty() {
            continue;
        }
        let target = segment
            .target
            .as_deref()
            .filter(|target| !target.is_empty())
            .unwrap_or("Player");
        if let Some(group) = groups
            .last_mut()
            .filter(|group| group.target.eq_ignore_ascii_case(target))
        {
            group.text.push(' ');
            group.text.push_str(text);
        } else {
            groups.push(SpeechGroup {
                target: target.into(),
                text: text.into(),
            });
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_use_historical_offsets_and_explicit_utc_fallback() {
        let winter = chrono::DateTime::parse_from_rfc3339("2026-01-01T10:00:00Z")
            .unwrap()
            .timestamp_millis() as u64;
        let summer = chrono::DateTime::parse_from_rfc3339("2026-07-01T10:00:00Z")
            .unwrap()
            .timestamp_millis() as u64;
        let zone = Some(chrono_tz::Europe::Amsterdam);
        assert_eq!(format_timestamp(winter, zone).unwrap().0, "11:00");
        assert_eq!(format_timestamp(summer, zone).unwrap().0, "12:00");
        assert!(format_timestamp(summer, zone).unwrap().1.contains("+02:00"));
        assert!(format_timestamp(summer, None).unwrap().1.ends_with("UTC"));
        assert!(format_timestamp(u64::MAX, None).is_none());
    }

    #[test]
    fn grouping_preserves_consecutive_recipients_and_ignores_empty_segments() {
        let make = |text: &str, target: Option<&str>| ResponseSegment {
            text: text.into(),
            target: target.map(str::to_owned),
            ..Default::default()
        };
        let groups = speech_groups(&[
            make("One", None),
            make(" two ", Some("player")),
            make("  ", Some("Kind")),
            make("Three", Some("Kind")),
            make("Four", None),
        ]);
        assert_eq!(
            groups,
            vec![
                SpeechGroup {
                    target: "Player".into(),
                    text: "One two".into()
                },
                SpeechGroup {
                    target: "Kind".into(),
                    text: "Three".into()
                },
                SpeechGroup {
                    target: "Player".into(),
                    text: "Four".into()
                },
            ]
        );
    }
}

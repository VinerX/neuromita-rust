//! Composition boundary for virtual-row, context-menu and message-dialog events.
use super::State;
use crate::desktop::{
    features::chat::disclosure::Publication,
    features::chat::media::{ThumbnailKey, image_keys},
    sandbox_messages::{
        MessageDialogBinding, MessageEditRead, MessageImageRead, MessageMenuBinding,
        MessageMenuIntent, MessageMenuRead, MessageScope, VoiceReplay, bubble_text,
    },
};
use neuromita::{
    request::TimelineFence,
    settings::StructuredDisplayMode,
    timeline::{EventId, domain::MessageRole},
};
use rune::{Image, PointerPress, TextEdit};
use uuid::Uuid;

impl State {
    pub(in crate::desktop) fn hidden_chat_through(&self) -> Option<u64> {
        self.sandbox_ui.messages.hidden_through()
    }

    pub(in crate::desktop) fn set_hidden_chat_through(&mut self, through: Option<u64>) {
        self.sandbox_ui.messages.set_hidden_through(through);
    }

    pub(in crate::desktop) fn message_epoch(&self) -> u64 {
        self.sandbox_ui.messages.epoch()
    }
    pub(in crate::desktop) fn system_message_epoch(&self) -> u64 {
        self.sandbox_ui.messages.system_epoch()
    }
    pub(in crate::desktop) fn message_timezone(&self) -> Option<chrono_tz::Tz> {
        self.sandbox_ui.message_timezone
    }
    pub(in crate::desktop) fn message_expansion(
        &self,
        event: EventId,
        series: bool,
    ) -> Publication<bool> {
        self.sandbox_ui.messages.expansion(event, series)
    }
    pub(in crate::desktop) fn message_thumbnail(
        &self,
        key: &ThumbnailKey,
    ) -> Option<&Result<Image, String>> {
        self.sandbox_ui.messages.thumbnails.get(key)
    }
    pub(in crate::desktop) fn message_menu_open(
        &mut self,
        scope: MessageScope,
        event: EventId,
        index: usize,
        point: PointerPress,
        expected: &str,
        last: bool,
    ) {
        if !scope
            .message(self, event)
            .and_then(|m| bubble_text(m, index))
            .is_some_and(|(text, end)| text == expected && end == last)
        {
            return;
        }
        self.sandbox_ui
            .messages
            .menu
            .open(Uuid::new_v4(), (event, index, point));
    }
    pub(in crate::desktop) fn message_menu_read(&self) -> Option<MessageMenuRead> {
        let (ticket, &(event, index, point)) = self.sandbox_ui.messages.menu.read()?;
        let snapshot = self.chat().conversation().snapshot()?;
        let scope = MessageScope::new(self, snapshot);
        let message = scope.message(self, event)?;
        let (copy_text, last) = bubble_text(message, index)?;
        let can_hide = last
            && self.sandbox_live()
            && !self.group_busy()
            && self.media_idle()
            && self.staged_file().is_none()
            && snapshot.actionable_messages.contains(&event);
        let can_edit = can_hide
            && message.role == MessageRole::User
            && message.speaker.as_deref() == Some("player")
            && message
                .fields
                .get("content")
                .is_some_and(serde_json::Value::is_string);
        let fence = TimelineFence {
            at: snapshot.at,
            selection: snapshot.selection,
        };
        let diagnostic_request = (self.sandbox_connected()
            && message.role == MessageRole::Assistant)
            .then_some(message.diagnostic_request())
            .flatten();
        Some(MessageMenuRead {
            binding: MessageMenuBinding {
                dialog: MessageDialogBinding { scope, ticket },
                fence,
            },
            event,
            index,
            point,
            copy_text,
            can_edit,
            can_hide,
            replaying: match &self.sandbox_ui.messages.replay {
                Some(replay) => (replay.event == event).then_some(true),
                None => (self.sandbox_live() && snapshot.can_replay_voice(event)).then_some(false),
            },
            diagnostic_request,
        })
    }
    pub(in crate::desktop) fn message_menu_intent(
        &mut self,
        binding: MessageMenuBinding,
        intent: MessageMenuIntent,
    ) -> Option<String> {
        if !binding.dialog.scope.current(self)
            || self
                .sandbox_ui
                .messages
                .menu
                .at(binding.dialog.ticket)
                .is_none()
        {
            return None;
        }
        if matches!(intent, MessageMenuIntent::Close) {
            self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
            return None;
        }
        let read = self.message_menu_read()?;
        match intent {
            MessageMenuIntent::Close => unreachable!(),
            MessageMenuIntent::ReplayVoice(stopping)
                if read.replaying == Some(stopping) && read.binding.fence == binding.fence =>
            {
                let origin = self.origin()?;
                self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
                if stopping {
                    self.sandbox_ui.messages.replay = None;
                } else {
                    let ticket = Uuid::new_v4();
                    let stop = tokio_util::sync::CancellationToken::new();
                    if self.dispatch(super::Command::ReplayVoice(
                        ticket,
                        origin,
                        binding.fence,
                        read.event,
                        stop.clone(),
                    )) {
                        self.sandbox_ui.messages.replay = Some(VoiceReplay {
                            ticket,
                            event: read.event,
                            stop,
                        });
                    }
                }
                None
            }
            MessageMenuIntent::Copy(expected) => {
                self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
                (expected == read.copy_text).then_some(read.copy_text)
            }
            MessageMenuIntent::Record if read.binding.fence == binding.fence => {
                self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
                self.sandbox_ui
                    .messages
                    .record
                    .open(Uuid::new_v4(), read.event);
                None
            }
            MessageMenuIntent::Diagnostics(request, section)
                if read.diagnostic_request == Some(request) =>
            {
                self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
                self.open_request_diagnostics(Some(request), section);
                None
            }
            MessageMenuIntent::Edit if read.can_edit && read.binding.fence == binding.fence => {
                self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
                self.sandbox_message_edit(read.event);
                None
            }
            MessageMenuIntent::Hide if read.can_hide && read.binding.fence == binding.fence => {
                self.sandbox_ui.messages.menu.close(binding.dialog.ticket);
                self.sandbox_hide_message(read.event, binding.fence);
                None
            }
            _ => None,
        }
    }
    pub(in crate::desktop) fn message_record_read(
        &self,
    ) -> Option<(
        MessageDialogBinding,
        Uuid,
        &neuromita::timeline::domain::ProjectedMessage,
    )> {
        let (ticket, &event) = self.sandbox_ui.messages.record.read()?;
        let snapshot = self.chat().conversation().snapshot()?;
        let scope = MessageScope::new(self, snapshot);
        Some((
            MessageDialogBinding { scope, ticket },
            snapshot.at.branch_id,
            scope.message(self, event)?,
        ))
    }
    pub(in crate::desktop) fn message_record_close(&mut self, binding: MessageDialogBinding) {
        if binding.scope.current(self) {
            self.sandbox_ui.messages.record.close(binding.ticket);
        }
    }
    pub(in crate::desktop) fn message_edit_read(&self) -> Option<MessageEditRead<'_>> {
        if self.chat().operations().change().is_some() {
            return None;
        }
        let (ticket, edit) = self.sandbox_ui.messages.edit.read()?;
        let scope = MessageScope::new(self, self.chat().conversation().snapshot()?);
        scope.message(self, edit.event)?;
        Some(MessageEditRead {
            binding: MessageDialogBinding { scope, ticket },
            text: &edit.text,
            can_save: self.sandbox_live()
                && !edit.text.text.trim().is_empty()
                && edit.original != edit.text.text,
        })
    }
    fn message_edit_current(&self, binding: MessageDialogBinding) -> bool {
        self.chat().operations().change().is_none()
            && self
                .sandbox_ui
                .messages
                .edit
                .at(binding.ticket)
                .is_some_and(|e| binding.scope.message(self, e.event).is_some())
    }
    pub(in crate::desktop) fn message_edit_at(
        &mut self,
        binding: MessageDialogBinding,
    ) -> Option<&mut TextEdit> {
        if !self.sandbox_live() || !self.message_edit_current(binding) {
            return None;
        }
        self.sandbox_ui
            .messages
            .edit
            .at_mut(binding.ticket)
            .map(|edit| &mut edit.text)
    }
    pub(in crate::desktop) fn message_edit_close(&mut self, binding: MessageDialogBinding) {
        if self.message_edit_current(binding) {
            self.sandbox_ui.messages.edit.close(binding.ticket);
        }
    }
    pub(in crate::desktop) fn message_edit_save(
        &mut self,
        binding: MessageDialogBinding,
        expected: &str,
    ) {
        if self.message_edit_current(binding)
            && self
                .sandbox_ui
                .messages
                .edit
                .at(binding.ticket)
                .is_some_and(|e| e.text.text == expected)
        {
            self.sandbox_save_message_edit();
        }
    }
    pub(in crate::desktop) fn message_image_read(&self) -> Option<MessageImageRead<'_>> {
        let (ticket, image) = self.sandbox_ui.messages.image.read()?;
        let scope = MessageScope::new(self, self.chat().conversation().snapshot()?);
        scope.message(self, image.event)?;
        Some(MessageImageRead {
            binding: MessageDialogBinding { scope, ticket },
            result: &image.result,
        })
    }
    pub(in crate::desktop) fn message_image_close(&mut self, binding: MessageDialogBinding) {
        if binding.scope.current(self) {
            self.sandbox_ui.messages.image.close(binding.ticket);
        }
    }
    pub(in crate::desktop) fn message_image_open(
        &mut self,
        scope: MessageScope,
        key: &ThumbnailKey,
        series: Option<Publication<bool>>,
    ) -> bool {
        if !self.message_tile_current(scope, key, series) {
            return false;
        }
        self.sandbox_open_image(key.event, key.part);
        true
    }
    fn message_tile_current(
        &self,
        scope: MessageScope,
        key: &ThumbnailKey,
        series: Option<Publication<bool>>,
    ) -> bool {
        key.matches(scope.message(self, key.event))
            && series.is_none_or(|binding| {
                binding.value() && self.message_expansion(key.event, true) == binding
            })
    }
    pub(in crate::desktop) fn message_tile_visibility(
        &mut self,
        scope: MessageScope,
        key: ThumbnailKey,
        series: Option<Publication<bool>>,
        visible: bool,
    ) {
        if visible {
            if !self.message_tile_current(scope, &key, series) {
                return;
            }
        } else if !key.matches(scope.canonical_message(self, key.event))
            || series.is_some_and(|binding| self.message_expansion(key.event, true) != binding)
        {
            return;
        }
        let Some(snapshot) = self.chat().conversation().snapshot() else {
            return;
        };
        self.sandbox_thumbnail_visibility(self.origin(), snapshot.selection, key, visible);
    }
    pub(in crate::desktop) fn message_series_toggle(
        &mut self,
        scope: MessageScope,
        event: EventId,
        keys: &[ThumbnailKey],
        binding: Publication<bool>,
    ) -> bool {
        if !scope
            .message(self, event)
            .is_some_and(|m| image_keys(m) == keys)
            || !self.sandbox_ui.messages.toggle_at(event, true, binding)
        {
            return false;
        }
        self.queue_thumbnail();
        true
    }
    pub(in crate::desktop) fn message_reply(
        &self,
        message: &neuromita::timeline::domain::ProjectedMessage,
    ) -> Option<&crate::desktop::sandbox_messages::ReplyRead> {
        let entry = self.sandbox_ui.messages.replies.get(&message.event_id)?;
        (entry.scope.current(self)
            && self.settings.as_ref()?.values.interface.structured_display == entry.mode
            && message.role == MessageRole::Assistant
            && message.diagnostic_request() == Some(entry.request)
            && self.message_expansion(message.event_id, false) == entry.expansion)
            .then_some(entry)
    }

    pub(in crate::desktop) fn load_message_reply(
        &mut self,
        scope: MessageScope,
        event: EventId,
        request: Option<neuromita::request::RequestId>,
        expansion: Publication<bool>,
    ) {
        let Some(request) = request else { return };
        let Some(message) = scope.message(self, event) else {
            return;
        };
        let Some(mode) = self
            .settings
            .as_ref()
            .map(|settings| settings.values.interface.structured_display)
        else {
            return;
        };
        if !expansion.value()
            || self.message_expansion(event, false) != expansion
            || message.role != MessageRole::Assistant
            || message.diagnostic_request() != Some(request)
            || self.message_reply(message).is_some()
            || mode == StructuredDisplayMode::Off
        {
            return;
        }
        let ticket = Uuid::new_v4();
        let Some(snapshot) = self.chat().conversation().snapshot() else {
            return;
        };
        let sent = self.dispatch(super::Command::ReadReplyText(
            ticket,
            snapshot.selection,
            event,
            request,
            mode == StructuredDisplayMode::Brief,
        ));
        self.sandbox_ui.messages.replies.insert(
            event,
            crate::desktop::sandbox_messages::ReplyRead {
                mode,
                ticket,
                scope,
                request,
                expansion,
                result: (!sent).then_some(None),
            },
        );
    }

    pub(in crate::desktop) fn receive_message_reply(
        &mut self,
        ticket: Uuid,
        event: EventId,
        result: Option<String>,
    ) -> bool {
        let Some(entry) = self.sandbox_ui.messages.replies.get(&event) else {
            return false;
        };
        if entry.ticket != ticket || entry.result.is_some() {
            return false;
        }
        let scope = entry.scope;
        if !self
            .settings
            .as_ref()
            .is_some_and(|v| v.values.interface.structured_display != StructuredDisplayMode::Off)
            || scope
                .message(self, event)
                .and_then(|message| self.message_reply(message))
                .is_none()
        {
            self.sandbox_ui.messages.replies.remove(&event);
            return false;
        }
        self.sandbox_ui
            .messages
            .replies
            .get_mut(&event)
            .unwrap()
            .result = Some(result);
        true
    }

    pub(in crate::desktop) fn message_structured_toggle(
        &mut self,
        scope: MessageScope,
        event: EventId,
        mode: StructuredDisplayMode,
        binding: Publication<bool>,
    ) -> bool {
        if mode == StructuredDisplayMode::Off
            || !self
                .settings
                .as_ref()
                .is_some_and(|v| v.values.interface.structured_display == mode)
            || !scope
                .message(self, event)
                .is_some_and(|m| m.role == MessageRole::Assistant)
        {
            return false;
        }
        if !self.sandbox_ui.messages.toggle_at(event, false, binding) {
            return false;
        }
        self.sandbox_ui.messages.replies.remove(&event);
        let expansion = self.message_expansion(event, false);
        if expansion.value() {
            let request = scope
                .message(self, event)
                .and_then(|m| m.diagnostic_request());
            self.load_message_reply(scope, event, request, expansion);
        }
        true
    }
}

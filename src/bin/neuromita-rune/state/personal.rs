use super::{Connection, Page, State};
use crate::desktop_common::contracts::{Command, PersonalAction, PersonalReceipt, PersonalTicket};
use neuromita::{character::CharacterId, presentation::ConversationSnapshot};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

#[derive(Default)]
pub(in crate::desktop) struct PersonalUi {
    pub active: bool,
    selected: Option<CharacterId>,
    threads: HashMap<CharacterId, Thread>,
    pub picker: bool,
    playback: tokio_util::sync::CancellationToken,
}

pub(in crate::desktop) struct Thread {
    pub editor: rune::TextEdit,
    pub history: Option<Arc<ConversationSnapshot>>,
    pub non_system: Arc<[usize]>,
    pub failure: Option<String>,
    pending: Option<(Uuid, bool)>,
    pub interrupted: bool,
}

impl Default for Thread {
    fn default() -> Self {
        Self {
            editor: rune::TextEdit::new(""),
            history: None,
            non_system: Default::default(),
            failure: None,
            pending: None,
            interrupted: false,
        }
    }
}

impl Thread {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn sending(&self) -> bool {
        matches!(self.pending, Some((_, true)))
    }
}

impl PersonalUi {
    pub(super) fn leave_view(&mut self) {
        self.picker = false;
        self.playback.cancel();
        self.playback = Default::default();
    }

    pub(super) fn disconnect(&mut self) {
        self.leave_view();
        for thread in self.threads.values_mut() {
            thread.interrupted |= thread.sending();
            thread.pending = None;
            thread.history = None;
            thread.failure = None;
        }
    }

    pub fn current(&self) -> Option<(CharacterId, &Thread)> {
        let id = self.selected?;
        Some((id, self.threads.get(&id)?))
    }

    pub(super) fn receive(&mut self, receipt: PersonalReceipt) -> bool {
        let PersonalReceipt {
            ticket,
            admitted,
            failure,
            history,
        } = receipt;
        let Some(thread) = self.threads.get_mut(&ticket.character) else {
            return false;
        };
        let Some((id, sending)) = thread.pending else {
            return false;
        };
        if id != ticket.id
            || history
                .as_ref()
                .is_ok_and(|v| v.character != ticket.character || v.group.is_some())
        {
            return false;
        }
        thread.pending = None;
        if sending && admitted {
            thread.editor = rune::TextEdit::new("");
        }
        if sending || thread.history.is_none() {
            thread.failure = failure;
        }
        match history {
            Ok(snapshot) => {
                use neuromita::timeline::domain::MessageRole;
                thread.non_system = snapshot
                    .messages
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| (m.role != MessageRole::System).then_some(i))
                    .collect();
                thread.history = Some(Arc::from(snapshot));
            }
            Err(error) => {
                thread.failure = Some(error);
                thread.history = None;
            }
        }
        self.active && self.selected == Some(ticket.character)
    }
}

impl State {
    pub(in crate::desktop) fn personal_connected(&self) -> bool {
        !self.preview && matches!(self.connection, Connection::Connected(_))
    }

    pub(in crate::desktop) fn choose_history(&mut self, epoch: u64, personal: bool) {
        if self.mount().page() != Some(Page::Sandbox)
            || epoch != self.navigation_epoch()
            || self.personal.active == personal
        {
            return;
        }
        if personal {
            let Some(id) = self
                .personal
                .selected
                .or_else(|| self.selection.map(|s| s.character))
            else {
                return;
            };
            self.sandbox_ui.dismiss_menus();
            self.sandbox_ui.messages.clear_dialogs();
            self.personal.selected = Some(id);
            self.personal.threads.entry(id).or_default();
        }
        self.navigation_changed();
        self.personal.active = personal;
        if personal {
            self.refresh_personal();
        } else {
            self.sandbox_ui.enter_media(self.capture_ui.view());
            self.queue_thumbnail();
        }
    }

    pub(in crate::desktop) fn personal_current(&self, epoch: u64) -> bool {
        self.personal.active
            && self.mount().page() == Some(Page::Sandbox)
            && self.navigation_epoch() == epoch
    }

    pub(in crate::desktop) fn personal_choose(&mut self, epoch: u64, id: CharacterId) {
        if !self.personal_current(epoch) || !self.personal.picker {
            return;
        }
        self.navigation_changed();
        self.personal.selected = Some(id);
        self.personal.threads.entry(id).or_default();
        self.refresh_personal();
    }

    pub(super) fn refresh_personal(&mut self) {
        if self.personal.active
            && self.personal_connected()
            && self.mount().page() == Some(Page::Sandbox)
        {
            self.queue_personal(PersonalAction::Read);
        }
    }

    fn queue_personal(&mut self, action: PersonalAction) {
        let Some(character) = self.personal.selected else {
            return;
        };
        let thread = self
            .personal
            .threads
            .get_mut(&character)
            .expect("selected personal thread");
        if thread.busy() {
            return;
        }
        let ticket = PersonalTicket {
            character,
            id: Uuid::new_v4(),
        };
        let sending = matches!(action, PersonalAction::Reply(..));
        if let Some(runtime) = &self.runtime
            && runtime
                .commands
                .try_send(Command::Personal(ticket, action))
                .is_ok()
        {
            thread.pending = Some((ticket.id, sending));
            if sending {
                thread.failure = None;
                thread.interrupted = false;
            }
        } else {
            let error = self.t(super::strings::core_unavailable());
            self.personal.threads.entry(character).or_default().failure = Some(error);
        }
    }

    pub(in crate::desktop) fn personal_editable(&self, epoch: u64) -> bool {
        self.personal_current(epoch)
            && self.personal_connected()
            && self.personal.current().is_some_and(|(_, thread)| {
                !thread.busy()
                    && thread
                        .history
                        .as_ref()
                        .is_some_and(|h| !h.read_only && !h.hardcore)
            })
    }

    pub(in crate::desktop) fn personal_editor(
        &mut self,
        epoch: u64,
    ) -> Option<&mut rune::TextEdit> {
        if !self.personal_editable(epoch) {
            return None;
        }
        Some(
            &mut self
                .personal
                .threads
                .get_mut(&self.personal.selected?)?
                .editor,
        )
    }

    pub(in crate::desktop) fn personal_submit(&mut self, epoch: u64) {
        if !self.personal_editable(epoch) {
            return;
        }
        let Some((_, thread)) = self.personal.current() else {
            return;
        };
        if thread.editor.text.trim().is_empty()
            || thread
                .history
                .as_ref()
                .is_none_or(|h| h.preset_setup_required)
        {
            return;
        }
        self.queue_personal(PersonalAction::Reply(
            thread.editor.text.clone(),
            self.personal.playback.clone(),
        ));
    }

    pub(in crate::desktop) fn personal_reload(&mut self, epoch: u64) {
        if self.personal_current(epoch) {
            self.refresh_personal();
        }
    }
}

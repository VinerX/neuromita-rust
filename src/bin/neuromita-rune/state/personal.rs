use super::{Connection, Page, State};
use crate::desktop::{
    features::chat::disclosure::{Publication, RosterMenu},
    sandbox_state::RosterIntent,
};
use crate::desktop_common::contracts::{Command, PersonalAction, PersonalReceipt, PersonalTicket};
use neuromita::{
    character::CharacterId,
    presentation::{ChatRoster, ConversationSnapshot},
};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

#[derive(Default)]
pub(in crate::desktop) struct PersonalUi {
    pub active: bool,
    live_hardcore: Option<bool>,
    sandbox_roster: Option<ChatRoster>,
    saved_character: Option<CharacterId>,
    sandbox: HashMap<ChatRoster, Thread>,
    saved: HashMap<ChatRoster, Thread>,
    pub roster_menu: RosterMenu,
    pub picker: bool,
    playback: tokio_util::sync::CancellationToken,
}

pub(in crate::desktop) struct Thread {
    pub editor: rune::TextEdit,
    pub history: Option<Arc<ConversationSnapshot>>,
    pub rows: Arc<crate::desktop::features::chat::HistoryRows>,
    pub failure: Option<String>,
    pending: Option<(Uuid, bool)>,
    pub interrupted: bool,
}

impl Default for Thread {
    fn default() -> Self {
        Self {
            editor: rune::TextEdit::new(""),
            history: None,
            rows: Default::default(),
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
    fn threads_mut(&mut self) -> &mut HashMap<ChatRoster, Thread> {
        if self.live_hardcore == Some(false) {
            &mut self.saved
        } else {
            &mut self.sandbox
        }
    }

    pub fn viewing_hardcore(&self) -> bool {
        self.live_hardcore.unwrap_or(false) != self.active
    }

    pub fn mode_known(&self) -> bool {
        self.live_hardcore.is_some()
    }

    pub(super) fn leave_view(&mut self) {
        self.picker = false;
        self.roster_menu.dismiss();
        self.playback.cancel();
        self.playback = Default::default();
    }

    pub(super) fn disconnect(&mut self) {
        self.leave_view();
        for thread in self.sandbox.values_mut().chain(self.saved.values_mut()) {
            thread.interrupted |= thread.sending();
            thread.pending = None;
            thread.history = None;
            thread.failure = None;
        }
    }

    fn selected(&self) -> Option<ChatRoster> {
        if self.live_hardcore == Some(false) {
            self.saved_character.map(ChatRoster::single)
        } else {
            self.sandbox_roster
        }
    }

    pub fn current(&self) -> Option<(ChatRoster, &Thread)> {
        let id = self.selected()?;
        let threads = if self.live_hardcore == Some(false) {
            &self.saved
        } else {
            &self.sandbox
        };
        Some((id, threads.get(&id)?))
    }

    pub(super) fn receive(&mut self, receipt: PersonalReceipt, wrong_mode: String) -> bool {
        let PersonalReceipt {
            ticket,
            admitted,
            failure,
            history,
        } = receipt;
        let saved_hardcore = self
            .saved
            .get(&ticket.roster)
            .is_some_and(|t| t.pending.is_some_and(|(id, _)| id == ticket.id));
        let threads = if saved_hardcore {
            &mut self.saved
        } else {
            &mut self.sandbox
        };
        let Some(thread) = threads.get_mut(&ticket.roster) else {
            return false;
        };
        let Some((id, sending)) = thread.pending else {
            return false;
        };
        if id != ticket.id
            || history.as_ref().is_ok_and(|v| {
                let roster = v
                    .group
                    .as_ref()
                    .map_or_else(|| ChatRoster::single(v.character), |group| group.roster);
                roster != ticket.roster || !roster.contains(v.character)
            })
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
            Ok(snapshot)
                if snapshot.hardcore != saved_hardcore
                    || (saved_hardcore && !snapshot.read_only) =>
            {
                thread.history = None;
                thread.failure = Some(wrong_mode);
            }
            Ok(snapshot) => {
                let mut rows = crate::desktop::features::chat::HistoryRows::default();
                rows.observe_transition(None, &snapshot);
                thread.rows = Arc::new(rows);
                thread.history = Some(Arc::from(snapshot));
            }
            Err(error) => {
                thread.failure = Some(error);
                thread.history = None;
            }
        }
        self.active
            && saved_hardcore == self.viewing_hardcore()
            && self.selected() == Some(ticket.roster)
    }
}

impl State {
    pub(in crate::desktop) fn personal_connected(&self) -> bool {
        !self.preview && matches!(self.connection, Connection::Connected(_))
    }

    pub(super) fn follow_history_mode(&mut self, hardcore: bool) {
        if self
            .personal
            .live_hardcore
            .replace(hardcore)
            .is_none_or(|old| old == hardcore)
        {
            return;
        }
        self.personal.saved.clear();
        for thread in self.personal.sandbox.values_mut() {
            thread.history = None;
            thread.rows = Default::default();
            thread.failure = None;
            if !thread.sending() {
                thread.pending = None;
            }
        }
        if self.personal.active {
            self.personal.active = false;
            if self.mount().page() == Some(Page::Sandbox) {
                self.navigation_changed();
                self.sandbox_ui.enter_media(self.capture_ui.view());
            }
        }
    }

    pub(in crate::desktop) fn choose_history(&mut self, epoch: u64, hardcore: bool) {
        let Some(live) = self.personal.live_hardcore else {
            return;
        };
        let personal = live != hardcore;
        if self.mount().page() != Some(Page::Sandbox)
            || epoch != self.navigation_epoch()
            || self.personal.active == personal
        {
            return;
        }
        if personal {
            let roster = self
                .personal
                .selected()
                .or_else(|| self.selection.map(|s| ChatRoster::single(s.character)));
            let Some(roster) = roster else { return };
            self.sandbox_ui.messages.clear_dialogs();
            if live {
                self.personal.sandbox_roster = Some(roster);
            } else {
                self.personal.saved_character = roster.members().next();
            }
            self.personal.threads_mut().entry(roster).or_default();
        }
        self.sandbox_ui.dismiss_menus();
        self.sandbox_ui
            .set_inspector_tab(crate::desktop::sandbox_state::InspectorTab::Session);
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
        if !self.personal_current(epoch)
            || !self.personal.viewing_hardcore()
            || !self.personal.picker
        {
            return;
        }
        self.navigation_changed();
        self.personal.saved_character = Some(id);
        self.personal
            .saved
            .entry(ChatRoster::single(id))
            .or_default();
        self.refresh_personal();
    }

    pub(in crate::desktop) fn personal_roster_intent(
        &mut self,
        epoch: u64,
        binding: Publication<bool>,
        intent: RosterIntent,
    ) {
        if !self.personal_current(epoch)
            || self.personal.viewing_hardcore()
            || !self.personal_connected()
        {
            return;
        }
        let Some(current) = self.personal.sandbox_roster else {
            return;
        };
        let menu = &mut self.personal.roster_menu;
        if !menu.admits(binding) {
            return;
        }
        let roster = match intent {
            RosterIntent::Toggle if !menu.open() => {
                menu.begin(binding, current);
                None
            }
            RosterIntent::Toggle | RosterIntent::Finish => {
                menu.finish(binding, current.members().next().expect("nonempty roster"))
            }
            RosterIntent::Select(id) => menu.select(binding, id),
            RosterIntent::Member(id, expected) => {
                menu.toggle_member(binding, id, expected);
                None
            }
            RosterIntent::Group(expected) => {
                menu.toggle_group(binding, expected, current);
                None
            }
            RosterIntent::AllHistory => None,
        };
        if let Some(roster) = roster.filter(|roster| *roster != current) {
            self.navigation_changed();
            self.personal.sandbox_roster = Some(roster);
            self.personal.sandbox.entry(roster).or_default();
            self.refresh_personal();
        }
    }

    pub(in crate::desktop) fn personal_diagnostic_request(
        &self,
    ) -> Option<neuromita::request::RequestId> {
        let (_, thread) = self.personal.current()?;
        let snapshot = thread.history.as_ref()?;
        snapshot
            .messages
            .iter()
            .rev()
            .filter(|message| message.role == neuromita::timeline::domain::MessageRole::Assistant)
            .filter(|message| thread.rows.includes(message, &snapshot.participants))
            .find_map(|message| message.diagnostic_request())
    }

    pub(in crate::desktop) fn personal_diagnostics(&mut self, epoch: u64) {
        if !self.personal_current(epoch) || !self.personal_connected() {
            return;
        }
        let (Some(origin), Some(request)) = (self.origin(), self.personal_diagnostic_request())
        else {
            return;
        };
        let Some(request) = self.personal.current().and_then(|(_, thread)| {
            let snapshot = thread.history.as_deref()?;
            crate::desktop_common::contracts::DiagnosticReply::from_history(
                snapshot,
                request,
                false,
                |message| thread.rows.includes(message, &snapshot.participants),
            )
        }) else {
            return;
        };
        // A missing archive must never fall back to the live character's latest trace.
        let ticket = uuid::Uuid::new_v4();
        if self.dispatch(crate::desktop_common::contracts::Command::DiagnosticView(
            origin,
            ticket,
            Some(request),
        )) {
            self.sandbox_ui
                .diagnostics
                .begin_at(ticket, crate::desktop::sandbox_diagnostics::Section::Prompt);
        }
    }

    pub(super) fn refresh_personal(&mut self) {
        if self.personal.active
            && self.personal_connected()
            && self.mount().page() == Some(Page::Sandbox)
        {
            self.queue_personal(if self.personal.viewing_hardcore() {
                PersonalAction::ReadHardcore
            } else {
                PersonalAction::Read
            });
        }
    }

    fn queue_personal(&mut self, action: PersonalAction) {
        let Some(roster) = self.personal.selected() else {
            return;
        };
        let thread = self
            .personal
            .threads_mut()
            .get_mut(&roster)
            .expect("selected personal thread");
        if thread.busy() {
            return;
        }
        let ticket = PersonalTicket {
            roster,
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
            self.personal
                .threads_mut()
                .entry(roster)
                .or_default()
                .failure = Some(error);
        }
    }

    pub(in crate::desktop) fn personal_editable(&self, epoch: u64) -> bool {
        self.personal_current(epoch)
            && !self.personal.viewing_hardcore()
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
                .sandbox
                .get_mut(&self.personal.sandbox_roster?)?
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

//! Rune adapter for the dialog-scoped history owner.
use super::{
    features::history::{
        HistoryEditor, HistoryEpoch, HistoryIntent, HistoryReceipt, HistoryRequest,
    },
    settings_kit as sk,
    state::State,
    strings as tr,
    theme::*,
};
use crate::desktop_common::contracts::{
    CharacterHistoryAction as Action, CharacterHistoryOutcome as Outcome, Command,
};
use neuromita::{
    character::CharacterId, presentation::ConversationChange, settings::SettingsArea,
    timeline::EventId,
};
use rune::{El, FileDialogOptions, ScrollSpec, TextStyle, col, row, text_input};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct HistoryScope {
    navigation: u64,
    epoch: HistoryEpoch,
}
impl State {
    pub(super) fn history_scope(&self) -> Option<HistoryScope> {
        Some(HistoryScope {
            navigation: self.navigation_epoch(),
            epoch: self.characters_ui.data.history()?.epoch(),
        })
    }
    pub(super) fn history_scope_current(&self, scope: HistoryScope) -> bool {
        self.characters_live()
            && self.mount().settings()
                == Some(super::settings_state::Tab::Section(
                    SettingsArea::Characters,
                ))
            && self.history_scope() == Some(scope)
            && self
                .characters_ui
                .data
                .history()
                .is_some_and(|h| h.character() == self.characters_ui.profile().selected())
    }
    pub(super) fn history_at(&mut self, scope: HistoryScope) -> Option<&mut HistoryEditor> {
        if !self.history_scope_current(scope) {
            return None;
        }
        self.characters_ui.data.history_mut()
    }
    pub(super) fn history_close_at(&mut self, scope: HistoryScope) {
        if self.history_at(scope).is_some_and(|h| h.browse()) {
            self.characters_ui.data = Default::default();
        }
    }
    pub(super) fn character_history_select_at(&mut self, scope: HistoryScope, id: EventId) {
        if let Some(h) = self.history_at(scope) {
            h.select(id);
        }
    }
    pub(super) fn history_writable(&self) -> bool {
        let Some(page) = self
            .character_history_read()
            .filter(|h| !h.detailed)
            .and_then(HistoryEditor::page)
        else {
            return false;
        };
        self.sandbox_live()
            && self
                .chat()
                .conversation()
                .snapshot()
                .is_some_and(|snapshot| {
                    snapshot.selection == page.selection
                        && snapshot.at.branch_id == page.at.branch_id
                })
    }
    fn character_history_request(&mut self, intent: HistoryIntent) {
        if !self.characters_live()
            || (!self.history_writable() && !matches!(&intent, HistoryIntent::Export(..)))
        {
            return;
        }
        let Some(h) = self.characters_ui.data.history().filter(|h| {
            h.pending().is_none() && h.character() == self.characters_ui.profile().selected()
        }) else {
            return;
        };
        let character = h.character();
        let ticket = self.next_history_ticket();
        let (action, request) = match intent {
            HistoryIntent::Preview(fence, change) => (
                Action::Preview(fence, change.clone()),
                HistoryRequest::Preview(ticket, fence, change),
            ),
            HistoryIntent::Apply(plan) => (Action::Apply(plan), HistoryRequest::Apply(ticket)),
            HistoryIntent::Export(fence, path) => {
                (Action::Export(fence, path), HistoryRequest::Export(ticket))
            }
        };
        let sent = self.dispatch(Command::CharacterHistoryAction(ticket, character, action));
        let result = if sent {
            Ok(())
        } else {
            Err(self
                .error
                .clone()
                .unwrap_or_else(|| "History dispatch failed".into()))
        };
        if let Some(h) = self.characters_ui.data.history_mut() {
            h.record_request(request, result);
        }
    }
    fn history_revise(&mut self, scope: HistoryScope, revision: u64) {
        if let Some(intent) = self
            .history_at(scope)
            .and_then(|h| h.revise_intent(revision))
        {
            self.character_history_request(intent);
        }
    }
    fn history_hide(&mut self, scope: HistoryScope) {
        if let Some(intent) = self.history_at(scope).and_then(|h| h.hide_intent()) {
            self.character_history_request(intent);
        }
    }
    fn history_confirm(&mut self, scope: HistoryScope) {
        if !self.history_writable() {
            return;
        }
        if let Some(intent) = self
            .history_at(scope)
            .and_then(HistoryEditor::confirm_intent)
        {
            self.character_history_request(intent);
        }
    }
    fn history_export(&mut self, scope: HistoryScope, tx: &mut rune::Tx) {
        let Some(h) = self.history_at(scope) else {
            return;
        };
        let character = h.character();
        let Some(ticket) = h.begin_export() else {
            return;
        };
        let scope = HistoryScope {
            navigation: scope.navigation,
            epoch: h.epoch(),
        };
        tx.save_file(
            FileDialogOptions {
                title: self.t(tr::history_export()),
                file_name: Some(format!("{}-visible-history.json", character.as_str())),
                ..Default::default()
            }
            .filter("JSON", &["json"]),
            move |s: &mut State, result, tx| {
                let Some(h) = s.history_at(scope) else {
                    tx.live_only();
                    return;
                };
                if let Some(intent) = h.finish_export(ticket, result.map_err(|e| e.to_string())) {
                    s.character_history_request(intent);
                }
            },
        );
    }
    pub fn character_history_action_result(
        &mut self,
        ticket: u64,
        character: CharacterId,
        result: Result<Outcome, String>,
    ) -> bool {
        if self.characters_ui.profile().selected() != character {
            return false;
        }
        let result = result.map(|outcome| match outcome {
            Outcome::Preview(plan) => HistoryReceipt::Preview(plan),
            Outcome::Applied(refresh) => HistoryReceipt::Applied(refresh),
            Outcome::Exported(publication) => HistoryReceipt::Exported(publication),
        });
        self.characters_ui
            .data
            .history_mut()
            .is_some_and(|h| h.action_result(ticket, character, result))
    }
}

pub(super) fn view(s: &State) -> El {
    let h = s.character_history_read().expect("history view");
    let scope = s.history_scope().expect("history view scope");
    let idle = h.pending().is_none() && s.characters_live();
    let browse = idle && h.browse();
    let writable = s.history_writable();
    let mut body = col().key("characters-history-actions").w_full().gap(8.0);
    if !h.detailed
        && let Some(content) = h.content()
    {
        let revision = content.content_revision();
        body = body
            .child(sk::ink(s.t(tr::history_edit())).key("history-edit-label"))
            .child(
                col()
                    .key("history-edit-scroll")
                    .w_full()
                    .h(84.0)
                    .padding(8.0)
                    .fill(c(SETTINGS_FIELD))
                    .border(1.0, c(SETTINGS_BORDER))
                    .radius(8.0)
                    .scroll(ScrollSpec::default())
                    .child(
                        text_input(content, TextStyle::new(12.0, 400.0).lh(18.0))
                            .key("history-edit-content")
                            .label(s.t(tr::history_edit()))
                            .w_full()
                            .min_h(24.0)
                            .wrap_anywhere()
                            .color(c(TEXT))
                            .focusable(writable && idle && h.can_revise() && h.preview().is_none())
                            .disabled(
                                !writable || !idle || !h.can_revise() || h.preview().is_some(),
                            )
                            .on_edit_opt(move |s: &mut State| {
                                if !s.history_writable() {
                                    return None;
                                }
                                s.history_at(scope)?.content_mut(scope.epoch)
                            }),
                    ),
            )
            .child(
                row()
                    .key("history-edit-actions")
                    .gap(8.0)
                    .child(
                        sk::button_enabled(
                            "history-edit-save",
                            s.t(tr::api_save()),
                            None,
                            true,
                            writable
                                && idle
                                && h.can_revise()
                                && h.dirty()
                                && h.preview().is_none()
                                && !content.text.trim().is_empty(),
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| s.history_revise(scope, revision))
                        .build(),
                    )
                    .child(
                        sk::button_enabled(
                            "history-hide",
                            s.t(tr::history_hide()),
                            None,
                            false,
                            writable && browse,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| s.history_hide(scope))
                        .build(),
                    )
                    .child(
                        sk::button_enabled(
                            "history-edit-discard",
                            s.t(tr::api_cancel()),
                            None,
                            false,
                            idle && h.preview().is_none(),
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(h) = s.history_at(scope) {
                                h.discard(revision);
                            }
                        })
                        .build(),
                    ),
            );
    }
    if let Some(p) = h.preview() {
        let note=match p.operation(){ConversationChange::ClearMessages=>s.t(neuromita::localization::i18n("conversation.clear.body","Сообщения скроются только у этого персонажа. Исходные события, файлы диагностики и резервные копии сохранятся.")),ConversationChange::HideMessage(_)=>s.t(tr::history_hide_note()),ConversationChange::ReviseMessage(_,_)=>s.t(tr::history_revise_note()),ConversationChange::ResetContext=>s.t(neuromita::localization::i18n("conversation.reset.body","Начнётся новый контекст персонажа. Запросы со старым контекстом потеряют актуальность. Прежние события, файлы диагностики и резервные копии сохранятся."))};
        body = body.child(
            col()
                .key("history-confirmation")
                .w_full()
                .gap(6.0)
                .padding(10.0)
                .radius(8.0)
                .border(1.0, c(ACCENT))
                .child(sk::hint(format!("{} ({})", note, p.message_count())))
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            sk::button_enabled(
                                "history-confirm",
                                s.t(neuromita::localization::i18n(
                                    "conversation.confirm",
                                    "Подтвердить",
                                )),
                                None,
                                true,
                                writable && idle,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| s.history_confirm(scope))
                            .build(),
                        )
                        .child(
                            sk::button_enabled(
                                "history-cancel",
                                s.t(tr::api_cancel()),
                                None,
                                false,
                                idle,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                if let Some(h) = s.history_at(scope) {
                                    h.cancel_preview();
                                }
                            })
                            .build(),
                        ),
                ),
        );
    }
    body = body.child(
        row()
            .key("history-page-actions")
            .gap(8.0)
            .child(
                sk::button_enabled(
                    "history-export",
                    s.t(tr::history_export()),
                    Some('\u{f56e}'),
                    false,
                    browse && !h.export_picker_pending(),
                    std::convert::identity,
                )
                .on_press(move |s: &mut State, tx: &mut rune::Tx| s.history_export(scope, tx))
                .build(),
            )
            .children((!h.detailed).then(|| {
                sk::button_enabled(
                    "history-clear",
                    s.t(tr::history_clear()),
                    None,
                    false,
                    writable && browse && h.page().is_some_and(|p| p.total > 0),
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    if let Some(intent) = s.history_at(scope).and_then(|h| h.clear_intent()) {
                        s.character_history_request(intent);
                    }
                })
                .build()
            })),
    );
    if h.exported() {
        body = body.child(sk::hint(s.t(tr::history_exported())).key("history-exported"));
    }
    body
}

#[cfg(test)]
mod scope_tests {
    use super::super::{
        settings_state::Tab,
        state::{Connection, Page},
    };
    use super::*;

    #[test]
    fn history_callbacks_cannot_close_or_edit_replacement_dialog() {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(super::super::settings_state::fixture());
        s.navigate(Page::Settings);
        s.select_settings_tab(Tab::Section(SettingsArea::Characters));
        s.set_settings_section_open("characters-history", true);
        let entry = s.character_data_entry_epoch();
        assert!(s.character_data_entry_current(entry));
        s.set_settings_section_open("characters-history", false);
        s.set_settings_section_open("characters-history", true);
        assert!(!s.character_data_entry_current(entry));
        let entry = s.character_data_entry_epoch();
        assert!(s.character_data_entry_current(entry));
        s.character_history(0, true);
        assert!(!s.character_data_entry_current(entry));
        let (first, character) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::ReadCharacterHistory(ticket, character, ..) => Some((ticket, character)),
                _ => None,
            })
            .unwrap();
        assert!(
            s.characters_ui
                .history_result(first, character, Err("initial".into()))
        );
        let old = s.history_scope().unwrap();
        s.history_close_at(old);
        assert!(s.characters_ui.data.history().is_none());
        assert!(!s.character_data_entry_current(entry));
        assert!(s.character_data_entry_current(s.character_data_entry_epoch()));
        s.character_history(0, true);
        let (second, _) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::ReadCharacterHistory(ticket, character, ..) => Some((ticket, character)),
                _ => None,
            })
            .unwrap();
        assert_ne!(first, second);
        assert!(s.history_at(old).is_none());
        s.history_close_at(old);
        s.history_confirm(old);
        assert!(s.characters_ui.data.history().is_some());
        assert!(commands.try_recv().is_err());
        assert!(
            !s.characters_ui
                .history_result(first, character, Err("retired".into()))
        );
        assert!(
            s.characters_ui
                .history_result(second, character, Err("current".into()))
        );
        assert_eq!(
            s.characters_ui.data.history().unwrap().error(),
            Some("current")
        );
        s.history_close_at(s.history_scope().unwrap());
        assert!(s.characters_ui.data.history().is_none());
    }
}

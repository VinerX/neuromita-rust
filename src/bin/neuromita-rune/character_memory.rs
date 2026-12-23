//! Snapshot-fenced memory editor. Canonical mutation and transfer stay in Core.
use super::{settings_kit as sk, state::State, theme::*};
use crate::desktop_common::contracts::{
    CharacterMemoryAction as Action, CharacterMemoryOutcome as Outcome, Command,
    MemoryMaintenancePlan as Plan, MemoryMaintenanceRequest as Maintenance,
};
use neuromita::{
    character::{CharacterId, character_definition},
    knowledge::maintenance::GraphMaintenanceMode,
    localization::i18n,
    memory::{MemoryKind, MemoryPriority, MemoryState},
};
use rune::{El, FileDialogOptions, ScrollSpec, TextStyle, col, row, text_input};
use rune_kit::Dialog;
use uuid::Uuid;

use super::features::memory::{
    MemoryEditor, MemoryEpoch, MemoryFileIntent, MemoryObservation, MemoryReceipt,
    MemoryReceiptKind, Operation,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct MemoryScope {
    navigation: u64,
    editor: MemoryEpoch,
}

pub(super) struct MemoryDialog {
    editor: MemoryEditor,
    pub(super) graph: Option<super::character_memory_graph::GraphBrowser>,
}
impl MemoryDialog {
    pub(super) fn new(character: CharacterId) -> Self {
        Self {
            editor: MemoryEditor::new(character),
            graph: None,
        }
    }
    fn scope(&self, navigation: u64) -> MemoryScope {
        MemoryScope {
            navigation,
            editor: self.editor.epoch(),
        }
    }
    pub(super) fn editor(&self) -> &MemoryEditor {
        &self.editor
    }
    pub(super) fn graph_and_snapshot(
        &mut self,
    ) -> Option<(
        &mut super::character_memory_graph::GraphBrowser,
        &neuromita::character::CharacterMemorySnapshot,
    )> {
        Some((self.graph.as_mut()?, self.editor.page()?.snapshot()))
    }
    pub(super) fn browse(&self) -> bool {
        self.editor.browse()
    }
    pub(super) fn observes_graph_capability(&self) -> bool {
        self.editor.page().is_some() && self.graph.is_none() && self.editor.maintenance_open()
    }
    #[cfg(test)]
    pub(super) fn recall_ticket(&self) -> Option<Uuid> {
        self.editor.draft()?.recall_pending()
    }
    #[cfg(test)]
    pub(super) fn recall_result(&self) -> Option<&Result<Option<String>, String>> {
        self.editor.draft()?.recall_result()
    }
    pub(super) fn open_maintenance(&mut self) {
        self.editor.open_maintenance();
    }
    pub(super) fn close_graph(&mut self) {
        self.graph = None;
        self.editor.retire_scope();
    }
}

fn receipt_kind(action: &Action) -> MemoryReceiptKind {
    match action {
        Action::Read
        | Action::Edit(..)
        | Action::ApplyImport(..)
        | Action::ApplyMaintenance(..) => MemoryReceiptKind::Page,
        Action::PreviewImport(..) => MemoryReceiptKind::ImportPreview,
        Action::PreviewMaintenance(..) => MemoryReceiptKind::MaintenancePreview,
        Action::Export(..) => MemoryReceiptKind::Exported,
    }
}
fn receipt(outcome: Outcome) -> MemoryReceipt {
    match outcome {
        Outcome::Page(page) => MemoryReceipt::Page(page),
        Outcome::ImportPreview(plan) => MemoryReceipt::ImportPreview(plan),
        Outcome::MaintenancePreview(plan) => MemoryReceipt::MaintenancePreview(plan),
        Outcome::Exported(publication) => MemoryReceipt::Exported(publication),
    }
}

impl State {
    fn memory_graph_dialog_at(
        &mut self,
        scope: super::character_memory_graph::Scope,
    ) -> Option<&mut MemoryDialog> {
        if self.mount().settings()
            != Some(super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Characters,
            ))
            || !self.characters_live()
        {
            return None;
        }
        let navigation = self.navigation_epoch();
        let selected = self.characters_ui.profile().selected();
        self.characters_ui.data.memory_mut().filter(|d| {
            d.editor().character() == selected
                && d.browse()
                && d.graph
                    .as_ref()
                    .is_some_and(|g| g.scope(navigation) == scope)
        })
    }
    pub(super) fn memory_graph_at(
        &mut self,
        scope: super::character_memory_graph::Scope,
    ) -> Option<(
        &mut super::character_memory_graph::GraphBrowser,
        &neuromita::character::CharacterMemorySnapshot,
    )> {
        self.memory_graph_dialog_at(scope)?.graph_and_snapshot()
    }
    pub(super) fn close_memory_graph_at(&mut self, scope: super::character_memory_graph::Scope) {
        if let Some(d) = self.memory_graph_dialog_at(scope) {
            d.close_graph();
        }
    }
    fn memory_scope_current(&self, scope: MemoryScope) -> bool {
        self.mount().settings()
            == Some(super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Characters,
            ))
            && self.characters_live()
            && self.characters_ui.data.memory().is_some_and(|d| {
                d.scope(self.navigation_epoch()) == scope
                    && d.editor.character() == self.characters_ui.profile().selected()
            })
    }
    fn memory_at(&mut self, scope: MemoryScope) -> Option<&mut MemoryDialog> {
        if !self.memory_scope_current(scope) {
            return None;
        }
        self.characters_ui.data.memory_mut()
    }
    fn memory_read(&self) -> Option<&MemoryDialog> {
        self.characters_ui.data.memory()
    }
    fn memory_reindex_available(&self) -> bool {
        self.characters_ui.graph_reindex
    }
    fn memory_refresh_at(&mut self, scope: MemoryScope) {
        if self.memory_at(scope).is_some_and(|d| d.browse()) {
            self.memory_request(Action::Read);
        }
    }
    fn memory_close_at(&mut self, scope: MemoryScope) {
        if self
            .memory_at(scope)
            .is_some_and(|d| !d.editor.pending() && !d.editor.dirty())
        {
            self.characters_ui.data = Default::default();
        }
    }
    fn memory_graph_open_at(&mut self, scope: MemoryScope) {
        let Some(d) = self
            .memory_at(scope)
            .filter(|d| d.browse() && d.graph.is_none())
        else {
            return;
        };
        if let Some(page) = d.editor.page() {
            d.graph = Some(super::character_memory_graph::GraphBrowser::new(
                page.snapshot(),
            ));
            d.editor.retire_scope();
        }
    }
    fn memory_records_at(&mut self, scope: MemoryScope) -> Option<&mut MemoryEditor> {
        self.memory_at(scope)
            .filter(|d| d.graph.is_none())
            .map(|d| &mut d.editor)
    }
    pub(super) fn memory_initial_read(&mut self) {
        self.memory_request(Action::Read);
    }
    fn memory_request(&mut self, action: Action) {
        if !self.characters_live() {
            return;
        }
        let Some(d) = self
            .characters_ui
            .data
            .memory()
            .filter(|d| !d.editor.pending())
        else {
            return;
        };
        let character = d.editor.character();
        let ticket = Uuid::new_v4();
        let kind = receipt_kind(&action);
        let sent = self.dispatch(Command::CharacterMemory(ticket, character, action));
        let result = if sent {
            Ok(())
        } else {
            Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Memory command was not admitted".into()))
        };
        self.characters_ui
            .data
            .memory_mut()
            .expect("synchronous dispatch")
            .editor
            .record_request(ticket, kind, result);
    }
    fn memory_maintenance_preview(&mut self, request: Maintenance) {
        let Some(d) = self.characters_ui.data.memory().filter(|d| d.browse()) else {
            return;
        };
        let Some(page) = d.editor.page() else {
            return;
        };
        self.memory_request(Action::PreviewMaintenance(
            Box::new(page.snapshot().clone()),
            request,
        ));
    }
    fn memory_capacity_preview(&mut self, revision: u64) {
        let Some(d) = self.characters_ui.data.memory() else {
            return;
        };
        let Some(limit) = d.editor.capacity_limit(revision) else {
            return;
        };
        self.memory_maintenance_preview(Maintenance::Capacity(limit));
    }
    fn memory_graph_preview(&mut self, mode: GraphMaintenanceMode) {
        if mode == GraphMaintenanceMode::Reindex && !self.characters_ui.graph_reindex {
            return;
        }
        let Some(id) = self
            .characters_ui
            .data
            .memory()
            .and_then(|d| d.editor.record())
            .filter(|r| {
                matches!(r.kind, MemoryKind::Fact | MemoryKind::RagOnly)
                    && r.state == MemoryState::Active
            })
            .map(|r| r.id)
        else {
            return;
        };
        self.memory_maintenance_preview(Maintenance::Graph(id, mode));
    }
    fn memory_maintenance_apply(&mut self) {
        if !self.characters_live() {
            return;
        }
        let Some(d) = self
            .characters_ui
            .data
            .memory_mut()
            .filter(|d| !d.editor.pending() && !d.editor.dirty())
        else {
            return;
        };
        if matches!(d.editor.maintenance(), Some(Plan::Graph(p)) if p.mode()==GraphMaintenanceMode::Reindex)
            && !self.characters_ui.graph_reindex
        {
            return;
        }
        if let Some(plan) = d.editor.take_maintenance() {
            self.memory_request(Action::ApplyMaintenance(plan));
        }
    }
    fn memory_apply(&mut self, op: Operation, revision: u64) {
        let Some(d) = self.characters_ui.data.memory() else {
            return;
        };
        let Some(command) = d.editor.command(op, revision) else {
            return;
        };
        let Some(page) = d.editor.page() else {
            return;
        };
        self.memory_request(Action::Edit(Box::new(page.snapshot().clone()), command));
    }
    pub fn character_memory_result(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        result: Result<Outcome, String>,
    ) -> bool {
        let Some(d) = self.characters_ui.data.memory_mut() else {
            return false;
        };
        let observation = d
            .editor
            .finish_request(ticket, character, result.map(receipt));
        if observation == MemoryObservation::Page
            && let Some(graph) = &mut d.graph
        {
            graph.refresh(d.editor.page().expect("accepted page").snapshot());
        }
        observation != MemoryObservation::Ignored
    }
    fn memory_recall(&mut self, revision: u64) {
        if !self.characters_live() {
            return;
        }
        let Some(d) = self.characters_ui.data.memory() else {
            return;
        };
        let Some((id, query)) = d.editor.recall_intent(revision) else {
            return;
        };
        let ticket = Uuid::new_v4();
        let sent = self.dispatch(Command::MemoryRecall(
            ticket,
            d.editor.character(),
            id,
            query,
        ));
        let result = if sent {
            Ok(())
        } else {
            Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Memory recall was not admitted".into()))
        };
        self.characters_ui
            .data
            .memory_mut()
            .expect("synchronous dispatch")
            .editor
            .record_recall(ticket, result);
    }
    pub fn character_memory_recall_result(
        &mut self,
        ticket: Uuid,
        result: Result<Option<String>, String>,
    ) -> bool {
        self.characters_ui
            .data
            .memory_mut()
            .is_some_and(|d| d.editor.finish_recall(ticket, result))
    }
    fn memory_file(&mut self, scope: MemoryScope, tx: &mut rune::Tx, export: bool) {
        let navigation = self.navigation_epoch();
        let Some(d) = self.memory_at(scope).filter(|d| d.graph.is_none()) else {
            return;
        };
        let Some(ticket) = d.editor.begin_file(export) else {
            return;
        };
        let scope = d.scope(navigation);
        let character = d.editor.character();
        let title = if export {
            self.t(super::strings::memory_export())
        } else {
            self.t(super::strings::memory_import())
        };
        let options = FileDialogOptions {
            title,
            file_name: export.then(|| format!("{}-memory.json", character.as_str())),
            ..Default::default()
        }
        .filter("JSON", &["json"]);
        let answer = move |s: &mut State, result: rune::FileDialogResult, tx: &mut rune::Tx| {
            let Some(d) = s.memory_at(scope).filter(|d| d.graph.is_none()) else {
                tx.live_only();
                return;
            };
            match d
                .editor
                .finish_file(ticket, result.map_err(|e| e.to_string()))
            {
                Some(MemoryFileIntent::Export(path)) => s.memory_request(Action::Export(path)),
                Some(MemoryFileIntent::Import(path)) => {
                    s.memory_request(Action::PreviewImport(path))
                }
                None => {}
            }
        };
        if export {
            tx.save_file(options, answer)
        } else {
            tx.open_file(options, answer)
        };
    }
    fn memory_import_apply(&mut self) {
        let Some(d) = self
            .characters_ui
            .data
            .memory_mut()
            .filter(|d| !d.editor.pending() && !d.editor.dirty())
        else {
            return;
        };
        if let Some(plan) = d.editor.take_import() {
            self.memory_request(Action::ApplyImport(plan));
        }
    }
}

pub(super) fn maintenance_entry(s: &State) -> El {
    let binding = s.character_data_binding("characters-maintenance");
    col()
        .w_full()
        .gap(8.0)
        .child(sk::hint(s.t(super::strings::memory_maintenance_note())))
        .child(
            sk::button_enabled(
                "characters-maintenance-open",
                s.t(super::strings::memory_maintenance_open()),
                Some('\u{f013}'),
                false,
                s.characters_live(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.memory_maintenance_entry(binding);
            })
            .build(),
        )
}

pub(super) fn entry(s: &State) -> El {
    let epoch = s.character_data_entry_epoch();
    let title = s.t(i18n("sandbox.state.memory", "Контекст и память"));
    row()
        .w_full()
        .items_center()
        .gap(14.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(sk::ink(title.clone()))
                .child(sk::hint(s.t(super::strings::memory_note()))),
        )
        .child(
            sk::button_enabled(
                "characters-memory-open",
                title,
                Some('\u{f5dc}'),
                false,
                s.characters_live(),
                |visual| visual.w(180.0).h(34.0),
            )
            .on_press(move |s: &mut State| {
                if s.character_data_entry_current(epoch) {
                    s.memory_open();
                }
            })
            .build(),
        )
}

fn state_title(s: &State, state: MemoryState) -> String {
    match state {
        MemoryState::Active => s.t(i18n("memory.active", "Активно")),
        MemoryState::Forgotten => s.t(i18n("memory.forgotten", "Забыто")),
        MemoryState::Deleted => s.t(i18n("memory.deleted", "Удалено")),
    }
}
fn priority_title(s: &State, p: MemoryPriority) -> String {
    match p {
        MemoryPriority::Low => s.t(i18n("memory.priority.low", "Низкий")),
        MemoryPriority::Normal => s.t(i18n("memory.priority.normal", "Обычный")),
        MemoryPriority::High => s.t(i18n("memory.priority.high", "Высокий")),
        MemoryPriority::Critical => s.t(i18n("memory.priority.critical", "Критический")),
    }
}
fn op_button(
    s: &State,
    d: &MemoryDialog,
    key: &str,
    title: String,
    op: Operation,
    accent: bool,
) -> El {
    let scope = d.scope(s.navigation_epoch());
    let revision = d.editor.draft().map(|d| d.content().content_revision());
    sk::button_enabled(
        key,
        title,
        None,
        accent,
        s.characters_live() && revision.is_some_and(|r| d.editor.command(op, r).is_some()),
        std::convert::identity,
    )
    .on_press(move |s: &mut State| {
        if let Some(revision) = revision
            && s.memory_scope_current(scope)
        {
            s.memory_apply(op, revision);
        }
    })
    .build()
}
fn editor(s: &State, d: &MemoryDialog) -> El {
    let scope = d.scope(s.navigation_epoch());
    let mut body = col().grow(1.0).min_w(0.0).gap(8.0).child(
        sk::ink(s.t(i18n("memory.content", "Содержимое воспоминания")))
            .key("memory-editor-heading"),
    );
    let Some(draft) = d.editor.draft() else {
        return body
            .child(sk::hint(s.t(super::strings::memory_select())).key("memory-editor-empty"));
    };
    let revision = draft.content().content_revision();
    let record = d.editor.record();
    let idle = d.editor.idle() && s.characters_live();
    let editable = d.editor.content_editable() && s.characters_live();
    body = body.child(
        col()
            .key("memory-content-frame")
            .w_full()
            .h(130.0)
            .padding(10.0)
            .radius(8.0)
            .border(1.0, c(SETTINGS_BORDER))
            .fill(c(SETTINGS_FIELD))
            .scroll(ScrollSpec::default())
            .child(
                text_input(draft.content(), TextStyle::new(12.0, 400.0).lh(18.0))
                    .key("memory-content")
                    .label(s.t(i18n("memory.content", "Содержимое воспоминания")))
                    .w_full()
                    .min_h(24.0)
                    .wrap_anywhere()
                    .color(c(if editable { TEXT } else { MUTED }))
                    .focusable(editable)
                    .disabled(!editable)
                    .on_edit_opt(move |s: &mut State| s.memory_records_at(scope)?.content_mut()),
            ),
    );
    body = body.child(
        row()
            .key("memory-editor-save-actions")
            .gap(8.0)
            .child(op_button(
                s,
                d,
                "memory-save",
                s.t(i18n("settings.save", "Сохранить")),
                Operation::Save,
                true,
            ))
            .child(
                sk::button_enabled(
                    "memory-discard",
                    s.t(i18n("rune.api.pipeline-cancel", "Отмена")),
                    None,
                    false,
                    idle,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    if let Some(d) = s.memory_records_at(scope) {
                        d.discard(revision);
                    }
                })
                .build(),
            ),
    );
    if let Some(r) = record {
        body = body
            .child(
                row()
                    .key("memory-editor-state-actions")
                    .gap(8.0)
                    .child(op_button(
                        s,
                        d,
                        "memory-forget",
                        s.t(i18n("memory.forget", "Забыть")),
                        Operation::Forget,
                        false,
                    ))
                    .child(op_button(
                        s,
                        d,
                        "memory-restore",
                        s.t(i18n("memory.restore", "Восстановить")),
                        Operation::Restore,
                        false,
                    )),
            )
            .child(
                row()
                    .key("memory-editor-protection-actions")
                    .gap(8.0)
                    .child(op_button(
                        s,
                        d,
                        "memory-protect",
                        s.t(i18n("memory.protect", "Переключить защиту")),
                        Operation::Protect,
                        false,
                    ))
                    .child(
                        sk::button_enabled(
                            "memory-delete",
                            s.t(i18n("settings.delete", "Удалить")),
                            None,
                            false,
                            idle && !d.editor.dirty()
                                && !r.protected
                                && r.state != MemoryState::Deleted,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(d) = s.memory_records_at(scope) {
                                d.request_delete();
                            }
                        })
                        .build(),
                    ),
            );
        if draft.delete_confirm() {
            body = body.child(
                row()
                    .key("memory-editor-delete-confirmation")
                    .gap(6.0)
                    .child(op_button(
                        s,
                        d,
                        "memory-delete-confirm",
                        s.t(i18n(
                            "memory.delete.confirm",
                            "Подтвердить перенос в корзину",
                        )),
                        Operation::Delete,
                        true,
                    ))
                    .child(
                        sk::button(
                            "memory-delete-cancel",
                            s.t(i18n("rune.api.pipeline-cancel", "Отмена")),
                            None,
                            false,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(d) = s.memory_records_at(scope) {
                                d.cancel_delete();
                            }
                        })
                        .build(),
                    ),
            );
        }
        if r.kind == MemoryKind::Fact && r.state == MemoryState::Forgotten {
            let recall_revision = draft.recall_query().content_revision();
            let query = s.t(i18n("memory.recall.query", "Поисковый запрос"));
            body = body
                .child(
                    sk::hint(s.t(i18n(
                        "memory.recall.title",
                        "Просмотр забытого воспоминания (без восстановления)",
                    )))
                    .key("memory-recall-heading"),
                )
                .child(sk::line_edit_opt(
                    draft.recall_query(),
                    "memory-recall-query",
                    &query,
                    query.clone(),
                    idle && draft.recall_pending().is_none(),
                    move |s: &mut State| s.memory_records_at(scope)?.recall_query_mut(),
                ))
                .child(
                    sk::button_enabled(
                        "memory-recall",
                        s.t(i18n("memory.recall.inspect", "Просмотреть забытое")),
                        None,
                        false,
                        idle && draft.recall_pending().is_none()
                            && !draft.recall_query().text.trim().is_empty(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.memory_scope_current(scope) {
                            s.memory_recall(recall_revision);
                        }
                    })
                    .build(),
                );
            if draft.recall_pending().is_some() {
                body = body.child(
                    sk::hint(s.t(i18n("memory.recall.loading", "Проверка Timeline и поиск…")))
                        .key("memory-recall-loading"),
                );
            }
            if let Some(result) = draft.recall_result() {
                body = body.child(
                    (match result {
                        Ok(Some(text)) => label(text.clone(), 12.0, 400.0, TEXT).wrap(),
                        Ok(None) => sk::hint(s.t(super::strings::memory_no_recall())),
                        Err(e) => label(e.clone(), 12.0, 400.0, DANGER).wrap(),
                    })
                    .key("memory-recall-result"),
                );
            }
        }
    }
    body
}

fn maintenance_view(s: &State, d: &MemoryDialog) -> El {
    let scope = d.scope(s.navigation_epoch());
    let browse = d.browse() && s.characters_live();
    let title = s.t(super::strings::memory_maintenance_open());
    let mut body = col().w_full().gap(8.0).child(
        sk::button_enabled(
            "memory-maintenance-toggle",
            title,
            Some('\u{f013}'),
            false,
            browse && d.editor.page().is_some(),
            std::convert::identity,
        )
        .on_press(move |s: &mut State| {
            if let Some(d) = s.memory_records_at(scope) {
                d.toggle_maintenance();
            }
        })
        .build(),
    );
    if !d.editor.maintenance_open() {
        return body;
    }
    let capacity_revision = d.editor.capacity().content_revision();
    let limit = d.editor.capacity_limit(capacity_revision);
    let caption = s.t(super::strings::memory_capacity_target());
    let source = d.editor.record().filter(|r| {
        matches!(r.kind, MemoryKind::Fact | MemoryKind::RagOnly) && r.state == MemoryState::Active
    });
    body = body
        .child(sk::hint(s.t(super::strings::memory_capacity_note())))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(sk::ink(caption.clone()).grow(1.0).wrap())
                .child(col().w(92.0).child(sk::line_edit_opt(
                    d.editor.capacity(),
                    "memory-capacity-limit",
                    &caption,
                    String::new(),
                    browse,
                    move |s: &mut State| s.memory_records_at(scope)?.capacity_mut(),
                )))
                .child(
                    sk::button_enabled(
                        "memory-capacity-preview",
                        s.t(super::strings::memory_maintenance_preview()),
                        None,
                        false,
                        browse && limit.is_some(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.memory_scope_current(scope) {
                            s.memory_capacity_preview(capacity_revision);
                        }
                    })
                    .build(),
                ),
        )
        .child(sk::hint(s.t(super::strings::memory_graph_note())))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    sk::button_enabled(
                        "memory-graph-clear",
                        s.t(super::strings::memory_graph_clear()),
                        None,
                        false,
                        browse && source.is_some(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.memory_scope_current(scope) {
                            s.memory_graph_preview(GraphMaintenanceMode::Clear);
                        }
                    })
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        "memory-graph-reindex",
                        s.t(super::strings::memory_graph_reindex()),
                        None,
                        false,
                        browse && source.is_some() && s.memory_reindex_available(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if s.memory_scope_current(scope) {
                            s.memory_graph_preview(GraphMaintenanceMode::Reindex);
                        }
                    })
                    .build(),
                ),
        );
    if !s.memory_reindex_available() {
        body = body.child(sk::hint(s.t(super::strings::memory_graph_unavailable())));
    }
    if let Some(plan) = d.editor.maintenance() {
        let mut review = col()
            .key("memory-maintenance-review")
            .w_full()
            .gap(8.0)
            .padding(10.0)
            .radius(8.0)
            .border(1.0, c(ACCENT));
        let can_apply = match plan {
            Plan::Capacity(p) => {
                let plan = p.plan();
                review = review.child(
                    sk::ink(format!(
                        "{}: {} → {} · {}: {}",
                        s.t(super::strings::memory_capacity_active()),
                        plan.active_facts(),
                        plan.active_facts() - plan.victims().len(),
                        s.t(super::strings::memory_capacity_forget()),
                        plan.victims().len()
                    ))
                    .key("memory-capacity-summary"),
                );
                for id in plan.victims() {
                    if let Some(r) = p.snapshot().records().iter().find(|r| r.id == *id) {
                        review = review.child(
                            sk::hint(format!("{} · {}", priority_title(s, r.priority), r.content))
                                .key(format!("memory-capacity-victim-{}", id.0)),
                        );
                    }
                }
                true
            }
            Plan::Graph(p) => {
                let title = if p.mode() == GraphMaintenanceMode::Clear {
                    s.t(super::strings::memory_graph_clear())
                } else {
                    s.t(super::strings::memory_graph_reindex())
                };
                review = review.child(sk::ink(title).key("memory-graph-review-title"));
                for entry in p.entries() {
                    let mut entry_view = col()
                        .key(format!(
                            "memory-graph-review-{}-{}",
                            entry.source.record.id.0, entry.source.revision
                        ))
                        .w_full()
                        .gap(8.0)
                        .child(sk::hint(entry.source.record.content.clone()).key("source"));
                    for (n, relation) in entry.existing_relations.iter().enumerate() {
                        entry_view = entry_view.child(
                            sk::hint(format!(
                                "{} → {} → {}",
                                relation.subject, relation.predicate, relation.object
                            ))
                            .key(format!("relation-{n}")),
                        );
                    }
                    if entry.existing_relations.is_empty() {
                        entry_view = entry_view.child(
                            sk::hint(s.t(super::strings::memory_graph_empty())).key("empty"),
                        );
                    }
                    review = review.child(entry_view);
                }
                p.mode() == GraphMaintenanceMode::Clear || s.memory_reindex_available()
            }
        };
        body = body.child(
            review.child(
                row()
                    .key("memory-maintenance-actions")
                    .gap(8.0)
                    .child(
                        sk::button_enabled(
                            "memory-maintenance-confirm",
                            s.t(i18n("conversation.confirm", "Подтвердить")),
                            None,
                            true,
                            !d.editor.pending() && can_apply,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if s.memory_scope_current(scope) {
                                s.memory_maintenance_apply();
                            }
                        })
                        .build(),
                    )
                    .child(
                        sk::button_enabled(
                            "memory-maintenance-cancel",
                            s.t(i18n("rune.api.pipeline-cancel", "Отмена")),
                            None,
                            false,
                            !d.editor.pending(),
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(d) = s.memory_records_at(scope) {
                                d.cancel_maintenance();
                            }
                        })
                        .build(),
                    ),
            ),
        );
    }
    body
}

pub(super) fn view(s: &State, layer: &mut Vec<El>, tabs: El) {
    let Some(d) = s.memory_read() else {
        return;
    };
    let scope = d.scope(s.navigation_epoch());
    let browse = d.browse() && s.characters_live();
    let mut content = col().w_full().padding(16.0).gap(10.0).child(tabs);
    let feedback = d
        .editor
        .error()
        .map(|error| (error.to_owned(), DANGER))
        .or_else(|| {
            d.editor
                .pending()
                .then(|| (s.t(super::strings::memory_pending()), MUTED))
        })
        .or_else(|| {
            d.editor
                .exported()
                .then(|| (s.t(super::strings::memory_exported()), SUCCESS))
        });
    content = content.child(sk::operation_feedback(
        "memory-operation-feedback",
        feedback,
    ));
    if let (Some(page), Some(graph)) = (d.editor.page(), &d.graph) {
        content = content.child(super::character_memory_graph::view(
            s,
            graph,
            page.snapshot(),
            browse,
        ));
    } else if let Some(page) = d.editor.page() {
        content = content.child(
            sk::button_enabled(
                "memory-graph-open",
                if s.locale.as_str() == "ru" {
                    "Граф связей".into()
                } else {
                    "Relation graph".into()
                },
                None,
                false,
                browse,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.memory_graph_open_at(scope);
            })
            .build(),
        );
        let summary = page.summary();
        content = content.child(sk::hint(format!(
            "{}: {} / {} / {}",
            s.t(i18n("memory.summary", "Активных / забытых / удалённых")),
            summary.active,
            summary.forgotten,
            summary.deleted
        )));
        let mut cards = col().w_full().gap(6.0);
        for r in page.records() {
            let id = r.id;
            let record = r.clone();
            let anchor = page.snapshot().anchor();
            let selected = d.editor.draft().is_some_and(|d| d.id() == Some(id));
            let mut subtitle = format!(
                "{} · {}",
                state_title(s, r.state),
                priority_title(s, r.priority)
            );
            if r.protected {
                subtitle.push_str(&format!(" · {}", s.t(i18n("memory.protected", "Защищено"))));
            }
            cards = cards.child(
                rune_kit::headless::Button::new(
                    col()
                        .key(format!("memory-record-{}", id.0))
                        .w_full()
                        .min_h(61.0)
                        .padding(9.0)
                        .gap(4.0)
                        .radius(8.0)
                        .border(1.0, c(if selected { ACCENT } else { SETTINGS_BORDER }))
                        .fill(c(if selected {
                            ACCENT_SOFT
                        } else {
                            SETTINGS_FIELD
                        }))
                        .child(sk::hint(subtitle))
                        .child(label(r.content.clone(), 12.0, 400.0, TEXT).wrap()),
                )
                .label(&r.content)
                .disabled(!browse)
                .on_press(move |s: &mut State| {
                    if let Some(d) = s.memory_records_at(scope).filter(|d| {
                        d.browse()
                            && d.page().is_some_and(|p| {
                                p.snapshot().anchor() == anchor
                                    && p.records().iter().any(|r| r == &record)
                            })
                    }) {
                        d.select(Some(id));
                    }
                })
                .build(),
            );
        }
        let search_revision = d.editor.search().content_revision();
        let search = s.t(i18n("memory.search", "Найти"));
        let next = page.next_offset();
        let prev = d.editor.offset().saturating_sub(50);
        let sidebar = col()
            .w(290.0)
            .shrink()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(6.0)
                    .child(col().grow(1.0).min_w(0.0).child(sk::line_edit_opt(
                        d.editor.search(),
                        "memory-search",
                        &search,
                        search.clone(),
                        browse,
                        move |s: &mut State| s.memory_records_at(scope)?.search_mut(),
                    )))
                    .child(
                        sk::button_enabled(
                            "memory-search-submit",
                            search,
                            None,
                            false,
                            browse,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(d) = s.memory_records_at(scope) {
                                d.paginate(0, Some(search_revision));
                            }
                        })
                        .build(),
                    ),
            )
            .child(
                sk::button_enabled(
                    "memory-add",
                    s.t(i18n("memory.add", "Добавить воспоминание")),
                    Some('\u{f067}'),
                    false,
                    browse,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    if let Some(d) = s.memory_records_at(scope) {
                        d.select(None);
                    }
                })
                .build(),
            )
            .child(
                col()
                    .key("memory-record-list")
                    .w_full()
                    .h(250.0)
                    .min_h(0.0)
                    .shrink()
                    .scroll(ScrollSpec::default())
                    .child(cards),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        sk::button_enabled(
                            "memory-prev",
                            s.t(i18n("memory.previous", "Назад")),
                            None,
                            false,
                            browse && d.editor.offset() > 0,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(d) = s.memory_records_at(scope) {
                                d.paginate(prev, None);
                            }
                        })
                        .build(),
                    )
                    .child(
                        sk::button_enabled(
                            "memory-next",
                            s.t(i18n("memory.next", "Далее")),
                            None,
                            false,
                            browse && next.is_some(),
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            if let Some(next) = next
                                && let Some(d) = s.memory_records_at(scope)
                            {
                                d.paginate(next, None);
                            }
                        })
                        .build(),
                    )
                    .child(sk::hint(format!(
                        "{} / {}",
                        d.editor.offset() + page.records().len(),
                        page.total_matches()
                    ))),
            );
        content = content.child(
            row()
                .w_full()
                .gap(14.0)
                .items_start()
                .child(sidebar)
                .child(editor(s, d)),
        );
    }
    if d.editor.page().is_some() && d.graph.is_none() {
        content = content.child(maintenance_view(s, d));
    }
    if let Some(plan) = d.editor.import() {
        let source = s.t(character_definition(plan.source_character()).name);
        let target = s.t(character_definition(plan.target_character()).name);
        content = content.child(
            col()
                .w_full()
                .gap(8.0)
                .padding(10.0)
                .radius(8.0)
                .border(1.0, c(ACCENT))
                .child(sk::ink(s.t(super::strings::memory_import_preview())))
                .child(sk::hint(format!(
                    "{source} → {target} · {}: {} · {}: {}",
                    s.t(super::strings::memory_new_records()),
                    plan.new_records(),
                    s.t(super::strings::memory_identical_records()),
                    plan.identical_records()
                )))
                .child(sk::hint(s.t(super::strings::memory_import_scope())))
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            sk::button_enabled(
                                "memory-import-confirm",
                                s.t(i18n("conversation.confirm", "Подтвердить")),
                                None,
                                true,
                                !d.editor.pending(),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                if s.memory_scope_current(scope) {
                                    s.memory_import_apply();
                                }
                            })
                            .build(),
                        )
                        .child(
                            sk::button(
                                "memory-import-cancel",
                                s.t(i18n("rune.api.pipeline-cancel", "Отмена")),
                                None,
                                false,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                if let Some(d) = s.memory_records_at(scope) {
                                    d.cancel_import();
                                }
                            })
                            .build(),
                        ),
                ),
        );
    }
    let footer = row()
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .items_center()
        .child(
            sk::button_enabled(
                "memory-refresh",
                s.t(super::strings::memory_refresh()),
                Some('\u{f021}'),
                false,
                browse,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.memory_refresh_at(scope);
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "memory-import",
                s.t(super::strings::memory_import()),
                None,
                false,
                browse
                    && d.editor.page().is_some()
                    && d.graph.is_none()
                    && !d.editor.file_picker_pending(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| s.memory_file(scope, tx, false))
            .build(),
        )
        .child(
            sk::button_enabled(
                "memory-export",
                s.t(super::strings::memory_export()),
                None,
                false,
                browse
                    && d.editor.page().is_some()
                    && d.graph.is_none()
                    && !d.editor.file_picker_pending(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| s.memory_file(scope, tx, true))
            .build(),
        )
        .child(spacer())
        .child(
            sk::button_enabled(
                "memory-close",
                s.t(i18n("rune.api.close", "Закрыть")),
                None,
                false,
                !d.editor.pending() && !d.editor.dirty(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.memory_close_at(scope);
            })
            .build(),
        );
    Dialog::new(
        "characters-memory-dialog",
        format!(
            "{} — {}",
            s.t(i18n("sandbox.state.memory", "Контекст и память")),
            s.t(character_definition(d.editor.character()).name)
        ),
    )
    .width(940.0)
    .fit()
    .open(true)
    .close_disabled(d.editor.pending() || d.editor.dirty())
    .close_label(s.t(i18n("rune.api.close", "Закрыть")))
    .on_close(move |s: &mut State| {
        s.memory_close_at(scope);
    })
    .child(
        col()
            .w_full()
            .min_h(0.0)
            .shrink()
            .scroll(ScrollSpec::default())
            .child(content),
    )
    .child(footer)
    .build(&sk::form_kit(), layer);
}

#[cfg(test)]
mod scope_tests {
    use super::super::{
        settings_state::Tab,
        state::{Connection, Page},
    };
    use super::*;
    use neuromita::settings::SettingsArea;

    #[test]
    fn retired_memory_dialog_callbacks_cannot_reach_replacement() {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(super::super::settings_state::fixture());
        s.navigate(Page::Settings);
        s.select_settings_tab(Tab::Section(SettingsArea::Characters));
        s.memory_open();
        let (first, character) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::CharacterMemory(ticket, character, Action::Read) => {
                    Some((ticket, character))
                }
                _ => None,
            })
            .unwrap();
        let old = s
            .characters_ui
            .data
            .memory()
            .unwrap()
            .scope(s.navigation_epoch());
        assert!(s.memory_at(old).is_some());
        s.navigate(Page::Home);
        assert!(s.memory_at(old).is_none());
        s.navigate(Page::Settings);
        s.select_settings_tab(Tab::Section(SettingsArea::Characters));
        s.memory_open();
        let second = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::CharacterMemory(ticket, target, Action::Read) if target == character => {
                    Some(ticket)
                }
                _ => None,
            })
            .unwrap();
        assert_ne!(first, second);
        let current = s
            .characters_ui
            .data
            .memory()
            .unwrap()
            .scope(s.navigation_epoch());
        assert!(s.memory_at(old).is_none());
        assert!(s.memory_records_at(old).is_none());
        assert!(s.memory_at(current).is_some());
        assert!(!s.character_memory_result(first, character, Err("retired".into())));
        assert!(s.characters_ui.data.memory().unwrap().editor().pending());
        assert!(s.character_memory_result(second, character, Err("current".into())));
        assert_eq!(
            s.characters_ui.data.memory().unwrap().editor().error(),
            Some("current")
        );
    }
}

//! Scoped semantic actions for preset dialogs; native editor state stays with the draft.
use super::State;
use crate::desktop::features::presets::{
    connection::PipelineDialog,
    parameters::{Editor, ParametersDraft, SchemaDialog, SupportFlag},
};
use neuromita::{
    generation::{MessageTransform, MessageTransformKind, parameter_schema::Kind},
    presentation::PresetsPresenter,
};
use rune::TextEdit;

#[derive(Clone, Copy)]
pub(in crate::desktop) struct PipelineBinding {
    navigation: u64,
    draft: u64,
    row: u64,
    popup: u64,
}
pub(in crate::desktop) struct PipelineRead<'a> {
    dialog: &'a PipelineDialog,
    pub binding: PipelineBinding,
    pub items: &'a [MessageTransform],
    pub selected: Option<usize>,
    pub choice: Option<MessageTransformKind>,
    pub help: Option<MessageTransformKind>,
    pub popup_open: bool,
    pub can_reset: bool,
    pub can_apply: bool,
}
impl PipelineRead<'_> {
    pub fn available(&self) -> impl Iterator<Item = MessageTransformKind> + '_ {
        self.dialog.available()
    }
}
pub(in crate::desktop) enum PipelineIntent<'a> {
    ToggleChoice,
    CloseChoice,
    Choose(&'a str),
    Add,
    Remove,
    Move(isize),
    Select(usize),
    Reset,
    Apply,
    Cancel,
}

pub(in crate::desktop) enum ParameterIntent<'a> {
    OpenEditor,
    ToggleChoice(u64, &'a str),
    CloseChoice(u64, &'a str),
    Choose(u64, &'a str, usize),
    ToggleEnabled(&'a str, bool),
    ToggleSupport(SupportFlag, bool),
}
pub(in crate::desktop) enum SchemaEditorIntent<'a> {
    Tab(bool),
    Select(usize, &'a str),
    Add,
    Remove,
    ToggleKind(u64),
    CloseKind(u64),
    ChooseKind(u64, Kind),
    Apply,
    Cancel,
}

impl State {
    pub(in crate::desktop) fn api_pipeline_read(&self) -> Option<PipelineRead<'_>> {
        let draft = &self.api_ui.draft;
        let dialog = draft.pipeline_dialog.as_ref()?;
        let base = PresetsPresenter::template(&draft.template)
            .ok()
            .map(|t| t.protocol.base_transforms())
            .unwrap_or_default();
        Some(PipelineRead {
            dialog,
            binding: PipelineBinding {
                navigation: self.navigation_epoch(),
                draft: draft.epoch(),
                row: dialog.epoch(),
                popup: dialog.choice_select.epoch(),
            },
            items: &dialog.items,
            selected: dialog.selected,
            choice: dialog.choice,
            help: dialog.help,
            popup_open: dialog.choice_select.is_open(),
            can_reset: dialog.items != base,
            can_apply: dialog.items != draft.transforms,
        })
    }
    pub(in crate::desktop) fn api_pipeline_intent(
        &mut self,
        b: PipelineBinding,
        intent: PipelineIntent<'_>,
    ) {
        if !self.api_pipeline_scope(b.navigation, b.draft, b.row) {
            return;
        }
        match intent {
            PipelineIntent::Reset => self.api_ui.reset_pipeline(),
            PipelineIntent::Apply => self.api_ui.accept_pipeline(),
            PipelineIntent::Cancel => self.api_ui.draft.retire(),
            intent => {
                let Some(dialog) = self.api_ui.draft.pipeline_edit(b.draft, b.row) else {
                    return;
                };
                match intent {
                    PipelineIntent::ToggleChoice => dialog.choice_select.toggle_at(b.popup),
                    PipelineIntent::CloseChoice => dialog.choice_select.close_at(b.popup),
                    PipelineIntent::Choose(id) => dialog.choose_at(b.popup, id),
                    PipelineIntent::Add => dialog.add(),
                    PipelineIntent::Remove => dialog.remove(),
                    PipelineIntent::Move(step) => dialog.move_selected(step),
                    PipelineIntent::Select(index) => dialog.select(index),
                    _ => unreachable!("handled pipeline terminal action"),
                }
            }
        }
    }
    pub(in crate::desktop) fn api_parameter_read(&self) -> &ParametersDraft {
        &self.api_ui.draft.parameters
    }
    pub(in crate::desktop) fn api_schema_editor_read(&self) -> Option<&SchemaDialog> {
        self.api_parameter_read().dialog.as_ref()
    }
    pub(in crate::desktop) fn api_parameter_intent(
        &mut self,
        nav: u64,
        epoch: u64,
        intent: ParameterIntent<'_>,
    ) {
        if !self.parameter_scope(nav, epoch) {
            return;
        }
        let draft = &mut self.api_ui.draft.parameters;
        match intent {
            ParameterIntent::OpenEditor => draft.open_editor(self.locale.as_str()),
            ParameterIntent::ToggleChoice(popup, id) => draft.toggle_choice(epoch, popup, id),
            ParameterIntent::CloseChoice(popup, id) => draft.close_choice(epoch, popup, id),
            ParameterIntent::Choose(popup, id, index) => draft.choose(epoch, popup, id, index),
            ParameterIntent::ToggleEnabled(id, observed) => {
                draft.toggle_enabled(epoch, id, observed)
            }
            ParameterIntent::ToggleSupport(flag, observed) => {
                draft.toggle_support(epoch, flag, observed)
            }
        }
    }
    pub(in crate::desktop) fn api_schema_editor_intent(
        &mut self,
        nav: u64,
        epoch: u64,
        row: u64,
        intent: SchemaEditorIntent<'_>,
    ) {
        let Some(dialog) = self.schema_dialog_edit(nav, epoch, row) else {
            return;
        };
        match intent {
            SchemaEditorIntent::Tab(json) => dialog.tab(json),
            SchemaEditorIntent::Select(index, id) => {
                if !dialog.json_tab
                    && dialog
                        .schema
                        .fields
                        .get(index)
                        .is_some_and(|field| field.id == id)
                {
                    dialog.select(index);
                }
            }
            SchemaEditorIntent::Add if !dialog.json_tab => dialog.add(),
            SchemaEditorIntent::Remove if !dialog.json_tab => dialog.remove(),
            SchemaEditorIntent::ToggleKind(popup) => dialog.toggle_kind(popup),
            SchemaEditorIntent::CloseKind(popup) => dialog.close_kind(popup),
            SchemaEditorIntent::ChooseKind(popup, kind) => dialog.choose_kind(popup, kind),
            SchemaEditorIntent::Apply => self.api_ui.draft.parameters.apply_editor(),
            SchemaEditorIntent::Cancel => self.api_ui.draft.parameters.close_popups(),
            _ => {}
        }
    }
    pub(in crate::desktop) fn api_schema_json_edit(
        &mut self,
        nav: u64,
        epoch: u64,
        row: u64,
    ) -> Option<&mut TextEdit> {
        self.schema_dialog_edit(nav, epoch, row)
            .filter(|dialog| dialog.json_tab)
            .map(|dialog| &mut dialog.json)
    }
    pub(in crate::desktop) fn api_schema_field_edit(
        &mut self,
        nav: u64,
        epoch: u64,
        row: u64,
        field: Editor,
    ) -> Option<&mut TextEdit> {
        self.schema_dialog_edit(nav, epoch, row)?.field_edit(field)
    }
}

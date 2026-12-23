//! Root binding and asynchronous file adapter for the parameter editor.
use super::State;
use crate::desktop::{
    api_state::Field,
    features::presets::parameters::{ParameterSnapshot, SchemaDialog},
    file_work::FileWork,
    settings_state::Tab,
};
use neuromita::generation::{
    PresetId,
    parameter_schema::{Dialect, MAX_SCHEMA_BYTES, Schema},
};
use std::{io::Read, path::PathBuf};

#[derive(Clone, PartialEq)]
pub(in crate::desktop) struct SchemaIntent {
    epoch: u64,
    selected: Option<PresetId>,
    provider: String,
    model: String,
    model_revision: u64,
    snapshot: ParameterSnapshot,
}
impl SchemaIntent {
    pub(in crate::desktop) fn capture(s: &State) -> Option<Self> {
        let ui = &s.api_ui;
        let draft = &ui.draft.parameters;
        if !s.parameter_scope(s.navigation_epoch(), draft.epoch())
            || draft.dialog.is_some()
            || s.schema_file_pending()
        {
            return None;
        }
        Some(Self {
            epoch: s.navigation_epoch(),
            selected: ui.selected,
            provider: ui.draft.template.clone(),
            model: ui.field(Field::Model).text.clone(),
            model_revision: ui.field(Field::Model).content_revision(),
            snapshot: draft.snapshot()?,
        })
    }
    fn current(&self, s: &State) -> bool {
        let ui = &s.api_ui;
        s.parameter_scope(self.epoch, ui.draft.parameters.epoch())
            && ui.selected == self.selected
            && ui.draft.template == self.provider
            && ui.field(Field::Model).text == self.model
            && ui.field(Field::Model).content_revision() == self.model_revision
            && ui.draft.parameters.matches_snapshot(&self.snapshot)
    }
    pub(in crate::desktop) fn schema_id(&self) -> &str {
        &self.snapshot.base.schema.id
    }
}

#[derive(Clone, Copy)]
pub(in crate::desktop) enum SchemaFileKind {
    Import,
    Export,
}
enum SchemaReceipt {
    Imported(Schema),
    Exported,
}

fn read_schema(path: PathBuf, dialect: Dialect) -> Result<Schema, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take((MAX_SCHEMA_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Schema::read(&bytes, dialect).map_err(|e| e.to_string())
}

fn write_schema(path: PathBuf, schema: Schema) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(&schema).map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

pub(in crate::desktop) fn start_schema_file(
    s: &mut State,
    tx: &mut rune::Tx,
    ticket: uuid::Uuid,
    result: rune::FileDialogResult,
) {
    let Some((intent, kind)) = s.schema_picker.take(ticket) else {
        tx.live_only();
        return;
    };
    if !intent.current(s) || s.schema_file.is_some() {
        return;
    }
    let path = match result {
        Ok(Some(path)) => path,
        Ok(None) => return,
        Err(error) => {
            s.api_ui.error = Some(error.to_string());
            return;
        }
    };
    let schema = intent.snapshot.base.schema.clone();
    let work = FileWork::spawn(
        "neuromita-schema-file",
        s.resource_handle(),
        move || match kind {
            SchemaFileKind::Import => {
                read_schema(path, schema.dialect).map(SchemaReceipt::Imported)
            }
            SchemaFileKind::Export => write_schema(path, schema).map(|()| SchemaReceipt::Exported),
        },
    );
    match work {
        Ok(work) => {
            s.schema_file = Some(SchemaFileJob { intent, work });
            s.api_ui.error = None;
            tx.request_poll();
        }
        Err(error) => s.api_ui.error = Some(error),
    }
}

pub(super) struct SchemaFileJob {
    intent: SchemaIntent,
    work: FileWork<SchemaReceipt>,
}

impl State {
    pub(in crate::desktop) fn schema_file_pending(&self) -> bool {
        self.schema_file.is_some() || !self.schema_picker.is_none()
    }
    pub(in crate::desktop) fn begin_schema_picker(
        &mut self,
        kind: SchemaFileKind,
    ) -> Option<(uuid::Uuid, String)> {
        let intent = SchemaIntent::capture(self)?;
        let name = intent.schema_id().to_owned();
        let ticket = self.schema_picker.try_open((intent, kind))?;
        Some((ticket, name))
    }
    pub(in crate::desktop) fn parameter_scope(&self, nav: u64, epoch: u64) -> bool {
        self.api_scope(nav)
            && !self.onboarding.requires_consent
            && !self.onboarding.requires_guide
            && self.api_ui.generation
            && self.api_ui.selected.is_some()
            && self.api_ui.draft.parameters.epoch() == epoch
    }
    pub(in crate::desktop) fn parameter_field_edit(
        &mut self,
        nav: u64,
        epoch: u64,
        id: &str,
    ) -> Option<&mut rune::TextEdit> {
        if !self.parameter_scope(nav, epoch) {
            return None;
        }
        self.api_ui.draft.parameters.field_edit(epoch, id)
    }
    pub(in crate::desktop) fn schema_dialog_edit(
        &mut self,
        nav: u64,
        epoch: u64,
        row_epoch: u64,
    ) -> Option<&mut SchemaDialog> {
        if !self.parameter_scope(nav, epoch) {
            return None;
        }
        self.api_ui.draft.parameters.dialog_edit(epoch, row_epoch)
    }
    pub(in crate::desktop) fn poll_schema_file(&mut self) -> bool {
        let Some(receipt) = self.schema_file.as_ref().and_then(|job| job.work.poll()) else {
            return false;
        };
        let SchemaFileJob { intent, .. } = self.schema_file.take().expect("polled schema file");
        let visible = self.mount().settings()
            == Some(Tab::Section(neuromita::settings::SettingsArea::Api))
            && self.api_ui.generation;
        if intent.current(self) {
            self.api_ui.error = match receipt {
                Ok(SchemaReceipt::Imported(schema)) => {
                    self.api_ui.draft.parameters.replace(schema).err()
                }
                Ok(SchemaReceipt::Exported) => None,
                Err(error) => Some(error),
            };
        }
        visible
    }
}

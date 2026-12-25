//! Parameter document and transactional schema editor, independent of rendering and file I/O.
use neuromita::{
    generation::parameter_schema::{self as ps, Dialect, Document, Kind, Localized, Schema},
    presentation::PresetView,
};
use rune::TextEdit;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct ParametersDraft {
    base: Option<Document>,
    automatic_model: Option<String>,
    fields: BTreeMap<String, TextEdit>,
    open: Option<String>,
    popup_epoch: u64,
    pub dialog: Option<SchemaDialog>,
    file_epoch: u64,
}
impl ParametersDraft {
    pub fn from_record(record: &PresetView) -> Option<Document> {
        if let Some(d) = &record.parameters {
            return Some(d.clone());
        }
        let mut d = ps::for_model(record.template_id, &record.model)?;
        if record.template_id == "gemini"
            && record.advanced_values.contains_key("thinking_level")
            && !d.values.contains_key("thinking_level")
        {
            d = ps::for_provider(record.template_id)?;
        }
        // Existing native options were already explicit; the recommendation must not silently change transport capabilities.
        d.schema.supports = ps::Supports::default();
        d.enabled.clear();
        for (id, value, on) in [
            (
                "temperature",
                serde_json::from_str(&record.temperature.to_string()).unwrap_or(json!(1.0)),
                record.send_temperature,
            ),
            (
                "max_tokens",
                json!(record.max_output_tokens),
                record.send_max_output_tokens,
            ),
        ] {
            if d.values.contains_key(id) {
                d.values.insert(id.into(), value);
                if on {
                    d.enabled.insert(id.into());
                }
            }
        }
        for (id, value) in &record.advanced_values {
            if let Some(f) = d.schema.fields.iter_mut().find(|f| f.id == *id) {
                let value = f.parse_text(value);
                if *id == "thinking_level"
                    && let Some(choices) = &mut f.choices
                    && !choices.contains(&value)
                {
                    choices.insert(0, value.clone());
                }
                d.values.insert((*id).into(), value);
                d.enabled.insert((*id).into());
            }
        }
        Some(d)
    }
    pub fn load(&mut self, document: Option<Document>) {
        self.fields = document
            .as_ref()
            .map(|d| {
                d.schema
                    .fields
                    .iter()
                    .map(|f| (f.id.clone(), TextEdit::new(f.display(d.value(f)))))
                    .collect()
            })
            .unwrap_or_default();
        self.base = document;
        self.automatic_model = None;
        self.close_popups();
    }
    pub fn load_defaults(&mut self, provider: &str, model: &str) {
        self.load(ps::for_model(provider, model));
        if provider == "gemini" {
            self.automatic_model = Some(model.trim().into());
        }
    }
    pub fn model_changed(&mut self, provider: &str, model: &str) {
        let Some(old) = self.automatic_model.as_ref() else {
            return;
        };
        if old == model.trim() {
            return;
        }
        if self.document() == ps::for_model(provider, old) {
            self.load_defaults(provider, model);
        } else {
            self.automatic_model = None;
        }
    }
    pub fn close_popups(&mut self) {
        self.open = None;
        self.popup_epoch = self.popup_epoch.wrapping_add(1);
        self.dialog = None;
        self.file_epoch = self.file_epoch.wrapping_add(1);
    }
    pub(crate) fn base(&self) -> Option<&Document> {
        self.base.as_ref()
    }
    pub(crate) fn field(&self, id: &str) -> Option<&TextEdit> {
        self.fields.get(id)
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.file_epoch
    }
    pub(crate) fn popup_epoch(&self) -> u64 {
        self.popup_epoch
    }
    pub(crate) fn choice_open(&self, id: &str) -> bool {
        self.open.as_deref() == Some(id)
    }
    pub(crate) fn toggle_choice(&mut self, epoch: u64, popup: u64, id: &str) {
        if self.file_epoch != epoch
            || self.popup_epoch != popup
            || self.dialog.is_some()
            || !self.base.as_ref().is_some_and(|d| {
                d.enabled.contains(id)
                    && d.schema
                        .fields
                        .iter()
                        .any(|f| f.id == id && f.choices.is_some())
            })
        {
            return;
        }
        self.open = (!self.choice_open(id)).then(|| id.to_owned());
        self.popup_epoch = self.popup_epoch.wrapping_add(1);
    }
    pub(crate) fn close_choice(&mut self, epoch: u64, popup: u64, id: &str) {
        if self.file_epoch == epoch && self.popup_epoch == popup && self.choice_open(id) {
            self.open = None;
            self.popup_epoch = self.popup_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn choose(&mut self, epoch: u64, popup: u64, id: &str, index: usize) {
        if self.file_epoch != epoch
            || self.popup_epoch != popup
            || !self.choice_open(id)
            || self.dialog.is_some()
        {
            return;
        }
        let value = self
            .base
            .as_ref()
            .and_then(|d| {
                d.schema
                    .fields
                    .iter()
                    .find(|f| f.id == id && d.enabled.contains(id))
            })
            .and_then(|f| f.choices.as_ref()?.get(index).map(|v| f.display(v)));
        if let Some(value) = value
            && let Some(edit) = self.fields.get_mut(id)
        {
            edit.replace_text(value);
            self.close_choice(epoch, popup, id);
        }
    }
    pub(crate) fn toggle_enabled(&mut self, epoch: u64, id: &str, observed: bool) {
        if self.file_epoch == epoch
            && self.dialog.is_none()
            && self
                .base
                .as_ref()
                .is_some_and(|d| d.enabled.contains(id) == observed)
        {
            self.toggle(id);
        }
    }
    pub(crate) fn toggle_support(&mut self, epoch: u64, flag: SupportFlag, observed: bool) {
        if self.file_epoch != epoch || self.dialog.is_some() {
            return;
        }
        let Some(d) = &mut self.base else {
            return;
        };
        if flag.value(d) != observed {
            return;
        }
        match flag {
            SupportFlag::Structured => d.support_overrides.structured_output = Some(!observed),
            SupportFlag::Tools => d.support_overrides.tools_native = Some(!observed),
            SupportFlag::Streaming => d.support_overrides.streaming = Some(!observed),
        }
        self.file_epoch = self.file_epoch.wrapping_add(1);
    }
    pub(crate) fn field_edit(&mut self, epoch: u64, id: &str) -> Option<&mut TextEdit> {
        if self.file_epoch != epoch
            || self.dialog.is_some()
            || !self.base.as_ref()?.enabled.contains(id)
        {
            return None;
        }
        self.fields.get_mut(id)
    }
    pub(crate) fn snapshot(&self) -> Option<ParameterSnapshot> {
        Some(ParameterSnapshot {
            epoch: self.file_epoch,
            base: self.base.clone()?,
            raw_fields: self
                .fields
                .iter()
                .map(|(id, edit)| (id.clone(), (edit.text.clone(), edit.content_revision())))
                .collect(),
        })
    }
    pub(crate) fn matches_snapshot(&self, snapshot: &ParameterSnapshot) -> bool {
        self.dialog.is_none()
            && self.file_epoch == snapshot.epoch
            && self.base.as_ref() == Some(&snapshot.base)
            && self.fields.len() == snapshot.raw_fields.len()
            && self.fields.iter().all(|(id, edit)| {
                snapshot.raw_fields.get(id).is_some_and(|(text, revision)| {
                    text == &edit.text && *revision == edit.content_revision()
                })
            })
    }
    pub(crate) fn dialog_edit(&mut self, epoch: u64, row_epoch: u64) -> Option<&mut SchemaDialog> {
        if self.file_epoch != epoch {
            return None;
        }
        self.dialog.as_mut().filter(|d| d.row_epoch == row_epoch)
    }
    pub fn document(&self) -> Option<Document> {
        let mut d = self.base.clone()?;
        for f in &d.schema.fields {
            let text = &self.fields[&f.id].text;
            // Keep the original JSON representation of untouched imported values and implicit defaults.
            if *text != f.display(d.value(f)) {
                d.values.insert(f.id.clone(), f.parse_text(text));
            }
        }
        Some(d)
    }
    pub fn edit(&self) -> Result<Document, &'static str> {
        let d = self.document().ok_or("schema")?;
        d.compile(d.schema.dialect)
            .map_err(|_| "parameter schema")?;
        Ok(d)
    }
    pub fn dirty(&self, record: &PresetView) -> bool {
        self.document() != Self::from_record(record)
    }
    pub fn replace(&mut self, schema: Schema) -> Result<(), String> {
        let mut d = self.document().ok_or("No active parameter schema")?;
        schema
            .validate(d.schema.dialect)
            .map_err(|e| e.to_string())?;
        d.change_schema(schema);
        self.load(Some(d));
        Ok(())
    }
    fn toggle(&mut self, id: &str) {
        if let Some(d) = &mut self.base {
            if !d.schema.fields.iter().any(|f| f.id == id) {
                return;
            }
            if !d.enabled.remove(id) {
                if let Some(g) = d
                    .schema
                    .fields
                    .iter()
                    .find(|f| f.id == id)
                    .and_then(|f| f.exclusive_group.as_ref())
                {
                    for f in &d.schema.fields {
                        if f.exclusive_group.as_ref() == Some(g) {
                            d.enabled.remove(&f.id);
                        }
                    }
                }
                d.enabled.insert(id.into());
            }
            if self
                .open
                .as_ref()
                .is_some_and(|open| !d.enabled.contains(open))
            {
                self.open = None;
                self.popup_epoch = self.popup_epoch.wrapping_add(1);
            }
            self.file_epoch = self.file_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn open_editor(&mut self, locale: &str) {
        if self.dialog.is_some() {
            return;
        }
        if let Some(d) = self.document() {
            self.close_popups();
            self.dialog = Some(SchemaDialog::new(d.schema, locale));
        }
    }
    pub(crate) fn apply_editor(&mut self) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        match dialog.definition() {
            Ok(schema) => {
                if let Err(e) = self.replace(schema) {
                    if let Some(d) = &mut self.dialog {
                        d.error = Some(e);
                    }
                }
            }
            Err(e) => dialog.error = Some(e),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SupportFlag {
    Structured,
    Tools,
    Streaming,
}
impl SupportFlag {
    pub(crate) fn value(self, d: &Document) -> bool {
        match self {
            Self::Structured => d.structured(),
            Self::Tools => d.native_tools(),
            Self::Streaming => d.streaming(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct ParameterSnapshot {
    epoch: u64,
    pub(crate) base: Document,
    raw_fields: BTreeMap<String, (String, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Editor {
    Title,
    Path,
    Default,
    Minimum,
    Maximum,
    Choices,
    Description,
}
const EDITORS: [Editor; 7] = [
    Editor::Title,
    Editor::Path,
    Editor::Default,
    Editor::Minimum,
    Editor::Maximum,
    Editor::Choices,
    Editor::Description,
];
pub(crate) const KINDS: [Kind; 6] = [
    Kind::Number,
    Kind::Integer,
    Kind::Boolean,
    Kind::String,
    Kind::Array,
    Kind::Object,
];
pub(crate) fn kind_name(k: Kind) -> String {
    serde_json::to_value(k).unwrap().as_str().unwrap().into()
}
pub(crate) struct SchemaDialog {
    pub(crate) schema: Schema,
    pub(crate) selected: Option<usize>,
    pub(crate) fields: BTreeMap<Editor, TextEdit>,
    pub(crate) kind: Kind,
    kind_open: bool,
    kind_epoch: u64,
    pub(crate) row_epoch: u64,
    pub(crate) json_tab: bool,
    pub(crate) json: TextEdit,
    pub(crate) error: Option<String>,
    locale: String,
}
impl SchemaDialog {
    #[cfg(test)]
    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    fn new(schema: Schema, locale: &str) -> Self {
        let mut d = Self {
            schema,
            selected: None,
            fields: EDITORS
                .into_iter()
                .map(|f| (f, TextEdit::new("")))
                .collect(),
            kind: Kind::Number,
            kind_open: false,
            kind_epoch: 0,
            row_epoch: 0,
            json_tab: false,
            json: TextEdit::new(""),
            error: None,
            locale: locale.into(),
        };
        d.load(0);
        d
    }
    pub(crate) fn kind_open(&self) -> bool {
        self.kind_open
    }
    pub(crate) fn kind_epoch(&self) -> u64 {
        self.kind_epoch
    }
    pub(crate) fn toggle_kind(&mut self, epoch: u64) {
        if self.kind_epoch == epoch && !self.json_tab && self.selected.is_some() {
            self.kind_open = !self.kind_open;
            self.kind_epoch = self.kind_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn close_kind(&mut self, epoch: u64) {
        if self.kind_epoch == epoch && self.kind_open {
            self.kind_open = false;
            self.kind_epoch = self.kind_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn choose_kind(&mut self, epoch: u64, kind: Kind) {
        if self.kind_epoch == epoch && self.kind_open && !self.json_tab && self.selected.is_some() {
            self.kind = kind;
            self.close_kind(epoch);
            self.row_epoch = self.row_epoch.wrapping_add(1);
        }
    }
    pub(crate) fn field_edit(&mut self, field: Editor) -> Option<&mut TextEdit> {
        if self.json_tab
            || self.selected.is_none()
            || (matches!(field, Editor::Minimum | Editor::Maximum)
                && !matches!(self.kind, Kind::Number | Kind::Integer))
        {
            return None;
        }
        self.fields.get_mut(&field)
    }
    fn load(&mut self, i: usize) {
        self.row_epoch = self.row_epoch.wrapping_add(1);
        self.selected =
            (!self.schema.fields.is_empty()).then(|| i.min(self.schema.fields.len() - 1));
        self.kind_open = false;
        let Some(f) = self.selected.map(|i| &self.schema.fields[i]) else {
            return;
        };
        self.kind = f.kind;
        let path = if self.schema.dialect == Dialect::GeminiGenerateContent {
            &f.path[1..]
        } else {
            &f.path[..]
        };
        for (k, v) in [
            (
                Editor::Title,
                if f.title.text(&self.locale).is_empty() {
                    f.id.clone()
                } else {
                    f.title.text(&self.locale).into()
                },
            ),
            (Editor::Path, path.join(".")),
            (Editor::Default, f.display(&f.default)),
            (
                Editor::Minimum,
                f.minimum.map(|v| v.to_string()).unwrap_or_default(),
            ),
            (
                Editor::Maximum,
                f.maximum.map(|v| v.to_string()).unwrap_or_default(),
            ),
            (
                Editor::Choices,
                f.choices
                    .as_ref()
                    .map(|v| serde_json::to_string(v).unwrap())
                    .unwrap_or_default(),
            ),
            (Editor::Description, f.description.text(&self.locale).into()),
        ] {
            self.fields.get_mut(&k).unwrap().replace_text(v);
        }
    }
    fn commit(&mut self) -> Result<(), String> {
        let Some(i) = self.selected else {
            return Ok(());
        };
        let mut f = self.schema.fields[i].clone();
        let get = |k| self.fields[&k].text.as_str();
        for (value, new) in [
            (&mut f.title, get(Editor::Title)),
            (&mut f.description, get(Editor::Description)),
        ] {
            if value.text(&self.locale) != new {
                let mut m = match value {
                    Localized::Translations(m) => m.clone(),
                    Localized::Plain(s) => BTreeMap::from([("en".into(), s.clone())]),
                };
                m.insert(self.locale.clone(), new.into());
                *value = Localized::Translations(m);
            }
        }
        f.kind = self.kind;
        f.path = get(Editor::Path)
            .split('.')
            .map(|s| s.trim().into())
            .collect();
        if self.schema.dialect == Dialect::GeminiGenerateContent
            && f.path.first().is_none_or(|s| s != "generationConfig")
        {
            f.path.insert(0, "generationConfig".into());
        }
        f.default = if f.kind == Kind::String {
            json!(get(Editor::Default))
        } else {
            serde_json::from_str(get(Editor::Default)).map_err(|e| e.to_string())?
        };
        let numeric = matches!(f.kind, Kind::Number | Kind::Integer);
        let bound = |k| -> Result<Option<f64>, String> {
            let s = get(k).trim();
            if !numeric || s.is_empty() {
                Ok(None)
            } else {
                s.parse::<f64>().map(Some).map_err(|e| e.to_string())
            }
        };
        f.minimum = bound(Editor::Minimum)?;
        f.maximum = bound(Editor::Maximum)?;
        if !numeric {
            f.special_values.clear();
        }
        if !matches!(f.kind, Kind::String | Kind::Array) {
            f.min_length = None;
            f.max_length = None;
        }
        f.choices = if get(Editor::Choices).trim().is_empty() {
            None
        } else {
            Some(serde_json::from_str(get(Editor::Choices)).map_err(|e| e.to_string())?)
        };
        self.schema.fields[i] = f;
        Ok(())
    }
    pub(crate) fn select(&mut self, i: usize) {
        match self.commit() {
            Ok(()) => {
                self.error = None;
                self.load(i)
            }
            Err(e) => self.error = Some(e),
        }
    }
    pub(crate) fn add(&mut self) {
        if let Err(e) = self.commit() {
            self.error = Some(e);
            return;
        }
        let id = (1..)
            .map(|i| format!("parameter_{i}"))
            .find(|id| !self.schema.fields.iter().any(|f| &f.id == id))
            .unwrap();
        let mut path = vec![id.clone()];
        if self.schema.dialect == Dialect::GeminiGenerateContent {
            path.insert(0, "generationConfig".into());
        }
        self.schema.fields.push(
            serde_json::from_value(json!({"id":id,"path":path,"type":"number","default":1.0}))
                .unwrap(),
        );
        self.load(self.schema.fields.len() - 1);
        self.error = None;
    }
    pub(crate) fn remove(&mut self) {
        if let Some(i) = self.selected {
            self.schema.fields.remove(i);
            self.load(i);
            self.error = None;
        }
    }
    fn definition(&mut self) -> Result<Schema, String> {
        if self.json_tab {
            Schema::read(self.json.text.as_bytes(), self.schema.dialect).map_err(|e| e.to_string())
        } else {
            self.commit()?;
            self.schema
                .validate(self.schema.dialect)
                .map_err(|e| e.to_string())?;
            Ok(self.schema.clone())
        }
    }
    pub(crate) fn tab(&mut self, json_tab: bool) {
        if self.json_tab == json_tab {
            return;
        }
        match self.definition() {
            Ok(schema) => {
                self.row_epoch = self.row_epoch.wrapping_add(1);
                self.kind_open = false;
                self.schema = schema;
                self.json_tab = json_tab;
                self.error = None;
                if json_tab {
                    self.json
                        .replace_text(serde_json::to_string_pretty(&self.schema).unwrap());
                } else {
                    self.load(0);
                }
            }
            Err(e) => self.error = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> ParametersDraft {
        let mut d = ParametersDraft::default();
        d.load_defaults("ollama", "fixture");
        d
    }

    #[test]
    fn schema_replacement_retires_old_fields_and_invalid_ids() {
        let mut d = draft();
        let id = d.base.as_ref().unwrap().schema.fields[0].id.clone();
        if !d.base.as_ref().unwrap().enabled.contains(&id) {
            d.toggle(&id);
        }
        let old = d.file_epoch;
        assert!(d.field_edit(old, &id).is_some());
        d.toggle("removed-id");
        assert!(!d.base.as_ref().unwrap().enabled.contains("removed-id"));
        let mut schema = d.base.as_ref().unwrap().schema.clone();
        schema.fields.retain(|f| f.id != id);
        d.replace(schema).unwrap();
        assert!(d.field_edit(old, &id).is_none());
        assert!(d.field_edit(d.file_epoch, &id).is_none());
        assert!(d.edit().is_ok());
    }

    #[test]
    fn popup_generations_reject_old_close_and_choose() {
        let mut d = ParametersDraft::default();
        let mut document = ps::for_model("ollama", "fixture").unwrap();
        let field = &mut document.schema.fields[0];
        field.choices = Some(vec![field.default.clone()]);
        let id = field.id.clone();
        document.schema.validate(document.schema.dialect).unwrap();
        d.load(Some(document));
        if !d.base.as_ref().unwrap().enabled.contains(&id) {
            d.toggle(&id);
        }
        let epoch = d.epoch();
        d.toggle_choice(epoch, d.popup_epoch(), &id);
        let old = d.popup_epoch();
        assert!(d.choice_open(&id));
        d.close_choice(epoch, old, &id);
        d.toggle_choice(epoch, d.popup_epoch(), &id);
        let current = d.popup_epoch();
        d.close_choice(epoch, old, &id);
        d.choose(epoch, old, &id, 0);
        assert!(d.choice_open(&id));
        d.choose(epoch, current, &id, 0);
        assert!(!d.choice_open(&id));
        d.open_editor("en");
        let dialog = d.dialog.as_mut().unwrap();
        dialog.toggle_kind(dialog.kind_epoch());
        let old = dialog.kind_epoch();
        dialog.close_kind(old);
        dialog.toggle_kind(dialog.kind_epoch());
        let current = dialog.kind_epoch();
        let kind = dialog.kind;
        dialog.choose_kind(old, Kind::String);
        dialog.close_kind(old);
        assert!(dialog.kind_open());
        assert_eq!(dialog.kind, kind);
        dialog.choose_kind(current, Kind::String);
        assert!(!dialog.kind_open());
        assert_eq!(dialog.kind, Kind::String);
    }

    #[test]
    fn schema_dialog_selection_and_tab_aba_retire_row_bindings() {
        let mut d = draft();
        d.open_editor("en");
        let epoch = d.file_epoch;
        let row = d.dialog.as_ref().unwrap().row_epoch;
        let dialog = d.dialog_edit(epoch, row).unwrap();
        assert!(dialog.schema.fields.len() > 1);
        dialog.select(1);
        dialog.select(0);
        assert!(d.dialog_edit(epoch, row).is_none());
        let row = d.dialog.as_ref().unwrap().row_epoch;
        let dialog = d.dialog_edit(epoch, row).unwrap();
        dialog.tab(true);
        assert!(dialog.json_tab);
        dialog.tab(false);
        assert!(!dialog.json_tab);
        assert!(d.dialog_edit(epoch, row).is_none());
        let row = d.dialog.as_ref().unwrap().row_epoch;
        d.close_popups();
        d.open_editor("en");
        assert!(d.dialog_edit(epoch, row).is_none());
    }

    #[test]
    fn file_snapshot_checks_raw_edits_and_editor_lifetime() {
        let mut d = draft();
        let snapshot = d.snapshot().unwrap();
        assert!(d.matches_snapshot(&snapshot));
        let id = d.base.as_ref().unwrap().schema.fields[0].id.clone();
        d.fields
            .get_mut(&id)
            .unwrap()
            .replace_text("not the rendered value");
        assert!(!d.matches_snapshot(&snapshot));
        let edited = d.snapshot().unwrap();
        assert!(d.matches_snapshot(&edited));
        let text = d.fields[&id].text.clone();
        d.fields.get_mut(&id).unwrap().replace_text("different");
        d.fields.get_mut(&id).unwrap().replace_text(text);
        assert!(!d.matches_snapshot(&edited));
        let edited = d.snapshot().unwrap();
        d.open_editor("en");
        assert!(!d.matches_snapshot(&edited));
        d.close_popups();
        assert!(!d.matches_snapshot(&edited));
    }
}

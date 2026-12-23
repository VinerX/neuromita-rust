use super::{
    Popup, parameters::ParametersDraft, resilience::ResilienceDraft, routing::RoutingDraft,
};
use neuromita::{
    generation::{
        CredentialReference, MessageTransform, MessageTransformKind, PresetConnectionEdit,
        PresetGenerationEdit, PresetId, SecretKey,
    },
    presentation::{PresetView, PresetsPresenter},
};
use rune::{SecretInput, TextEdit};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Name,
    Endpoint,
    Scheme,
    Model,
    Key,
    Timeout,
    Retries,
}
const FIELDS: [Field; 7] = [
    Field::Name,
    Field::Endpoint,
    Field::Scheme,
    Field::Model,
    Field::Key,
    Field::Timeout,
    Field::Retries,
];
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Stream,
}
pub struct PipelineDialog {
    pub items: Vec<MessageTransform>,
    pub selected: Option<usize>,
    pub choice: Option<MessageTransformKind>,
    pub help: Option<MessageTransformKind>,
    pub(crate) choice_select: Popup,
    epoch: u64,
}
impl PipelineDialog {
    pub fn available(&self) -> impl Iterator<Item = MessageTransformKind> + '_ {
        MessageTransformKind::EDITOR
            .into_iter()
            .filter(|kind| !self.items.iter().any(|item| item.kind() == *kind))
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
    pub(crate) fn reload(&mut self, index: usize) {
        self.epoch = self.epoch.wrapping_add(1);
        self.selected = (!self.items.is_empty()).then(|| index.min(self.items.len() - 1));
        if self
            .choice
            .is_none_or(|choice| !self.available().any(|kind| kind == choice))
        {
            let next = self.available().next();
            self.choice = next;
        }
        self.help = self.selected.map(|i| self.items[i].kind()).or(self.choice);
        self.choice_select.close();
    }
    pub fn select(&mut self, index: usize) {
        if let Some(item) = self.items.get(index) {
            self.epoch = self.epoch.wrapping_add(1);
            self.selected = Some(index);
            self.help = Some(item.kind());
        }
    }
    pub fn choose(&mut self, kind: MessageTransformKind) {
        if self.available().any(|candidate| candidate == kind) {
            self.epoch = self.epoch.wrapping_add(1);
            self.choice = Some(kind);
            self.help = Some(kind);
            self.choice_select.close();
        }
    }
    pub(crate) fn choose_at(&mut self, popup: u64, id: &str) {
        let kind = self.available().find(|kind| kind.id() == id);
        if let Some(kind) = kind
            && self.choice_select.accept(popup)
        {
            self.choose(kind);
        }
    }
    pub fn add(&mut self) {
        if let Some(kind) = self.choice
            && self.available().any(|candidate| candidate == kind)
        {
            self.items.push(kind.instantiate());
            self.reload(self.items.len() - 1);
        }
    }
    pub fn remove(&mut self) {
        if let Some(i) = self.selected.take().filter(|&i| i < self.items.len()) {
            self.items.remove(i);
            self.reload(i);
        }
    }
    pub fn move_selected(&mut self, step: isize) {
        if let Some(i) = self.selected
            && i < self.items.len()
            && let Some(next) = i.checked_add_signed(step).filter(|&n| n < self.items.len())
        {
            self.items.swap(i, next);
            self.reload(next);
        }
    }
}

pub(crate) struct ConnectionDraft {
    fields: BTreeMap<Field, TextEdit>,
    baseline: Option<PresetView>,
    pub(crate) parameters: ParametersDraft,
    pub(crate) transforms: Vec<MessageTransform>,
    pub(crate) resilience: ResilienceDraft,
    pub(crate) routing: RoutingDraft,
    pub(crate) pipeline_dialog: Option<PipelineDialog>,
    pub(crate) template: String,
    pub(crate) stream: bool,
    pub(crate) key: SecretInput,
    pub(crate) provider_select: Popup,
    epoch: u64,
}
impl Default for ConnectionDraft {
    fn default() -> Self {
        Self {
            fields: FIELDS
                .into_iter()
                .filter(|f| *f != Field::Key)
                .map(|f| (f, TextEdit::new("")))
                .collect(),
            baseline: None,
            parameters: Default::default(),
            transforms: Vec::new(),
            resilience: Default::default(),
            routing: Default::default(),
            pipeline_dialog: None,
            template: String::new(),
            stream: false,
            key: SecretInput::empty(),
            provider_select: Default::default(),
            epoch: 0,
        }
    }
}
impl ConnectionDraft {
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
    pub(crate) fn invalidate_bindings(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub(crate) fn retire(&mut self) {
        self.invalidate_bindings();
        self.resilience.close_popups();
        self.routing.close_popups();
        self.pipeline_dialog = None;
        self.provider_select.close();
        self.parameters.close_popups();
        self.key.set_revealed(false);
    }
    pub(crate) fn load(&mut self, record: Option<PresetView>) {
        self.retire();
        for f in FIELDS.into_iter().filter(|f| *f != Field::Key) {
            self.set(
                f,
                record
                    .as_ref()
                    .map(|r| Self::baseline_value(r, f))
                    .unwrap_or_default(),
            );
        }
        self.key.replace_str(
            record
                .as_ref()
                .and_then(|r| r.api_key.as_ref())
                .map(|k| k.expose())
                .unwrap_or_default(),
        );
        self.template = record
            .as_ref()
            .map(|r| r.template_id.to_string())
            .unwrap_or_default();
        self.stream = record.as_ref().is_some_and(|r| r.stream);
        self.transforms = record
            .as_ref()
            .map(|r| r.transforms.clone())
            .unwrap_or_default();
        self.parameters
            .load(record.as_ref().and_then(ParametersDraft::from_record));
        self.resilience.load(record.as_ref());
        self.routing
            .load(record.as_ref().and_then(|r| r.routing.as_ref()));
        self.baseline = record;
    }
    pub(crate) fn field_edit(&mut self, epoch: u64, f: Field) -> Option<&mut TextEdit> {
        if self.epoch != epoch || self.pipeline_dialog.is_some() || self.parameters.dialog.is_some()
        {
            return None;
        }
        self.fields.get_mut(&f)
    }
    pub(crate) fn pipeline_edit(&mut self, epoch: u64, row: u64) -> Option<&mut PipelineDialog> {
        if self.epoch != epoch {
            return None;
        }
        self.pipeline_dialog.as_mut().filter(|d| d.epoch() == row)
    }
    pub fn field(&self, f: Field) -> &TextEdit {
        &self.fields[&f]
    }
    pub fn field_mut(&mut self, f: Field) -> &mut TextEdit {
        self.fields.get_mut(&f).expect("fixed API fields")
    }
    pub(crate) fn value(&self, f: Field) -> &str {
        &self.field(f).text
    }
    pub(crate) fn set(&mut self, f: Field, value: impl Into<String>) {
        if f == Field::Key {
            self.key.replace(value.into());
        } else {
            self.field_mut(f).replace_text(value);
        }
    }
    pub fn endpoint(&self) -> Option<String> {
        if PresetsPresenter::local_request_path(&self.template).is_some() {
            let scheme = self.value(Field::Scheme);
            if !matches!(scheme, "" | "s") {
                return None;
            }
            PresetsPresenter::local_endpoint(
                &self.template,
                scheme == "s",
                self.value(Field::Endpoint),
            )
        } else {
            Some(self.value(Field::Endpoint).trim().into())
        }
    }
    pub fn display_url(&self) -> String {
        self.endpoint()
            .and_then(|endpoint| {
                PresetsPresenter::display_request_url(
                    &self.template,
                    &endpoint,
                    self.value(Field::Model),
                )
            })
            .unwrap_or_default()
    }
    pub fn normalize_local_paste(&mut self) {
        if let Some((secure, address)) =
            PresetsPresenter::local_endpoint_parts(&self.template, self.value(Field::Endpoint))
        {
            self.set(Field::Scheme, if secure { "s" } else { "" });
            self.set(Field::Endpoint, address);
        }
    }
    pub fn record(&self) -> Option<&PresetView> {
        self.baseline.as_ref()
    }
    pub fn flag(&self, _: Flag) -> bool {
        self.stream
    }
    fn baseline_value(record: &PresetView, f: Field) -> String {
        match f {
            Field::Name => record.name.clone(),
            Field::Endpoint => {
                PresetsPresenter::local_endpoint_parts(record.template_id, &record.endpoint)
                    .map(|(_, address)| address)
                    .unwrap_or_else(|| record.endpoint.clone())
            }
            Field::Scheme => {
                PresetsPresenter::local_endpoint_parts(record.template_id, &record.endpoint)
                    .filter(|(secure, _)| *secure)
                    .map(|_| "s".into())
                    .unwrap_or_default()
            }
            Field::Model => record.model.clone(),
            Field::Key => unreachable!("secret values use SecretInput"),
            Field::Timeout if record.configured => record.timeout_ms.to_string(),
            Field::Retries => record.max_retries.to_string(),
            _ => String::new(),
        }
    }
    pub fn field_dirty(&self, f: Field) -> bool {
        self.baseline.as_ref().is_some_and(|r| {
            if f == Field::Key {
                self.key.expose_secret(|value| {
                    value != r.api_key.as_ref().map(|k| k.expose()).unwrap_or_default()
                })
            } else {
                self.value(f) != Self::baseline_value(r, f)
            }
        })
    }
    pub fn dirty(&self) -> bool {
        self.baseline.as_ref().is_some_and(|r| {
            self.template != r.template_id
                || self.stream != r.stream
                || self.parameters.dirty(r)
                || self.transforms != r.transforms
                || self.resilience.dirty(r)
                || (self.template == "openrouter" && self.routing.dirty(r.routing.as_ref()))
                || FIELDS.into_iter().any(|f| self.field_dirty(f))
        })
    }
    pub fn model_changed(&mut self) {
        let model = self.value(Field::Model).to_owned();
        self.parameters.model_changed(&self.template, &model);
    }
    pub fn choose_template(&mut self, id: &str, default_model: Option<&str>) {
        if id == self.template {
            return;
        }
        if !id.is_empty() && PresetsPresenter::template(id).is_err() {
            return;
        }
        self.retire();
        if id.is_empty() {
            self.template.clear();
            self.transforms.clear();
            self.resilience.load(None);
            self.routing.load(None);
            self.parameters.load(None);
            for f in FIELDS.into_iter().filter(|f| *f != Field::Name) {
                self.set(f, "");
            }
            self.set(Field::Retries, "2");
            self.stream = false;
            self.key.set_revealed(false);
            return;
        }
        let Ok(t) = PresetsPresenter::template(id) else {
            return;
        };
        if let Some((secure, address)) = PresetsPresenter::local_endpoint_parts(id, &t.endpoint) {
            self.set(Field::Endpoint, address);
            self.set(Field::Scheme, if secure { "s" } else { "" });
        } else {
            self.set(Field::Endpoint, t.endpoint);
            self.set(Field::Scheme, "");
        }
        if self.value(Field::Model).is_empty()
            && let Some(model) = default_model
        {
            self.set(Field::Model, model);
        }
        for (f, v) in [
            (Field::Timeout, t.timeout_ms.to_string()),
            (Field::Retries, "2".into()),
        ] {
            if self.value(f).is_empty() {
                self.set(f, v);
            }
        }
        self.template = id.to_owned();
        self.routing.load(None);
        self.transforms = t.protocol.base_transforms();
        let model = self.value(Field::Model).to_owned();
        self.parameters.load_defaults(id, &model);
    }
    pub fn edit(
        &self,
        selected: Option<PresetId>,
        catalog: Option<&[PresetView]>,
    ) -> Result<PresetConnectionEdit, &'static str> {
        let name = self.value(Field::Name).trim();
        if name.is_empty() {
            return Err("name");
        }
        if self.template.is_empty() {
            return Ok(PresetConnectionEdit {
                resilience: None,
                name: name.into(),
                key: None,
                connection: None,
            });
        }
        let t = PresetsPresenter::template(&self.template).map_err(|_| "provider")?;
        let parameters = self.parameters.edit()?;
        let temperature = parameters
            .values
            .get("temperature")
            .and_then(|v| v.as_f64())
            .filter(|v| (0.0..=2.0).contains(v))
            .unwrap_or(t.temperature as f64) as f32;
        let max_output_tokens = parameters
            .values
            .get("max_tokens")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0)
            .unwrap_or(t.max_output_tokens);
        let send_temperature = parameters.enabled.contains("temperature");
        let send_max_output_tokens = parameters.enabled.contains("max_tokens");
        let timeout_ms = self
            .value(Field::Timeout)
            .parse::<u64>()
            .ok()
            .filter(|v| *v > 0)
            .ok_or("timeout")?;
        let max_retries = self
            .value(Field::Retries)
            .parse::<u8>()
            .ok()
            .filter(|v| *v <= 4)
            .ok_or("retries")?;
        let endpoint = self.endpoint().ok_or("connection")?;
        let model = self.value(Field::Model).trim();
        if endpoint.is_empty() || model.is_empty() {
            return Err("connection");
        }
        let original = self.baseline.as_ref();
        let key = if self.field_dirty(Field::Key) || original.is_none_or(|r| !r.configured) {
            Some(self.key.expose_secret(|value| SecretKey::new(value)))
        } else {
            None
        };
        let credential = if key.is_none() {
            original.and_then(|r| CredentialReference::parse(&r.credential).ok())
        } else {
            None
        };
        Ok(PresetConnectionEdit {
            resilience: Some(self.resilience.edit(selected, catalog)?),
            name: name.into(),
            key,
            connection: Some(PresetGenerationEdit {
                routing: if self.template == "openrouter" {
                    Some(self.routing.edit()?)
                } else {
                    None
                },
                transforms: Some(self.transforms.clone()),
                advanced: None,
                parameters: Some(parameters),
                protocol: t.protocol,
                send_temperature,
                send_max_output_tokens,
                stream: self.stream,
                max_retries,
                endpoint,
                model: model.into(),
                credential,
                temperature,
                max_output_tokens,
                timeout_ms,
            }),
        })
    }
    pub fn open_pipeline(&mut self) {
        if PresetsPresenter::pipeline_editable(&self.template) {
            self.retire();
            let mut dialog = PipelineDialog {
                items: self.transforms.clone(),
                selected: None,
                choice: None,
                help: None,
                choice_select: Default::default(),
                epoch: 0,
            };
            dialog.reload(0);
            self.pipeline_dialog = Some(dialog);
        }
    }
    pub fn reset_pipeline(&mut self) {
        if let Some(dialog) = &mut self.pipeline_dialog
            && let Ok(template) = PresetsPresenter::template(&self.template)
        {
            dialog.items = template.protocol.base_transforms();
            dialog.reload(0);
        }
    }
    pub fn accept_pipeline(&mut self) {
        if let Some(dialog) = self.pipeline_dialog.take() {
            self.transforms = dialog.items;
            self.retire();
        }
    }
}

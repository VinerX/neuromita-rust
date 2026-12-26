//! The model catalog dialog projects only metadata returned by the provider.
use super::{state::State, strings as tr};
use neuromita::generation::preset_probe::ProbeModel;
use rune::TextEdit;
use rune_kit::{SortDir, TableState};
mod view;
use serde_json::Value;
use std::{cmp::Ordering, collections::BTreeSet};
pub(super) use view::view;

const ROW_PREFIX: &str = "api-model-option-";
const PRICES: [&str; 4] = [
    "prompt",
    "completion",
    "input_cache_read",
    "input_cache_write",
];
const LIMITS: [&str; 6] = [
    "requests_per_minute",
    "requests_per_day",
    "tokens_per_minute",
    "tokens_per_day",
    "images_per_minute",
    "images_per_day",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Column {
    Model,
    Type,
    Context,
    Price(&'static str),
    Limit(String),
    Latency,
    Speed,
}
impl Column {
    fn key(&self) -> String {
        match self {
            Self::Model => "model".into(),
            Self::Type => "type".into(),
            Self::Context => "context".into(),
            Self::Price(k) => format!("price-{k}"),
            Self::Limit(k) => format!("limit-{k}"),
            Self::Latency => "latency".into(),
            Self::Speed => "speed".into(),
        }
    }
    fn title(&self, s: &State, currency: &str) -> String {
        match self {
            Self::Model => s.t(tr::models_id()),
            Self::Type => s.t(tr::models_type()),
            Self::Context => s.t(tr::api_context_length()),
            Self::Price(k) => format!(
                "{} {currency}/1M",
                s.t(match *k {
                    "prompt" => tr::models_input(),
                    "completion" => tr::models_output(),
                    "input_cache_read" => tr::models_cache_read(),
                    _ => tr::models_cache_write(),
                })
            ),
            Self::Limit(k) => humanize(k),
            Self::Latency => s.t(tr::models_latency()),
            Self::Speed => s.t(tr::models_speed()),
        }
    }
    fn value(&self, s: &State, m: &ProbeModel) -> String {
        match self {
            Self::Model => m.id.clone(),
            Self::Type => match m.free {
                Some(true) => s.t(tr::models_free()),
                Some(false) => s.t(tr::models_paid()),
                None => "—".into(),
            },
            Self::Context => m.context_length.map(grouped).unwrap_or_else(missing),
            Self::Price(k) => m
                .pricing
                .get(*k)
                .map(|v| format!("{}{}", currency_symbol(m.currency.as_deref()), price(*v)))
                .unwrap_or_else(missing),
            Self::Limit(k) => m.rate_limits.get(k).map(limit_text).unwrap_or_else(missing),
            Self::Latency => m.latency.map(metric).unwrap_or_else(missing),
            Self::Speed => m.tokens_per_second.map(metric).unwrap_or_else(missing),
        }
    }
    fn compare(&self, a: &ProbeModel, b: &ProbeModel, dir: SortDir) -> Ordering {
        match self {
            Self::Model => dir.apply(a.id.cmp(&b.id)),
            Self::Type => compare_some(a.free.map(|f| !f), b.free.map(|f| !f), dir, Ord::cmp),
            Self::Context => compare_some(a.context_length, b.context_length, dir, Ord::cmp),
            Self::Price(k) => compare_some(
                a.pricing
                    .get(*k)
                    .map(|p| (a.currency.as_deref().unwrap_or(""), *p)),
                b.pricing
                    .get(*k)
                    .map(|p| (b.currency.as_deref().unwrap_or(""), *p)),
                dir,
                |(ca, a), (cb, b)| ca.cmp(cb).then_with(|| a.total_cmp(b)),
            ),
            Self::Limit(k) => {
                compare_some(a.rate_limits.get(k), b.rate_limits.get(k), dir, |a, b| {
                    compare_limits(a, b)
                })
            }
            Self::Latency => compare_some(a.latency, b.latency, dir, f64::total_cmp),
            Self::Speed => compare_some(
                a.tokens_per_second,
                b.tokens_per_second,
                dir,
                f64::total_cmp,
            ),
        }
    }
}
fn compare_some<T>(
    a: Option<T>,
    b: Option<T>,
    dir: SortDir,
    cmp: impl FnOnce(&T, &T) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => dir.apply(cmp(&a, &b)),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        _ => Ordering::Equal,
    }
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .or_else(|| v.as_bool().map(|b| if b { 1.0 } else { 0.0 }))
        .filter(|n| n.is_finite())
}
fn compare_limits(a: &Value, b: &Value) -> Ordering {
    match (number(a), number(b)) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        _ => limit_text(a).cmp(&limit_text(b)),
    }
}
fn missing() -> String {
    "—".into()
}
fn grouped(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}
fn trimmed(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        s
    }
}
fn metric(n: f64) -> String {
    trimmed(if n >= 100.0 {
        format!("{n:.0}")
    } else if n >= 10.0 {
        format!("{n:.1}")
    } else {
        format!("{n:.2}")
    })
}
fn price(n: f64) -> String {
    let n = n * 1_000_000.0;
    trimmed(if n >= 100.0 {
        format!("{n:.2}")
    } else if n >= 1.0 {
        format!("{n:.3}")
    } else if n >= 0.01 {
        format!("{n:.4}")
    } else {
        format!("{n:.6}")
    })
}
fn currency_symbol(currency: Option<&str>) -> String {
    match currency {
        Some("RUB") => "₽".into(),
        Some("USD") => "$".into(),
        Some("EUR") => "€".into(),
        Some(other) => format!("{other} "),
        None => String::new(),
    }
}
fn limit_text(v: &Value) -> String {
    if let Some(n) = v.as_u64() {
        grouped(n)
    } else if let Some(n) = v.as_f64() {
        metric(n)
    } else if let Some(b) = v.as_bool() {
        if b { "yes" } else { "no" }.into()
    } else {
        v.as_str().unwrap_or("—").into()
    }
}
fn humanize(k: &str) -> String {
    k.split(['_', '-'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            if p.len() <= 3 {
                p.to_uppercase()
            } else {
                let mut chars = p.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) struct ModelsUi {
    pub table: TableState,
    pub search: TextEdit,
    pub include_paid: bool,
    mixed: bool,
    indices: Vec<usize>,
    columns: Vec<Column>,
    currency: String,
    epoch: u64,
    selection: Option<String>,
    selection_epoch: u64,
}
impl Default for ModelsUi {
    fn default() -> Self {
        Self {
            table: TableState::new().key("api-models-list"),
            search: TextEdit::new(""),
            include_paid: false,
            mixed: false,
            indices: Vec::new(),
            columns: Vec::new(),
            currency: String::new(),
            epoch: 0,
            selection: None,
            selection_epoch: 0,
        }
    }
}
impl ModelsUi {
    pub(super) fn epoch(&self) -> u64 {
        self.epoch
    }
    fn selection_epoch(&self) -> u64 {
        self.selection_epoch
    }
    fn selection_at(&self, epoch: u64) -> bool {
        self.selection_epoch == epoch
    }
    fn set_selection(&mut self, selection: Option<String>) {
        if self.selection != selection {
            self.selection_epoch = self
                .selection_epoch
                .checked_add(1)
                .expect("probe selection epoch exhausted");
            self.selection = selection;
        }
    }
    pub fn rebuild(&mut self, models: &[ProbeModel]) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("probe table epoch exhausted");
        self.mixed = models.iter().any(|m| m.free == Some(true))
            && models.iter().any(|m| m.free == Some(false));
        let query = self.search.text.trim().to_lowercase();
        let hide = self.mixed && !self.include_paid;
        self.indices = models
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                (!hide || m.free != Some(false))
                    && (query.is_empty()
                        || format!(
                            "{} {} {}",
                            m.id,
                            m.name,
                            m.canonical_slug.as_deref().unwrap_or_default()
                        )
                        .to_lowercase()
                        .contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        let visible = || self.indices.iter().map(|&i| &models[i]);
        let mut columns = vec![Column::Model];
        if self.mixed {
            columns.push(Column::Type);
        }
        if visible().any(|m| m.context_length.is_some()) {
            columns.push(Column::Context);
        }
        let mut limit_keys = BTreeSet::new();
        if self.include_paid {
            for m in visible() {
                limit_keys.extend(m.rate_limits.keys().cloned());
            }
        }
        if !limit_keys.is_empty() {
            let mut keys = Vec::new();
            for k in LIMITS {
                if limit_keys.remove(k) {
                    keys.push(k.to_owned());
                }
            }
            keys.extend(limit_keys);
            columns.extend(keys.into_iter().take(4).map(Column::Limit));
        } else {
            for k in PRICES {
                if visible().any(|m| m.pricing.contains_key(k)) {
                    columns.push(Column::Price(k));
                }
            }
        }
        if visible().any(|m| m.latency.is_some()) {
            columns.push(Column::Latency);
        }
        if visible().any(|m| m.tokens_per_second.is_some()) {
            columns.push(Column::Speed);
        }
        let currencies: BTreeSet<_> = visible()
            .filter(|m| !m.pricing.is_empty())
            .map(|m| currency_symbol(m.currency.as_deref()))
            .collect();
        self.currency = if currencies.len() == 1 {
            currencies.into_iter().next().unwrap()
        } else {
            String::new()
        };
        self.columns = columns;
        self.table = TableState::new().key("api-models-list");
        self.table.set_sort("model", SortDir::Ascending);
        self.sort(models, "model", SortDir::Ascending);
        self.set_selection(self.indices.first().map(|&i| models[i].id.clone()));
        if let Some(id) = &self.selection {
            self.table.select(row_key(id));
        }
    }
    pub fn sort(&mut self, models: &[ProbeModel], key: &str, dir: SortDir) {
        if let Some(col) = self.columns.iter().find(|c| c.key() == key) {
            self.indices.sort_by(|&a, &b| {
                col.compare(&models[a], &models[b], dir)
                    .then_with(|| models[a].id.cmp(&models[b].id))
            });
        }
    }
    fn model<'a>(&self, models: &'a [ProbeModel], index: usize) -> Option<&'a ProbeModel> {
        models.get(*self.indices.get(index)?)
    }
    pub(super) fn select_row(&mut self, models: &[ProbeModel], row: &str) -> bool {
        let Some(id) = row.strip_prefix(ROW_PREFIX) else {
            return false;
        };
        if !self.indices.iter().any(|&i| models[i].id == id) {
            return false;
        }
        self.set_selection(Some(id.to_owned()));
        true
    }
    pub fn selected<'a>(&self, models: &'a [ProbeModel]) -> Option<&'a str> {
        let key = self.selection.as_deref()?;
        self.indices
            .iter()
            .map(|&i| &models[i])
            .find(|m| m.id == key)
            .map(|m| m.id.as_str())
    }
    fn copy(&self, s: &State, models: &[ProbeModel]) -> String {
        let mut lines = vec![
            self.columns
                .iter()
                .map(|c| c.title(s, &self.currency))
                .collect::<Vec<_>>()
                .join("\t"),
        ];
        for &i in &self.indices {
            lines.push(
                self.columns
                    .iter()
                    .map(|c| c.value(s, &models[i]))
                    .collect::<Vec<_>>()
                    .join("\t"),
            );
        }
        lines.join("\n")
    }
}
fn row_key(id: &str) -> String {
    format!("{ROW_PREFIX}{id}")
}
#[derive(Clone, Copy)]
struct ProbeBinding {
    navigation: u64,
    probe: u64,
    table: u64,
    selection: u64,
}
impl ProbeBinding {
    fn native_table_key(self) -> String {
        format!(
            "api-models-publication-{}-{}-{}",
            self.navigation, self.probe, self.table
        )
    }
}
struct ProbeRead<'a> {
    result: &'a Result<Vec<ProbeModel>, String>,
    ui: &'a ModelsUi,
    binding: ProbeBinding,
}
impl<'a> ProbeRead<'a> {
    fn models(&self) -> &'a [ProbeModel] {
        self.result.as_ref().map(Vec::as_slice).unwrap_or_default()
    }
    fn model(&self, index: usize) -> Option<&'a ProbeModel> {
        self.ui.model(self.models(), index)
    }
    fn count(&self) -> usize {
        self.ui.indices.len()
    }
    fn selected(&self) -> Option<&'a str> {
        self.ui.selected(self.models())
    }
}
enum ProbeIntent<'a> {
    Close,
    Refresh,
    TogglePaid(bool),
    Sort(&'a str, SortDir),
    Select(&'a str),
    Open(&'a str),
    Use,
}
impl State {
    fn api_probe_read(&self) -> Option<ProbeRead<'_>> {
        let ui = &self.api_ui.models_ui;
        Some(ProbeRead {
            result: self.api_ui.probe_result()?,
            ui,
            binding: ProbeBinding {
                navigation: self.navigation_epoch(),
                probe: self.api_ui.probe_epoch(),
                table: ui.epoch(),
                selection: ui.selection_epoch(),
            },
        })
    }
    fn api_probe_read_at(&self, b: ProbeBinding) -> Option<ProbeRead<'_>> {
        if !self.api_probe_table_scope(b.navigation, b.probe, b.table) {
            return None;
        }
        self.api_probe_read()
    }
    fn api_probe_search_at(&mut self, b: ProbeBinding) -> Option<&mut TextEdit> {
        self.api_probe_scope(b.navigation, b.probe)
            .then_some(&mut self.api_ui.models_ui.search)
    }
    fn api_probe_intent(&mut self, b: ProbeBinding, intent: ProbeIntent<'_>) {
        if !self.api_probe_scope(b.navigation, b.probe) {
            return;
        }
        match intent {
            ProbeIntent::Close => self.api_ui.close_probe(),
            ProbeIntent::Refresh => self.api_ui.refresh_model_table(),
            intent => {
                if !self.api_probe_table_scope(b.navigation, b.probe, b.table) {
                    return;
                }
                match intent {
                    ProbeIntent::TogglePaid(observed) => {
                        if self.api_ui.models_ui.mixed
                            && self.api_ui.models_ui.include_paid == observed
                        {
                            self.api_ui.models_ui.include_paid = !observed;
                            self.api_ui.refresh_model_table();
                        }
                    }
                    ProbeIntent::Sort(key, direction) => {
                        self.api_ui.sort_model_table(key, direction)
                    }
                    ProbeIntent::Select(row) => {
                        self.api_ui.select_probe_model(row);
                    }
                    ProbeIntent::Open(row) => {
                        if self.api_ui.select_probe_model(row) {
                            self.api_ui.choose_checked_model();
                        }
                    }
                    ProbeIntent::Use => {
                        if self.api_ui.models_ui.selection_at(b.selection) {
                            self.api_ui.choose_checked_model();
                        }
                    }
                    _ => unreachable!("handled probe session action"),
                }
            }
        }
    }
    fn api_probe_copy_at(&self, b: ProbeBinding) -> Option<String> {
        let read = self.api_probe_read_at(b)?;
        (read.count() > 0).then(|| read.ui.copy(self, read.models()))
    }
    // Publication keys retire ordinary gestures; retired cleanup still reaches Rune's unconditional state lenses.
    fn api_probe_native_table(&self) -> &TableState {
        &self.api_ui.models_ui.table
    }
    fn api_probe_native_table_mut(&mut self) -> &mut TableState {
        &mut self.api_ui.models_ui.table
    }
}

pub(super) fn preview_models() -> Vec<ProbeModel> {
    [
        (
            "example/compact:free",
            Some(true),
            8192,
            0.0,
            0.0,
            120,
            21.0,
        ),
        ("example/medium", Some(false), 32768, 0.25, 0.7, 60, 55.0),
        ("example/large", Some(false), 131072, 2.4, 8.0, 15, 12.0),
        ("example/unknown", None, 16384, 0.0, 0.0, 0, 0.0),
    ]
    .into_iter()
    .map(|(id, free, context, input, output, rpm, speed)| {
        let mut m = ProbeModel {
            id: id.into(),
            name: id.into(),
            free,
            context_length: Some(context),
            canonical_slug: Some(id.replace("example/", "")),
            ..Default::default()
        };
        if free.is_some() {
            m.currency = Some("USD".into());
            m.pricing = std::collections::BTreeMap::from([
                ("prompt".into(), input / 1_000_000.0),
                ("completion".into(), output / 1_000_000.0),
            ]);
            m.rate_limits
                .insert("requests_per_minute".into(), Value::from(rpm));
            m.tokens_per_second = Some(speed);
        }
        m
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_publication_retires_aba_choice() {
        let models = preview_models();
        let mut ui = ModelsUi::default();
        ui.rebuild(&models);
        let first = ui.selection_epoch();
        assert!(ui.select_row(&models, &row_key(&models[0].id)));
        assert!(ui.selection_at(first));
        assert!(ui.select_row(&models, &row_key(&models[3].id)));
        assert!(!ui.selection_at(first));
        assert!(ui.select_row(&models, &row_key(&models[0].id)));
        assert!(!ui.selection_at(first));
        assert_eq!(ui.selected(&models), Some(models[0].id.as_str()));
    }
    #[test]
    fn dynamic_columns_filter_sort_and_copy_order() {
        let models = preview_models();
        let mut ui = ModelsUi::default();
        ui.rebuild(&models);
        assert_eq!(ui.indices, [0, 3]);
        let admitted = ui.selected(&models).unwrap().to_owned();
        ui.table.select(row_key(&models[3].id));
        assert_eq!(ui.selected(&models), Some(admitted.as_str()));
        assert!(!ui.select_row(&models, &row_key(&models[1].id)));
        assert!(ui.select_row(&models, &row_key(&models[3].id)));
        assert_eq!(ui.selected(&models), Some(models[3].id.as_str()));
        assert!(ui.columns.contains(&Column::Price("prompt")));
        assert!(!ui.columns.iter().any(|c| matches!(c, Column::Limit(_))));
        ui.include_paid = true;
        ui.rebuild(&models);
        assert!(
            ui.columns
                .contains(&Column::Limit("requests_per_minute".into()))
        );
        assert!(!ui.columns.contains(&Column::Price("prompt")));
        ui.sort(&models, "context", SortDir::Descending);
        assert_eq!(ui.indices, [2, 1, 3, 0]);
        ui.sort(&models, "limit-requests_per_minute", SortDir::Descending);
        assert_eq!(ui.indices, [0, 1, 2, 3]);
        ui.search.replace_text("medium");
        ui.rebuild(&models);
        assert_eq!(ui.indices, [1]);
        assert_eq!(ui.selected(&models), Some("example/medium"));
        ui.search.replace_text("missing");
        ui.rebuild(&models);
        assert!(ui.selected(&models).is_none());
        assert_eq!(metric(100.0), "100");
        assert_eq!(price(0.0), "0");
        assert_eq!(grouped(1_000_000), "1 000 000");
    }
}

//! Inspector surface and Rune adapters. Data/receipts belong to InspectorData.
use super::{
    components::scoped_combobox::{ScopedComboboxState, View as ScopedCombo},
    features::inspector::{Effect, InspectorData, InspectorEpoch, Intent, PAGE, Pending, Receipt},
    image_policy::{physical_side, static_limits},
    settings_kit as sk,
    state::State,
    theme::*,
};
use crate::desktop_common::contracts::{Command, InspectorAction, InspectorOutcome};
use neuromita::localization::i18n;
use neuromita::timeline::domain::inspection::{EventCatalog, EventTarget};
use neuromita::{
    character::{CharacterId, character_definition},
    presentation::character_inspector::InspectorKind,
    settings::SettingsArea,
};
use rune::{
    AppHandle, El, FileDialogOptions, Image, ImageCache, ScrollSpec, SurfaceFit, col, el, row,
};
use rune_kit::{ComboboxOption, Dialog};
use std::sync::Arc;
use uuid::Uuid;
const PREVIEW_PT: f32 = 160.0;
const PREVIEW_HEIGHT: f32 = 120.0;
const PREVIEW_CAP: u32 = 512;
#[derive(Clone, Copy, PartialEq, Eq)]
struct InspectorScope {
    navigation: u64,
    epoch: InspectorEpoch,
}
pub(super) struct InspectorUi {
    data: InspectorData,
    event_combo: ScopedComboboxState,
    event_target: Option<EventTarget>,
    filter_combo: ScopedComboboxState,
    operator_combo: ScopedComboboxState,
    search_combo: ScopedComboboxState,
    extended: bool,
    wrap: bool,
    image: Option<Image>,
    cache: ImageCache,
    preview_side: u32,
    decoded_side: Option<u32>,
    ready_observed: bool,
}
impl InspectorUi {
    pub(super) fn new(
        character: CharacterId,
        kind: InspectorKind,
        handle: Option<AppHandle<State>>,
    ) -> Self {
        let waker: rune::Waker = Arc::new(move || {
            if let Some(handle) = &handle {
                handle.wake();
            }
        });
        Self {
            data: InspectorData::new(character, kind),
            event_combo: Default::default(),
            event_target: None,
            filter_combo: Default::default(),
            operator_combo: Default::default(),
            search_combo: Default::default(),
            extended: false,
            wrap: false,
            image: None,
            cache: ImageCache::new(waker),
            preview_side: physical_side(PREVIEW_PT, 1.0, PREVIEW_CAP),
            decoded_side: None,
            ready_observed: false,
        }
    }
    pub(super) fn kind(&self) -> InspectorKind {
        self.data.kind()
    }
    fn scope(&self, navigation: u64) -> InspectorScope {
        InspectorScope {
            navigation,
            epoch: self.data.epoch(),
        }
    }
    fn clear_preview(&mut self) {
        self.image = None;
        self.decoded_side = None;
        self.ready_observed = false;
    }
    fn retire_controls(&mut self) {
        self.event_combo.retire();
        self.filter_combo.retire();
        self.operator_combo.retire();
        self.search_combo.retire();
    }
    pub(super) fn select_kind(&mut self, kind: InspectorKind) {
        if self.data.select_kind(kind) {
            self.retire_controls();
            self.clear_preview();
        }
    }
    pub(super) fn epoch(&self) -> InspectorEpoch {
        self.data.epoch()
    }
    pub fn ready(&self) -> bool {
        self.data.ready()
    }
    #[cfg(test)]
    pub fn snapshot(
        &self,
    ) -> Option<&neuromita::presentation::character_inspector::InspectorSnapshot> {
        self.data.snapshot()
    }
    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.data.error()
    }
    pub fn poll_preview_ready(&mut self) -> bool {
        let ready = self.image.as_ref().is_some_and(Image::is_ready);
        let before = std::mem::replace(&mut self.ready_observed, ready);
        ready && !before
    }
    #[cfg(test)]
    pub fn preview_ready(&self) -> bool {
        self.image.as_ref().is_some_and(|image| image.is_ready())
    }
    #[cfg(test)]
    pub fn preview_size(&self) -> Option<[u32; 2]> {
        self.image.as_ref().and_then(Image::size)
    }
    #[cfg(test)]
    pub fn match_count(&self) -> usize {
        self.data.indices().len()
    }
}
impl State {
    fn inspector_scope_current(&self, scope: InspectorScope) -> bool {
        self.characters_live()
            && self.mount().settings()
                == Some(super::settings_state::Tab::Section(
                    SettingsArea::Characters,
                ))
            && self.characters_ui.data.inspector().is_some_and(|i| {
                i.scope(self.navigation_epoch()) == scope
                    && i.data.character() == self.characters_ui.profile().selected()
            })
    }
    fn inspector_at(&mut self, scope: InspectorScope) -> Option<&mut InspectorUi> {
        if !self.inspector_scope_current(scope) {
            return None;
        }
        self.characters_ui.data.inspector_mut()
    }
    fn inspector_close_at(&mut self, scope: InspectorScope) {
        if self.inspector_scope_current(scope) {
            self.characters_ui.data = Default::default();
        }
    }
    fn character_inspector_read(&self) -> Option<&InspectorUi> {
        self.characters_ui.data.inspector()
    }
    pub(super) fn inspector_initial_read(&mut self) {
        self.inspector_request(Intent::Read, false);
    }
    fn inspector_request(&mut self, intent: Intent, preserve_notice: bool) {
        if !self.characters_live() {
            return;
        }
        let Some(i) =
            self.characters_ui.data.inspector().filter(|i| {
                i.ready() && i.data.character() == self.characters_ui.profile().selected()
            })
        else {
            return;
        };
        let character = i.data.character();
        let (action, kind) = match intent {
            Intent::Caption(fence, image, value) => (
                InspectorAction::Caption(fence, image, value),
                Pending::Caption,
            ),
            Intent::Read if i.kind() == InspectorKind::Events => {
                (InspectorAction::Events(i.event_target), Pending::Read)
            }
            Intent::Read => (InspectorAction::Read, Pending::Read),
            Intent::Image(fence, image) => (InspectorAction::Image(fence, image), Pending::Image),
            Intent::Export(path, bytes) => (InspectorAction::Export(path, bytes), Pending::Export),
        };
        let ticket = Uuid::new_v4();
        let sent = self.dispatch(Command::CharacterInspector(ticket, character, action));
        let result = if sent {
            Ok(())
        } else {
            Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Inspector dispatch failed".into()))
        };
        if let Some(i) = self.characters_ui.data.inspector_mut() {
            i.data.record_request(ticket, kind, result, preserve_notice);
        }
    }
    fn inspector_refresh(&mut self, scope: InspectorScope) {
        let Some(i) = self.inspector_at(scope) else {
            return;
        };
        if i.ready() && i.data.error().is_some() && i.data.snapshot().is_none() {
            i.event_target = None;
        }
        if !i.data.refresh() {
            return;
        }
        i.retire_controls();
        i.clear_preview();
        self.inspector_request(Intent::Read, false);
    }
    pub(super) fn inspector_result(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        result: Result<InspectorOutcome, String>,
    ) -> bool {
        if self.characters_ui.profile().selected() != character {
            return false;
        }
        let Some(i) = self.characters_ui.data.inspector_mut() else {
            return false;
        };
        let result = result.map(|outcome| match outcome {
            InspectorOutcome::CaptionSaved => Receipt::CaptionSaved,
            InspectorOutcome::Snapshot(snapshot) => Receipt::Snapshot(snapshot),
            InspectorOutcome::Image(bytes) => Receipt::Image(bytes),
            InspectorOutcome::Exported(publication) => Receipt::Exported(publication),
        });
        match i.data.receipt(ticket, character, result) {
            Effect::Reload => {
                i.clear_preview();
                i.retire_controls();
                self.inspector_request(Intent::Read, false);
            }
            Effect::Ignored => return false,
            Effect::ResetPreview => i.clear_preview(),
            Effect::Image(bytes) => {
                i.image = Some(i.cache.load_scaled_with_limits(
                    bytes,
                    i.preview_side as f32,
                    1.0,
                    static_limits(PREVIEW_CAP, 16 * 1024 * 1024),
                ));
                i.decoded_side = Some(i.preview_side);
                i.ready_observed = i.image.as_ref().is_some_and(Image::is_ready);
            }
            Effect::Exported => {
                self.inspector_rescale();
            }
            Effect::Changed => {}
        }
        true
    }
    fn inspector_select(&mut self, scope: InspectorScope, index: usize) {
        let Some(i) = self.inspector_at(scope) else {
            return;
        };
        if !i.data.select_row(index) {
            return;
        }
        i.clear_preview();
        if let Some(intent) = i.data.image_intent() {
            self.inspector_request(intent, false);
        }
    }
    fn inspector_preview_scale(&mut self, scope: InspectorScope, scale: f32) -> bool {
        let Some(i) = self
            .inspector_at(scope)
            .filter(|i| i.kind() == InspectorKind::Images)
        else {
            return false;
        };
        let side = physical_side(PREVIEW_PT, scale, PREVIEW_CAP);
        if i.preview_side == side {
            return false;
        }
        i.preview_side = side;
        self.inspector_rescale()
    }
    fn inspector_rescale(&mut self) -> bool {
        let Some(i) =
            self.characters_ui.data.inspector().filter(|i| {
                i.ready() && i.image.is_some() && i.decoded_side != Some(i.preview_side)
            })
        else {
            return false;
        };
        let Some(intent) = i.data.image_intent() else {
            return false;
        };
        self.inspector_request(intent, true);
        true
    }
    fn inspector_export(&mut self, scope: InspectorScope, tx: &mut rune::Tx) {
        let Some(i) = self.inspector_at(scope) else {
            return;
        };
        let kind = i.data.kind();
        let character = i.data.character();
        let Some(ticket) = i.data.begin_export() else {
            return;
        };
        let scope = InspectorScope {
            navigation: scope.navigation,
            epoch: i.data.epoch(),
        };
        tx.save_file(
            FileDialogOptions {
                title: self.t(i18n(
                    "rune.character-data.export-filtered-rows",
                    "Экспорт отфильтрованных строк",
                )),
                file_name: Some(format!("{}-{}.json", character.as_str(), kind.key())),
                ..Default::default()
            }
            .filter("JSON", &["json"]),
            move |s: &mut State, result, tx| {
                let Some(i) = s.inspector_at(scope) else {
                    tx.live_only();
                    return;
                };
                if let Some(intent) = i
                    .data
                    .finish_export(ticket, result.map_err(|e| e.to_string()))
                {
                    s.inspector_request(intent, false);
                }
            },
        );
    }
}
pub(super) fn entry(s: &State) -> El {
    let epoch = s.character_data_entry_epoch();
    let title = s.t(i18n(
        "rune.character-data.character-data-viewer",
        "Просмотр данных персонажа",
    ));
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
                .child(sk::hint(s.t(i18n(
                    "rune.character-data.variables-images-and-embedding-cache",
                    "Переменные, изображения и метаданные embedding-кеша.",
                )))),
        )
        .child(
            sk::button_enabled(
                "characters-data-open",
                title,
                Some('\u{f1c0}'),
                false,
                s.characters_live(),
                |visual| visual.w(180.0).h(34.0),
            )
            .on_press(move |s: &mut State| {
                if s.character_data_entry_current(epoch) {
                    s.open_inspector(InspectorKind::Variables);
                }
            })
            .build(),
        )
}
fn headers(s: &State, kind: InspectorKind) -> [String; 4] {
    match kind {
        InspectorKind::Events => [
            "№".into(),
            s.t(i18n("rune.inspector.event-kind", "Событие")),
            s.t(i18n("rune.inspector.event-learned", "Узнала на шаге")),
            s.t(i18n(
                "rune.inspector.event-request",
                "Запрос для диагностики",
            )),
        ],
        InspectorKind::Variables => [
            s.t(i18n("rune.character-data.name", "Имя")),
            s.t(i18n("rune.character-data.type", "Тип")),
            s.t(i18n("rune.character-data.value", "Значение")),
            s.t(i18n("rune.character-data.json-size", "Размер JSON")),
        ],
        InspectorKind::Images => [
            s.t(i18n("rune.character-data.time", "Время")),
            s.t(i18n("rune.character-data.speaker", "Автор")),
            s.t(i18n("rune.character-data.attachment", "Файл")),
            s.t(i18n("rune.character-data.digest-part", "Хеш · часть")),
        ],
        InspectorKind::Embeddings => [
            s.t(i18n("rune.character-data.backend", "Бэкенд")),
            s.t(i18n("rune.character-data.model", "Модель")),
            s.t(i18n("rune.character-data.entries", "Записей")),
            s.t(i18n(
                "rune.character-data.protocol-dimensions",
                "Протокол · размерность",
            )),
        ],
    }
}
fn update(s: &mut State, scope: InspectorScope, f: impl FnOnce(&mut InspectorUi)) {
    if let Some(i) = s.inspector_at(scope).filter(|i| i.ready()) {
        f(i);
    }
}
fn check(
    key: &str,
    title: String,
    checked: bool,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let visual = row()
        .key(key)
        .items_center()
        .gap(6.0)
        .child(
            el().size(17.0, 17.0)
                .center()
                .radius(4.0)
                .border(
                    1.0,
                    c(if checked {
                        ACCENT_HOVER
                    } else {
                        SETTINGS_FIELD
                    }),
                )
                .fill(c(if checked { ACCENT } else { SETTINGS_FIELD }))
                .children(checked.then(|| sk::glyph('\u{f00c}', 10.0, TEXT))),
        )
        .child(label(title.clone(), 11.0, 450.0, TEXT).wrap());
    rune_kit::headless::Checkbox::new(checked, visual)
        .label(title)
        .disabled(!enabled)
        .on_toggle(action)
        .build()
}
#[derive(Clone, Copy)]
enum Combo {
    Filter,
    Operator,
    Search,
}
impl Combo {
    fn key(self) -> &'static str {
        match self {
            Self::Filter => "inspector-filter-column",
            Self::Operator => "inspector-filter-operator",
            Self::Search => "inspector-search-column",
        }
    }
    fn get(self, i: &InspectorUi) -> &ScopedComboboxState {
        match self {
            Self::Filter => &i.filter_combo,
            Self::Operator => &i.operator_combo,
            Self::Search => &i.search_combo,
        }
    }
    fn get_mut(self, i: &mut InspectorUi) -> &mut ScopedComboboxState {
        match self {
            Self::Filter => &mut i.filter_combo,
            Self::Operator => &mut i.operator_combo,
            Self::Search => &mut i.search_combo,
        }
    }
    fn current(self, i: &InspectorUi) -> String {
        match self {
            Self::Filter => i.data.filter_column().to_string(),
            Self::Operator => {
                if i.data.filter_exact() {
                    "exact".into()
                } else {
                    "contains".into()
                }
            }
            Self::Search => i
                .data
                .query()
                .column
                .map(|v| v.to_string())
                .unwrap_or_else(|| "all".into()),
        }
    }
    fn choose(self, i: &mut InspectorUi, id: &str) {
        match self {
            Self::Filter => {
                if let Ok(v) = id.parse::<usize>() {
                    i.data.set_filter_column(v);
                }
            }
            Self::Operator => i.data.set_filter_exact(id == "exact"),
            Self::Search => {
                i.data.set_search_column(id.parse::<usize>().ok());
                i.clear_preview();
            }
        }
    }
}
fn event_source_picker(
    s: &State,
    i: &InspectorUi,
    catalog: &EventCatalog,
    enabled: bool,
    layer: &mut Vec<El>,
) -> El {
    let scope = i.scope(s.navigation_epoch());
    let mut options = Vec::new();
    let mut current = String::new();
    let mut shown = String::new();
    for (n, source) in catalog.sources.iter().enumerate() {
        let target = source.target;
        let mode = if source.hardcore {
            "Hardcore".to_owned()
        } else {
            s.t(i18n("rune.inspector.sandbox", "Песочница"))
        };
        let actor = if target.owner.is_primary() {
            s.t(i18n("rune.inspector.primary", "Основной"))
        } else {
            s.t(i18n("rune.inspector.instance", "Экземпляр"))
        };
        let active = if target.branch == catalog.active_branch {
            "● "
        } else {
            ""
        };
        let branch = s.t(i18n("rune.inspector.branch", "Ветка"));
        let title = format!(
            "{active}{mode} {:.8} · {branch} {:.8} · {actor} {:.8} · № {}",
            target.owner.session().0.to_string(),
            target.branch.0.to_string(),
            target.owner.actor().0.to_string(),
            source.through
        );
        if target == catalog.selected.target {
            current = n.to_string();
            shown = title.clone();
        }
        options.push(ComboboxOption::new(n.to_string(), title));
    }
    let picker = ScopedCombo {
        key: "inspector-source",
        title: shown.clone(),
        search: s.t(i18n(
            "rune.inspector.search-source",
            "Поиск по сессии, ветке или экземпляру",
        )),
        empty: s.t(i18n("rune.inspector.empty-source", "Нет совпадений")),
        current: Some(current),
        options,
        trigger: sk::field_trigger(s, "inspector-source-value", shown, None).w_full(),
        width: 550.0,
        max_height: 220.0,
        disabled: !enabled,
        render_option: None,
    }
    .build(
        &i.event_combo,
        move |s: &mut State| Some(&mut s.inspector_at(scope).filter(|i| i.ready())?.event_combo),
        move |s: &mut State, id, _| {
            let Some(i) = s.inspector_at(scope).filter(|i| i.ready()) else {
                return;
            };
            let Some(catalog) = i
                .data
                .snapshot()
                .and_then(|snap| snap.event_catalog.as_ref())
            else {
                return;
            };
            let Some(source) = id
                .parse::<usize>()
                .ok()
                .and_then(|n| catalog.sources.get(n))
            else {
                return;
            };
            if source.target == catalog.selected.target {
                return;
            }
            i.event_target = Some(source.target);
            s.inspector_refresh(scope);
        },
        &sk::form_kit(),
        layer,
    );
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(picker.grow(1.0).min_w(0.0))
        .child(
            sk::hint(s.t(i18n(
                "rune.inspector.event-info",
                "● Активная ветка · только чтение",
            )))
            .key("inspector-event-info"),
        )
}

fn combo(s: &State, i: &InspectorUi, kind: Combo, enabled: bool, layer: &mut Vec<El>) -> El {
    let mut options = Vec::new();
    if matches!(kind, Combo::Operator) {
        options.push(ComboboxOption::new(
            "contains",
            s.t(i18n("rune.character-data.contains", "Содержит")),
        ));
        options.push(ComboboxOption::new(
            "exact",
            s.t(i18n("rune.character-data.equals", "Равно")),
        ));
    } else {
        if matches!(kind, Combo::Search) {
            options.push(ComboboxOption::new(
                "all",
                s.t(i18n("rune.character-data.all-columns", "Все колонки")),
            ));
        }
        for (n, title) in headers(s, i.data.kind()).into_iter().enumerate() {
            options.push(ComboboxOption::new(n.to_string(), title));
        }
    }
    let scope = i.scope(s.navigation_epoch());
    let current = kind.current(i);
    let shown = options
        .iter()
        .find(|o| o.id == current)
        .map(|o| o.label.clone())
        .unwrap_or_default();
    ScopedCombo {
        key: kind.key(),
        title: shown.clone(),
        search: s.t(i18n("rune.character-data.search-placeholder", "Поиск…")),
        empty: s.t(i18n("rune.character-data.no-matches", "Нет совпадений")),
        current: Some(current),
        options,
        trigger: sk::field_trigger(s, &format!("{}-value", kind.key()), shown, None).w_full(),
        width: 180.0,
        max_height: 240.0,
        disabled: !enabled,
        render_option: None,
    }
    .build(
        kind.get(i),
        move |s: &mut State| Some(kind.get_mut(s.inspector_at(scope).filter(|i| i.ready())?)),
        move |s: &mut State, id, _| update(s, scope, |i| kind.choose(i, id)),
        &sk::form_kit(),
        layer,
    )
}

fn toolbar(s: &State, i: &InspectorUi, enabled: bool, layer: &mut Vec<El>) -> El {
    let scope = i.scope(s.navigation_epoch());
    let filter_revision = i.data.filter_text().content_revision();
    let filter = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(label(
            s.t(i18n("rune.character-data.column", "Колонка:")),
            11.0,
            500.0,
            MUTED,
        ))
        .child(combo(s, i, Combo::Filter, enabled, layer).w(148.0))
        .child(label(
            s.t(i18n("rune.character-data.operator", "Оператор:")),
            11.0,
            500.0,
            MUTED,
        ))
        .child(combo(s, i, Combo::Operator, enabled, layer).w(122.0))
        .child(col().grow(1.0).min_w(0.0).child(sk::line_edit_opt(
            i.data.filter_text(),
            "inspector-filter-value",
            "Value",
            s.t(i18n("rune.character-data.value-placeholder", "Значение…")),
            enabled,
            move |s: &mut State| s.inspector_at(scope)?.data.filter_text_mut(),
        )))
        .child(
            sk::button_enabled(
                "inspector-filter-apply",
                s.t(i18n("rune.character-data.apply-filter", "Применить")),
                None,
                false,
                enabled,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                update(s, scope, |i| {
                    if i.data.apply_filter(filter_revision) {
                        i.clear_preview();
                    }
                })
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "inspector-filter-clear",
                s.t(i18n("rune.character-data.clear", "Сброс")),
                None,
                false,
                enabled && i.data.query().filter.is_some(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                update(s, scope, |i| {
                    if i.data.clear_filter(filter_revision) {
                        i.clear_preview();
                    }
                })
            })
            .build(),
        )
        .child(label(
            if i.data.query().filter.is_some() {
                "ON"
            } else {
                "OFF"
            },
            11.0,
            600.0,
            if i.data.query().filter.is_some() {
                SUCCESS
            } else {
                MUTED
            },
        ));
    let search = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(label(
            s.t(i18n("rune.character-data.search", "Поиск:")),
            11.0,
            500.0,
            MUTED,
        ))
        .child(col().grow(1.0).min_w(0.0).child(sk::line_edit_opt_changed(
            i.data.search(),
            "inspector-search",
            "Search",
            s.t(i18n(
                "rune.character-data.search-rows-placeholder",
                "Поиск по строкам…",
            )),
            enabled,
            move |s: &mut State| s.inspector_at(scope)?.data.search_mut(),
            move |s: &mut State, _| {
                update(s, scope, |i| {
                    if i.data.search_changed() {
                        i.clear_preview();
                    }
                })
            },
        )))
        .child(label(
            s.t(i18n("rune.character-data.in", "В:")),
            11.0,
            500.0,
            MUTED,
        ))
        .child(combo(s, i, Combo::Search, enabled, layer).w(148.0))
        .child(check(
            "inspector-case",
            s.t(i18n(
                "rune.character-data.case-sensitive",
                "С учётом регистра",
            )),
            i.data.query().case_sensitive,
            enabled,
            move |s| {
                update(s, scope, |i| {
                    i.data.toggle_case();
                    i.clear_preview();
                })
            },
        ))
        .child(
            sk::button_enabled(
                "inspector-search-clear",
                s.t(i18n("rune.character-data.clear-search", "Очистить поиск")),
                None,
                false,
                enabled,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                update(s, scope, |i| {
                    i.data.clear_search();
                    i.clear_preview();
                })
            })
            .build(),
        );
    col().w_full().gap(5.0).child(filter).child(search)
}

fn cell(e: El, n: usize, kind: InspectorKind) -> El {
    if kind == InspectorKind::Events {
        return match n {
            0 => e.w(78.0).min_w(0.0).shrink(),
            1 => e.w(190.0).min_w(0.0).shrink(),
            2 => e.w(138.0).min_w(0.0).shrink(),
            _ => e.grow(1.0).min_w(0.0),
        };
    }
    match n {
        0 => e
            .w(if kind == InspectorKind::Images {
                184.0
            } else {
                160.0
            })
            .min_w(0.0)
            .shrink(),
        1 => e.w(122.0).min_w(0.0).shrink(),
        2 => e.grow(1.0).min_w(0.0),
        _ => e.w(200.0).min_w(0.0).shrink(),
    }
}
fn table(s: &State, i: &InspectorUi, indices: &[usize], enabled: bool) -> El {
    let scope = i.scope(s.navigation_epoch());
    let count = if i.extended { 4 } else { 3 };
    let kind = i.data.kind();
    let head = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .px(8.0)
        .fill(c(SETTINGS_HEADING_BG))
        .children(
            headers(s, kind)
                .into_iter()
                .take(count)
                .enumerate()
                .map(|(n, title)| {
                    let title = if i.data.query().sort_column == Some(n) {
                        format!(
                            "{title} {}",
                            if i.data.query().descending {
                                "↓"
                            } else {
                                "↑"
                            }
                        )
                    } else {
                        title
                    };
                    cell(
                        sk::button_enabled(
                            &format!("inspector-sort-{n}"),
                            title,
                            None,
                            false,
                            enabled,
                            |visual| visual.h(30.0).justify_start(),
                        )
                        .on_press(move |s: &mut State| {
                            update(s, scope, |i| {
                                i.data.sort(n);
                                i.clear_preview();
                            })
                        })
                        .build(),
                        n,
                        kind,
                    )
                }),
        );
    let mut rows = col().w_full().gap(1.0);
    for (n, &index) in indices.iter().enumerate().skip(i.data.offset()).take(PAGE) {
        let record = &i.data.rows()[index];
        let selected = i.data.selected() == Some(index);
        let visual = row()
            .key(format!("inspector-row-{index}"))
            .w_full()
            .min_h(32.0)
            .px(8.0)
            .py(5.0)
            .gap(6.0)
            .items_start()
            .fill(c(if selected {
                ACCENT_SOFT
            } else if n % 2 == 0 {
                SETTINGS_FIELD
            } else {
                SETTINGS_PANEL
            }))
            .hover_fill(c(ACCENT_SOFT))
            .children(
                record
                    .columns
                    .iter()
                    .take(count)
                    .enumerate()
                    .map(|(n, value)| {
                        let text = label(value.clone(), 12.0, 400.0, TEXT);
                        cell(
                            if i.wrap {
                                text.wrap_anywhere()
                            } else {
                                text.truncate()
                            },
                            n,
                            kind,
                        )
                    }),
            );
        rows = rows.child(
            rune_kit::headless::Button::new(visual)
                .label(record.columns.first().cloned().unwrap_or_default())
                .disabled(!enabled)
                .on_press(move |s: &mut State| {
                    s.inspector_select(scope, index);
                })
                .build(),
        );
    }
    if indices.is_empty() {
        rows = rows.child(col().padding(12.0).child(sk::hint(s.t(i18n(
            "rune.character-data.no-records-or-matches",
            "Нет записей или совпадений.",
        )))));
    }
    col()
        .key("inspector-table")
        .w_full()
        .h(270.0)
        .shrink()
        .min_h(80.0)
        .radius(7.0)
        .border(1.0, c(SETTINGS_BORDER))
        .clip_rounded(7.0)
        .child(head)
        .child(
            col()
                .key("inspector-table-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(rows),
        )
}
fn caption_editor(s: &State, i: &InspectorUi, enabled: bool) -> Option<El> {
    let record = &i.data.caption_row()?.record;
    let scope = i.scope(s.navigation_epoch());
    let title = if record["caption_scope"] == "sequence" {
        s.t(i18n(
            "rune.inspector.caption-sequence",
            "Общее описание серии кадров",
        ))
    } else {
        s.t(i18n("rune.inspector.caption-image", "Описание изображения"))
    };
    let count = i.data.caption().text.chars().count();
    let limit = neuromita::generation::MAX_CAPTION_CHARS;
    let editor = sk::line_edit_opt_changed(
        i.data.caption(),
        "inspector-caption",
        &title,
        s.t(i18n(
            "rune.inspector.caption-hint",
            "Когда кадр уйдёт из последних, Мита увидит это описание.",
        )),
        enabled,
        move |s: &mut State| s.inspector_at(scope)?.data.caption_mut(),
        |_, _| {},
    );
    let button = |reset: bool, key: &'static str, text: String| {
        sk::button_enabled(
            key,
            text,
            None,
            false,
            enabled && i.data.caption_intent(reset).is_some(),
            std::convert::identity,
        )
        .on_press(move |s: &mut State| {
            if let Some(intent) = s
                .inspector_at(scope)
                .and_then(|i| i.data.caption_intent(reset))
            {
                s.inspector_request(intent, false);
            }
        })
        .build()
    };
    let mut actions = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(label(
            format!("{count} / {limit}"),
            11.0,
            500.0,
            if count > limit { DANGER } else { MUTED },
        ))
        .child(spacer());
    if record.get("manual").is_some() {
        actions = actions.child(button(
            true,
            "inspector-caption-reset",
            s.t(i18n(
                "rune.inspector.caption-reset",
                "Убрать ручное описание",
            )),
        ));
    }
    Some(
        col()
            .w_full()
            .gap(4.0)
            .child(sk::ink(title))
            .child(editor)
            .child(actions.child(button(
                false,
                "inspector-caption-save",
                s.t(i18n("rune.inspector.caption-save", "Сохранить")),
            ))),
    )
}

fn detail_heading(s: &State, kind: InspectorKind, record: &serde_json::Value) -> String {
    let default = || s.t(i18n("rune.character-data.record-details", "Детали записи"));
    if kind != InspectorKind::Events {
        return default();
    }
    if record["scope"] == "branch" && record["kind"] == "Checkpoint" {
        return s.t(i18n(
            "rune.inspector.detail-checkpoint",
            "Контрольная точка ветки · без наблюдателей",
        ));
    }
    let change = &record["change"];
    if let Some(state) = change.get("state_after") {
        return format!(
            "{} {}   ·   {} {}   ·   {} {}",
            s.t(i18n("rune.inspector.detail-attitude", "Отношение")),
            state["attitude"],
            s.t(i18n("rune.inspector.detail-boredom", "Скука")),
            state["boredom"],
            s.t(i18n("rune.inspector.detail-stress", "Стресс")),
            state["stress"]
        );
    }
    match change["operation"].as_str() {
        Some("upsert") => s.t(i18n(
            "rune.inspector.detail-upsert",
            "Память · запись или обновление",
        )),
        Some("delete") => s.t(i18n("rune.inspector.detail-delete", "Память · удаление")),
        Some("set_protection") => s.t(i18n(
            "rune.inspector.detail-set-protection",
            "Память · изменение защиты",
        )),
        Some("upsert_relation") => s.t(i18n(
            "rune.inspector.detail-upsert-relation",
            "Память · запись связи",
        )),
        Some("replace_extracted_relations") => s.t(i18n(
            "rune.inspector.detail-replace-extracted-relations",
            "Память · замена извлечённых связей",
        )),
        _ => default(),
    }
}

fn detail(s: &State, i: &InspectorUi) -> El {
    let scope = i.scope(s.navigation_epoch());
    let selected = i.data.selected().and_then(|n| i.data.rows().get(n));
    let text = selected
        .map(|r| serde_json::to_string_pretty(&r.record).unwrap_or_default())
        .unwrap_or_else(|| {
            s.t(i18n(
                "rune.character-data.select-a-row-to-inspect",
                "Выберите строку для просмотра.",
            ))
        });
    let mut content = col().w_full().gap(3.0).grow(1.0).min_w(0.0);
    if let Some(r) = selected {
        let value = serde_json::to_string_pretty(&r.record).unwrap_or_default();
        content = content.child(
            row()
                .key("inspector-detail-heading")
                .w_full()
                .items_center()
                .child(
                    label(
                        detail_heading(s, i.data.kind(), &r.record),
                        12.0,
                        600.0,
                        TEXT,
                    )
                    .grow(1.0),
                )
                .child(
                    sk::button(
                        "inspector-copy",
                        s.t(i18n("rune.character-data.copy", "Копировать")),
                        None,
                        false,
                        |visual| visual.h(26.0),
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        if s.inspector_scope_current(scope) {
                            tx.copy(value.clone());
                        }
                    })
                    .build(),
                ),
        );
    }
    content = content.child(
        col()
            .key("inspector-details")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(7.0)
            .radius(6.0)
            .fill(c(SETTINGS_FIELD))
            .scroll(ScrollSpec::default())
            .child(
                label(text, 11.0, 400.0, TEXT)
                    .wrap_anywhere()
                    .selectable(true),
            ),
    );
    let images = i.data.kind() == InspectorKind::Images;
    let min_height = if images { PREVIEW_HEIGHT } else { 85.0 };
    let mut body = row()
        .w_full()
        .h(130.0)
        .shrink()
        .min_h(min_height)
        .gap(8.0)
        .child(content);
    if images {
        let frame = el()
            .key("inspector-image-preview")
            .size(PREVIEW_PT, PREVIEW_HEIGHT)
            .on_layout_tx(move |s: &mut State, _, tx| {
                if !s.inspector_preview_scale(scope, tx.scale()) {
                    tx.live_only();
                }
            })
            .radius(6.0)
            .border(1.0, c(SETTINGS_BORDER))
            .fill(c(SETTINGS_FIELD))
            .clip_rounded(6.0);
        let preview = if let Some(image) = &i.image {
            if let Some(error) = image.error() {
                frame.center().child(sk::hint(error.to_string()))
            } else if image.is_ready() {
                frame.pixels_fit(image.pixels(), SurfaceFit::Fit)
            } else {
                frame.center().child(sk::hint(
                    s.t(i18n("rune.character-data.loading", "Загрузка…")),
                ))
            }
        } else {
            frame
                .center()
                .child(sk::hint(if i.data.pending() == Some(Pending::Image) {
                    s.t(i18n("rune.character-data.loading", "Загрузка…"))
                } else {
                    s.t(i18n("rune.character-data.no-preview", "Нет превью"))
                }))
        };
        body = body.child(preview);
    }
    body
}
pub(super) fn view(s: &State, layer: &mut Vec<El>, tabs: El) {
    let Some(i) = s.character_inspector_read() else {
        return;
    };
    let scope = i.scope(s.navigation_epoch());
    let enabled = i.ready() && s.characters_live();
    let mut menus = Vec::new();
    let indices = i.data.indices();
    let count = indices.len();
    let next = i.data.offset() + PAGE < count;
    let title = format!(
        "{} — {}",
        s.t(i18n(
            "rune.character-data.character-data-viewer",
            "Просмотр данных персонажа"
        )),
        s.t(character_definition(i.data.character()).name)
    );
    let mut body = col()
        .w_full()
        .gap(6.0)
        .padding(12.0)
        .shrink()
        .min_h(0.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(18.0)
                .child(check(
                    "inspector-extended",
                    s.t(i18n(
                        "rune.character-data.extended-output-all-columns",
                        "Расширенный вывод (все колонки)",
                    )),
                    i.extended,
                    enabled,
                    move |s| update(s, scope, |i| i.extended = !i.extended),
                ))
                .child(check(
                    "inspector-wrap",
                    s.t(i18n(
                        "rune.character-data.wrap-text-auto-row-height",
                        "Перенос текста + авто высота строк",
                    )),
                    i.wrap,
                    enabled,
                    move |s| update(s, scope, |i| i.wrap = !i.wrap),
                ))
                .child(spacer()),
        )
        .child(tabs)
        .child(toolbar(
            s,
            i,
            enabled && i.data.snapshot().is_some(),
            &mut menus,
        ));
    if let Some(snapshot) = i.data.snapshot() {
        if i.data.kind() == InspectorKind::Images && snapshot.image_total > i.data.rows().len() {
            body = body.child(
                sk::hint(format!(
                    "{} {} / {}",
                    s.t(i18n(
                        "rune.character-data.latest-attachments-snapshot-search-and",
                        "Снимок последних вложений; поиск и экспорт только в пределах снимка:"
                    )),
                    i.data.rows().len(),
                    snapshot.image_total
                ))
                .key("inspector-image-snapshot-info"),
            );
        }
        if let Some(catalog) = &snapshot.event_catalog {
            body = body.child(event_source_picker(s, i, catalog, enabled, &mut menus));
        }
        if i.data.kind() == InspectorKind::Embeddings {
            body = body.child(
                sk::hint(if let Some(e) = &snapshot.embedding_error {
                    e.clone()
                } else {
                    s.t(i18n(
                        "rune.character-data.current-model-s-derived-cache",
                        "Производный кеш текущей модели; только метаданные, без векторов.",
                    ))
                })
                .key("inspector-embedding-info"),
            );
        }
    } else if !i.ready() {
        body = body.child(
            sk::hint(s.t(i18n("rune.character-data.reading-data", "Чтение данных…")))
                .key("inspector-loading"),
        );
    }
    if let Some(e) = i.data.error() {
        body = body.child(label(e, 12.0, 400.0, DANGER).wrap().key("inspector-error"));
    }
    if i.data.exported() {
        body = body.child(
            label(
                s.t(i18n("rune.character-data.export-saved", "Экспорт сохранён")),
                12.0,
                500.0,
                SUCCESS,
            )
            .wrap()
            .key("inspector-notice"),
        );
    }
    body = body
        .child(table(s, i, &indices, enabled))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    sk::button_enabled(
                        "inspector-prev",
                        "‹".into(),
                        None,
                        false,
                        enabled && i.data.offset() > 0,
                        |visual| visual.h(28.0),
                    )
                    .on_press(move |s: &mut State| {
                        update(s, scope, |i| {
                            if i.data.paginate(false) {
                                i.clear_preview();
                            }
                        })
                    })
                    .build(),
                )
                .child(sk::hint(format!(
                    "{}–{} / {}",
                    if count == 0 { 0 } else { i.data.offset() + 1 },
                    (i.data.offset() + PAGE).min(count),
                    count
                )))
                .child(
                    sk::button_enabled(
                        "inspector-next",
                        "›".into(),
                        None,
                        false,
                        enabled && next,
                        |visual| visual.h(28.0),
                    )
                    .on_press(move |s: &mut State| {
                        update(s, scope, |i| {
                            if i.data.paginate(true) {
                                i.clear_preview();
                            }
                        })
                    })
                    .build(),
                )
                .child(spacer())
                .child(sk::hint(if i.data.caption_row().is_some() {
                    s.t(i18n(
                        "rune.inspector.caption-scope",
                        "Правки только для выбранной Миты",
                    ))
                } else {
                    s.t(i18n(
                        "rune.character-data.read-only-snapshot",
                        "Только чтение · снимок",
                    ))
                })),
        )
        .child(detail(s, i));
    if let Some(editor) = caption_editor(s, i, enabled) {
        body = body.child(editor);
    }
    let footer = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .padding(10.0)
        .child(
            sk::button_enabled(
                "inspector-refresh",
                s.t(i18n("rune.character-data.refresh", "Обновить")),
                None,
                false,
                enabled,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.inspector_refresh(scope))
            .build(),
        )
        .child(
            sk::button_enabled(
                "inspector-export",
                s.t(i18n("rune.character-data.export-rows", "Экспорт строк")),
                None,
                false,
                enabled
                    && i.data.snapshot().is_some()
                    && count > 0
                    && !i.data.export_picker_pending(),
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| s.inspector_export(scope, tx))
            .build(),
        )
        .child(spacer())
        .child(
            sk::button(
                "inspector-close",
                s.t(i18n("rune.character-data.close", "Закрыть")),
                None,
                false,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| s.inspector_close_at(scope))
            .build(),
        );
    Dialog::new("characters-data", title)
        .width(1080.0)
        .fit()
        .open(true)
        .close_label(s.t(i18n("rune.character-data.close", "Закрыть")))
        .on_close(move |s: &mut State| s.inspector_close_at(scope))
        .child(
            col()
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
        .child(footer)
        .build(&sk::form_kit(), layer);
    layer.extend(menus);
}

#[cfg(test)]
mod scope_tests {
    use super::super::{
        settings_state::Tab as SettingsTab,
        state::{Connection, Page},
    };
    use super::*;

    #[test]
    fn inspector_callbacks_cannot_reenter_after_tab_aba_or_close_replacement() {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(super::super::settings_state::fixture());
        s.navigate(Page::Settings);
        s.select_settings_tab(SettingsTab::Section(SettingsArea::Characters));
        s.open_inspector(InspectorKind::Variables);
        let (ticket, character) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::CharacterInspector(ticket, character, InspectorAction::Read) => {
                    Some((ticket, character))
                }
                _ => None,
            })
            .unwrap();
        assert!(s.inspector_result(ticket, character, Err("initial".into())));
        let old = s
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .scope(s.navigation_epoch());
        s.open_inspector(InspectorKind::Images);
        s.open_inspector(InspectorKind::Variables);
        let current = s
            .characters_ui
            .data
            .inspector()
            .unwrap()
            .scope(s.navigation_epoch());
        assert!(s.inspector_at(old).is_none());
        s.inspector_refresh(old);
        s.inspector_close_at(old);
        assert!(commands.try_recv().is_err());
        assert!(s.inspector_at(current).is_some());
        s.inspector_close_at(current);
        s.open_inspector(InspectorKind::Variables);
        let next = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::CharacterInspector(ticket, _, InspectorAction::Read) => Some(ticket),
                _ => None,
            })
            .unwrap();
        assert_ne!(ticket, next);
        assert!(!s.inspector_result(ticket, character, Err("retired".into())));
        assert!(s.inspector_at(current).is_none());
        assert!(s.inspector_result(next, character, Err("current".into())));
        assert_eq!(
            s.characters_ui.data.inspector().unwrap().error(),
            Some("current")
        );
    }
}

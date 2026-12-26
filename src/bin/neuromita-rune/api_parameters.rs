//! Schema-driven preset form and the PyQt field/JSON definition editor.
use super::{
    api_state::{ParameterIntent, SchemaEditorIntent},
    features::presets::parameters::{Editor, KINDS, SupportFlag, kind_name},
    settings_kit as sk,
    state::{
        State,
        api_schema::{SchemaFileKind, start_schema_file},
    },
    strings as tr,
    theme::*,
};
use neuromita::generation::parameter_schema::{Kind, Localized};
use neuromita::localization::i18n;
use rune::{El, FileDialogOptions, ScrollSpec, TextEdit, TextStyle, col, el, row, text_input};
use rune_kit::headless::SelectOption;

fn localized(s: &State, l: &Localized, fallback: &str) -> String {
    let v = l.text(s.locale.as_str());
    if v.is_empty() {
        fallback.into()
    } else {
        v.into()
    }
}

pub(super) fn toolbar(s: &State, enabled: bool) -> El {
    let enabled = enabled && s.api_parameter_read().base().is_some();
    let files_enabled = enabled && !s.schema_file_pending();
    let nav = s.navigation_epoch();
    let epoch = s.api_parameter_read().epoch();
    row()
        .gap(10.0)
        .items_center()
        .child(
            sk::button_enabled(
                "api-import",
                s.t(tr::api_import()),
                Some('\u{f56f}'),
                false,
                files_enabled,
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                if !s.parameter_scope(nav, epoch) {
                    tx.live_only();
                    return;
                }
                let Some((ticket, _)) = s.begin_schema_picker(SchemaFileKind::Import) else {
                    tx.live_only();
                    return;
                };
                tx.open_file(
                    FileDialogOptions {
                        title: s.t(tr::api_import()),
                        ..Default::default()
                    }
                    .filter("JSON", &["json"]),
                    move |s: &mut State, result, tx| start_schema_file(s, tx, ticket, result),
                );
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "api-export",
                s.t(tr::api_export()),
                Some('\u{f56e}'),
                false,
                files_enabled,
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                if !s.parameter_scope(nav, epoch) {
                    tx.live_only();
                    return;
                }
                let Some((ticket, name)) = s.begin_schema_picker(SchemaFileKind::Export) else {
                    tx.live_only();
                    return;
                };
                tx.save_file(
                    FileDialogOptions {
                        title: s.t(tr::api_export()),
                        file_name: Some(format!("{name}.json")),
                        ..Default::default()
                    }
                    .filter("JSON", &["json"]),
                    move |s: &mut State, result, tx| start_schema_file(s, tx, ticket, result),
                );
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "api-customize",
                s.t(tr::api_customize()),
                Some('\u{f1de}'),
                false,
                enabled,
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State| {
                s.api_parameter_intent(nav, epoch, ParameterIntent::OpenEditor);
            })
            .build(),
        )
}

fn check(
    key: &str,
    on: bool,
    enabled: bool,
    title: String,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let visual = el()
        .key(key)
        .size(18.0, 18.0)
        .radius(4.0)
        .center()
        .fill(c(if on && enabled {
            ACCENT
        } else {
            SETTINGS_FIELD
        }))
        .border(1.0, c(SETTINGS_FIELD_BORDER))
        .opacity(if enabled { 1.0 } else { 0.55 })
        .children(on.then(|| sk::glyph('\u{f00c}', 11.0, if enabled { TEXT } else { MUTED })));
    rune_kit::headless::Checkbox::new(on, visual)
        .label(title)
        .disabled(!enabled)
        .on_toggle(action)
        .build()
}
pub(super) fn form(s: &State, enabled: bool, layer: &mut Vec<El>) -> El {
    let draft = s.api_parameter_read();
    let Some(d) = draft.base() else {
        return col();
    };
    let nav = s.navigation_epoch();
    let epoch = draft.epoch();
    let popup = draft.popup_epoch();
    let mut body = col().w_full().gap(0.0);
    let note = d.schema.description.text(s.locale.as_str());
    if !note.is_empty() {
        body = body.child(sk::hint(note.to_owned()));
    }
    if let Some(error) = draft
        .document()
        .and_then(|d| d.compile(d.schema.dialect).err())
    {
        body = body.child(label(error.to_string(), 12.0, 400.0, DANGER).wrap());
    }
    for f in &d.schema.fields {
        let id = f.id.clone();
        let title = localized(s, &f.title, &id);
        let key = format!("api-param-{id}");
        let on = d.enabled.contains(&id);
        let active = enabled && on;
        let Some(edit) = draft.field(&id) else {
            continue;
        };
        let control = if let Some(choices) = &f.choices {
            let trigger = sk::field_trigger(s, &key, edit.text.clone(), None)
                .h(40.0)
                .opacity(if active { 1.0 } else { 0.65 });
            let options = choices
                .iter()
                .enumerate()
                .map(|(i, v)| SelectOption::new(i.to_string(), f.display(v)))
                .collect::<Vec<_>>();
            let current = options
                .iter()
                .find(|o| o.label() == edit.text)
                .map(|o| o.id().to_owned());
            let select = sk::form_select(
                &format!("api-choice-{id}"),
                trigger,
                title.clone(),
                current.as_deref(),
                options,
                active,
                180.0,
            )
            .current_label(Some(edit.text.clone()))
            .open(draft.choice_open(&id))
            .on_toggle({
                let id = id.clone();
                move |s: &mut State| {
                    s.api_parameter_intent(nav, epoch, ParameterIntent::ToggleChoice(popup, &id));
                }
            })
            .on_close({
                let id = id.clone();
                move |s: &mut State| {
                    s.api_parameter_intent(nav, epoch, ParameterIntent::CloseChoice(popup, &id));
                }
            })
            .on_choose({
                let id = id.clone();
                move |s: &mut State, option, _| {
                    if let Ok(index) = option.parse() {
                        s.api_parameter_intent(
                            nav,
                            epoch,
                            ParameterIntent::Choose(popup, &id, index),
                        );
                    }
                }
            });
            select.build(layer)
        } else if f.kind == Kind::Boolean {
            let checked = edit.text == "true";
            let id = id.clone();
            row()
                .w_full()
                .h(40.0)
                .gap(8.0)
                .items_center()
                .child(check(
                    &key,
                    checked,
                    active,
                    title.clone(),
                    move |s: &mut State| {
                        if let Some(edit) = s.parameter_field_edit(nav, epoch, &id)
                            && (edit.text == "true") == checked
                        {
                            edit.replace_text(if checked { "false" } else { "true" });
                        }
                    },
                ))
                .child(label(
                    s.t(tr::settings_on()),
                    12.0,
                    400.0,
                    if active { TEXT } else { MUTED },
                ))
        } else {
            let id = id.clone();
            sk::line_edit_opt(
                edit,
                &key,
                &title,
                f.display(&f.default),
                active,
                move |s: &mut State| s.parameter_field_edit(nav, epoch, &id),
            )
        };
        let toggle = check(
            &format!("api-send-{id}"),
            on,
            enabled,
            s.t(tr::api_send_parameter()),
            {
                let id = id.clone();
                move |s: &mut State| {
                    s.api_parameter_intent(nav, epoch, ParameterIntent::ToggleEnabled(&id, on));
                }
            },
        );
        body = body.child(
            row()
                .key(format!("api-parameter-{id}"))
                .w_full()
                .min_h(60.0)
                .py(10.0)
                .gap(16.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(
                            row()
                                .gap(8.0)
                                .items_center()
                                .child(sk::ink(title).wrap())
                                .child(
                                    label(f.path.last().unwrap().clone(), 11.0, 400.0, MUTED)
                                        .wrap(),
                                ),
                        )
                        .child(sk::hint(localized(s, &f.description, ""))),
                )
                .child(toggle)
                .child(col().w(180.0).min_w(0.0).child(control)),
        );
    }
    for (title, key, flag) in [
        (
            s.t(i18n(
                "rune.library.api-parameters.native-json-schema",
                "Нативная JSON-схема",
            )),
            "structured_output",
            SupportFlag::Structured,
        ),
        (
            s.t(i18n(
                "rune.library.api-parameters.native-tools",
                "Нативные инструменты",
            )),
            "tools_native",
            SupportFlag::Tools,
        ),
        (
            s.t(i18n(
                "rune.library.api-parameters.streaming-support",
                "Поддержка стриминга",
            )),
            "streaming",
            SupportFlag::Streaming,
        ),
    ] {
        let on = flag.value(d);
        body = body.child(
            row()
                .w_full()
                .min_h(50.0)
                .gap(16.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(sk::ink(title.clone()).wrap())
                        .child(sk::hint(key)),
                )
                .child(
                    col().w(180.0).child(
                        row()
                            .gap(8.0)
                            .items_center()
                            .child(check(
                                &format!("api-support-{key}"),
                                on,
                                enabled,
                                title,
                                move |s: &mut State| {
                                    s.api_parameter_intent(
                                        nav,
                                        epoch,
                                        ParameterIntent::ToggleSupport(flag, on),
                                    );
                                },
                            ))
                            .child(sk::hint(s.t(i18n(
                                "rune.library.api-parameters.supported",
                                "Поддерживается",
                            )))),
                    ),
                ),
        );
    }
    body
}

fn area<S: 'static>(
    edit: &TextEdit,
    key: &str,
    title: &str,
    height: f32,
    access: impl for<'a> Fn(&'a mut S) -> Option<&'a mut TextEdit> + 'static,
) -> El {
    col()
        .w_full()
        .h(height)
        .shrink()
        .min_h(0.0)
        .radius(8.0)
        .fill(c(SETTINGS_FIELD))
        .border(1.0, c(SETTINGS_BORDER))
        .padding(8.0)
        .scroll(ScrollSpec::default())
        .child(
            text_input(edit, TextStyle::new(12.0, 400.0).lh(18.0))
                .key(key)
                .label(title)
                .w_full()
                .min_h(24.0)
                .wrap_anywhere()
                .color(c(TEXT))
                .on_edit_opt(access),
        )
}
pub(super) fn dialog(s: &State, layer: &mut Vec<El>) {
    let Some(d) = s.api_schema_editor_read() else {
        return;
    };
    let mut popups = Vec::new();
    let nav = s.navigation_epoch();
    let epoch = s.api_parameter_read().epoch();
    let row_epoch = d.row_epoch;
    use rune_kit::headless::{TabActivation, TabItem, Tabs};
    let tabs = Tabs::new("api-schema-navigation")
        .label(s.t(i18n(
            "rune.library.api-parameters.schema-editor",
            "Редактор схемы",
        )))
        .activation(TabActivation::Manual)
        .selected(usize::from(d.json_tab))
        .tablist(row().w_full().gap(4.0))
        .tabs(
            [
                (false, s.t(i18n("rune.diagnostics.parameters", "Параметры"))),
                (true, "JSON".into()),
            ]
            .into_iter()
            .map(|(json, title)| {
                let key = if json {
                    "api-schema-tab-json"
                } else {
                    "api-schema-tab-fields"
                };
                let trigger = row()
                    .key(key)
                    .h(38.0)
                    .px(18.0)
                    .items_center()
                    .radius(8.0)
                    .focus_ring(2.0, 1.0, c(ACCENT))
                    .fill(c(if d.json_tab == json {
                        SETTINGS_BUTTON
                    } else {
                        SETTINGS_FIELD
                    }))
                    .child(sk::ink(title.clone()));
                let item = TabItem::new(key, title).trigger(trigger);
                if d.json_tab == json {
                    item.controls("api-schema-tab-panel")
                } else {
                    item
                }
            }),
        )
        .on_select(move |s: &mut State, _, key| {
            s.api_schema_editor_intent(
                nav,
                epoch,
                row_epoch,
                SchemaEditorIntent::Tab(key == "api-schema-tab-json"),
            );
        })
        .build_tablist();
    let content = if d.json_tab {
        area(
            &d.json,
            "api-schema-json",
            "JSON",
            440.0,
            move |s: &mut State| s.api_schema_json_edit(nav, epoch, row_epoch),
        )
    } else {
        let mut sidebar = col().w(244.0).gap(8.0).shrink();
        let fields = col()
            .w_full()
            .gap(2.0)
            .children(d.schema.fields.iter().enumerate().map(|(i, f)| {
                let id = f.id.clone();
                let title = localized(s, &f.title, &f.id);
                let visual = row()
                    .key(format!("api-schema-field-{i}"))
                    .w_full()
                    .min_h(32.0)
                    .px(8.0)
                    .items_center()
                    .radius(5.0)
                    .fill(c(if d.selected == Some(i) {
                        ACCENT_SOFT
                    } else {
                        SETTINGS_FIELD
                    }))
                    .child(label(title.clone(), 12.0, 400.0, TEXT).wrap());
                rune_kit::headless::Button::new(visual)
                    .label(title)
                    .on_press(move |s: &mut State| {
                        s.api_schema_editor_intent(
                            nav,
                            epoch,
                            row_epoch,
                            SchemaEditorIntent::Select(i, &id),
                        );
                    })
                    .build()
            }));
        sidebar = sidebar
            .child(
                col()
                    .w_full()
                    .h(350.0)
                    .shrink()
                    .min_h(80.0)
                    .border(1.0, c(SETTINGS_BORDER))
                    .radius(8.0)
                    .padding(5.0)
                    .scroll(ScrollSpec::default())
                    .child(fields),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(
                        sk::button(
                            "api-schema-add",
                            s.t(i18n("rune.library.api-parameters.add", "Добавить параметр")),
                            Some('\u{f067}'),
                            false,
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            s.api_schema_editor_intent(
                                nav,
                                epoch,
                                row_epoch,
                                SchemaEditorIntent::Add,
                            );
                        })
                        .build(),
                    )
                    .child(
                        sk::button_enabled(
                            "api-schema-remove",
                            s.t(i18n("rune.library.api-parameters.remove", "Удалить")),
                            None,
                            false,
                            d.selected.is_some(),
                            std::convert::identity,
                        )
                        .on_press(move |s: &mut State| {
                            s.api_schema_editor_intent(
                                nav,
                                epoch,
                                row_epoch,
                                SchemaEditorIntent::Remove,
                            );
                        })
                        .build(),
                    ),
            );
        let mut editor = col().grow(1.0).min_w(0.0).gap(12.0);
        if d.selected.is_some() {
            for (field, title, key) in [
                (
                    Editor::Title,
                    s.t(i18n("rune.library.api-parameters.name", "Название")),
                    "title",
                ),
                (
                    Editor::Path,
                    s.t(i18n("rune.library.api-parameters.key", "Ключ параметра")),
                    "path",
                ),
                (
                    Editor::Default,
                    s.t(i18n(
                        "rune.library.api-parameters.default-value",
                        "Значение по умолчанию",
                    )),
                    "default",
                ),
                (
                    Editor::Minimum,
                    s.t(i18n("rune.library.api-parameters.minimum", "Минимум")),
                    "minimum",
                ),
                (
                    Editor::Maximum,
                    s.t(i18n("rune.library.api-parameters.maximum", "Максимум")),
                    "maximum",
                ),
                (
                    Editor::Choices,
                    s.t(i18n(
                        "rune.library.api-parameters.choices",
                        "Допустимые значения (JSON)",
                    )),
                    "choices",
                ),
                (
                    Editor::Description,
                    s.t(i18n("rune.retrieval.query-description", "Описание")),
                    "description",
                ),
            ] {
                if field == Editor::Default {
                    let title = s.t(i18n(
                        "rune.library.api-parameters.value-type",
                        "Тип значения",
                    ));
                    let current = kind_name(d.kind);
                    let options = KINDS.into_iter().map(|kind| {
                        let name = kind_name(kind);
                        SelectOption::new(name.clone(), name)
                    });
                    let kind_epoch = d.kind_epoch();
                    let select = sk::form_select(
                        "api-schema-kind",
                        sk::field_trigger(s, "api-schema-kind", current.clone(), None),
                        title.clone(),
                        Some(&current),
                        options,
                        true,
                        180.0,
                    )
                    .open(d.kind_open())
                    .on_toggle(move |s: &mut State| {
                        s.api_schema_editor_intent(
                            nav,
                            epoch,
                            row_epoch,
                            SchemaEditorIntent::ToggleKind(kind_epoch),
                        );
                    })
                    .on_close(move |s: &mut State| {
                        s.api_schema_editor_intent(
                            nav,
                            epoch,
                            row_epoch,
                            SchemaEditorIntent::CloseKind(kind_epoch),
                        );
                    })
                    .on_choose(move |s: &mut State, id, _| {
                        if let Some(kind) = KINDS.into_iter().find(|kind| kind_name(*kind) == id) {
                            s.api_schema_editor_intent(
                                nav,
                                epoch,
                                row_epoch,
                                SchemaEditorIntent::ChooseKind(kind_epoch, kind),
                            );
                        }
                    });
                    editor = editor.child(
                        row()
                            .w_full()
                            .gap(10.0)
                            .items_center()
                            .child(sk::ink(title).w(148.0).wrap())
                            .child(col().grow(1.0).min_w(0.0).child(select.build(&mut popups))),
                    );
                }
                let enabled = !matches!(field, Editor::Minimum | Editor::Maximum)
                    || matches!(d.kind, Kind::Number | Kind::Integer);
                let input = if field == Editor::Description {
                    area(
                        &d.fields[&field],
                        "api-schema-description",
                        &title,
                        86.0,
                        move |s: &mut State| s.api_schema_field_edit(nav, epoch, row_epoch, field),
                    )
                } else {
                    sk::line_edit_opt(
                        &d.fields[&field],
                        &format!("api-schema-{key}"),
                        &title,
                        String::new(),
                        enabled,
                        move |s: &mut State| s.api_schema_field_edit(nav, epoch, row_epoch, field),
                    )
                };
                editor = editor.child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .items_center()
                        .child(sk::ink(title).w(148.0).wrap())
                        .child(col().grow(1.0).min_w(0.0).child(input)),
                );
            }
        }
        row()
            .w_full()
            .gap(16.0)
            .items_start()
            .child(sidebar)
            .child(editor)
    };
    let title = s.t(tr::api_customize());
    let panel=col().key("api-schema-dialog").role("dialog").label(&title).w_full().max_w(820.0).min_h(0.0).shrink().radius(12.0).fill(c(BACKGROUND)).border(1.0,c(SETTINGS_BORDER)).padding(18.0).gap(12.0)
        .child(label(title,18.0,600.0,TEXT)).child(sk::hint(s.t(i18n("rune.library.api-parameters.format-note","Формат параметров определяется подключением. Здесь можно добавлять и изменять поля только этого пресета."))))
        .child(tabs).child(col().key("api-schema-tab-panel").role("tabpanel").labelled_by(if d.json_tab { "api-schema-tab-json" } else { "api-schema-tab-fields" }).w_full().min_h(0.0).shrink().scroll(ScrollSpec::default()).child(content)).children(d.error.as_ref().map(|e|label(e.clone(),12.0,400.0,DANGER).wrap()))
        .child(row().gap(10.0).child(spacer()).child(sk::button("api-schema-cancel",s.t(tr::api_cancel()),None,false, std::convert::identity).on_press(move |s:&mut State| { s.api_schema_editor_intent(nav,epoch,row_epoch,SchemaEditorIntent::Cancel); }).build()).child(sk::button("api-schema-save",s.t(tr::api_save()),None,true, std::convert::identity).on_press(move |s:&mut State| { s.api_schema_editor_intent(nav,epoch,row_epoch,SchemaEditorIntent::Apply); }).build()))
        .modal(false,move |s:&mut State| { s.api_schema_editor_intent(nav,epoch,row_epoch,SchemaEditorIntent::Cancel); });
    layer.push(
        el().absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(sk::form_kit().c.scrim)
            .a11y_hidden(),
    );
    layer.push(
        col()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(16.0)
            .center()
            .child(panel),
    );
    layer.extend(popups);
}

#[cfg(test)]
mod file_tests {
    use super::*;
    use crate::desktop::{
        settings_state::Tab,
        state::{Page, api_schema::SchemaIntent},
    };
    use neuromita::generation::parameter_schema::{self as ps, MAX_SCHEMA_BYTES};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    struct TempFile(PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    fn input(bytes: &[u8]) -> TempFile {
        let path =
            std::env::temp_dir().join(format!("neuromita-schema-{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&path, bytes).unwrap();
        TempFile(path)
    }
    fn fixture() -> State {
        let mut s = State::fixture();
        s.navigate(Page::Settings);
        s.select_settings_tab(Tab::Section(neuromita::settings::SettingsArea::Api));
        s.api_ui.selected = Some(neuromita::generation::PresetId(1));
        s.api_ui.draft.template = "ollama".into();
        s.api_ui.generation = true;
        s.api_ui
            .draft
            .parameters
            .load(ps::for_model("ollama", "fixture"));
        assert!(SchemaIntent::capture(&s).is_some());
        s
    }
    fn drain(s: &mut State) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while s.schema_file_pending() {
            s.poll_schema_file();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    fn schema_bindings_reject_replaced_documents_and_retired_surfaces() {
        let mut s = fixture();
        let id = s
            .api_parameter_read()
            .base()
            .unwrap()
            .enabled
            .iter()
            .next()
            .unwrap()
            .clone();
        let nav = s.navigation_epoch();
        let epoch = s.api_parameter_read().epoch();
        assert!(s.parameter_field_edit(nav, epoch, &id).is_some());
        let schema = s.api_parameter_read().base().unwrap().schema.clone();
        s.api_ui.draft.parameters.replace(schema).unwrap();
        assert!(s.parameter_field_edit(nav, epoch, &id).is_none());
        s.api_ui.draft.parameters.open_editor("en");
        let epoch = s.api_parameter_read().epoch();
        let row = s.api_ui.draft.parameters.dialog.as_ref().unwrap().row_epoch;
        assert!(s.schema_dialog_edit(nav, epoch, row).is_some());
        s.navigate(Page::Home);
        s.navigate(Page::Settings);
        s.api_ui.draft.parameters.open_editor("en");
        assert!(s.schema_dialog_edit(nav, epoch, row).is_none());
        let epoch = s.api_parameter_read().epoch();
        let row = s.api_ui.draft.parameters.dialog.as_ref().unwrap().row_epoch;
        assert!(
            s.schema_dialog_edit(s.navigation_epoch(), epoch, row)
                .is_some()
        );
    }

    #[test]
    fn schema_picker_rejects_duplicate_and_retired_callbacks() {
        let mut s = fixture();
        let (old, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        assert!(s.begin_schema_picker(SchemaFileKind::Export).is_none());
        s.navigate(Page::Home);
        s.navigate(Page::Settings);
        let (current, _) = s.begin_schema_picker(SchemaFileKind::Export).unwrap();
        start_schema_file(&mut s, &mut rune::Tx::default(), old, Ok(None));
        assert!(s.schema_file_pending());
        start_schema_file(&mut s, &mut rune::Tx::default(), current, Ok(None));
        assert!(!s.schema_file_pending());
    }
    #[test]
    fn schema_file_receipt_is_fenced_against_navigation_and_raw_edits() {
        let mut s = fixture();
        let original = s.api_ui.draft.parameters.document().unwrap();
        let mut replacement = original.schema.clone();
        replacement.revision += 1;
        let file = input(&serde_json::to_vec(&replacement).unwrap());
        let (ticket, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        start_schema_file(
            &mut s,
            &mut rune::Tx::default(),
            ticket,
            Ok(Some(file.0.clone())),
        );
        assert!(s.schema_file_pending());
        let id = s
            .api_parameter_read()
            .base()
            .unwrap()
            .enabled
            .iter()
            .next()
            .unwrap()
            .clone();
        let epoch = s.api_parameter_read().epoch();
        s.api_ui
            .draft
            .parameters
            .field_edit(epoch, &id)
            .unwrap()
            .replace_text("42");
        let edited = s.api_ui.draft.parameters.document().unwrap();
        drain(&mut s);
        assert_eq!(s.api_ui.draft.parameters.document().unwrap(), edited);
        let (ticket, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        start_schema_file(
            &mut s,
            &mut rune::Tx::default(),
            ticket,
            Ok(Some(file.0.clone())),
        );
        s.navigate(Page::Home);
        s.navigate(Page::Settings);
        drain(&mut s);
        assert_eq!(s.api_ui.draft.parameters.document().unwrap(), edited);
        let (ticket, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        start_schema_file(
            &mut s,
            &mut rune::Tx::default(),
            ticket,
            Ok(Some(file.0.clone())),
        );
        drain(&mut s);
        assert_eq!(
            s.api_ui.draft.parameters.document().unwrap().schema,
            replacement
        );
    }
    #[test]
    fn schema_file_hidden_receipt_does_not_rebuild_root() {
        let mut s = fixture();
        let original = s.api_ui.draft.parameters.document().unwrap();
        let mut replacement = original.schema.clone();
        replacement.revision += 1;
        let file = input(&serde_json::to_vec(&replacement).unwrap());
        let (ticket, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        start_schema_file(
            &mut s,
            &mut rune::Tx::default(),
            ticket,
            Ok(Some(file.0.clone())),
        );
        assert!(s.schema_file_pending());
        s.navigate(Page::Home);
        let mut rt = rune::Runtime::new(
            s,
            super::super::view,
            (1120.0, 680.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let baseline = rt.stats.rebuilds;
        rt.poll = Some(State::poll_resources);
        let deadline = Instant::now() + Duration::from_secs(5);
        while rt.state.schema_file_pending() {
            rt.frame(0.016);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, baseline);
        assert_eq!(
            rt.state.api_ui.draft.parameters.document().unwrap(),
            original
        );
        println!("hidden schema receipt: 0 root rebuilds; original document preserved");
    }

    #[test]
    fn schema_file_oversize_and_cancel_preserve_draft() {
        let mut s = fixture();
        let original = s.api_ui.draft.parameters.document().unwrap();
        let (ticket, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        start_schema_file(&mut s, &mut rune::Tx::default(), ticket, Ok(None));
        assert!(!s.schema_file_pending());
        let file = input(&vec![b' '; MAX_SCHEMA_BYTES + 1]);
        let (ticket, _) = s.begin_schema_picker(SchemaFileKind::Import).unwrap();
        start_schema_file(
            &mut s,
            &mut rune::Tx::default(),
            ticket,
            Ok(Some(file.0.clone())),
        );
        drain(&mut s);
        assert!(
            s.api_ui
                .error
                .as_deref()
                .is_some_and(|e| e.contains("too large"))
        );
        assert_eq!(s.api_ui.draft.parameters.document().unwrap(), original);
    }
}

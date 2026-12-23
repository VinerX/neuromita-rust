//! Native model catalog rendering; semantic actions are admitted by the probe adapter.
use super::{Column, ProbeIntent, row_key};
use crate::desktop::{settings_kit as sk, state::State, strings as tr, theme::*};
use rune::{Align, El, TextStyle, col, el, row};
use rune_kit::{Cell, Dialog, Table, TableColumn, TableStyle, TextInput};

pub(in crate::desktop) fn view(s: &State, layer: &mut Vec<El>) {
    let Some(read) = s.api_probe_read() else {
        return;
    };
    let result = read.result;
    let binding = read.binding;
    let mut content = col().w_full().min_h(0.0).shrink().padding(16.0).gap(10.0);
    let title = match result {
        Err(error) => {
            content = content
                .child(label(error, 12.0, 400.0, DANGER).wrap())
                .child(
                    sk::button(
                        "api-models-close",
                        s.t(tr::api_close()),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.api_probe_intent(binding, ProbeIntent::Close);
                    })
                    .build(),
                );
            s.t(tr::api_check_failed())
        }
        Ok(models) => {
            let ui = read.ui;
            content = content.child(sk::ink(if s.preview {
                s.t(tr::models_preview())
            } else {
                format!("{} — {}", s.t(tr::api_check_success()), models.len())
            }));
            let search = TextInput::new(&ui.search)
                .label(s.t(tr::models_search()))
                .placeholder(s.t(tr::models_search()))
                .height(40.0)
                .width(None)
                .leading_icon(&rune_kit::glyphs::SEARCH)
                .on_edit_opt(move |s: &mut State| s.api_probe_search_at(binding))
                .on_change(move |s: &mut State, _| {
                    s.api_probe_intent(binding, ProbeIntent::Refresh);
                })
                .build(&sk::form_kit())
                .key("api-models-search");
            let mut controls = row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(search));
            if ui.mixed {
                let observed = ui.include_paid;
                let visual = row()
                    .key("api-models-paid")
                    .gap(6.0)
                    .items_center()
                    .child(
                        el().size(18.0, 18.0)
                            .radius(4.0)
                            .border(1.0, c(SETTINGS_FIELD_BORDER))
                            .fill(c(if ui.include_paid {
                                ACCENT
                            } else {
                                SETTINGS_FIELD
                            }))
                            .center()
                            .children(ui.include_paid.then(|| sk::glyph('\u{f00c}', 11.0, TEXT))),
                    )
                    .child(sk::ink(s.t(tr::api_include_paid())));
                controls = controls.child(
                    rune_kit::headless::Checkbox::new(ui.include_paid, visual)
                        .label(s.t(tr::api_include_paid()))
                        .on_toggle(move |s: &mut State| {
                            s.api_probe_intent(binding, ProbeIntent::TogglePaid(observed));
                        })
                        .build(),
                );
            }
            let count = read.count();
            let mut table = Table::new(
                State::api_probe_native_table,
                State::api_probe_native_table_mut,
                move |s: &State| s.api_probe_read_at(binding).map_or(0, |read| read.count()),
                move |s: &State, i| {
                    if let Some(m) = s.api_probe_read_at(binding).and_then(|read| read.model(i)) {
                        row_key(&m.id).into()
                    } else {
                        format!("api-model-retired-{i}").into()
                    }
                },
            )
            .name(s.t(tr::api_models_loaded()))
            .scroll_wide(true)
            .zebra(true)
            .cell(move |s: &State, i, key| {
                let Some(read) = s.api_probe_read_at(binding) else {
                    return Cell::text("");
                };
                let ui = read.ui;
                let Some(m) = read.model(i) else {
                    return Cell::text("");
                };
                let Some(col) = ui.columns.iter().find(|c| c.key() == key) else {
                    return Cell::text("");
                };
                let value = col.value(s, m);
                if matches!(col, Column::Model) && m.name != m.id {
                    Cell::el(
                        label(value, 12.0, 400.0, TEXT)
                            .truncate()
                            .help(m.name.clone())
                            .min_w(0.0),
                    )
                } else {
                    Cell::text(value)
                }
            })
            .on_sort(move |s: &mut State, key, dir, _| {
                s.api_probe_intent(binding, ProbeIntent::Sort(key, dir));
            })
            .on_select(move |s: &mut State, id, _| {
                s.api_probe_intent(binding, ProbeIntent::Select(id));
            })
            .on_open(move |s: &mut State, id, _| {
                s.api_probe_intent(binding, ProbeIntent::Open(id));
            });
            for col in &ui.columns {
                let title = col.title(s, &ui.currency);
                let column = TableColumn::new(col.key(), title.clone()).sortable();
                let column = if matches!(col, Column::Model) {
                    column.flex(1.0).min(255.0)
                } else {
                    let width = (title.chars().count() as f32 * 7.0 + 34.0).clamp(74.0, 185.0);
                    column.width(width).min(64.0).align(Align::End)
                };
                table = table.column(column);
            }
            let mut kit = sk::form_kit();
            kit.c.bg_base = c(SETTINGS_FIELD);
            let style = TableStyle {
                row_height: 30.0,
                header_height: 32.0,
                cell_pad: 8.0,
                font: TextStyle::new(12.0, 400.0),
                header_font: TextStyle::new(12.0, 600.0),
                header_text: c(TEXT),
                text: c(TEXT),
                selected: c(ACCENT_SOFT),
                stripe: c(SETTINGS_PANEL),
                rule: c(SETTINGS_BORDER),
                ..TableStyle::from_kit(&kit)
            };
            let status = s.t(tr::models_showing()
                .arg("shown", count.to_string())
                .arg("total", models.len().to_string()));
            let native_table = table
                .style(style)
                .build(s, &kit)
                .grow(1.0)
                .min_h(0.0)
                .fill(c(SETTINGS_FIELD))
                .border(1.0, c(SETTINGS_BORDER));
            content = content
                .child(controls)
                .child(sk::hint(status))
                .child(
                    col()
                        .key(binding.native_table_key())
                        .w_full()
                        .h(410.0)
                        .min_h(0.0)
                        .shrink()
                        .child(native_table),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            sk::button_enabled(
                                "api-models-use",
                                s.t(tr::api_model_use()),
                                None,
                                true,
                                read.selected().is_some(),
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.api_probe_intent(binding, ProbeIntent::Use);
                            })
                            .build(),
                        )
                        .child(
                            sk::button_enabled(
                                "api-models-copy",
                                s.t(tr::api_models_copy()),
                                None,
                                false,
                                count > 0,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                                if let Some(value) = s.api_probe_copy_at(binding) {
                                    tx.copy(value);
                                }
                            })
                            .build(),
                        )
                        .child(spacer())
                        .child(
                            sk::button(
                                "api-models-close",
                                s.t(tr::api_close()),
                                None,
                                false,
                                std::convert::identity,
                            )
                            .on_press(move |s: &mut State| {
                                s.api_probe_intent(binding, ProbeIntent::Close);
                            })
                            .build(),
                        ),
                );
            s.t(tr::api_models_loaded())
        }
    };
    Dialog::new("api-probe", title)
        .width(if result.is_ok() { 1100.0 } else { 480.0 })
        .fit()
        .open(true)
        .close_label(s.t(tr::api_close()))
        .on_close(move |s: &mut State| {
            s.api_probe_intent(binding, ProbeIntent::Close);
        })
        .child(content)
        .build(&sk::form_kit(), layer);
}

//! The active PyQt MessageProcessingDialog, projected from an isolated preset draft.
use super::super::{
    api_state::PipelineIntent, settings_kit as sk, state::State, strings as tr, theme::*,
};
use rune::{El, ScrollSpec, col, el, row};
use rune_kit::headless::SelectOption;

pub(super) fn view(s: &State, layer: &mut Vec<El>) {
    let Some(dialog) = s.api_pipeline_read() else {
        return;
    };
    let mut popups = Vec::new();
    let title = s.t(tr::api_pipeline());
    let header = row()
        .gap(12.0)
        .items_center()
        .child(
            el().size(44.0, 44.0)
                .radius(12.0)
                .fill(c(SETTINGS_HEADING_BG))
                .center()
                .child(sk::glyph('\u{f1de}', 26.0, ACCENT)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(label(title.clone(), 21.0, 600.0, TEXT))
                .child(label(s.t(tr::pipeline_steps()), 12.0, 400.0, MUTED).wrap()),
        );
    let available = dialog.choice.is_some();
    let choice = dialog
        .choice
        .map(|kind| s.t(tr::transform_title(kind)))
        .unwrap_or_else(|| "—".into());
    let trigger = sk::field_trigger(s, "api-transform-choice-value", choice, None).h(40.0);
    let options = dialog
        .available()
        .map(|kind| SelectOption::new(kind.id(), s.t(tr::transform_title(kind))));
    let binding = dialog.binding;
    let select = sk::form_select(
        "api-transform-choice",
        trigger,
        s.t(tr::pipeline_add()),
        dialog.choice.map(|kind| kind.id()),
        options,
        available,
        460.0,
    )
    .open(dialog.popup_open)
    .on_toggle(move |s: &mut State| {
        s.api_pipeline_intent(binding, PipelineIntent::ToggleChoice);
    })
    .on_close(move |s: &mut State| {
        s.api_pipeline_intent(binding, PipelineIntent::CloseChoice);
    })
    .on_choose(move |s: &mut State, id, _| {
        s.api_pipeline_intent(binding, PipelineIntent::Choose(id));
    });
    let add = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(select.build(&mut popups)))
        .child(
            sk::button_enabled(
                "api-transform-add",
                s.t(tr::pipeline_add()),
                Some('\u{f067}'),
                true,
                available,
                |visual| visual.h(40.0),
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Add);
            })
            .build(),
        );
    let help = dialog
        .help
        .map(|kind| s.t(tr::transform_help(kind)))
        .unwrap_or_default();
    let explain = col()
        .w_full()
        .gap(8.0)
        .child(label(s.t(tr::pipeline_help()), 13.0, 600.0, TEXT))
        .child(
            col()
                .key(format!(
                    "api-transform-help-{}",
                    dialog.help.map(|k| k.id()).unwrap_or("none")
                ))
                .w_full()
                .h(150.0)
                .radius(9.0)
                .border(1.0, c(SETTINGS_BORDER))
                .fill(c(SETTINGS_ASR_ROW))
                .padding(10.0)
                .scroll(ScrollSpec::default())
                .child(label(help, 12.0, 400.0, TEXT).wrap().w_full()),
        );
    let order = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            sk::ink(format!(
                "{} · {}",
                s.t(tr::pipeline_order()),
                dialog.items.len()
            ))
            .grow(1.0),
        )
        .child(
            sk::button_enabled(
                "api-transform-up",
                String::new(),
                Some('\u{f062}'),
                false,
                dialog.selected.is_some_and(|i| i > 0),
                |visual| visual.w(36.0).label(s.t(tr::api_move_up())),
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Move(-1));
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "api-transform-down",
                String::new(),
                Some('\u{f063}'),
                false,
                dialog.selected.is_some_and(|i| i + 1 < dialog.items.len()),
                |visual| visual.w(36.0).label(s.t(tr::api_move_down())),
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Move(1));
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "api-transform-remove",
                String::new(),
                Some('\u{f2ed}'),
                false,
                dialog.selected.is_some(),
                |visual| visual.w(36.0).label(s.t(tr::pipeline_remove())),
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Remove);
            })
            .build(),
        );
    let list = if dialog.items.is_empty() {
        col()
            .w_full()
            .min_h(0.0)
            .child(sk::hint(s.t(tr::pipeline_empty())))
    } else {
        use rune_kit::headless::{RadioGroup, RadioItem};
        let cards = RadioGroup::new("api-transform-choices")
            .container(col().w_full().gap(8.0))
            .label(s.t(tr::pipeline_steps()))
            .selected_opt(dialog.selected)
            .items(dialog.items.iter().enumerate().map(|(i, item)| {
                let kind = item.kind();
                let selected = dialog.selected == Some(i);
                let title = s.t(tr::transform_title(kind));
                RadioItem::new(i.to_string(), title.clone()).visual(
                    row()
                        .key(format!("api-transform-step-{i}"))
                        .w_full()
                        .min_h(78.0)
                        .radius(10.0)
                        .border(1.0, c(if selected { ACCENT } else { SETTINGS_BORDER }))
                        .fill(c(SETTINGS_ASR_ROW))
                        .px(14.0)
                        .py(10.0)
                        .gap(14.0)
                        .items_center()
                        .child(el().w(22.0).center().child(label(
                            (i + 1).to_string(),
                            17.0,
                            600.0,
                            ACCENT,
                        )))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(4.0)
                                .child(label(title, 13.0, 600.0, TEXT).wrap())
                                .child(
                                    label(s.t(tr::transform_description(kind)), 12.0, 400.0, MUTED)
                                        .wrap(),
                                ),
                        ),
                )
            }))
            .on_select(move |s: &mut State, i, _| {
                s.api_pipeline_intent(binding, PipelineIntent::Select(i));
            })
            .build();
        col()
            .key("api-transform-list")
            .w_full()
            .h((dialog.items.len().min(3) * 86) as f32)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(cards)
    };
    let footer = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            sk::button_enabled(
                "api-transform-reset",
                s.t(tr::pipeline_reset()),
                Some('\u{f2ea}'),
                false,
                dialog.can_reset,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Reset);
            })
            .build(),
        )
        .child(spacer())
        .child(
            sk::button(
                "api-transform-cancel",
                s.t(tr::pipeline_cancel()),
                None,
                false,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Cancel);
            })
            .build(),
        )
        .child(
            sk::button_enabled(
                "api-transform-apply",
                s.t(tr::pipeline_apply()),
                Some('\u{f00c}'),
                true,
                dialog.can_apply,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.api_pipeline_intent(binding, PipelineIntent::Apply);
            })
            .build(),
        );
    let body = col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .gap(16.0)
        .child(header)
        .child(add)
        .child(explain)
        .child(order)
        .child(list);
    let panel = col()
        .key("api-transform-dialog")
        .role("dialog")
        .label(title)
        .w_full()
        .max_w(740.0)
        .min_h(0.0)
        .shrink()
        .radius(12.0)
        .fill(c(BACKGROUND))
        .border(1.0, c(SETTINGS_BORDER))
        .padding(22.0)
        .gap(16.0)
        .child(
            col()
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
        .child(footer)
        .modal(false, move |s: &mut State| {
            s.api_pipeline_intent(binding, PipelineIntent::Cancel);
        });
    layer.push(
        el().key("api-transform-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(sk::form_kit().c.scrim)
            .a11y_hidden(),
    );
    layer.push(
        col()
            .key("api-transform-layer")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(16.0)
            .center()
            .child(panel),
    );
    layer.extend(popups);
}

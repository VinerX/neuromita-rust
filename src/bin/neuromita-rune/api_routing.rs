//! PyQt OpenRouter routing section. The draft is saved with the preset revision.
use super::{settings_kit as sk, state::State, strings as tr, theme::*};
use rune::{El, col, el, row};
use rune_kit::headless::SelectOption;

use super::{
    api_state::{ApiSection, RoutingIntent},
    features::presets::routing::{Choice, Field, Flag},
};

fn checkbox(s: &State, flag: Flag, key: &str, title: String, enabled: bool) -> El {
    let checked = s.api_routing_read().flag(flag);
    let binding = s.api_section_binding(ApiSection::Routing);
    let visual = row()
        .key(key)
        .min_h(26.0)
        .gap(8.0)
        .items_center()
        .child(
            el().size(18.0, 18.0)
                .radius(4.0)
                .border(1.0, c(SETTINGS_FIELD_BORDER))
                .fill(c(if checked { ACCENT } else { SETTINGS_FIELD }))
                .center()
                .children(checked.then(|| sk::glyph('\u{f00c}', 11.0, TEXT))),
        )
        .child(
            label(
                title.clone(),
                12.0,
                400.0,
                if enabled { TEXT } else { MUTED },
            )
            .wrap(),
        );
    rune_kit::headless::Checkbox::new(checked, visual)
        .label(title)
        .disabled(!enabled)
        .on_toggle(move |s: &mut State| {
            s.api_routing_intent(binding, RoutingIntent::Toggle(flag, checked));
        })
        .build()
}
fn field(s: &State, f: Field, title: &str, hint: &str, enabled: bool) -> El {
    let binding = s.api_section_binding(ApiSection::Routing);
    sk::line_edit_opt(
        s.api_routing_read().field(f),
        &format!("api-routing-{}", f.id()),
        title,
        hint.into(),
        enabled,
        move |s: &mut State| s.api_routing_field_at(binding, f),
    )
}
fn labeled_row(title: String, value: El) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .py(2.0)
        .items_center()
        .child(label(title, 12.0, 400.0, TEXT).w(140.0).wrap())
        .child(col().grow(1.0).min_w(0.0).child(value))
}
fn choice(
    s: &State,
    f: Choice,
    title: String,
    key: &'static str,
    choices: Vec<String>,
    enabled: bool,
    layer: &mut Vec<El>,
) -> El {
    let index = s.api_routing_read().choice(f);
    let trigger = sk::field_trigger(s, &format!("{key}-value"), choices[index].clone(), None);
    let len = choices.len();
    let options = choices
        .into_iter()
        .enumerate()
        .map(|(i, label)| SelectOption::new(i.to_string(), label));
    let binding = s.api_section_binding(ApiSection::Routing);
    let popup = s.api_routing_read().picker(f).epoch();
    let select = sk::form_select(
        key,
        trigger,
        title.clone(),
        Some(&index.to_string()),
        options,
        enabled,
        180.0,
    )
    .open(s.api_routing_read().picker(f).is_open())
    .on_toggle(move |s: &mut State| {
        s.api_routing_intent(binding, RoutingIntent::Open(f, popup));
    })
    .on_close(move |s: &mut State| {
        s.api_routing_intent(binding, RoutingIntent::Close(f, popup));
    })
    .on_choose(move |s: &mut State, id, _| {
        if let Ok(i) = id.parse::<usize>()
            && i < len
        {
            s.api_routing_intent(binding, RoutingIntent::Choose(f, popup, i));
        }
    });
    labeled_row(title, select.build(layer))
}

pub(super) fn view(s: &State, enabled: bool, layer: &mut Vec<El>) -> El {
    let mut body = col()
        .w_full()
        .gap(4.0)
        .child(sk::hint(s.t(tr::routing_note())))
        .child(checkbox(
            s,
            Flag::Enabled,
            "api-routing-enabled",
            s.t(tr::routing_enabled()),
            enabled,
        ))
        .child(checkbox(
            s,
            Flag::TailSystem,
            "api-routing-tail-system",
            s.t(tr::routing_tail_system()),
            enabled,
        ));
    for (f, title, hint) in [
        (
            Field::Order,
            s.t(tr::routing_order()),
            "together, fireworks, groq",
        ),
        (Field::Only, s.t(tr::routing_only()), "together, groq"),
        (Field::Ignore, s.t(tr::routing_ignore()), "azure"),
        (
            Field::Quantizations,
            s.t(tr::routing_quantizations()),
            "fp8, int8",
        ),
    ] {
        body = body.child(labeled_row(
            title.clone(),
            field(s, f, &title, hint, enabled),
        ));
    }
    body = body
        .child(choice(
            s,
            Choice::Sort,
            s.t(tr::routing_sort()),
            "api-routing-sort",
            vec![
                s.t(tr::routing_default()),
                s.t(tr::routing_price()),
                s.t(tr::routing_latency()),
                s.t(tr::routing_throughput()),
            ],
            enabled,
            layer,
        ))
        .child(choice(
            s,
            Choice::DataCollection,
            s.t(tr::routing_data_collection()),
            "api-routing-data",
            vec![
                s.t(tr::routing_default()),
                s.t(tr::routing_allow()),
                s.t(tr::routing_deny()),
            ],
            enabled,
            layer,
        ));
    let flags = row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(checkbox(
            s,
            Flag::Fallbacks,
            "api-routing-fallbacks",
            s.t(tr::routing_fallbacks()),
            enabled,
        ))
        .child(checkbox(
            s,
            Flag::RequireParameters,
            "api-routing-require-parameters",
            s.t(tr::routing_require_parameters()),
            enabled,
        ))
        .child(checkbox(
            s,
            Flag::Zdr,
            "api-routing-zdr",
            s.t(tr::routing_zdr()),
            enabled,
        ));
    body = body.child(flags).child(sk::hint("Max price ($)"));
    let prices = row().w_full().gap(8.0).items_center().children(
        [
            Field::Prompt,
            Field::Completion,
            Field::Request,
            Field::Image,
        ]
        .into_iter()
        .map(|f| {
            col()
                .grow(1.0)
                .max_w(90.0)
                .min_w(0.0)
                .child(field(s, f, f.id(), f.id(), enabled))
        }),
    );
    body = body.child(prices);
    sk::collapsible(
        s,
        "api-routing",
        s.t(tr::api_routing()),
        None,
        '\u{f1de}',
        false,
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::features::presets::routing::RoutingDraft;
    use neuromita::generation::openrouter_routing::{MaxPrice, OpenRouterRouting};

    #[test]
    fn routing_draft_retains_disabled_values_and_rejects_bad_price() {
        let policy = OpenRouterRouting {
            order: vec!["together".into()],
            max_price: MaxPrice {
                audio: Some(0.15),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut draft = RoutingDraft::default();
        draft.load(Some(&policy));
        assert!(!draft.dirty(Some(&policy)));
        draft
            .field_mut(Field::Order)
            .unwrap()
            .replace_text("groq, together, groq");
        draft.field_mut(Field::Prompt).unwrap().replace_text("0,05");
        let saved = draft.edit().unwrap();
        assert!(!saved.enabled);
        assert_eq!(saved.order, ["groq", "together"]);
        assert_eq!(saved.max_price.prompt, Some(0.05));
        assert_eq!(saved.max_price.audio, Some(0.15));
        draft.field_mut(Field::Prompt).unwrap().replace_text("-1");
        assert!(draft.dirty(Some(&policy)));
        assert!(draft.edit().is_err());
    }
}

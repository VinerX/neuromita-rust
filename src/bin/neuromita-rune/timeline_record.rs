//! Read-only inspection of a visible message projection. No database access.
use super::{settings_kit as sk, state::State, theme::*};
use neuromita::timeline::domain::ProjectedMessage;
use rune::{El, ScrollSpec, col, row};
use uuid::Uuid;

pub(super) fn local(s: &State, ru: &str, en: &str) -> String {
    if s.locale.as_str() == "ru" {
        ru.into()
    } else {
        en.into()
    }
}

fn columns(m: &ProjectedMessage) -> Vec<(&'static str, String)> {
    let mut values = vec![
        ("event_id", m.event_id.0.to_string()),
        ("message_id", m.message_id.clone()),
        ("sequence", m.sequence.to_string()),
        ("learned_at", m.learned_at.to_string()),
        ("occurred_at_unix_ms", m.occurred_at_unix_ms.to_string()),
        ("kind", format!("{:?}", m.kind)),
        ("role", format!("{:?}", m.role)),
    ];
    for (key, value) in [
        ("speaker", m.speaker.clone()),
        ("external_message_id", m.external_message_id.clone()),
        ("request_id", m.request_id.map(|id| id.0.to_string())),
        (
            "diagnostic_request_id",
            m.diagnostic_request_id.map(|id| id.0.to_string()),
        ),
    ] {
        if let Some(value) = value {
            values.push((key, value));
        }
    }
    values
}

pub(super) fn matches(m: &ProjectedMessage, lowercase_query: &str) -> bool {
    if let Some(value) = lowercase_query.strip_prefix("request_id=") {
        return Uuid::parse_str(value).is_ok_and(|id| {
            [m.request_id, m.diagnostic_request_id]
                .into_iter()
                .flatten()
                .any(|key| key.0 == id)
        });
    }
    let contains = |text: &str| text.to_lowercase().contains(lowercase_query);
    lowercase_query.is_empty()
        || contains(&m.content)
        || columns(m)
            .iter()
            .any(|(key, value)| contains(key) || contains(value))
        || m.fields
            .iter()
            .any(|(key, value)| contains(key) || contains(&value.to_string()))
}

pub(super) fn detail(s: &State, branch: Uuid, m: &ProjectedMessage) -> El {
    let cell = |key: &str, value: &str| {
        row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(
                label(key, 12.0, 600.0, MUTED)
                    .w(164.0)
                    .wrap_anywhere()
                    .selectable(true),
            )
            .child(
                label(value, 13.0, 400.0, TEXT)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap_anywhere()
                    .selectable(true),
            )
    };
    col()
        .key(format!("timeline-detail-{}", m.event_id.0))
        .w_full()
        .gap(6.0)
        .padding(10.0)
        .scroll(ScrollSpec::default())
        .child(sk::hint(local(
            s,
            "Видимые данные Timeline · только чтение",
            "Visible Timeline data · read only",
        )))
        .child(cell("branch_id", &branch.to_string()))
        .children(columns(m).into_iter().map(|(key, value)| cell(key, &value)))
        .child(cell("content", &m.content))
        .children(m.fields.iter().map(|(key, value)| {
            cell(
                &format!("fields.{key}"),
                &serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
            )
        }))
}

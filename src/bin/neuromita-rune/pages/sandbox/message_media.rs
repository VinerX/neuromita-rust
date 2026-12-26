//! PyQt ImageWidget and ImageSeriesWidget counterparts.
use crate::desktop::{
    features::chat::media::{ThumbnailKey, image_keys},
    sandbox_messages::MessageScope,
    settings_kit as sk,
    state::State,
    theme::*,
};
use neuromita::localization::i18n;
use neuromita::{
    presentation::ConversationSnapshot,
    timeline::domain::{MessageRole, ProjectedMessage},
};
use rune::{El, SurfaceFit, col, el, row};

pub(super) fn album_icon(count: usize, images: Option<&[rune::Image]>) -> El {
    let count = count.clamp(1, 3);
    let mut icon = el().size(24.0 + (count - 1) as f32 * 7.0, 26.0);
    for i in (0..count).rev() {
        let mut frame = el()
            .size(22.0, 22.0)
            .pin(Some(i as f32 * 7.0), Some(i as f32), None, None)
            .radius(5.0)
            .clip_rounded(5.0)
            .fill(c(CONTROL))
            .border(1.0, c(ACCENT_BORDER))
            .opacity(1.0 - i as f32 * 0.23);
        if let Some(image) = images
            .and_then(|v| v.get(i))
            .filter(|img| img.is_ready() && img.error().is_none())
        {
            frame = frame.pixels_fit(image.pixels(), SurfaceFit::Fit);
        } else {
            frame = frame.center().child(sk::glyph('\u{f03e}', 11.0, MUTED));
        }
        icon = icon.child(frame);
    }
    icon
}

pub(super) fn images(message: &ProjectedMessage) -> Vec<ThumbnailKey> {
    image_keys(message)
}

pub(super) fn tile(
    s: &State,
    snapshot: &ConversationSnapshot,
    key: ThumbnailKey,
    series: bool,
) -> El {
    let cached = s.message_thumbnail(&key);
    let image = cached.and_then(|v| v.as_ref().ok());
    let dimensions = if series { [128.0, 80.0] } else { [44.0, 36.0] };
    let id = key.event;
    let part = key.part;
    let scope = MessageScope::new(s, snapshot);
    let publication = series.then(|| s.message_expansion(id, true));
    let failed =
        cached.is_some_and(|v| v.is_err()) || image.is_some_and(|img| img.error().is_some());
    let mut tile = el()
        .size(dimensions[0], dimensions[1])
        .min_w(0.0)
        .shrink()
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(c("#00000026"))
        .center();
    if let Some(image) = image.filter(|img| img.is_ready() && img.error().is_none()) {
        tile = tile.pixels_fit(image.pixels(), SurfaceFit::Fit);
    } else {
        tile = tile.child(sk::glyph(
            if failed { '\u{f071}' } else { '\u{f03e}' },
            16.0,
            if failed { DANGER } else { MUTED },
        ));
    }
    let control = if series {
        tile
    } else {
        row()
            .w_fit()
            .min_w(0.0)
            .gap(7.0)
            .items_center()
            .radius(7.0)
            .px(3.0)
            .py(3.0)
            .fill(c("#00000026"))
            .hover_fill(c(CONTROL))
            .child(tile)
            .child(label(
                s.t(i18n("rune.chat-panel.image", "Изображение")),
                12.0,
                500.0,
                TEXT,
            ))
            .child(sk::glyph('\u{f08e}', 10.0, MUTED))
    };
    let title = if failed {
        s.t(i18n(
            "rune.chat-panel.load-failed-open-image",
            "Ошибка загрузки; открыть изображение",
        ))
    } else {
        s.t(i18n("rune.chat-panel.open-image", "Открыть изображение"))
    };
    let visible_key = key.clone();
    rune_kit::headless::Button::new(
        control
            .key(format!("sandbox-attachment-{}-{part}", id.0))
            .help(&title),
    )
    .label(title)
    .disabled(!s.sandbox_connected())
    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
        if !s.message_image_open(scope, &key, publication) {
            tx.live_only();
        }
    })
    .build()
    .on_visible(move |s: &mut State, visible, _| {
        s.message_tile_visibility(scope, visible_key.clone(), publication, visible)
    })
}

pub(super) fn series_card(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
    keys: Vec<ThumbnailKey>,
) -> El {
    let id = message.event_id;
    let scope = MessageScope::new(s, snapshot);
    let publication = s.message_expansion(id, true);
    let expanded = publication.value();
    let title = format!(
        "{} · {} {}",
        s.t(i18n("rune.chat-panel.image-sequence", "Серия изображений")),
        keys.len(),
        s.t(i18n("rune.chat-panel.frames", "кадров"))
    );
    let visual = row()
        .key(format!("sandbox-image-series-toggle-{}", id.0))
        .w_full()
        .min_h(34.0)
        .gap(8.0)
        .items_center()
        .radius(7.0)
        .px(5.0)
        .hover_fill(c(CONTROL))
        .child(album_icon(keys.len(), None))
        .child(label(&title, 12.0, 550.0, TEXT).grow(1.0).min_w(0.0).wrap())
        .child(sk::glyph(
            if expanded { '\u{f077}' } else { '\u{f078}' },
            10.0,
            MUTED,
        ));
    let expected = keys.clone();
    let header = rune_kit::headless::Button::new(visual)
        .label(title)
        .expanded(expanded)
        .controls(format!("sandbox-image-series-strip-{}", id.0))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if s.message_series_toggle(scope, id, &expected, publication) {
                tx.keep_on_screen(format!("sandbox-image-series-toggle-{}", id.0));
            } else {
                tx.live_only();
            }
        })
        .build();
    let card = col()
        .key(format!("sandbox-image-series-{}", id.0))
        .w_full()
        .min_w(0.0)
        .shrink()
        .padding(5.0)
        .gap(5.0)
        .radius(9.0)
        .fill(c(PANEL))
        .border(1.0, c(BORDER))
        .child(header);
    let mut card = if expanded {
        super::messages::bubble_limit(s, card, 0.0)
    } else {
        let width = s.settings.as_ref().map_or(600, |v| {
            v.values.interface.chat_presentation.max_bubble_width
        });
        card.max_w(if width == 0 {
            250.0
        } else {
            f32::from(width.min(250))
        })
    };
    if expanded {
        let frames = row()
            .gap(8.0)
            .children(keys.into_iter().enumerate().map(|(i, key)| {
                let caption = message
                    .fields
                    .get("tv_observation")
                    .and_then(|tv| tv["frame_times_seconds"].get(i))
                    .and_then(serde_json::Value::as_f64)
                    .map_or_else(
                        || (i + 1).to_string(),
                        |time| format!("{time:.1} {}", s.t(i18n("rune.media.seconds", "с"))),
                    );
                col()
                    .w(128.0)
                    .gap(4.0)
                    .items_center()
                    .child(tile(s, snapshot, key, true))
                    .child(label(caption, 11.0, 500.0, "#e4dce9"))
            }));
        card = card.child(
            col()
                .key(format!("sandbox-image-series-strip-{}", id.0))
                .w_full()
                .min_w(0.0)
                .h(110.0)
                .scroll_x()
                .child(frames),
        );
    }
    card
}

pub(super) fn series(
    s: &State,
    snapshot: &ConversationSnapshot,
    message: &ProjectedMessage,
    keys: Vec<ThumbnailKey>,
) -> El {
    let card = series_card(s, snapshot, message, keys);
    let line = row().w_full().gap(8.0).py(4.0);
    match message.role {
        MessageRole::User => line.pr(44.0).child(spacer()).child(card),
        MessageRole::Assistant => line.pl(44.0).child(card).child(spacer()),
        MessageRole::System => line.child(spacer()).child(card).child(spacer()),
    }
}

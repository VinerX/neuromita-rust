//! Speech view contributions consume only their own read models and native Rune callback handles.
use crate::desktop::{
    components::control_visuals::{glyph, icon_button},
    theme::{ACCENT, MUTED, PANEL, TEXT, c, label},
};
use rune::{
    EditLens, El, KeyHandler, LiveText, TextEdit, TextStyle, TxHandler, col, row, text_input,
};

pub(in crate::desktop) struct ReviewView<'a> {
    pub text: &'a TextEdit,
    pub revision: u64,
    pub pending: bool,
    pub title: String,
    pub confirm_title: String,
    pub confirm_enabled: bool,
    pub edit: EditLens,
    pub key: KeyHandler,
    pub confirm: TxHandler,
}

pub(in crate::desktop) enum TranscriptView<'a> {
    Review(ReviewView<'a>),
    Partial {
        title: String,
        text: &'a str,
        live: &'a LiveText,
    },
}

pub(in crate::desktop) fn transcript_strip(
    key: &str,
    view: TranscriptView<'_>,
    border: &str,
) -> El {
    let frame = col()
        .key(format!("{key}-strip"))
        .w_full()
        .gap(2.0)
        .px(10.0)
        .py(7.0)
        .radius(11.0)
        .fill(c(PANEL))
        .border(1.0, c(border));
    match view {
        TranscriptView::Review(review) => {
            let input = text_input(review.text, TextStyle::new(13.0, 450.0))
                .key(format!("{key}-review-{}", review.revision))
                .label(&review.title)
                .w_full()
                .min_w(0.0)
                .min_h(27.0)
                .color(c(TEXT))
                .wrap_anywhere()
                .disabled(review.pending)
                .on_edit_handler(review.edit)
                .on_input_key_handler(review.key);
            frame.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(1.0)
                            .child(label(review.title, 10.0, 600.0, MUTED))
                            .child(rune::auto_grow(input, 1, 3).max_h(64.0).min_h(27.0)),
                    )
                    .child(
                        icon_button(
                            &format!("{key}-confirm"),
                            review.confirm_title,
                            '\u{f00c}',
                            32.0,
                            review.confirm_enabled,
                            review.confirm_enabled,
                        )
                        .on_press(review.confirm)
                        .build(),
                    ),
            )
        }
        TranscriptView::Partial { title, text, live } => frame
            .key(format!("{key}-partial"))
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .child(glyph('\u{f130}', 11.0, ACCENT))
                    .child(label(title, 10.0, 600.0, ACCENT)),
            )
            .child(
                label(text, 13.0, 450.0, MUTED)
                    .wrap()
                    .max_h(64.0)
                    .clip_rounded(0.0)
                    .key(format!("{key}-partial-text"))
                    .live_text_reflow(live),
            ),
    }
}

pub(in crate::desktop) fn microphone_button(
    key: &str,
    title: String,
    enabled: bool,
    active: bool,
    toggle: TxHandler,
) -> El {
    let title = if active {
        title
    } else {
        format!("{title} (VAD)")
    };
    icon_button(key, title, '\u{f130}', 32.0, enabled, active)
        .on_press(toggle)
        .build()
}

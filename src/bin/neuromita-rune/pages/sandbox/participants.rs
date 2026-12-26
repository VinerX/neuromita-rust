//! Chronological conversation boundaries, independent of the selected model context.
use crate::desktop::{settings_kit as sk, state::State, strings, theme::*};
use neuromita::localization::i18n;
use neuromita::{character::character_definition, timeline::conversation::ConversationSpeaker};
use rune::{Anim, El, Transition, el, row};
use std::collections::BTreeSet;

type Participants = BTreeSet<ConversationSpeaker>;

pub(super) fn marker(s: &State, key: String, participants: &Participants, active: bool) -> El {
    let names = participants
        .iter()
        .map(|id| match id {
            ConversationSpeaker::Player => s.t(strings::chat_you()),
            ConversationSpeaker::Character(id) => s.t(character_definition(*id).name),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let title = format!(
        "{}: {names}",
        s.t(i18n("rune.chat-panel.participants", "Участники"))
    );
    let line = if active { "#CE60918C" } else { "#9D9BAB40" };
    let ink = if active { "#F7A4CF" } else { "#A6A5B5" };
    row()
        .key(key)
        .w_full()
        .min_h(32.0)
        .gap(9.0)
        .items_center()
        .py(4.0)
        .no_scroll_anchor()
        .frame_motion(Anim::INSTANT)
        .transition(Transition::opacity())
        .child(el().grow(1.0).min_w(0.0).h(1.0).fill(c(line)))
        .child(
            row()
                .w_fit()
                .max_w(480.0)
                .shrink()
                .min_w(0.0)
                .min_h(24.0)
                .px(9.0)
                .py(4.0)
                .radius(12.0)
                .gap(6.0)
                .items_center()
                .key(if active {
                    "sandbox-participants-current"
                } else {
                    "sandbox-participants-label"
                })
                .fill(c(if active { "#392137" } else { "#171825" }))
                .child(sk::glyph('\u{f0c0}', 11.0, ink))
                .child(label(title, 11.0, 600.0, ink).wrap()),
        )
        .child(el().grow(1.0).min_w(0.0).h(1.0).fill(c(line)))
}

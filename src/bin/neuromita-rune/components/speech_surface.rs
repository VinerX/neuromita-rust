//! Typed application bindings for shared Speech view contributions. No domain state here.
use crate::desktop::{
    features::speech::view::{self, ReviewView, TranscriptView},
    state::{ChatTranscriptRead, State},
};
use neuromita::localization::i18n;
use rune::{EditLens, El, Key, KeyHandler, TxHandler};

pub(in crate::desktop) fn transcript_strip(s: &State, border: &str) -> Option<El> {
    let content = match s.chat_transcript_read()? {
        ChatTranscriptRead::Review {
            text,
            revision,
            pending,
            scope,
            confirm_enabled,
        } => TranscriptView::Review(ReviewView {
            text,
            revision,
            pending,
            title: s.t(i18n(
                "rune.library.speech.recognized-text",
                "Распознанный текст",
            )),
            confirm_title: s.t(i18n(
                "rune.library.speech.add-to-input",
                "Добавить в поле ввода",
            )),
            confirm_enabled,
            edit: EditLens::new_opt(move |s: &mut State| s.speech_review_edit(scope)),
            key: KeyHandler::new(move |s: &mut State, ev, tx| {
                if ev.mods.shift || ev.mods.ctrl || ev.mods.cmd || ev.mods.alt {
                    return false;
                }
                match ev.key {
                    Key::Enter => {
                        if !tx.key_repeat() {
                            s.resolve_speech_review(scope, true);
                        }
                        true
                    }
                    Key::Escape => {
                        if !tx.key_repeat() {
                            s.resolve_speech_review(scope, false);
                        }
                        true
                    }
                    _ => false,
                }
            }),
            confirm: TxHandler::new(move |s: &mut State, _| s.resolve_speech_review(scope, true)),
        }),
        ChatTranscriptRead::Partial { text, live } => TranscriptView::Partial {
            title: s.t(i18n(
                "rune.library.speech.partial-transcript",
                "Распознавание · предварительный текст",
            )),
            text,
            live,
        },
    };
    Some(view::transcript_strip("sandbox-asr", content, border))
}

pub(in crate::desktop) fn microphone(s: &State) -> El {
    let read = s.chat_microphone_read();
    let binding = read.binding;
    view::microphone_button(
        "sandbox-microphone",
        if read.active {
            s.t(i18n(
                "rune.library.speech.stop-input",
                "Остановить голосовой ввод",
            ))
        } else {
            s.t(i18n(
                "rune.library.speech.start-input",
                "Начать голосовой ввод",
            ))
        },
        binding.is_some(),
        read.active,
        TxHandler::new(move |s: &mut State, tx| {
            if !s.chat_microphone_intent(binding) {
                tx.live_only();
            }
        }),
    )
}

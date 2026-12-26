//! Presentation of the shared GameLink DSP cache and explicit music scope.
use super::{State, button, i18n, sk};
use crate::desktop::features::beat_cache::Action;
use neuromita::settings::BeatSettings;
use rune::{El, col, row};

pub(super) fn view(s: &State, v: &BeatSettings) -> El {
    let ui = s.beat_read();
    let busy = ui.busy;
    let editable = ui.editable;
    let live = ui.live;
    let expected = v.clone();
    let scope = ui.scope;
    let folder_scope = ui.folder_scope;
    let section = ui.section;
    let title = s.t(i18n(
        "rune.standard.beats.enable-beat-synchronization",
        "Синхронизация покачивания от бита",
    ));
    let current = v
        .media_root
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| s.t(i18n("rune.standard.not-selected", "Не выбрана")));
    let mut body = col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .min_h(26.0)
                .items_center()
                .gap(10.0)
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(sk::ink(title.clone()).wrap()),
                )
                .child(sk::switch_control(
                    "beats-enable",
                    title,
                    v.enabled,
                    v.media_root.is_some() && editable,
                    move |s| s.beat_action(scope, Action::Toggle),
                )),
        )
        .child(sk::value_row(
            s.t(i18n(
                "rune.standard.beats.processing-backend",
                "Режим обработки",
            )),
            "DSP (WAV)".into(),
        ))
        .child(sk::hint(s.t(i18n(
            "rune.standard.beats.auto-description",
            "Auto использует нативный DSP. Beat This и Librosa пока не подключены.",
        ))))
        .child(sk::value_row(
            s.t(i18n(
                "rune.standard.beats.music-directory",
                "Музыкальная папка",
            )),
            current,
        ))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    sk::button_enabled(
                        "beats-folder",
                        s.t(i18n("rune.standard.beats.choose-folder", "Выбрать папку")),
                        None,
                        false,
                        editable && !ui.folder_pending,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.choose_beat_folder(folder_scope, expected.clone(), tx);
                    })
                    .build(),
                )
                .child(button(
                    s,
                    "beats-clear",
                    s.t(i18n("rune.standard.beats.clear", "Сбросить")),
                    editable && v.media_root.is_some(),
                    move |s| s.beat_action(scope, Action::Clear),
                )),
        )
        .child(button(
            s,
            "game-open-hub",
            "AI Hub".into(),
            true,
            move |s| s.beat_open_hub(section),
        ));
    let mut cache = col().w_full().gap(8.0);
    if let Some(Ok(view)) = ui.view {
        let status = if view.enabled != v.enabled || view.media_root != v.media_root {
            s.t(i18n(
                "rune.standard.beats.refresh-status",
                "Обновите статус",
            ))
        } else if view.ready {
            s.t(i18n("rune.standard.beats.ready", "Готов"))
        } else if v.enabled {
            s.t(i18n(
                "rune.standard.beats.directory-unavailable",
                "Папка недоступна",
            ))
        } else {
            s.t(super::strings::settings_off())
        };
        cache = cache
            .child(sk::value_row(
                s.t(i18n("rune.standard.beats.status", "Статус")),
                status,
            ))
            .child(sk::value_row(
                s.t(i18n("rune.standard.beats.cache-entries", "Записей в кеше")),
                view.stats.entries.to_string(),
            ))
            .child(sk::value_row(
                s.t(i18n("rune.standard.beats.cache-size", "Размер кеша")),
                format!("{:.1} KiB", view.stats.bytes as f64 / 1024.0),
            ));
        cache = cache.child(
            sk::button_enabled(
                "beats-cache-open",
                s.t(i18n(
                    "rune.standard.beats.open-cache-folder",
                    "Открыть папку кеша",
                )),
                None,
                false,
                live && !busy && !ui.cache_folder_pending,
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.open_beat_cache_folder_at(scope, tx)
            })
            .build(),
        );
    } else if let Some(Err(e)) = ui.view {
        cache = cache.child(sk::hint(e.clone()));
    } else {
        cache = cache.child(sk::hint(s.t(i18n(
            "rune.standard.beats.cache-unavailable",
            "Статистика ещё не получена.",
        ))));
    }
    cache = cache.child(
        row()
            .w_full()
            .gap(8.0)
            .child(button(
                s,
                "beats-refresh",
                s.t(i18n("rune.standard.beats.refresh", "Обновить")),
                live && !busy,
                move |s| s.beat_action(scope, Action::Refresh),
            ))
            .child(button(
                s,
                "beats-index",
                s.t(i18n(
                    "rune.standard.beats.index-wav-files",
                    "Индексировать WAV",
                )),
                live && editable && v.enabled && !busy,
                move |s| s.beat_action(scope, Action::Index),
            )),
    );
    if let Some(ticket) = ui.cancel_ticket {
        cache = cache.child(button(
            s,
            "beats-cancel",
            if ui.cancelling {
                s.t(i18n("rune.standard.beats.cancelling", "Отмена…"))
            } else {
                s.t(i18n("rune.standard.beats.cancel", "Отменить"))
            },
            live && !ui.cancelling,
            move |s| s.beat_action(scope, Action::Cancel(ticket)),
        ));
    }
    if let Some(progress) = ui.progress {
        cache = cache.child(
            row()
                .min_h(26.0)
                .gap(10.0)
                .items_center()
                .child(
                    sk::ink(s.t(i18n(
                        "rune.standard.beats.processed-hits-generated-failed",
                        "Обработано / из кеша / новых / ошибок",
                    )))
                    .grow(1.0)
                    .wrap(),
                )
                .child(
                    sk::ink(progress.get().to_string())
                        .key("beats-progress")
                        .wrap()
                        .live_text_reflow(progress),
                ),
        );
    }
    if let Some(result) = ui.result {
        cache = cache.child(sk::hint(match result {
            Ok(_) => s.t(i18n(
                "rune.standard.beats.indexing-completed",
                "Индексирование завершено",
            )),
            Err(e) => e.clone(),
        }));
    }
    cache=cache.child(sk::hint(s.t(i18n("rune.standard.beats.wav-only", "Индексируются только WAV внутри выбранной папки. Готовые записи переиспользуются; кеш не удаляется."))));
    body = body.child(super::section(
        s,
        "beats-cache",
        s.t(i18n("rune.standard.beats.cache", "Кеш")),
        s.t(i18n(
            "rune.standard.beats.statistics-and-indexing",
            "Статистика и индексирование",
        )),
        '\u{f07b}',
        true,
        cache,
    ));
    body
}

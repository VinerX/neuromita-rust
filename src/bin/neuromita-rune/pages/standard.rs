//! Standard settings pages; all writable controls address the existing Core owners.
use super::super::{
    features::standard_controls::{ControlEdit, MinigameField},
    settings_kit as sk,
    standard_state::{McpIntent, ModelsEdit, Number, StandardSurface},
    state::{Page, State},
    strings,
    theme::*,
};
use neuromita::{
    localization::i18n,
    presentation::ReleaseLoadState,
    settings::{AppSettings, HistoryGenerationMode, HistoryQueryRole},
    updater::check::{NativeDownloadResult as D, NativeUpdateResult as U},
};
use rune::{El, col, row};
mod beats;
pub(super) mod dataset;
mod rag_help;
mod rag_profiles;
mod reminders;
mod web_tools;

fn section(
    s: &State,
    key: &'static str,
    title: String,
    description: String,
    icon: char,
    open: bool,
    body: El,
) -> El {
    sk::collapsible(s, key, title, Some(description), icon, open, body)
}
fn button(
    s: &State,
    key: &str,
    title: String,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    sk::button_enabled(
        key,
        title,
        None,
        false,
        enabled && (s.preview || s.engine_live()),
        std::convert::identity,
    )
    .on_press(move |s: &mut State| {
        if enabled && (s.preview || s.engine_live()) {
            action(s)
        }
    })
    .build()
}
pub(super) struct ControlToggle<'a> {
    pub(super) key: &'a str,
    pub(super) title: String,
    pub(super) description: Option<String>,
    pub(super) on: bool,
    pub(super) enabled: bool,
    pub(super) surface: StandardSurface,
    pub(super) edit: ControlEdit,
}

pub(super) fn control_toggle(s: &State, toggle: ControlToggle<'_>) -> El {
    let ControlToggle {
        key,
        title,
        description,
        on,
        enabled,
        surface,
        edit,
    } = toggle;
    let stamp = s.standard_stamp(surface);
    let mut copy = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(sk::ink(title.clone()).wrap());
    if let Some(description) = description {
        copy = copy.child(sk::hint(description));
    }
    row()
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(10.0)
        .child(copy)
        .child(sk::switch_control(
            key,
            title,
            on,
            enabled && s.standard_editable(),
            move |s| s.standard_control_at(stamp, edit),
        ))
}
fn models_toggle(
    s: &State,
    key: &str,
    title: String,
    on: bool,
    enabled: bool,
    edit: ModelsEdit,
) -> El {
    let stamp = s.standard_stamp(edit.surface());
    row()
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(10.0)
        .child(sk::ink(title.clone()).grow(1.0).wrap())
        .child(sk::switch_control(
            key,
            title,
            on,
            enabled && s.standard_editable(),
            move |s| s.models_edit_at(stamp, edit),
        ))
}
pub(super) fn number(s: &State, f: Number, title: String) -> El {
    let Some(read) = s.number_read(f) else {
        return sk::hint(s.t(strings::settings_waiting()));
    };
    let stamp = read.stamp;
    let label = sk::ink(title.clone()).grow(1.0).wrap();
    let label = match rag_help::number(s, f) {
        Some(help) => label.help(help),
        None => label,
    };
    row()
        .w_full()
        .min_h(40.0)
        .gap(10.0)
        .items_center()
        .child(label)
        .child(sk::spinbox_scoped(
            read.editor,
            f.key(),
            &title,
            read.enabled,
            move |s: &mut State| s.standard_number_editor_at(stamp, f),
            move |s: &mut State, step| s.standard_number_at(stamp, f, step),
        ))
}
fn dialogue_limit(s: &State, values: &AppSettings, field: Number, title: String) -> El {
    let (min, max, _) = field.bounds();
    let title = if max == u32::MAX {
        title
    } else {
        format!("{title} ({min}–{max})")
    };
    let control = col().w_full().child(number(s, field, title));
    let Some(read) = s.number_read(field) else {
        return control;
    };
    if !s.standard_editable() || !field.has_dialogue_draft(&read.editor.text, values) {
        return control;
    }
    let current = field.value(values);
    let hint = if read.enabled {
        s.t(i18n(
            "rune.controls.dialogue-apply",
            "Сейчас в настройках {current}. Нажмите Enter, чтобы применить ввод.",
        )
        .arg("current", current.to_string()))
    } else {
        s.t(i18n(
            "rune.controls.dialogue-draft",
            "В настройках осталось {current}. Ввод не применён.",
        )
        .arg("current", current.to_string()))
    };
    control.child(sk::hint(hint))
}

pub fn game(s: &State, v: &AppSettings) -> El {
    let policy = v.minigames;
    let mut games = col().w_full().gap(8.0);
    for (field, key, title) in [
        (
            MinigameField::Enabled,
            "minigames-enable",
            s.t(i18n("rune.standard.enable-games", "Включить игры")),
        ),
        (
            MinigameField::Unity,
            "minigames-unity",
            s.t(i18n(
                "rune.standard.minigames.unity",
                "Разрешить запуск игр при подключённом Unity",
            )),
        ),
        (
            MinigameField::Chess,
            "minigames-chess",
            s.t(i18n("rune.standard.chess", "Шахматы")),
        ),
        (
            MinigameField::SeaBattle,
            "minigames-sea",
            s.t(i18n("rune.standard.sea-battle", "Морской бой")),
        ),
    ] {
        let observed = field.checked(&policy);
        games = games.child(control_toggle(
            s,
            ControlToggle {
                key,
                title,
                description: None,
                on: observed,
                enabled: field.available(&policy),
                surface: StandardSurface::Minigames,
                edit: ControlEdit::Minigame { field, observed },
            },
        ));
    }
    let game_binding = s.settings_section_read("game-minigames", true).binding;
    let selection = s.selection;
    let owner = s
        .selection
        .map(|selection| s.t(neuromita::character::character_definition(selection.character).name));
    games=games.child(sk::hint(s.t(i18n("rune.standard.minigames.policy", "Разрешения ограничивают новые партии. Уже начатые партии можно продолжать и завершать."))))
        .child(sk::value_row(s.t(i18n("rune.standard.sandbox-character", "Персонаж Sandbox")),owner.unwrap_or_else(||"—".into())))
        .child(row().w_full().gap(10.0)
            .child(button(s,"game-chess-open",s.t(i18n("rune.standard.chess", "Шахматы")),s.engine_live()&&s.selection.is_some(),move|s|s.open_game_at(super::super::game_windows::Kind::Chess,game_binding,selection)))
            .child(button(s,"sea-open",s.t(i18n("rune.standard.sea-battle", "Морской бой")),s.engine_live()&&s.selection.is_some(),move|s|s.open_game_at(super::super::game_windows::Kind::SeaBattle,game_binding,selection))));
    col().w_full().gap(12.0)
        .child(super::super::game_folder::view(s))
        .child(section(
            s, "game-mod", s.t(strings::settings_game_mod()),
            s.t(strings::settings_game_mod_hint()), '\u{f0b0}', true,
            col().gap(8.0)
                .child(control_toggle(
                    s,
                    ControlToggle {
                        key: "game-voice",
                        title: s.t(strings::settings_game_voice()),
                        description: None,
                        on: v.voice.in_game,
                        enabled: true,
                        surface: StandardSurface::GameMod,
                        edit: ControlEdit::GameVoice { observed: v.voice.in_game },
                    },
                ))
                .child(control_toggle(
                    s,
                    ControlToggle {
                        key: "game-ignore-requests",
                        title: s.t(strings::settings_ignore_requests()),
                        description: Some(s.t(strings::settings_ignore_requests_hint())),
                        on: v.game_link.ignore_requests,
                        enabled: true,
                        surface: StandardSurface::GameMod,
                        edit: ControlEdit::IgnoreRequests {
                            observed: v.game_link.ignore_requests,
                        },
                    },
                ))
                .child(control_toggle(
                    s,
                    ControlToggle {
                        key: "desktop-allowed",
                        title: s.t(strings::settings_desktop_allowed()),
                        description: None,
                        on: v.game_link.desktop_allowed,
                        enabled: true,
                        surface: StandardSurface::GameMod,
                        edit: ControlEdit::DesktopAllowed {
                            observed: v.game_link.desktop_allowed,
                        },
                    },
                ))
                .child(control_toggle(
                    s,
                    ControlToggle {
                        key: "desktop-watch-allowed",
                        title: s.t(strings::settings_desktop_watch_allowed()),
                        description: Some(s.t(strings::settings_desktop_watch_hint())),
                        on: v.game_link.desktop_watch_allowed,
                        enabled: true,
                        surface: StandardSurface::GameMod,
                        edit: ControlEdit::DesktopWatchAllowed {
                            observed: v.game_link.desktop_watch_allowed,
                        },
                    },
                ))
        ))
        .child(section(s,"game-dialogues",s.t(i18n("rune.controls.dialogues", "Диалоги")),s.t(i18n("rune.controls.dialogues-help", "Автоматические разговоры персонажей и продолжения.")),'\u{f086}',false,col().gap(8.0)
            .child(control_toggle(
                s,
                ControlToggle {
                    key: "game-master",
                    title: s.t(i18n("rune.controls.game-master", "Режиссёр диалога")),
                    description: Some(s.t(i18n("rune.controls.game-master-help", "После нескольких ответов Мит игра запрашивает у модели подсказку для персонажей."))),
                    on: v.dialogue.game_master_enabled,
                    enabled: true,
                    surface: StandardSurface::Dialogue,
                    edit: ControlEdit::GameMaster {
                        observed: v.dialogue.game_master_enabled,
                    },
                },
            ))
            .child(dialogue_limit(s, v, Number::GameMasterRepeat, s.t(i18n("rune.controls.game-master-repeat", "Ответов Мит между запросами"))))
            .child(control_toggle(
                s,
                ControlToggle {
                    key: "dialogue-automatic",
                    title: s.t(i18n("rune.controls.dialogue-auto", "Автодиалоги между персонажами")),
                    description: Some(s.t(i18n("rune.controls.dialogue-auto-help", "Разрешать Unity планировать следующие ходы после ответа Миты."))),
                    on: v.dialogue.automatic,
                    enabled: true,
                    surface: StandardSurface::Dialogue,
                    edit: ControlEdit::AutomaticDialogue {
                        observed: v.dialogue.automatic,
                    },
                },
            ))
            .child(dialogue_limit(s, v, Number::DialogueRounds, s.t(i18n("rune.controls.dialogue-rounds", "Минимум кругов разговора"))))
            .child(dialogue_limit(s, v, Number::DialogueChainTurns, s.t(i18n("rune.controls.dialogue-chainturns", "Предельное число ходов в цепочке"))))
            .child(sk::hint(s.t(i18n("rune.controls.rounds-help", "Круг задаёт по одному ходу каждой активной Мите. Прямые обращения между Митами могут добавить ходы. Общий предел включает первый ответ и завершает цепочку даже посреди круга. При 1 следующего автоматического хода нет."))))
            .child(dialogue_limit(s, v, Number::DialogueContinuations, s.t(i18n("rune.controls.dialogue-continuations", "Продолжения одной Миты подряд"))))
            .child(sk::hint(s.t(i18n("rune.controls.continue-help", "В Sandbox продолжения одной реплики считаются отдельно от ходов. 0 отключает продолжения, но другие Миты по-прежнему могут ответить. Выключение автодиалогов не запрещает продолжения."))))))
        .child(sk::collapsible(
            s,
            "game-roleplay",
            s.t(i18n("rune.controls.game-roleplay", "Ролевой режим")),
            None,
            '\u{f5ad}',
            false,
            roleplay(s, v.dialogue.roleplay_mode),
        ))
        .child(section(s,"game-minigames",s.t(i18n("rune.standard.games", "Игры")),s.t(i18n("rune.standard.minigames.description", "Включение и выбор доступных мини-игр с Митой.")),'\u{f11b}',true,games))
        .child(section(s,"game-beat",s.t(i18n("rune.standard.beat-synchronization", "Бит-синхронизация")),s.t(i18n("rune.standard.beats.description", "Синхронизация покачивания головы Миты с битами музыки.")),'\u{f001}',false,beats::view(s,&v.beats)))
}
fn tools(s: &State, v: &AppSettings) -> El {
    use super::super::features::web::ToolToggle;
    let p = &v.tools;
    let mut body = col().gap(8.0);
    for (field, key, title) in [
        (
            ToolToggle::Enabled,
            "models-tools-enable",
            s.t(i18n("rune.standard.tool-calls", "Вызов инструментов")),
        ),
        (
            ToolToggle::Reminders,
            "models-reminder-tools",
            s.t(i18n(
                "rune.standard.reminders.allow-tools",
                "Разрешить Мите создавать и удалять напоминания и таймеры",
            )),
        ),
        (
            ToolToggle::Calculator,
            "models-calculator",
            s.t(i18n("rune.standard.calculator", "Калькулятор")),
        ),
        (
            ToolToggle::MemorySearch,
            "models-memory-search",
            s.t(i18n("rune.standard.memory-search", "Поиск воспоминаний")),
        ),
        (
            ToolToggle::WebSearch,
            "models-web-search",
            s.t(i18n("rune.standard.web-search", "Поиск в интернете")),
        ),
        (
            ToolToggle::WebReader,
            "models-web-reader",
            s.t(i18n("rune.standard.web-reader", "Чтение страниц")),
        ),
    ] {
        let observed = field.checked(p);
        body = body.child(models_toggle(
            s,
            key,
            title,
            observed,
            field.available(p),
            ModelsEdit::Tools { field, observed },
        ));
    }
    body.child(number(
        s,
        Number::ToolDepth,
        s.t(i18n(
            "rune.standard.maximum-tool-chain-depth",
            "Макс. глубина цепочки тулов",
        )),
    ))
    .child(sk::value_row(
        s.t(i18n("rune.standard.reminders", "Напоминания")),
        s.t(if v.reminders.enabled {
            strings::settings_on()
        } else {
            strings::settings_off()
        }),
    ))
    .child(sk::hint(s.t(i18n(
        "rune.standard.web-tools.https",
        "Поиск и чтение требуют настроенного HTTPS endpoint и списка разрешённых хостов.",
    ))))
}

fn generation_retries(s: &State, v: &AppSettings) -> El {
    col().w_full().gap(8.0)
        .child(dialogue_limit(s, v, Number::RetryAttempts, s.t(i18n("rune.controls.retry-attempts", "Попытки на пресет (0 — как в пресете)"))))
        .child(control_toggle(
            s,
            ControlToggle {
                key: "fixed-retry-delay",
                title: s.t(i18n("rune.controls.fixed-retry-delay", "Задать паузу между попытками")),
                description: Some(s.t(i18n("rune.controls.fixed-retry-help", "Число попыток включает первый запрос и смену ключей. По умолчанию пауза растёт. Здесь можно задать постоянную паузу. Сервер может попросить подождать дольше, но в пределах лимита и таймаута запроса."))),
                on: v.dialogue.retries.fixed_delay,
                enabled: true,
                surface: StandardSurface::GenerationRetries,
                edit: ControlEdit::FixedRetryDelay {
                    observed: v.dialogue.retries.fixed_delay,
                },
            },
        ))
        .children(v.dialogue.retries.fixed_delay.then(|| {
            col().gap(8.0)
                .child(dialogue_limit(s, v, Number::RetryDelay, s.t(i18n("rune.controls.retry-delay", "Пауза между попытками, мс"))))
                .child(dialogue_limit(s, v, Number::RetryMaximum, s.t(i18n("rune.controls.retry-maximum", "Максимальная пауза, мс"))))
        }))
}

fn history_timing(s: &State, v: &AppSettings) -> El {
    col().w_full().gap(8.0)
        .child(control_toggle(
            s,
            ControlToggle {
                key: "current-gap",
                title: s.t(i18n("rune.controls.current-gap", "Время с прошлого сообщения")),
                description: Some(s.t(i18n("rune.controls.current-gap-help", "Мита узнает длительность паузы. После получаса она может отреагировать на возвращение игрока."))),
                on: v.dialogue.timing.current_gap,
                enabled: true,
                surface: StandardSurface::HistoryTiming,
                edit: ControlEdit::CurrentGap {
                    observed: v.dialogue.timing.current_gap,
                },
            },
        ))
        .child(control_toggle(
            s,
            ControlToggle {
                key: "history-gaps",
                title: s.t(i18n("rune.controls.history-gaps", "Паузы в истории")),
                description: Some(s.t(i18n("rune.controls.history-gaps-help", "Перед сообщениями игрока и событиями отмечаются паузы от часа. Ноль отключает отметки."))),
                on: v.dialogue.timing.history_markers,
                enabled: true,
                surface: StandardSurface::HistoryTiming,
                edit: ControlEdit::HistoryGaps {
                    observed: v.dialogue.timing.history_markers,
                },
            },
        ))
        .child(dialogue_limit(s, v, Number::HistoryGapMinutes, s.t(i18n("rune.controls.history-gap-minutes", "Минимальная пауза в минутах"))))
}

fn vision_history(s: &State, v: &AppSettings) -> El {
    col().w_full().gap(8.0)
        .child(control_toggle(
            s,
            ControlToggle {
                key: "image-description",
                title: s.t(i18n("rune.controls.image-description", "Описания кадров в истории")),
                description: Some(s.t(i18n("rune.controls.image-description-help", "Просить основную модель описать кадр или серию кадров для будущих разговоров. Оригиналы останутся в истории."))),
                on: v.dialogue.image_inline_description,
                enabled: true,
                surface: StandardSurface::VisionHistory,
                edit: ControlEdit::ImageDescription {
                    observed: v.dialogue.image_inline_description,
                },
            },
        ))
        .child(image_detail(s, v.dialogue.image_description_detail))
        .child(image_quality(s, v))
        .child(dialogue_limit(s, v, Number::HistoryImageKeepRecent,
            s.t(i18n("rune.controls.history-image-keep-recent", "Последних сообщений с кадрами без замены описанием"))))
}

fn image_quality(s: &State, v: &AppSettings) -> El {
    let q = v.dialogue.image_quality;
    let controls = col().w_full().gap(6.0).child(control_toggle(
        s,
        ControlToggle {
            key: "image-quality-enabled",
            title: s.t(i18n("rune.controls.image-quality-enabled", "Сжимать кадры в истории")),
            description: Some(s.t(i18n("rune.controls.image-quality-help", "Меняет только копии для модели. Шаг считается по сообщениям от начала окна истории. При нулевом качестве кадр пропускается."))),
            on: q.enabled,
            enabled: true,
            surface: StandardSurface::VisionHistory,
            edit: ControlEdit::ImageQuality { observed: q.enabled },
        },
    ));
    if !q.enabled {
        return controls;
    }
    let start = if q.percentage {
        s.t(i18n(
            "rune.controls.image-quality-percent",
            "Пропустить в начале, %",
        ))
    } else {
        s.t(i18n(
            "rune.controls.image-quality-start",
            "Пропустить сообщений в начале",
        ))
    };
    controls
        .child(control_toggle(
            s,
            ControlToggle {
                key: "image-quality-percentage",
                title: s.t(i18n(
                    "rune.controls.image-quality-percentage",
                    "Считать начало в процентах окна истории",
                )),
                description: None,
                on: q.percentage,
                enabled: true,
                surface: StandardSurface::VisionHistory,
                edit: ControlEdit::QualityPercentage {
                    observed: q.percentage,
                },
            },
        ))
        .child(dialogue_limit(s, v, Number::QualityStart, start))
        .child(dialogue_limit(
            s,
            v,
            Number::QualityInitial,
            s.t(i18n(
                "rune.controls.image-quality-initial",
                "Начальное качество JPEG",
            )),
        ))
        .child(dialogue_limit(
            s,
            v,
            Number::QualityMinimum,
            s.t(i18n(
                "rune.controls.image-quality-minimum",
                "Минимальное качество",
            )),
        ))
        .child(dialogue_limit(
            s,
            v,
            Number::QualityStep,
            s.t(i18n(
                "rune.controls.image-quality-step",
                "Снижение за сообщение",
            )),
        ))
}

fn image_detail(s: &State, observed: neuromita::settings::ImageDescriptionDetail) -> El {
    use neuromita::settings::ImageDescriptionDetail::*;
    let stamp = s.standard_stamp(StandardSurface::VisionHistory);
    let options = [
        (
            Brief,
            "image-detail-brief",
            s.t(i18n("rune.controls.image-detail-brief", "Кратко")),
        ),
        (
            Normal,
            "image-detail-normal",
            s.t(i18n("rune.controls.image-detail-normal", "Обычно")),
        ),
        (
            Detailed,
            "image-detail-detailed",
            s.t(i18n("rune.controls.image-detail-detailed", "Подробно")),
        ),
    ];
    col()
        .gap(6.0)
        .child(sk::ink(s.t(i18n(
            "rune.controls.image-detail-title",
            "Детализация описаний кадров",
        ))))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(6.0)
                .children(options.into_iter().map(|(desired, key, title)| {
                    sk::button_enabled(
                        key,
                        title,
                        None,
                        observed == desired,
                        s.standard_editable(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.standard_control_at(stamp, ControlEdit::ImageDetail { observed, desired })
                    })
                    .build()
                })),
        )
}

fn roleplay(s: &State, observed: neuromita::settings::RoleplayMode) -> El {
    use neuromita::settings::RoleplayMode::*;
    let stamp = s.standard_stamp(StandardSurface::Roleplay);
    let options = [
        (
            Off,
            "roleplay-off",
            s.t(i18n("rune.controls.roleplay-off", "Выкл.")),
        ),
        (
            Subtle,
            "roleplay-subtle",
            s.t(i18n("rune.controls.roleplay-subtle", "Сдержанно")),
        ),
        (
            Expressive,
            "roleplay-expressive",
            s.t(i18n("rune.controls.roleplay-expressive", "Выразительно")),
        ),
        (
            Full,
            "roleplay-full",
            s.t(i18n("rune.controls.roleplay-full", "Подробно")),
        ),
    ];
    col()
        .gap(6.0)
        .child(sk::ink(s.t(i18n(
            "rune.controls.roleplay",
            "Описание действий в репликах",
        ))))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(6.0)
                .children(options.into_iter().map(|(desired, key, title)| {
                    sk::button_enabled(
                        key,
                        title,
                        None,
                        observed == desired,
                        s.standard_editable(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.standard_control_at(stamp, ControlEdit::Roleplay { observed, desired })
                    })
                    .build()
                })),
        )
        .child(sk::hint(s.t(i18n(
            "rune.controls.roleplay-help",
            "Мита может описывать жесты между звёздочками. Они видны в тексте и не озвучиваются.",
        ))))
}

fn skills(s: &State, tools: &neuromita::generation::ToolSettings) -> El {
    use super::super::features::web::ToolToggle;
    use neuromita::generation_contract::SkillLoadingMode;

    let field = ToolToggle::LoadSkill;
    let observed = field.checked(tools);
    let stamp = s.standard_stamp(StandardSurface::Skills);
    let mode = tools.skill_loading_mode;
    let options = [
        (
            SkillLoadingMode::OnDemand,
            "models-skills-on-demand",
            s.t(i18n(
                "rune.controls.skillloadingmode-models-skills-on-demand",
                "По запросу",
            )),
        ),
        (
            SkillLoadingMode::Eager,
            "models-skills-eager",
            s.t(i18n(
                "rune.controls.skillloadingmode-models-skills-eager",
                "Всегда в промпте",
            )),
        ),
    ];
    col().gap(8.0)
        .child(row().w_full().gap(6.0).children(options.into_iter().map(|(next, key, title)| {
            sk::button_enabled(key, title, None, mode == next,
                s.standard_editable() && mode != next, std::convert::identity)
                .on_press(move |s: &mut State| s.models_edit_at(stamp, ModelsEdit::SkillMode { observed: mode, next }))
                .build()
        })))
        .child(models_toggle(s, "models-skills-load", s.t(i18n("rune.controls.load-skill", "Разрешить load_skill")),
            observed, field.available(tools), ModelsEdit::Tools { field, observed }))
        .child(sk::hint(s.t(i18n("rune.controls.skill-help", "Unity передаёт навыки текущей сцены. Загрузка по запросу работает независимо от общего переключателя инструментов."))))
}

fn knowledge_model(
    s: &State,
    v: &AppSettings,
    service: neuromita::ai_runtime::AiService,
    layer: &mut Vec<El>,
) -> El {
    use neuromita::ai_runtime::AiService;
    use rune_kit::ComboboxOption;

    let reranker = service == AiService::Reranker;
    let (key, title) = if reranker {
        ("settings-rag-reranker", "Reranker")
    } else {
        ("settings-rag-embedding", "Embedding")
    };
    let selected = v.native_knowledge.0.as_ref().and_then(|knowledge| {
        if reranker {
            knowledge.reranker.as_ref().map(|rank| &rank.model)
        } else {
            Some(&knowledge.embedding)
        }
    });
    let models = s.model_catalog().knowledge_choices(service);
    let current = models
        .iter()
        .find(|choice| Some(&choice.reference) == selected);
    let Some(picker) = s.knowledge_picker_read(service) else {
        return rune::el();
    };
    let stamp = picker.stamp;
    let options = models
        .iter()
        .map(|choice| ComboboxOption::new(&choice.key, &choice.title))
        .collect::<Vec<_>>();
    let loading = sk::worker_choices_loading(s);
    let trigger_key = format!("{key}-value-trigger");
    let trigger = if loading {
        sk::loading_field_trigger(s, &trigger_key)
    } else {
        let value = current
            .map(|choice| choice.title.clone())
            .unwrap_or_else(|| {
                if models.is_empty() && s.model_catalog().catalog_observation().error().is_some() {
                    s.t(strings::settings_choices_unavailable())
                } else if let Some(selected) = selected {
                    selected.model_id.clone()
                } else if models.is_empty() {
                    s.t(i18n(
                        "rune.standard.no-installed-models",
                        "Нет установленных моделей",
                    ))
                } else {
                    s.t(strings::ref_voice_local_choose())
                }
            });
        sk::field_trigger(s, &trigger_key, value, None)
    };
    sk::field_row(
        title.into(),
        crate::desktop::components::scoped_combobox::View {
            key,
            title: title.into(),
            search: s.t(i18n("rune.standard.search-models", "Поиск моделей")),
            empty: s.t(strings::hub_empty_filter()),
            current: current.map(|choice| choice.key.clone()),
            options,
            trigger,
            width: 300.0,
            max_height: 280.0,
            disabled: !picker.enabled,
            render_option: None,
        }
        .build(
            picker.picker,
            move |s: &mut State| s.knowledge_picker_at(stamp, service),
            move |s: &mut State, id, _| {
                if let Some(choice) = models.iter().find(|choice| choice.key == id) {
                    s.choose_knowledge_model(stamp, service, &choice.reference);
                }
            },
            &super::super::theme::kit(),
            layer,
        ),
    )
    .help(rag_help::model(s, reranker))
}

fn knowledge_policy(
    s: &State,
    selection: &neuromita::settings::NativeKnowledgeSelection,
    history: neuromita::settings::HistoryGenerationSettings,
) -> El {
    use neuromita::retrieval_contract::FusionMode;
    let stamp = s.standard_stamp(StandardSurface::Rag);
    let enabled = s.standard_editable() && !s.hub.busy();
    let modes = [
        (
            FusionMode::VectorOnly,
            "vector",
            s.t(i18n("rune.controls.fusionmode-vector", "Векторный")),
        ),
        (
            FusionMode::Union,
            "union",
            s.t(i18n("rune.controls.fusionmode-union", "Объединение")),
        ),
        (
            FusionMode::Intersect {
                min_methods: 2,
                require_vector: true,
            },
            "intersect",
            s.t(i18n("rune.controls.fusionmode-intersect", "Пересечение")),
        ),
        (
            if selection.fusion == FusionMode::TwoStageOrUnion {
                selection.fusion
            } else {
                FusionMode::TwoStage
            },
            "two-stage",
            s.t(i18n("rune.controls.fusionmode-two-stage", "Два этапа")),
        ),
        (
            FusionMode::Rrf { k: 60 },
            "rrf",
            s.t(i18n("rune.controls.fusionmode-rrf", "RRF")),
        ),
    ];
    let restart = selection.clone();
    let mut body = col().w_full().gap(8.0)
        .child(sk::button_enabled("rag-restart-workers",
            s.t(i18n("rune.rag.restart", "Перезапустить модели RAG")), None, false, enabled, std::convert::identity)
            .on_press(move |s: &mut State| s.restart_knowledge_at(stamp, &restart))
            .build())
        .child(sk::hint(s.t(i18n("rune.rag.restart-help", "Если поиск не запустился, загрузите выбранные модели заново. После загрузки повторите запрос в чате."))).wrap())
        .child(sk::ink(s.t(i18n("rune.controls.fusion", "Стратегия объединения результатов"))))
        .child(row().w_full().gap(6.0).children(modes.into_iter().map(|(fusion, key, title)| {
            let selected = std::mem::discriminant(&selection.fusion) == std::mem::discriminant(&fusion);
            let expected = selection.clone();
            let next = neuromita::settings::NativeKnowledgeSelection { fusion, ..selection.clone() };
            sk::button_enabled(&format!("rag-fusion-{key}"), title, None, selected, enabled && !selected, |el| el.help(rag_help::policy(s, fusion)))
                .on_press(move |s: &mut State| s.configure_knowledge_at(stamp, &expected, next.clone())).build()
        })))
        .child(number(s, Number::RagCache, s.t(i18n("rune.controls.cache-size", "Размер кеша эмбеддингов"))));
    match selection.fusion {
        FusionMode::TwoStage | FusionMode::TwoStageOrUnion => {
            let fallback = selection.fusion == FusionMode::TwoStageOrUnion;
            let available = history.mode.vector()
                && (history.mode.keyword() || history.mode.fts())
                && !history.use_rrf;
            let expected = selection.clone();
            let next = neuromita::settings::NativeKnowledgeSelection {
                fusion: if fallback {
                    FusionMode::TwoStage
                } else {
                    FusionMode::TwoStageOrUnion
                },
                ..selection.clone()
            };
            let title = s.t(i18n(
                "rune.controls.two-stage-union",
                "Если нет векторных совпадений, объединить результаты других методов",
            ));
            body = body.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(10.0)
                    .child(sk::ink(title.clone()).grow(1.0).wrap())
                    .child(sk::switch_control(
                        "rag-two-stage-union",
                        title,
                        fallback,
                        enabled && available,
                        move |s| s.configure_knowledge_at(stamp, &expected, next.clone()),
                    )),
            );
            if !available {
                body = body.child(sk::hint(s.t(i18n("rune.controls.two-stage-requires", "Для двухэтапного поиска с резервом включите Vector и хотя бы один из методов Keyword или FTS. Отключите RRF, он меняет порядок отбора."))).wrap());
            }
        }
        FusionMode::Rrf { .. } => {
            body = body.child(number(
                s,
                Number::RagRrfK,
                s.t(i18n("rune.controls.rrf-k", "Константа ранжирования RRF")),
            ));
        }
        FusionMode::Intersect {
            min_methods,
            require_vector,
        } => {
            let expected = selection.clone();
            let next = neuromita::settings::NativeKnowledgeSelection {
                fusion: FusionMode::Intersect {
                    min_methods,
                    require_vector: !require_vector,
                },
                ..selection.clone()
            };
            let title = s.t(i18n(
                "rune.controls.vector-required",
                "Требовать совпадение в векторном поиске",
            ));
            body = body
                .child(number(
                    s,
                    Number::RagMinMethods,
                    s.t(i18n(
                        "rune.controls.min-methods",
                        "Минимум совпавших методов",
                    )),
                ))
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .child(sk::ink(title.clone()).grow(1.0).wrap())
                        .child(sk::switch_control(
                            "rag-require-vector",
                            title,
                            require_vector,
                            enabled,
                            move |s| s.configure_knowledge_at(stamp, &expected, next.clone()),
                        )),
                );
        }
        _ => {}
    }
    if selection.reranker.is_some() {
        let expected = selection.clone();
        let next = neuromita::settings::NativeKnowledgeSelection {
            reranker: None,
            ..selection.clone()
        };
        body = body
            .child(number(
                s,
                Number::RagRerankWeight,
                s.t(i18n("rune.controls.rerank-weight", "Вес reranker (0–1)")),
            ))
            .child(number(
                s,
                Number::RagRerankLimit,
                s.t(i18n(
                    "rune.controls.rerank-count",
                    "Кандидатов для reranker",
                )),
            ))
            .child(button(
                s,
                "rag-disable-reranker",
                s.t(i18n("rune.controls.rerank-off", "Отключить reranker")),
                enabled,
                move |s| s.configure_knowledge_at(stamp, &expected, next.clone()),
            ));
    }
    body
}

fn history_continuity(s: &State, v: &AppSettings) -> El {
    let history = v.history_generation;
    let topic = history.continuity;
    if history.mode == HistoryGenerationMode::Off {
        return rune::el();
    }
    if !super::super::features::knowledge::KnowledgeFeature::joint_search(
        history.mode,
        v.native_knowledge.0.is_some(),
    ) {
        return sk::hint(s.t(i18n("rune.controls.rag-topic-mode", "Для удержания темы выберите Vector или Fusion с моделью эмбеддингов либо Keyword или FTS без неё.")));
    }
    let mut body = col().w_full().gap(8.0).child(models_toggle(
        s,
        "rag-topic-enabled",
        s.t(i18n(
            "rune.controls.rag-topic",
            "Удерживать тему при уточнениях",
        )),
        topic.enabled,
        true,
        ModelsEdit::TopicEnabled {
            observed: topic.enabled,
        },
    ));
    if topic.enabled {
        body = body
            .child(number(s, Number::RagTopicTurns, s.t(i18n("rune.controls.rag-topic-turns", "Ходов с учётом первого ответа"))))
            .child(number(s, Number::RagTopicRecords, s.t(i18n("rune.controls.rag-topic-records", "Максимум источников по теме"))))
            .child(number(s, Number::RagTopicDecay, s.t(i18n("rune.controls.rag-topic-decay", "Оставшийся вес после каждого хода, %"))))
            .child(sk::hint(s.t(i18n("rune.controls.rag-topic-hint", "Сначала идут новые результаты. Для прежних источников действует общий лимит поиска."))));
    }
    body
}

fn history_query_tail(s: &State, v: &AppSettings) -> El {
    let history = v.history_generation;
    let enabled = history.mode != HistoryGenerationMode::Off;
    let configured = history.query_tail.is_some();
    let mut body = col().w_full().gap(8.0).child(models_toggle(
        s,
        "rag-tail-enabled",
        s.t(i18n(
            "rune.controls.rag-tail",
            "Настраивать хвост запроса RAG",
        )),
        configured,
        enabled,
        ModelsEdit::QueryTailEnabled {
            observed: configured,
        },
    ));
    if let Some(tail) = history.query_tail {
        let options = [
            (
                HistoryQueryRole::Player,
                "player",
                s.t(i18n("rune.controls.historyqueryrole-player", "Игрок")),
            ),
            (
                HistoryQueryRole::Conversation,
                "conversation",
                s.t(i18n(
                    "rune.controls.historyqueryrole-conversation",
                    "Игрок и Мита",
                )),
            ),
            (
                HistoryQueryRole::Assistant,
                "assistant",
                s.t(i18n("rune.controls.historyqueryrole-assistant", "Мита")),
            ),
        ];
        body = body
            .child(number(
                s,
                Number::RagTailMessages,
                s.t(i18n(
                    "rune.controls.recent-messages",
                    "Недавние реплики в запросе",
                )),
            ))
            .child(number(
                s,
                Number::RagTailChars,
                s.t(i18n("rune.controls.message-chars", "Символов на реплику")),
            ))
            .child(sk::ink(s.t(i18n(
                "rune.controls.message-filter",
                "Чьи реплики добавлять",
            ))))
            .child(row().w_full().gap(6.0).children(options.into_iter().map(
                |(role, key, title)| {
                    let stamp = s.standard_stamp(StandardSurface::Rag);
                    let selected = role == tail.role;
                    let edit = ModelsEdit::QueryTailRole {
                        observed: tail.role,
                        next: role,
                    };
                    sk::button_enabled(
                        &format!("rag-tail-{key}"),
                        title,
                        None,
                        selected,
                        enabled && s.standard_editable() && tail.messages > 0 && !selected,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| s.models_edit_at(stamp, edit))
                    .build()
                },
            )));
    }
    body
}

fn memory_profiles(s: &State, v: &AppSettings) -> El {
    use neuromita::settings::MemoryProfile;
    let selected = MemoryProfile::detect(v);
    let stamp = s.standard_stamp(StandardSurface::Memory);
    let mut body = col().w_full().gap(6.0);
    if selected.is_none() {
        body = body.child(sk::hint(
            s.t(i18n("rune.memory.profile-custom", "Свой профиль")),
        ));
    }
    for (profile, key, title) in [
        (
            MemoryProfile::Optimized,
            "memory-optimized",
            s.t(i18n("rune.memory.profile-optimized", "Оптимизированный")),
        ),
        (
            MemoryProfile::Balanced,
            "memory-balanced",
            s.t(i18n("rune.memory.profile-balanced", "Сбалансированный")),
        ),
        (
            MemoryProfile::Large,
            "memory-large",
            s.t(i18n("rune.memory.profile-large", "Большой")),
        ),
    ] {
        let (messages, capacity, results) = profile.limits();
        let current = selected == Some(profile);
        body = body.child(
            sk::button_enabled(
                key,
                format!("{title}   {messages} / {capacity} / {results}"),
                None,
                current,
                s.standard_editable() && !current,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                s.models_edit_at(stamp, ModelsEdit::MemoryProfile(profile))
            })
            .build(),
        );
    }
    body.child(sk::hint(s.t(i18n("rune.memory.profile-info", "Числа означают сообщения диалога, активные воспоминания и результаты RAG. Для своего профиля измените поля здесь и в разделе RAG."))).wrap())
}

pub fn models(s: &State, v: &AppSettings, layer: &mut Vec<El>) -> El {
    let history = v.history_generation;
    let stamp = s.standard_stamp(StandardSurface::Rag);
    let modes = [
        (HistoryGenerationMode::Off, "Off"),
        (HistoryGenerationMode::Keyword, "Keyword"),
        (HistoryGenerationMode::Fts, "FTS"),
        (HistoryGenerationMode::KeywordFts, "Keyword+FTS"),
        (HistoryGenerationMode::Vector, "Vector"),
        (HistoryGenerationMode::Fusion, "Fusion"),
    ];
    let rag = col()
        .gap(8.0)
        .child(sk::ink(s.t(i18n("rune.standard.history-retrieval-mode", "Режим поиска по истории"))))
        .child(
            row()
                .gap(6.0)
                .children(modes.into_iter().map(|(mode, title)| {
                    let available = s.standard_editable()
                        && super::super::features::knowledge::KnowledgeFeature::mode_available(
                            mode,
                            history.mode,
                            v.native_knowledge.0.is_some(),
                        );
                    sk::button_enabled(
                        &format!("models-rag-{title}"),
                        title.into(),
                        None,
                        mode == history.mode,
                        available,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        if available {
                            s.knowledge_mode_at(stamp, history.mode, mode);
                        }
                    })
                    .build()
                    .help(rag_help::mode(s, mode))
                })),
        )
        .child(rag_profiles::panel(s, v, stamp))
        .child(sk::ink(s.t(i18n("rune.standard.retrieval-methods", "Источники поиска"))))
        .child({
            let mode = history.mode;
            let (keyword, fts, vector) = (mode.keyword(), mode.fts(), mode.vector());
            let mut list = col().gap(4.0);
            for (id, label, on, next) in [
                (
                    "rag-keyword",
                    "Keyword",
                    keyword,
                    HistoryGenerationMode::from_sources(!keyword, fts, vector),
                ),
                (
                    "rag-fts",
                    "FTS",
                    fts,
                    HistoryGenerationMode::from_sources(keyword, !fts, vector),
                ),
                (
                    "rag-vector",
                    "Vector",
                    vector,
                    HistoryGenerationMode::from_sources(keyword, fts, !vector),
                ),
            ] {
                let enabled =
                    s.standard_editable() && (!next.vector() || v.native_knowledge.0.is_some());
                list = list.child(sk::labeled_checkbox_for(
                    id,
                    label.to_owned(),
                    on,
                    enabled,
                    move |s: &mut State| {
                        if enabled {
                            s.knowledge_mode_at(stamp, mode, next);
                        }
                    },
                ));
            }
            let mut archive = history;
            archive.search_history = !history.search_history;
            let mut memories = history;
            memories.search_memory = !history.search_memory;
            let mut rank = history;
            rank.use_rrf = !history.use_rrf;
            let mut extraction = history;
            extraction.inline_graph = !history.inline_graph;
            let mut relations = history;
            relations.use_relations = !history.use_relations;
            let mut rerank = history;
            rerank.use_reranker = !history.use_reranker;
            for (id, label, on, next) in [
                ("rag-search-history", s.t(i18n("rune.rag.archive", "Искать по архиву диалогов")), history.search_history, archive),
                ("rag-search-memory", s.t(i18n("rune.rag.facts", "Искать по воспоминаниям")), history.search_memory, memories),
                (
                    "rag-use-rrf",
                    s.t(i18n("rune.rag.rrf", "Сглаживать различия между позициями в списках (RRF)")),
                    history.use_rrf,
                    rank,
                ),
                (
                    "rag-relations",
                    s.t(i18n(
                        "rune.rag.relations",
                        "Искать по связям между сущностями",
                    )),
                    history.use_relations,
                    relations,
                ),
                (
                    "rag-inline-graph",
                    s.t(i18n("rune.rag.inline-graph","Извлекать связи из новых воспоминаний при включённом поиске")),
                    history.inline_graph,
                    extraction,
                ),
                (
                    "rag-reranker",
                    s.t(i18n(
                        "rune.rag.reranker",
                        "Применять реранкер AI Hub при векторном поиске",
                    )),
                    history.use_reranker,
                    rerank,
                ),
            ] {
                list = list.child(sk::labeled_checkbox_for(
                    id,
                    label,
                    on,
                    s.standard_editable(),
                    move |s: &mut State| s.knowledge_policy_at(stamp, history, next),
                ));
            }
            list = list.child(sk::hint(s.t(i18n("rune.rag.sources-help", "Поиск дополняет активный диалог и память. Отключение источника не удаляет записи."))).wrap());
            let methods = [(keyword, Number::RagKeywordWeight, "Keyword"), (fts, Number::RagFtsWeight, "FTS"), (vector, Number::RagVectorWeight, "Vector")];
            if methods.iter().filter(|(on, _, _)| *on).count() > 1 {
                list = list.child(sk::hint(s.t(i18n("rune.rag.weights", "Вес метода в общем списке, %. При равных весах все методы влияют одинаково."))).wrap());
                for (on, field, method) in methods {
                    if on { list = list.child(number(s, field, format!("{method} (%)"))); }
                }
            }
            list
        })
        .child(number(
            s,
            Number::Results,
            s.t(i18n("rune.standard.maximum-rag-results", "Макс. результатов RAG")),
        ))
        .child(number(
            s,
            Number::Content,
            s.t(i18n("rune.standard.characters-per-result", "Символов на результат")),
        ))
        .child(number(
            s,
            Number::Window,
            s.t(i18n("rune.standard.active-messages", "Активные сообщения")),
        ))
        .child(models_toggle(
            s,
            "limit-without-retrieval",
            s.t(i18n(
                "rune.controls.limit-without-retrieval",
                "Ограничивать историю и при выключенном RAG",
            )),
            history.limit_without_retrieval,
            true,
            ModelsEdit::LimitWithoutRetrieval {
                observed: history.limit_without_retrieval,
            },
        ))
        .child(history_query_tail(s, v))
        .child(history_continuity(s, v))
        .child(knowledge_model(
            s,
            v,
            neuromita::ai_runtime::AiService::Embedding,
            layer,
        ))
        .child(knowledge_model(
            s,
            v,
            neuromita::ai_runtime::AiService::Reranker,
            layer,
        ))
        .child(
            v.native_knowledge
                .0
                .as_ref()
                .map(|selection| knowledge_policy(s, selection, history))
                .unwrap_or_else(rune::el),
        )
        .child(if s.hub.busy() {
            sk::hint(s.t(i18n(
                "rune.controls.model-applying",
                "Применение модели или параметров…",
            )))
        } else if let Some(error) = &s.hub.error {
            sk::hint(error.clone())
        } else {
            rune::el()
        })
        .child(button(s, "models-open-hub", "AI Hub".into(), true, |s| {
            s.navigate(Page::AiHub)
        }));
    col().w_full().gap(12.0)
        .child(section(s,"models-request",s.t(i18n("rune.standard.request-behavior", "Поведение запросов")),s.t(i18n("rune.standard.models.description", "Поведение запросов и работа инструментов. Параметры генерации — в API-пресете.")),'\u{f085}',true,tools(s,v)))
        .child(sk::collapsible(
            s,
            "models-generation",
            s.t(i18n("rune.controls.models-generation", "Настройки генерации")),
            Some(s.t(i18n("rune.controls.models-generation-help", "Общие параметры повторных попыток для запросов к модели."))),
            '\u{f021}',
            false,
            generation_retries(s, v),
        ))
        .child(sk::collapsible(
            s,
            "models-history-context",
            s.t(i18n("rune.controls.models-history-context", "История и контекст")),
            Some(s.t(i18n("rune.controls.models-history-context-help", "Отметки о времени и паузах в контексте модели."))),
            '\u{f017}',
            false,
            history_timing(s, v),
        ))
        .child(section(s, "models-skills", s.t(i18n("rune.controls.skills", "Навыки (Skills)")),
            s.t(i18n("rune.controls.skills-help", "Инструкции для игровых механик текущей сцены.")),
            '\u{f12e}', true, skills(s, &v.tools)))
        .child(section(s,"models-reactions",s.t(i18n("rune.standard.reaction-settings", "Настройки реакций")),s.t(i18n("rune.standard.providers.assignment", "Провайдеры Reply, React и Initiate назначаются персонажу.")),'\u{f0e7}',false,button(s,"models-open-characters",s.t(i18n("rune.standard.configure-characters", "Настроить персонажей")),true,|s|s.select_settings_tab(super::super::settings_state::Tab::Section(neuromita::settings::SettingsArea::Characters)))))
        .child(section(s,"models-memory",s.t(i18n("rune.standard.memory", "Память")),s.t(i18n("rune.standard.memory.description", "Управление тем, что персонаж запоминает.")),'\u{f004}',true,col().gap(8.0)
            .child(memory_profiles(s, v))
            .child(number(s, Number::Capacity, s.t(i18n("rune.memory.profile-capacity", "Лимит активных воспоминаний"))))
            .child(models_toggle(s, "memory-auto-forget", s.t(i18n("rune.memory.profile-forget", "Забывать при добавлении новых воспоминаний")),
                v.memory.auto_forget, true, ModelsEdit::AutoForget { observed: v.memory.auto_forget }))
            .child(models_toggle(s, "memory-use-retrieval", s.t(i18n("rune.memory.use-retrieval", "При равном приоритете дольше хранить найденное через RAG")),
                v.memory.forget_use_retrieval, v.memory.auto_forget, ModelsEdit::UseRetrieval { observed: v.memory.forget_use_retrieval }))
            .child(sk::hint(s.t(i18n("rune.memory.profile-help", "При включении Мита освобождает место для новой записи, начиная с наименее важных и самых старых. Критические и защищённые записи остаются. Забытые можно восстановить."))).wrap())
            .child(number(s, Number::PromptFacts, s.t(i18n("rune.memory.prompt-limit", "Воспоминаний в запросе"))))
            .child(number(s, Number::PromptChars, s.t(i18n("rune.memory.prompt-chars", "Символов на воспоминания"))))
            .child(sk::hint(s.t(i18n("rune.memory.prompt-limit-help", "Оба лимита учитывают уже найденные воспоминания. Записи передаются целиком. Большой объём увеличивает расход токенов. Сохранённые записи не меняются."))).wrap())
            .child(models_toggle(s,"models-dedup",s.t(i18n("rune.standard.deduplicate-on-add", "Дедуп при добавлении")),v.memory.model_add_dedup_enabled,true,ModelsEdit::MemoryDedup{observed:v.memory.model_add_dedup_enabled})).child(sk::hint(s.t(i18n("rune.standard.memory.proposals", "Только воспоминания, предложенные моделью; ручной редактор не затрагивается.")))).child(number(s,Number::Dedup,s.t(i18n("rune.standard.memory.dedup-range", "Порог дедупа (0.5–1.0)"))))))
        .child(section(s,"models-web",s.t(i18n("rune.standard.web-tools", "Веб-инструменты")),s.t(i18n("rune.standard.web-tools.description", "Адрес поиска и разрешённые домены чтения.")),'\u{f0ac}',false,web_tools::view(s,&v.tools)))
        .child(section(s,"models-reminders",s.t(i18n("rune.standard.reminders", "Напоминания")),s.t(i18n("rune.standard.scheduling-and-local-time", "Планирование и локальное время.")),'\u{f0f3}',false,reminders::view(s,&v.reminders)))
        .child(section(s,"models-rag",s.t(i18n("rune.standard.rag-and-embeddings", "RAG и эмбеддинги")),s.t(i18n("rune.standard.rag.description", "Поиск по истории и подключённые семантические модели.")),'\u{f1c0}',true,rag))
}
fn camera_selector(s: &State, v: &AppSettings, ready: bool, layer: &mut Vec<El>) -> El {
    use rune_kit::ComboboxOption;
    let inventory = s.capture_view();
    let receipt = inventory.map(|v| v.camera_inventory);
    let epoch = s.navigation_epoch();
    let mount = s.camera_surface_epoch();
    let mut options = vec![ComboboxOption::new(
        "none",
        s.t(i18n("rune.standard.not-selected", "Не выбрана")),
    )];
    if let Some(view) = inventory {
        for (index, name) in view.cameras.iter().enumerate() {
            let duplicates = view.cameras.iter().filter(|n| *n == name).count();
            let title = if duplicates > 1 {
                format!("{name} ({})", index + 1)
            } else {
                name.clone()
            };
            options.push(ComboboxOption::new(index.to_string(), title));
        }
    }
    let selected = v.capture.camera.device_id.as_deref();
    let index = selected.and_then(|id| inventory.and_then(|view| view.camera_index(id)));
    let current = index
        .map(|i| i.to_string())
        .or_else(|| selected.is_none().then(|| "none".into()));
    let shown = index
        .and_then(|i| options.get(i + 1))
        .map(|o| o.label.clone())
        .unwrap_or_else(|| {
            if selected.is_some() {
                s.t(i18n(
                    "rune.standard.selected-camera-unavailable",
                    "Выбранная камера недоступна",
                ))
            } else {
                s.t(i18n("rune.standard.not-selected", "Не выбрана"))
            }
        });
    let enabled = ready && s.camera_picker_enabled(epoch) && receipt.is_some();
    crate::desktop::components::scoped_combobox::View {
        key: "capture-camera",
        title: s.t(i18n("rune.standard.camera", "Камера")),
        search: s.t(strings::asr_search_devices()),
        empty: s.t(strings::hub_empty_filter()),
        current,
        options,
        trigger: sk::field_trigger(s, "capture-camera-value", shown, None).w_full(),
        width: 300.0,
        max_height: 240.0,
        disabled: !enabled,
        render_option: None,
    }
    .build(
        s.camera_picker_binding(),
        move |s: &mut State| s.camera_picker_at(epoch, mount, receipt?),
        move |s: &mut State, id, _| {
            let Some(inventory) = receipt else {
                return;
            };
            let index = if id == "none" {
                None
            } else {
                let Ok(i) = id.parse::<usize>() else {
                    return;
                };
                Some(i)
            };
            s.choose_camera_at(epoch, mount, inventory, index);
        },
        &sk::form_kit(),
        layer,
    )
}
pub fn images(s: &State, v: &AppSettings, layer: &mut Vec<El>) -> El {
    let cap = s.capture_view();
    let ready = s.camera_controls_ready();
    let epoch = s.navigation_epoch();
    let mount = s.camera_surface_epoch();
    use super::super::features::standard_controls::GameCameraField;
    let camera_policy = v.capture.game_camera;
    let camera_enabled = v.capture.effective_game_camera().enabled;
    let screen = col().gap(8.0).child(control_toggle(
        s,
        ControlToggle {
            key: "images-screen-allowed",
            title: s.t(i18n("rune.controls.screenshots", "Разрешить снимки экрана")),
            description: None,
            on: v.capture.screen_allowed,
            enabled: true,
            surface: StandardSurface::Screen,
            edit: ControlEdit::Screen {
                observed: v.capture.screen_allowed,
            },
        },
    ));
    let camera = col()
        .gap(8.0)
        .child(control_toggle(
            s,
            ControlToggle {
                key: "images-webcam-allowed",
                title: s.t(i18n("rune.controls.webcam", "Разрешить снимки камеры")),
                description: None,
                on: v.capture.webcam_allowed,
                enabled: true,
                surface: StandardSurface::Webcam,
                edit: ControlEdit::Webcam {
                    observed: v.capture.webcam_allowed,
                },
            },
        ))
        .child(sk::field_row(
            s.t(i18n("rune.standard.camera", "Камера")),
            camera_selector(s, v, ready, layer),
        ))
        .child(button(
            s,
            "images-refresh-cameras",
            s.t(i18n("rune.standard.refresh-list", "Обновить список")),
            ready,
            move |s| s.refresh_cameras_at(epoch, mount),
        ))
        .children(
            cap.filter(|v| !v.status.is_empty())
                .map(|v| sk::hint(&v.status)),
        );
    let game_camera = col()
        .gap(8.0)
        .child(control_toggle(
            s,
            ControlToggle {
                key: "game-images-enable",
                title: s.t(i18n(
                    "rune.controls.game-images",
                    "Разрешить игровые изображения",
                )),
                description: None,
                on: v.capture.game_images_allowed,
                enabled: true,
                surface: StandardSurface::GameCamera,
                edit: ControlEdit::GameImages {
                    observed: v.capture.game_images_allowed,
                },
            },
        ))
        .child(control_toggle(
            s,
            ControlToggle {
                key: "game-camera-enable",
                title: s.t(i18n("rune.controls.camera", "Камера Миты")),
                description: None,
                on: camera_policy.enabled,
                enabled: v.capture.game_images_allowed,
                surface: StandardSurface::GameCamera,
                edit: ControlEdit::GameCamera {
                    field: GameCameraField::Enabled,
                    observed: camera_policy.enabled,
                },
            },
        ))
        .child(control_toggle(
            s,
            ControlToggle {
                key: "game-camera-continuous",
                title: s.t(i18n("rune.controls.continuous", "Непрерывный захват")),
                description: None,
                on: camera_policy.continuous,
                enabled: camera_enabled,
                surface: StandardSurface::GameCamera,
                edit: ControlEdit::GameCamera {
                    field: GameCameraField::Continuous,
                    observed: camera_policy.continuous,
                },
            },
        ))
        .child(control_toggle(
            s,
            ControlToggle {
                key: "game-camera-on-demand",
                title: s.t(i18n("rune.controls.on-demand", "Снимки по запросу")),
                description: None,
                on: camera_policy.on_demand,
                enabled: camera_enabled,
                surface: StandardSurface::GameCamera,
                edit: ControlEdit::GameCamera {
                    field: GameCameraField::OnDemand,
                    observed: camera_policy.on_demand,
                },
            },
        ));
    let options = col()
        .gap(8.0)
        .child(sk::hint(s.t(i18n("rune.controls.screen", "Экран"))))
        .child(control_toggle(
            s,
            ControlToggle {
                key: "images-screen-on-send",
                title: s.t(i18n(
                    "rune.controls.attach-screen",
                    "Прикладывать снимок экрана к сообщению",
                )),
                description: Some(s.t(i18n(
                    "rune.controls.attach-screen-help",
                    "При отправке текста из песочницы свежий снимок передаётся выбранной модели.",
                ))),
                on: v.capture.screen_on_send,
                enabled: v.capture.screen_allowed,
                surface: StandardSurface::ImageOptions,
                edit: ControlEdit::ScreenOnSend {
                    observed: v.capture.screen_on_send,
                },
            },
        ))
        .child(number(
            s,
            Number::ScreenQuality,
            s.t(i18n("rune.controls.jpeg", "Качество JPEG (%)")),
        ))
        .child(number(
            s,
            Number::ScreenWidth,
            s.t(i18n("rune.controls.frame-width", "Макс. ширина кадра")),
        ))
        .child(number(
            s,
            Number::ScreenHeight,
            s.t(i18n("rune.controls.frame-height", "Макс. высота кадра")),
        ))
        .child(sk::hint(
            s.t(i18n("rune.controls.webcam-title", "Веб-камера")),
        ))
        .child(number(
            s,
            Number::WebcamQuality,
            s.t(i18n("rune.controls.jpeg", "Качество JPEG (%)")),
        ))
        .child(number(
            s,
            Number::WebcamWidth,
            s.t(i18n("rune.controls.frame-width", "Макс. ширина кадра")),
        ))
        .child(number(
            s,
            Number::WebcamHeight,
            s.t(i18n("rune.controls.frame-height", "Макс. высота кадра")),
        ))
        .child(sk::hint(s.t(i18n("rune.controls.camera", "Камера Миты"))))
        .child(number(
            s,
            Number::GameCameraInterval,
            s.t(i18n("rune.controls.interval", "Интервал захвата (мс)")),
        ))
        .child(number(
            s,
            Number::GameCameraBuffer,
            s.t(i18n("rune.controls.buffer", "Макс. кадров в буфере")),
        ))
        .child(number(
            s,
            Number::GameCameraFrames,
            s.t(i18n("rune.controls.frames", "Макс. кадров на запрос")),
        ))
        .child(number(
            s,
            Number::GameCameraQuality,
            s.t(i18n("rune.controls.jpeg", "Качество JPEG (%)")),
        ));
    col()
        .w_full()
        .gap(12.0)
        .child(section(
            s,
            "images-screen",
            s.t(i18n("rune.controls.screen", "Экран")),
            s.t(i18n(
                "rune.controls.screen-help",
                "Параметры снимков экрана в Песочнице.",
            )),
            '\u{f108}',
            true,
            screen,
        ))
        .child(section(
            s,
            "images-camera",
            s.t(i18n("rune.standard.webcam", "Веб-камера")),
            s.t(i18n(
                "rune.standard.camera.description",
                "Устройство для ручного кадра в Песочнице.",
            )),
            '\u{f030}',
            true,
            camera,
        ))
        .child(section(
            s,
            "images-mita",
            s.t(i18n("rune.controls.images", "Игровые изображения")),
            s.t(i18n(
                "rune.controls.images-help",
                "Кадры телевизора и камера Миты.",
            )),
            '\u{f03d}',
            false,
            game_camera,
        ))
        .child(sk::collapsible(
            s,
            "images-vision",
            s.t(i18n("rune.controls.images-vision", "Кадры и Vision")),
            Some(s.t(i18n(
                "rune.controls.images-vision-help",
                "Описания кадров и качество изображений из истории для модели.",
            ))),
            '\u{f03e}',
            false,
            vision_history(s, v),
        ))
        .child(section(
            s,
            "images-options",
            s.t(i18n("rune.controls.image-options", "Расширенные настройки")),
            s.t(i18n(
                "rune.controls.image-options-help",
                "Снимок при отправке текста, размеры, качество и буфер кадров.",
            )),
            '\u{f1de}',
            false,
            options,
        ))
}
fn update_status(s: &State, r: &Result<U, String>) -> String {
    match r {
        Ok(U::NotPublished) => s.t(i18n(
            "rune.standard.update.none",
            "Обновление пока не опубликовано.",
        )),
        Ok(U::UnsupportedPlatform) => s.t(i18n(
            "rune.standard.unsupported-platform",
            "Платформа не поддерживается.",
        )),
        Ok(U::NoCompatibleArtifact { tag }) => format!(
            "{tag}: {}",
            s.t(i18n(
                "rune.standard.update.unsupported",
                "нет проверяемого пакета для этой платформы"
            ))
        ),
        Ok(U::UncomparableVersion { tag }) => format!(
            "{tag}: {}",
            s.t(i18n(
                "rune.standard.version-cannot-be-compared",
                "версия несопоставима"
            ))
        ),
        Ok(U::Current { tag }) => format!(
            "{tag}: {}",
            s.t(i18n("rune.standard.up-to-date", "версия актуальна"))
        ),
        Ok(U::OlderPublished { tag }) => format!(
            "{tag}: {}",
            s.t(i18n(
                "rune.standard.published-release-is-older",
                "релиз старее установленного"
            ))
        ),
        Ok(U::Available { tag, asset_name }) => format!("{tag} · {asset_name}"),
        Err(e) => e.clone(),
    }
}
pub fn updates(s: &State) -> El {
    use crate::desktop::{features::releases::Surface, release_state::ReleaseIntent};
    let Some(feed) = s.release_read(Surface::Updates) else {
        return rune::el();
    };
    let binding = feed.binding;
    use crate::desktop::features::native_update::{Action, Operation};
    let u = s.updater_read();
    let scope = u.scope;
    let status = if matches!(u.pending, Some(Operation::Prepare(_))) {
        s.t(i18n(
            "rune.standard.preparing-verified-package",
            "Подготовка проверенного пакета…",
        ))
    } else if matches!(u.pending, Some(Operation::Check(_))) {
        s.t(i18n("rune.standard.checking-release", "Проверка релиза…"))
    } else if matches!(u.pending, Some(Operation::Download(_))) {
        s.t(i18n(
            "rune.standard.downloading-and-verifying",
            "Проверенное скачивание…",
        ))
    } else {
        u.checked.map(|r| update_status(s, r)).unwrap_or_else(|| {
            s.t(i18n(
                "rune.standard.not-checked-yet",
                "Проверка ещё не выполнялась.",
            ))
        })
    };
    let mut native = col()
        .gap(8.0)
        .child(sk::value_row(
            s.t(i18n(
                "rune.standard.installed-version",
                "Установленная версия",
            )),
            format!("v{}", neuromita::version::VERSION),
        ))
        .child(sk::operation_feedback(
            "updates-check-feedback",
            Some((status, MUTED)),
        ))
        .child(
            row()
                .gap(8.0)
                .child(button(
                    s,
                    "updates-check",
                    s.t(i18n(
                        "rune.standard.check-for-updates",
                        "Проверить обновления",
                    )),
                    u.can_check,
                    move |s| s.updater_action(scope, Action::Check),
                ))
                .child(button(
                    s,
                    "updates-download",
                    s.t(i18n("rune.standard.download", "Скачать")),
                    u.can_download,
                    move |s| s.updater_action(scope, Action::Download),
                )),
        );
    native = native.child(sk::operation_feedback(
        "updates-download-feedback",
        u.download.map(|result| {
            (
                match result {
                    Ok(D::Verified {
                        tag,
                        asset_name,
                        size,
                        ..
                    }) => format!(
                        "{tag} · {asset_name} · {size} B — {}",
                        s.t(i18n(
                            "rune.standard.update.verified",
                            "Скачано и проверено. Можно установить."
                        ))
                    ),
                    Ok(D::NotEligible(r)) => update_status(s, &Ok(r.clone())),
                    Err(e) => e.clone(),
                },
                if result.is_err() { DANGER } else { MUTED },
            )
        }),
    ));
    native = native.child(button(
        s,
        "updates-install",
        s.t(i18n(
            "rune.standard.install-and-restart",
            "Установить и перезапустить",
        )),
        u.can_install && u.review.is_none(),
        move |s| s.updater_action(scope, Action::Review),
    ));
    if let Some(D::Verified {
        tag,
        asset_name,
        size,
        ..
    }) = u.review
    {
        native=native.child(sk::hint(format!("{tag} · {asset_name} · {size} B"))).child(sk::hint(s.t(i18n("rune.standard.update.close-confirmation", "Чтобы установить обновление, приложение закроется. Сохраните незавершённые изменения. Продолжить?"))))
            .child(row().gap(8.0).child(button(s,"updates-install-confirm",s.t(i18n("rune.standard.confirm", "Подтвердить")),u.can_install,move|s|s.updater_action(scope,Action::Confirm))).child(button(s,"updates-install-cancel",s.t(i18n("rune.standard.cancel", "Отмена")),true,move|s|s.updater_action(scope,Action::Cancel))));
    }
    native = native.child(sk::operation_feedback(
        "updates-install-feedback",
        u.error.map(|error| (error.to_owned(), DANGER)),
    ));
    let mut releases = col().gap(8.0).child(
        row()
            .gap(8.0)
            .child(
                sk::button_enabled(
                    "updates-feed-refresh",
                    s.t(i18n("rune.standard.refresh-list", "Обновить список")),
                    None,
                    false,
                    feed.can_refresh,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.release_intent(binding, ReleaseIntent::Refresh, tx)
                })
                .build(),
            )
            .child(
                sk::button_enabled(
                    "updates-feed-open",
                    s.t(i18n("rune.standard.all-releases", "Все релизы")),
                    None,
                    false,
                    feed.can_browse,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.release_intent(binding, ReleaseIntent::BrowseAll, tx)
                })
                .build(),
            ),
    );
    releases = releases.child(sk::operation_feedback(
        "updates-feed-feedback",
        match feed.state {
            ReleaseLoadState::Failed(error) => Some((error.to_string(), DANGER)),
            _ => None,
        },
    ));
    for r in feed.records.iter() {
        let id = r.id.clone();
        releases = releases.child(
            row()
                .key(format!("updates-release-row-{}", r.id))
                .gap(8.0)
                .items_center()
                .child(sk::ink(&r.title).grow(1.0).wrap())
                .child(sk::hint(&r.date))
                .child(
                    sk::button(
                        &format!("updates-release-{}", r.id),
                        s.t(strings::releases_open()),
                        None,
                        false,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.release_intent(binding, ReleaseIntent::Open(&id), tx)
                    })
                    .build(),
                ),
        );
    }
    col()
        .w_full()
        .gap(12.0)
        .child(section(
            s,
            "updates-native",
            s.t(i18n("rune.standard.app-update", "Обновление приложения")),
            s.t(i18n(
                "rune.standard.update.description",
                "Проверка, скачивание и установка новой версии.",
            )),
            '\u{f2f1}',
            true,
            native.child(sk::hint(s.t(i18n(
                "rune.standard.update.data-moved",
                "Если папка данных перенесена, обновите приложение вручную.",
            )))),
        ))
        .child(section(
            s,
            "updates-feed",
            s.t(i18n("rune.standard.release-history", "История релизов")),
            s.t(i18n(
                "rune.standard.project-release-feed",
                "Лента релизов проекта.",
            )),
            '\u{f1da}',
            true,
            releases,
        ))
}
pub fn mcp(s: &State) -> El {
    use super::super::features::mcp::Field;
    let read = s.mcp_read();
    let binding = read.binding;
    let mut body = col().w_full().gap(10.0);
    for (field, key, name, on) in [
        (
            Field::Enabled,
            "mcp-enable",
            s.t(i18n("settings.mcp.enable", "Включить MCP")),
            read.enabled,
        ),
        (
            Field::Write,
            "mcp-write",
            s.t(i18n("settings.mcp.write", "Разрешить изменение данных")),
            read.write,
        ),
        (
            Field::Content,
            "mcp-content",
            s.t(i18n("settings.mcp.content", "Разрешить чтение содержимого")),
            read.content,
        ),
    ] {
        body = body.child(
            row()
                .w_full()
                .min_h(30.0)
                .items_center()
                .child(sk::ink(name.clone()).grow(1.0).wrap())
                .child(sk::switch_control(key, name, on, read.editable, move |s| {
                    s.mcp_toggle(binding, field, on)
                })),
        );
        if matches!(field, Field::Enabled) {
            body = body.child(sk::field_row(
                "HTTP URL".into(),
                sk::line_edit_opt(
                    read.endpoint,
                    "mcp-endpoint",
                    "HTTP URL",
                    "http://127.0.0.1:8766/mcp".into(),
                    read.editable,
                    move |s: &mut State| s.mcp_editor(binding),
                ),
            ));
        }
    }
    if let Some(v) = read.status {
        let endpoint = v.endpoint.clone();
        body = body.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    sk::status_pill(
                        "mcp-status",
                        format!(
                            "{} {}",
                            if v.active {
                                s.t(i18n("settings.mcp.active", "Активен"))
                            } else {
                                s.t(i18n("settings.mcp.inactive", "Неактивен"))
                            },
                            v.endpoint
                        ),
                        if v.active { SUCCESS } else { MUTED },
                    )
                    .grow(1.0)
                    .min_w(0.0),
                )
                .child(
                    sk::button_enabled(
                        "mcp-copy",
                        s.t(i18n("rune.standard.copy-url", "Копировать URL")),
                        None,
                        false,
                        !v.endpoint.is_empty(),
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        s.mcp_intent(binding, McpIntent::Copy(endpoint.clone()), tx)
                    })
                    .build(),
                ),
        );
    }
    body = body.child(sk::operation_feedback(
        "mcp-operation-feedback",
        read.status
            .and_then(|status| status.error.as_ref())
            .map(|error| (error.to_string(), DANGER)),
    ));
    if read.conflict {
        body = body.child(sk::hint(s.t(i18n(
            "rune.standard.mcp.conflict",
            "Настройки MCP изменены извне. Обновите черновик.",
        ))));
    }
    if !read.valid {
        body = body.child(sk::hint(s.t(i18n(
            "rune.standard.mcp.loopback",
            "Допустим HTTP loopback IP с явным портом и путём.",
        ))));
    }
    body.child(
        row()
            .gap(8.0)
            .child(
                sk::button_enabled(
                    "mcp-reset",
                    s.t(i18n("rune.standard.reset", "Сбросить")),
                    None,
                    false,
                    read.can_reset,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.mcp_intent(binding, McpIntent::Reset, tx)
                })
                .build(),
            )
            .child(
                sk::button_enabled(
                    "mcp-apply",
                    s.t(i18n("settings.mcp.apply", "Применить")),
                    None,
                    true,
                    read.can_save,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.mcp_intent(binding, McpIntent::Save, tx)
                })
                .build(),
            ),
    )
}
pub fn data(s: &State) -> El {
    col().w_full().gap(12.0).child(section(
        s,
        "dataset",
        s.t(i18n("rune.standard.data-collection", "Сбор данных")),
        s.t(i18n(
            "rune.standard.datasets-for-fine-tuning",
            "Наборы данных для дообучения.",
        )),
        '\u{f1c0}',
        true,
        dataset::view(s),
    ))
}

#[test]
fn rag_two_stage_switch_follows_the_persisted_native_policy() {
    use neuromita::retrieval_contract::FusionMode;
    use neuromita::settings::{InstalledWorkerReference, NativeKnowledgeSelection};
    for fusion in [
        FusionMode::Union,
        FusionMode::TwoStage,
        FusionMode::TwoStageOrUnion,
    ] {
        let selection = NativeKnowledgeSelection {
            embedding: InstalledWorkerReference {
                package_id: "semantic".into(),
                model_id: "fixture".into(),
            },
            cache_entries: 1024,
            fusion,
            reranker: None,
        };
        let restored: NativeKnowledgeSelection =
            serde_json::from_slice(&serde_json::to_vec(&selection).unwrap()).unwrap();
        assert_eq!(restored, selection);
        let mut snapshot = crate::desktop::settings_state::fixture();
        let settings = &mut std::sync::Arc::make_mut(&mut snapshot).values;
        settings.native_knowledge.0 = Some(restored);
        settings.history_generation.mode = HistoryGenerationMode::VectorKeywordFts;
        settings.history_generation.use_rrf = false;
        let mut state = State::fixture();
        state.settings = Some(snapshot);
        let mut rt = rune::Runtime::new(
            state,
            |state, _| {
                let v = &state.settings.as_ref().unwrap().values;
                knowledge_policy(
                    state,
                    v.native_knowledge.0.as_ref().unwrap(),
                    v.history_generation,
                )
            },
            (760.0, 900.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.016);
        let elements = rt.elements();
        let toggle = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("rag-two-stage-union"));
        assert_eq!(toggle.is_some(), fusion != FusionMode::Union);
        if let Some(toggle) = toggle {
            assert_eq!(toggle.role, "switch");
        }
    }
}

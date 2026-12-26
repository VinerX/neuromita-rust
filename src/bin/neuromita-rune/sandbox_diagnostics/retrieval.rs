//! Selection comes from the scoped request trace. Prompt markers carry no authority.
use super::*;
use neuromita::localization::i18n;

struct Fragment<'a> {
    name: &'a str,
    text: &'a str,
    closed: bool,
}

fn fragments<'a>(role: &str, text: &'a str) -> Vec<Fragment<'a>> {
    if role != "assistant" {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut lines = text.split_inclusive('\n');
    let mut offset = 0;
    while let Some(header) = lines.next() {
        let start = offset;
        offset += header.len();
        let Some(name) = header
            .trim()
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
        else {
            continue;
        };
        if !matches!(
            name,
            "ACTIVE MEMORY"
                | "LONG-TERM MEMORY"
                | "MEMORY ISLANDS"
                | "ENTITY RELATIONS"
                | "RETRIEVED DOCUMENT EVIDENCE"
                | "RETRIEVED TIMELINE EVIDENCE"
        ) {
            continue;
        }
        let close = format!("[/{name}]");

        let mut closed = false;
        for line in lines.by_ref() {
            offset += line.len();
            if line.trim() == close {
                closed = true;
                break;
            }
        }
        result.push(Fragment {
            name,
            text: &text[start..offset],
            closed,
        });
    }
    result
}

fn selection_text(
    s: &State,
    trace: &neuromita::knowledge::history_selection::HistorySelection,
) -> (String, Vec<(String, String)>) {
    use neuromita::knowledge::history_selection::{Decision, Selection};
    use neuromita::settings::HistoryGenerationMode;
    use std::fmt::Write;

    let status = match trace.outcome {
        Selection::EmptyArchive => s.t(i18n(
            "rune.retrieval.empty-archive",
            "Нет сообщений вне активного окна.",
        )),
        Selection::EmptyQuery => s.t(i18n("rune.retrieval.empty-query", "Нет слов для поиска.")),
        Selection::Capacity => s.t(i18n(
            "rune.retrieval.capacity",
            "Превышен лимит источников.",
        )),
        Selection::NoMatch => s.t(i18n("rune.retrieval.no-match", "Подходящих сообщений нет.")),
        Selection::NoHistory => s.t(i18n(
            "rune.retrieval.no-history",
            "Архивные сообщения не попали в отбор.",
        )),
        Selection::Selected => s.t(i18n(
            "rune.retrieval.selected",
            "Архивные сообщения отобраны для запроса.",
        )),
        Selection::Failed => s.t(i18n("rune.retrieval.failed", "Ошибка поиска.")),
    };
    let mut text = format!(
        "{:?}  ·  {} {}  ·  {} {}  ·  {} {}  ·  {} {}\n{}",
        trace.mode,
        s.t(i18n("rune.retrieval.window", "Окно диалога")),
        trace.active_limit,
        s.t(i18n("rune.retrieval.archive", "В архиве")),
        trace.archived,
        s.t(i18n("rune.retrieval.top", "Лимит")),
        trace.limit,
        s.t(i18n("rune.retrieval.rescore", "Повторно оценено")),
        trace.reranked,
        status
    );
    if matches!(
        trace.mode,
        HistoryGenerationMode::Vector
            | HistoryGenerationMode::Fusion
            | HistoryGenerationMode::VectorFts
            | HistoryGenerationMode::VectorKeywordFts
    ) && trace.candidates.iter().any(|row| row.vector.is_some())
    {
        let method = if trace.native_vectors {
            s.t(i18n("rune.retrieval.vector", "Векторы"))
        } else {
            s.t(i18n("rune.retrieval.trigrams", "Символьные триграммы"))
        };
        let _ = write!(text, "  ·  {method}");
    }
    let t = &trace.timing;
    let unit = s.t(neuromita::localization::i18n(
        "rune.retrieval.time-unit",
        "мс",
    ));
    let stages = [
        (
            s.t(neuromita::localization::i18n(
                "rune.retrieval.time-total",
                "Поиск всего",
            )),
            t.total_us,
        ),
        (
            s.t(neuromita::localization::i18n(
                "rune.retrieval.time-ready",
                "Ожидание моделей",
            )),
            t.model_wait_us,
        ),
        (
            s.t(neuromita::localization::i18n(
                "rune.retrieval.time-encoding",
                "Эмбеддинг запроса",
            )),
            t.query_us,
        ),
        (
            s.t(neuromita::localization::i18n(
                "rune.retrieval.time-batch",
                "Эмбеддинги записей",
            )),
            t.documents_us,
        ),
        (
            s.t(neuromita::localization::i18n(
                "rune.retrieval.time-rerank",
                "Повторное ранжирование",
            )),
            t.rerank_us,
        ),
    ];
    let mut first = true;
    for (name, value) in stages {
        if let Some(us) = value {
            let separator = if first { "\n" } else { "  ·  " };
            let _ = write!(text, "{separator}{name} {:.2} {unit}", us as f64 / 1000.0);
            first = false;
        }
    }
    if let Some(budget) = &trace.query_budget {
        let _ = write!(
            text,
            "\n{} {}/{}",
            s.t(i18n("rune.retrieval.query-budget", "Символы запроса")),
            budget.used,
            budget.limit
        );
        for (label, chars) in [
            (
                s.t(i18n("rune.retrieval.query-input", "Ввод")),
                budget.input,
            ),
            (
                s.t(i18n("rune.retrieval.query-reaction", "Причина реакции")),
                budget.reaction,
            ),
            (
                s.t(i18n("rune.retrieval.query-focus", "Фокус")),
                budget.focus,
            ),
            (
                s.t(i18n("rune.retrieval.query-event", "Событие")),
                budget.event,
            ),
            (
                s.t(i18n("rune.retrieval.history", "История")),
                budget.history,
            ),
            (
                s.t(i18n("rune.retrieval.query-description", "Описание")),
                budget.description,
            ),
        ] {
            if chars > 0 {
                let _ = write!(text, "  ·  {label} {chars}");
            }
        }
        if let Some(excluded) = &budget.exclusions {
            let mut first = true;
            for (label, count) in [
                (
                    s.t(i18n("rune.retrieval.query-outside", "Вне окна")),
                    excluded.outside_window,
                ),
                (
                    s.t(i18n("rune.retrieval.query-current", "Текущее событие")),
                    excluded.current,
                ),
                (
                    s.t(i18n("rune.retrieval.query-other", "Вне диалога")),
                    excluded.non_dialogue,
                ),
                (
                    s.t(i18n("rune.retrieval.query-role", "Фильтр ролей")),
                    excluded.wrong_role,
                ),
                (
                    s.t(i18n("rune.retrieval.query-blank", "Пустые сообщения")),
                    excluded.empty,
                ),
                (
                    s.t(i18n("rune.retrieval.query-slots", "Сверх лимита")),
                    excluded.over_slots,
                ),
            ] {
                if count > 0 {
                    if first {
                        let _ = write!(
                            text,
                            "\n{}",
                            s.t(i18n(
                                "rune.retrieval.query-excluded",
                                "Исключено из запроса"
                            ))
                        );
                        first = false;
                    }
                    let _ = write!(text, "  ·  {label} {count}");
                }
            }
        } else {
            let _ = write!(
                text,
                "\n{}",
                s.t(i18n(
                    "rune.retrieval.query-tail-off",
                    "Недавние реплики не добавляются."
                ))
            );
        }
    }
    let mut rows = Vec::new();
    for (index, row) in trace.candidates.iter().enumerate() {
        let source = if row.history {
            s.t(i18n("rune.retrieval.history", "История"))
        } else {
            s.t(i18n("rune.retrieval.memory", "Память"))
        };
        let decision = match row.decision {
            Decision::Included => s.t(i18n("rune.retrieval.included", "В контексте")),
            Decision::Limit => s.t(i18n("rune.retrieval.limit", "За пределами лимита")),
            Decision::TextBudget => s.t(i18n(
                "rune.retrieval.budget",
                "Не поместилось в блок памяти",
            )),
        };
        let title = format!("{source}  ·  {decision}   ·   {}", row.id);
        let mut text = format!("#{} ({:.5})", row.initial_rank, row.initial_score);
        if trace.reranked > 0 {
            let _ = write!(text, " → #{} ({:.5})", index + 1, row.final_score);
        }
        if let Some(rank) = row.vector {
            let _ = write!(
                text,
                "  ·  {} #{rank}",
                s.t(i18n("rune.retrieval.vector", "Векторы"))
            );
        }
        if let Some(rank) = row.keyword {
            let _ = write!(
                text,
                "  ·  {} #{rank}",
                s.t(i18n("rune.retrieval.lexical", "Ключевые слова"))
            );
        }
        if let Some(rank) = row.fts {
            let _ = write!(text, "  ·  FTS #{rank}");
        }
        rows.push((title, text));
    }
    (text, rows)
}

fn selection_notice(
    s: &State,
    route: Option<neuromita::knowledge::history_selection::HistoryRoute>,
) -> String {
    use neuromita::knowledge::history_selection::HistoryRoute::*;
    s.t(match route {
        Some(KnowledgeDisabled) => i18n("rune.retrieval.knowledge-off", "Поиск знаний отключён для этого запроса."),
        Some(HistoryDisabled) => i18n("rune.retrieval.history-off", "Поиск по архиву отключён для этого запроса."),
        Some(Separate) => i18n("rune.retrieval.separate", "Для истории и памяти выбран раздельный поиск. Общего рейтинга нет."),
        Some(Joint | Private) => i18n("rune.retrieval.selection-missing", "Результат отбора не сохранён."),
        None => i18n("rune.retrieval.markers", "Разделы по меткам в сохранённом запросе. Оценки поиска и порядок до повторного ранжирования в трассе отсутствуют."),
    }).to_string()
}

pub(super) fn view(s: &State, v: &DiagnosticView, binding: DiagnosticBinding) -> El {
    let mut body = col()
        .key("diagnostic-retrieval")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(10.0)
        .scroll(ScrollSpec::default());
    if let Some(ctx) = &v.context
        && let Some(owner) = ctx.owner
    {
        body = body.child(
            sk::hint(format!(
                "{}  {}\n{}  {}\n{}  {}",
                s.t(i18n("rune.retrieval.session", "Сессия")),
                owner.session.0,
                s.t(i18n("rune.retrieval.branch", "Ветка")),
                ctx.branch_id,
                s.t(i18n("rune.retrieval.owner", "Владелец памяти")),
                owner.actor.0
            ))
            .wrap(),
        );
        if let Some(identity) = &ctx.hardcore {
            let id = &identity.actor_instance_id;
            body = body.child(
                sk::hint(format!(
                    "{}  {}{}\n{}  {}",
                    s.t(i18n("rune.retrieval.actor", "Экземпляр персонажа")),
                    id.text,
                    if id.truncated { "…" } else { "" },
                    s.t(i18n("rune.retrieval.epoch", "Эпоха памяти")),
                    identity.epoch
                ))
                .wrap(),
            );
        }
    }
    if let Some(budget) = v
        .context
        .as_ref()
        .and_then(|ctx| ctx.memory_budget.as_ref())
    {
        let used = s.t(i18n(
            "rune.retrieval.memory-size",
            "Символов в блоке памяти",
        ));
        let omitted = s.t(i18n(
            "rune.retrieval.memory-overflow",
            "Активные факты, которые не поместились в блок памяти",
        ));
        let limit = s.t(i18n("rune.memory.prompt-limit", "Воспоминаний в запросе"));
        let limited = s.t(i18n(
            "rune.retrieval.memory-count",
            "Не вошли из-за ограничения числа воспоминаний",
        ));
        body = body.child(
            label(
                format!(
                    "{used}  {} / {}  ·  {limit}  ≤ {}",
                    budget.used_chars, budget.max_chars, budget.max_records
                ),
                13.0,
                600.0,
                YELLOW,
            )
            .wrap(),
        );
        for (reason, ids) in [(omitted, &budget.omitted), (limited, &budget.limited)] {
            if ids.is_empty() {
                continue;
            }
            body = body
                .child(label(format!("{reason}  ·  {}", ids.len()), 12.0, 600.0, YELLOW).wrap())
                .child(
                    sk::hint(
                        ids.iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("  ·  "),
                    )
                    .wrap(),
                );
        }
    }
    if let Some(selection) = v
        .context
        .as_ref()
        .and_then(|ctx| ctx.history_selection.as_ref())
    {
        let route = v.context.as_ref().and_then(|ctx| ctx.history_route);
        if route == Some(neuromita::knowledge::history_selection::HistoryRoute::Separate) {
            body = body.child(sk::hint(selection_notice(s, route)).wrap());
        }
        let (summary, rows) = selection_text(s, selection);
        body = body.child(label(summary, 13.0, 600.0, PURPLE).wrap());
        for ((title, ranks), candidate) in rows.into_iter().zip(&selection.candidates) {
            let included =
                candidate.decision == neuromita::knowledge::history_selection::Decision::Included;
            body = body.child(
                col()
                    .w_full()
                    .gap(4.0)
                    .padding(9.0)
                    .radius(5.0)
                    .fill(c("#232333"))
                    .child(label(title, 12.0, 600.0, if included { GREEN } else { YELLOW }).wrap())
                    .child(label(ranks, 12.0, 400.0, BLUE).wrap()),
            );
        }
        if !selection.candidates.is_empty() {
            let explanation = if selection.reranked == 0 {
                i18n(
                    "rune.retrieval.no-rescore",
                    "Повторного ранжирования не было. Показаны позиции и оценки поиска.",
                )
            } else {
                i18n(
                    "rune.retrieval.rank",
                    "Позиция и оценка до и после повторного ранжирования. Ниже — фрагменты сохранённого запроса.",
                )
            };
            body = body.child(sk::hint(s.t(explanation)).wrap());
        }
    } else {
        body = body.child(
            sk::hint(selection_notice(
                s,
                v.context.as_ref().and_then(|ctx| ctx.history_route),
            ))
            .wrap(),
        );
    }
    let Some(prompt) = &v.prompt else {
        return body.child(sk::hint(
            s.t(i18n("rune.retrieval.missing", "Запрос не сохранён.")),
        ));
    };
    let mut found = false;
    let mut partial = prompt.messages_truncated;
    for (position, message) in prompt.messages.iter().enumerate() {
        partial |= message.text.truncated;
        let parts = fragments(&message.role, &message.text.text);
        if parts.is_empty() {
            continue;
        }
        found = true;
        let source = position + usize::from(prompt.system_instruction.is_some());
        let index = message.index + usize::from(prompt.system_instruction.is_some());
        let title = format!(
            "{} #{} · {}",
            s.t(i18n("rune.retrieval.open", "Открыть сообщение")),
            index + 1,
            message.role
        );
        body = body.child(
            sk::button(
                &format!("diagnostic-rag-source-{source}"),
                title,
                None,
                false,
                std::convert::identity,
            )
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                let Some(ui) = DiagnosticsUi::at(s, binding) else {
                    return;
                };
                let Some(view) = ui.view.clone() else { return };
                let format = ui.format;
                let tree = tree(s, &view, format);
                let Some(target) = tree
                    .blocks
                    .iter()
                    .position(|b| matches!(b.kind,BlockKind::Message(i) if i==source))
                else {
                    return;
                };
                if let Some(ui) = DiagnosticsUi::at(s, binding) {
                    ui.select_section(Section::Prompt);
                    ui.select_block(target, Some(tree.messages[source].run));
                    tx.scroll_into_view(format!("diagnostic-block-{target}"));
                }
            })
            .build(),
        );
        for part in parts {
            partial |= !part.closed;
            body = body
                .child(label(part.name, 13.0, 600.0, GREEN))
                .child(code(part.text, "", false));
        }
    }
    if partial {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.retrieval.incomplete",
                "Сохранены не все сообщения или разделы. Выборка может быть неполной.",
            )))
            .wrap(),
        );
    }
    if !found {
        body = body.child(
            sk::hint(s.t(i18n(
                "rune.retrieval.empty",
                "В сохранённой части запроса метки RAG и памяти не найдены.",
            )))
            .wrap(),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_history_trace_is_not_treated_as_disabled() {
        use neuromita::knowledge::history_selection::HistoryRoute::*;
        let s = State::fixture();
        let notices = [
            None,
            Some(KnowledgeDisabled),
            Some(HistoryDisabled),
            Some(Separate),
            Some(Joint),
        ]
        .map(|route| selection_notice(&s, route));
        assert_eq!(
            notices
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            5
        );
    }

    #[test]
    fn private_selection_shows_both_ranks_and_the_actual_source() {
        use neuromita::knowledge::history_selection::*;
        let id = uuid::Uuid::new_v4();
        let trace = HistorySelection {
            mode: neuromita::settings::HistoryGenerationMode::Fusion,
            active_limit: 10,
            archived: 17,
            limit: 1,
            reranked: 2,
            native_vectors: true,
            outcome: Selection::Selected,
            query_budget: Some(Box::new(HistoryQueryBudget {
                used: 237,
                limit: 2048,
                input: 115,
                history: 121,
                exclusions: Some(QueryExclusions {
                    wrong_role: 13,
                    ..Default::default()
                }),
                ..Default::default()
            })),
            timing: RetrievalTiming {
                total_us: Some(12340),
                rerank_us: Some(1020),
                ..Default::default()
            },
            candidates: vec![Candidate {
                id,
                history: true,
                vector: Some(4),
                keyword: None,
                fts: Some(2),
                initial_rank: 2,
                initial_score: 0.125,
                final_score: 0.7,
                decision: Decision::Included,
            }],
        };
        let (summary, rows) = selection_text(&State::fixture(), &trace);
        assert!(summary.contains("12.34") && summary.contains("1.02"));
        assert!(
            summary.contains("237/2048") && summary.contains(" 121") && summary.contains(" 13")
        );
        let mut old = serde_json::to_value(&trace).unwrap();
        old.as_object_mut().unwrap().remove("query_budget");
        old.as_object_mut().unwrap().remove("timing");
        let old: HistorySelection = serde_json::from_value(old).unwrap();
        assert!(
            !selection_text(&State::fixture(), &old)
                .0
                .contains("237/2048")
        );
        assert!(old.timing.total_us.is_none());
        let (title, text) = &rows[0];
        assert!(title.contains(&id.to_string()));
        assert!(text.contains("#2 (0.12500) → #1 (0.70000)"));
        assert!(text.contains("FTS #2") && text.contains("#4"));

        let mut single = trace;
        single.reranked = 0;
        single.timing.rerank_us = None;
        single.candidates[0].initial_rank = 1;
        single.candidates[0].final_score = single.candidates[0].initial_score;
        let (_, rows) = selection_text(&State::fixture(), &single);
        assert!(rows[0].1.starts_with("#1 (0.12500)"));
        assert!(!rows[0].1.contains('→'));
    }

    #[test]
    fn mixed_sections_preserve_order_source_and_incomplete_tail() {
        let first = "[LONG-TERM MEMORY]\r\nПример\r\n[/LONG-TERM MEMORY]\r\n";
        let last = "[RETRIEVED TIMELINE EVIDENCE]\nevent=abc text=…";
        let text = format!("{first}{last}");
        let parts = fragments("assistant", &text);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, first);
        assert!(parts[0].closed);
        assert_eq!(parts[1].text, last);
        assert!(!parts[1].closed);
        assert!(fragments("user", &text).is_empty());
        assert!(fragments("assistant", "quoted [MEMORY ISLANDS]").is_empty());
    }
}

//! Bounded projection of the native session log; Rune owns virtual rows and styling.
use super::theme::{self, c};
use rune_kit::{AnsiLog, AnsiPalette, Kit};

use super::{
    features::logs::{LogDelta, Logs, ReadPlan},
    file_work::FileWork,
    log_reader::LogCursor,
    state::State,
};
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

use super::features::logs::{Projection, is_issue};
use super::log_document::LogDocument;
#[path = "log_query.rs"]
mod query;
use neuromita::request::{RejectionCategory, RejectionCode, RejectionField};
use neuromita::{
    diagnostics::attempt::ResultKind, generation_contract::ProviderFailureDetail,
    localization::i18n,
};
pub(super) use query::{Column, HttpFailure, Order, Row, Scope};

#[derive(Default)]
struct Format {
    technical: bool,
    issues_only: bool,
    zone: Option<chrono_tz::Tz>,
    labels: Labels,
}
struct Labels {
    events: Vec<(&'static str, &'static str, String)>,
    number: String,
    success: String,
    busy: String,
    timeout: String,
    connection: String,
    invalid: String,
    unavailable: String,
    other: String,
    retry: String,
    retry_now: String,
    ms: String,
    system: String,
    provider: String,
    generation: String,
    desktop: String,
    startup: String,
    startup_phases: [(&'static str, String); 12],
    failure_details: [(ProviderFailureDetail, &'static str, String); 11],
    worker: String,
    capture: String,
    acceptance: String,
    context_preparation: String,
    retrieval: String,
    invalid_request: String,
    missing_session: String,
    unsupported_parameter: String,
    invalid_parameter: String,
    context_length: String,
    authentication: String,
    permission: String,
    model_not_found: String,
    rate_limit: String,
    quota: String,
    service_unavailable: String,
    content_policy: String,
    invalid_json: String,
    invalid_response: String,
    unknown: String,
    queue: String,
    voice: String,
    limit: String,
    incomplete: String,
    http_failure: String,
}
impl Default for Labels {
    fn default() -> Self {
        Self::new(|text| text.source().to_owned())
    }
}
impl Labels {
    fn new(t: impl Fn(neuromita::localization::LocalizedText) -> String) -> Self {
        use ProviderFailureDetail::*;
        Self {
            events: vec![
                (
                    "desktop",
                    "desktop runtime thread started",
                    t(i18n("rune.logs.event.runtime_start", "Интерфейс запущен")),
                ),
                (
                    "desktop",
                    "desktop runtime thread finished",
                    t(i18n(
                        "rune.logs.event.runtime_end",
                        "Работа интерфейса завершена",
                    )),
                ),
                (
                    "desktop",
                    "first conversation snapshot ready",
                    t(i18n(
                        "rune.logs.event.history_ready",
                        "История диалога загружена",
                    )),
                ),
                (
                    "desktop",
                    "desktop operation reported a failure",
                    t(i18n(
                        "rune.logs.event.operation_failed",
                        "Ошибка операции в приложении",
                    )),
                ),
                (
                    "capture",
                    "ASR restart requested",
                    t(i18n(
                        "rune.logs.event.asr_restart",
                        "Запрошен перезапуск распознавания речи",
                    )),
                ),
                (
                    "capture",
                    "ASR restart could not be scheduled",
                    t(i18n(
                        "rune.logs.event.asr_failed",
                        "Не удалось перезапустить распознавание речи",
                    )),
                ),
                (
                    "worker",
                    "RVC session initialized",
                    t(i18n(
                        "rune.logs.event.rvc_ready",
                        "Голосовой модуль RVC готов",
                    )),
                ),
                (
                    "context_preparation",
                    "character context preparation invalidated",
                    t(i18n(
                        "rune.logs.event.context_changed",
                        "Контекст изменился во время подготовки",
                    )),
                ),
                (
                    "acceptance",
                    "response rejected after context changed",
                    t(i18n(
                        "rune.logs.event.stale",
                        "Ответ отклонён после изменения контекста",
                    )),
                ),
                (
                    "acceptance",
                    "discarded forbidden relationship fields under mind control",
                    t(i18n(
                        "rune.logs.event.relationships",
                        "Изменения отношений отфильтрованы",
                    )),
                ),
                (
                    "retrieval",
                    "private history reranked",
                    t(i18n(
                        "rune.logs.event.reranked",
                        "Результаты поиска по личной истории пересортированы",
                    )),
                ),
                (
                    "system",
                    "process panic",
                    t(i18n("rune.logs.event.panic", "Критический сбой приложения")),
                ),
                (
                    "system",
                    "lifecycle boundary stage=gui_start",
                    t(i18n("rune.logs.event.gui_start", "Запуск приложения")),
                ),
                (
                    "system",
                    "lifecycle boundary stage=gui_finish",
                    t(i18n("rune.logs.event.gui_finish", "Завершение приложения")),
                ),
                (
                    "system",
                    "lifecycle boundary stage=cli_start",
                    t(i18n(
                        "rune.logs.event.cli_start",
                        "Запуск консольной команды",
                    )),
                ),
                (
                    "system",
                    "lifecycle boundary stage=cli_finish",
                    t(i18n(
                        "rune.logs.event.cli_finish",
                        "Завершение консольной команды",
                    )),
                ),
                (
                    "startup",
                    "slow application startup phase",
                    t(i18n("rune.logs.event.slow_start", "Долгий этап запуска")),
                ),
                (
                    "provider",
                    "provider retry scheduled",
                    t(i18n("rune.logs.event.retry", "Запланирован повтор запроса")),
                ),
            ],
            number: t(i18n("rune.logs.number", "Попытка")),
            success: t(i18n("rune.logs.success", "Ответ получен")),
            busy: t(i18n(
                "rune.logs.busy",
                "Сервис временно недоступен (HTTP 503)",
            )),
            timeout: t(i18n("rune.logs.timeout", "Истекло время ожидания ответа")),
            connection: t(i18n("rune.logs.connection", "Ошибка соединения")),
            invalid: t(i18n("rune.logs.invalid", "Некорректный ответ")),
            unavailable: t(i18n("rune.logs.unavailable", "Провайдер недоступен")),
            other: t(i18n("rune.logs.other", "Ошибка генерации")),
            retry: t(i18n("rune.logs.retry", "Повтор через")),
            retry_now: t(i18n("rune.logs.retry_now", "Повтор сразу")),
            ms: t(i18n("rune.logs.ms", "мс")),
            system: t(i18n("rune.logs.system", "Система")),
            provider: t(i18n("rune.logs.provider", "Запрос к провайдеру")),
            generation: t(i18n("rune.logs.generation", "Генерация")),
            desktop: t(i18n("rune.logs.desktop", "Приложение")),
            startup: t(i18n("rune.logs.startup", "Запуск")),
            startup_phases: [
                (
                    "migrations",
                    t(i18n("rune.logs.startup.migrations", "Миграции")),
                ),
                (
                    "settings",
                    t(i18n("rune.logs.startup.settings", "Загрузка настроек")),
                ),
                (
                    "sources",
                    t(i18n("rune.logs.startup.sources", "Подготовка источников")),
                ),
                (
                    "listeners",
                    t(i18n("rune.logs.startup.listeners", "Запуск слушателей")),
                ),
                (
                    "timeline",
                    t(i18n("rune.logs.startup.timeline", "Загрузка истории")),
                ),
                (
                    "services",
                    t(i18n("rune.logs.startup.services", "Инициализация служб")),
                ),
                (
                    "retrieval_dispatch",
                    t(i18n(
                        "rune.logs.startup.retrieval_dispatch",
                        "Подготовка поиска",
                    )),
                ),
                (
                    "owners",
                    t(i18n(
                        "rune.logs.startup.owners",
                        "Инициализация компонентов",
                    )),
                ),
                (
                    "presenter",
                    t(i18n("rune.logs.startup.presenter", "Подготовка интерфейса")),
                ),
                (
                    "providers",
                    t(i18n(
                        "rune.logs.startup.providers",
                        "Инициализация провайдеров",
                    )),
                ),
                (
                    "profile",
                    t(i18n("rune.logs.startup.profile", "Открытие профиля")),
                ),
                (
                    "prompts",
                    t(i18n("rune.logs.startup.prompts", "Загрузка промптов")),
                ),
            ],
            failure_details: [
                (
                    Connect,
                    stringify!(Connect),
                    t(i18n("rune.logs.failure.connect", "Не удалось подключиться")),
                ),
                (
                    ReadBody,
                    stringify!(ReadBody),
                    t(i18n(
                        "rune.logs.failure.read_body",
                        "Сбой при чтении ответа",
                    )),
                ),
                (
                    InvalidHttpJson,
                    stringify!(InvalidHttpJson),
                    t(i18n(
                        "rune.logs.failure.invalid_http_json",
                        "Некорректный JSON HTTP-ответа",
                    )),
                ),
                (
                    InvalidStream,
                    stringify!(InvalidStream),
                    t(i18n(
                        "rune.logs.failure.invalid_stream",
                        "Некорректные данные в потоке ответа",
                    )),
                ),
                (
                    IncompleteStream,
                    stringify!(IncompleteStream),
                    t(i18n(
                        "rune.logs.failure.incomplete_stream",
                        "Поток оборвался до завершения",
                    )),
                ),
                (
                    ResponseTooLarge,
                    stringify!(ResponseTooLarge),
                    t(i18n(
                        "rune.logs.failure.response_too_large",
                        "Ответ превысил допустимый размер",
                    )),
                ),
                (
                    InvalidAnswerJson,
                    stringify!(InvalidAnswerJson),
                    t(i18n(
                        "rune.logs.failure.invalid_answer_json",
                        "Некорректный JSON ответа модели",
                    )),
                ),
                (
                    IncompleteAnswerJson,
                    stringify!(IncompleteAnswerJson),
                    t(i18n(
                        "rune.logs.failure.incomplete_answer_json",
                        "Неполный JSON ответа модели",
                    )),
                ),
                (
                    InvalidAnswerSchema,
                    stringify!(InvalidAnswerSchema),
                    t(i18n(
                        "rune.logs.failure.invalid_answer_schema",
                        "Ответ модели не соответствует схеме",
                    )),
                ),
                (
                    MissingAnswer,
                    stringify!(MissingAnswer),
                    t(i18n(
                        "rune.logs.failure.missing_answer",
                        "В ответе нет текста",
                    )),
                ),
                (
                    IncompleteAnswer,
                    stringify!(IncompleteAnswer),
                    t(i18n(
                        "rune.logs.failure.incomplete_answer",
                        "Модель не завершила ответ",
                    )),
                ),
            ],
            worker: t(i18n("rune.logs.worker", "Фоновая служба")),
            capture: t(i18n("rune.logs.capture", "Распознавание речи")),
            acceptance: t(i18n("rune.logs.acceptance", "Обработка ответа")),
            context_preparation: t(i18n(
                "rune.logs.context_preparation",
                "Подготовка контекста",
            )),
            retrieval: t(i18n("rune.logs.retrieval", "Поиск в памяти")),
            invalid_request: t(i18n("rune.logs.invalid_request", "Сервис отклонил запрос")),
            missing_session: t(i18n(
                "rune.logs.missing_session",
                "Сервису нужен идентификатор диалога",
            )),
            unsupported_parameter: t(i18n(
                "rune.logs.unsupported_parameter",
                "Модель не поддерживает параметр",
            )),
            invalid_parameter: t(i18n(
                "rune.logs.invalid_parameter",
                "Недопустимое значение параметра",
            )),
            context_length: t(i18n(
                "rune.logs.context_length",
                "Превышен размер контекста модели",
            )),
            authentication: t(i18n(
                "rune.logs.authentication",
                "Сервис не принял ключ API",
            )),
            permission: t(i18n("rune.logs.permission", "Нет доступа к ресурсу")),
            model_not_found: t(i18n(
                "rune.logs.model_not_found",
                "Модель не найдена или недоступна",
            )),
            rate_limit: t(i18n("rune.logs.rate_limit", "Слишком много запросов")),
            quota: t(i18n("rune.logs.quota", "Исчерпана квота сервиса")),
            service_unavailable: t(i18n(
                "rune.logs.service_unavailable",
                "Сервис временно недоступен",
            )),
            content_policy: t(i18n(
                "rune.logs.content_policy",
                "Ответ заблокирован фильтром сервиса",
            )),
            invalid_json: t(i18n(
                "rune.logs.invalid_json",
                "Сервис вернул некорректный JSON",
            )),
            invalid_response: t(i18n(
                "rune.logs.invalid_response",
                "Не удалось разобрать ответ модели",
            )),
            unknown: t(i18n(
                "rune.logs.unknown",
                "Сервис не сообщил распознаваемую причину",
            )),
            queue: t(i18n("rune.logs.queue", "Очередь запросов")),
            voice: t(i18n("rune.logs.voice", "Синтез речи")),
            limit: t(i18n(
                "rune.logs.limit",
                "Модель остановилась на лимите токенов",
            )),
            incomplete: t(i18n("rune.logs.incomplete", "Ответ получен не полностью")),
            http_failure: t(i18n("rune.logs.http_failure", "Ошибка HTTP")),
        }
    }
}

impl Labels {
    fn rejection(&self, category: RejectionCategory) -> &str {
        match category {
            RejectionCategory::InvalidRequest => &self.invalid_request,
            RejectionCategory::MissingSession => &self.missing_session,
            RejectionCategory::UnsupportedParameter => &self.unsupported_parameter,
            RejectionCategory::InvalidParameter => &self.invalid_parameter,
            RejectionCategory::ContextLength => &self.context_length,
            RejectionCategory::Authentication => &self.authentication,
            RejectionCategory::Permission => &self.permission,
            RejectionCategory::ModelNotFound => &self.model_not_found,
            RejectionCategory::RateLimit => &self.rate_limit,
            RejectionCategory::Quota => &self.quota,
            RejectionCategory::ServiceUnavailable => &self.service_unavailable,
            RejectionCategory::ContentPolicy => &self.content_policy,
            RejectionCategory::InvalidJson => &self.invalid_json,
            RejectionCategory::InvalidResponse => &self.invalid_response,
            RejectionCategory::Unknown => &self.unknown,
        }
    }
}

fn target(line: &str) -> Option<&str> {
    line.split_once("neuromita::diagnostics::")?
        .1
        .split_once(": ")
        .map(|(name, _)| name)
}

fn level_and_time(line: &str) -> (&str, Option<chrono::DateTime<chrono::FixedOffset>>) {
    let mut words = line.split_whitespace();
    let first = words.next().unwrap_or_default();
    let timestamp = chrono::DateTime::parse_from_rfc3339(first).ok();
    let level = if timestamp.is_some() {
        words.next().unwrap_or_default()
    } else {
        first
    };
    let level = match level {
        "INFO" | "WARN" | "ERROR" | "DEBUG" | "TRACE" => level,
        _ => "INFO",
    };
    (level, timestamp)
}

impl Format {
    #[cfg(test)]
    fn line(&self, line: &str) -> String {
        self.row(line).display
    }

    fn row(&self, line: &str) -> Row {
        let mut row = Row::default();
        row.display = self.render(line, &mut row);
        row
    }

    fn render(&self, line: &str, row: &mut Row) -> String {
        let (level, timestamp) = level_and_time(line);
        row.timestamp = timestamp;
        row.cells[Column::Level as usize] = level.into();
        let prefix = match timestamp {
            None => level.to_owned(),
            Some(time) if self.technical => format!("{} {level}", time.to_rfc3339()),
            Some(time) => match self.zone {
                Some(zone) => format!(
                    "{level}  {}",
                    time.with_timezone(&zone).format("%d.%m.%Y %H:%M:%S")
                ),
                None => format!("{level}  {} UTC", time.to_utc().format("%d.%m.%Y %H:%M:%S")),
            },
        };
        let labels = &self.labels;
        if !self.technical && timestamp.is_some() {
            row.cells[Column::Time as usize] = prefix[level.len()..].trim().to_owned();
        }
        if target(line) == Some("attempt")
            && let Some((event, request)) = query::attempt(line)
        {
            let detail = event.detail.and_then(|detail| {
                labels
                    .failure_details
                    .iter()
                    .find(|(kind, _, _)| *kind == detail)
            });
            let status = event
                .http_status
                .filter(|_| !matches!(event.result, ResultKind::Http(_)));
            if self.technical {
                let mut output = format!(
                    "{prefix} provider={} model={} attempt={} result={:?} retry_ms={:?}",
                    event.provider, event.model, event.number, event.result, event.retry_ms
                );
                if let Some((_, name, _)) = detail {
                    output.push_str(&format!(" detail={name}"));
                }
                if let Some(code) = status {
                    output.push_str(&format!(" http_status={code}"));
                }
                if let Some(request) = request {
                    output.push_str(&format!(" request_id={request}"));
                }
                return output;
            }
            let reason = match event.result {
                ResultKind::Http(503) => labels.busy.clone(),
                ResultKind::Http(code) => format!("HTTP {code}"),
                ResultKind::Timeout => labels.timeout.clone(),
                ResultKind::Connection => labels.connection.clone(),
                ResultKind::InvalidResponse => labels.invalid.clone(),
                ResultKind::Unavailable => labels.unavailable.clone(),
                ResultKind::Success => labels.success.clone(),
                ResultKind::Other => labels.other.clone(),
            };
            let retry = event
                .retry_ms
                .map(|ms| match ms {
                    0 => format!(" · {}", labels.retry_now),
                    _ => format!(" · {} {ms} {}", labels.retry, labels.ms),
                })
                .unwrap_or_default();
            let detail = detail
                .map(|(_, _, reason)| format!(" · {reason}"))
                .unwrap_or_default();
            let summary = format!(
                "{} {} · {reason}{detail}{retry}",
                labels.number, event.number
            );
            row.cells[Column::System as usize] = labels.generation.clone();
            row.cells[Column::Provider as usize] = event.provider.to_string();
            row.cells[Column::Model as usize] = event.model.to_string();
            row.cells[Column::Event as usize] = summary.clone();
            return format!("{prefix} {} · {} · {summary}", event.provider, event.model);
        }
        let (name, title) = match target(line) {
            Some("provider") => ("provider", labels.provider.clone()),
            Some("generation") => ("generation", labels.generation.clone()),
            Some("desktop") => ("desktop", labels.desktop.clone()),
            Some("startup") => ("startup", labels.startup.clone()),
            Some("worker") => ("worker", labels.worker.clone()),
            Some("capture") => ("capture", labels.capture.clone()),
            Some("acceptance") => ("acceptance", labels.acceptance.clone()),
            Some("context_preparation") => {
                ("context_preparation", labels.context_preparation.clone())
            }
            Some("retrieval") => ("retrieval", labels.retrieval.clone()),

            _ => ("system", labels.system.clone()),
        };
        let provider = matches!(name, "provider" | "generation");
        let stage = line.split_whitespace().find_map(|field| {
            if !provider {
                return None;
            }
            let stage = field.strip_prefix("stage=")?;
            let label = match stage {
                "ProviderHttp" => &labels.http_failure,
                "Queue" => &labels.queue,
                "VoiceSynthesis" => &labels.voice,
                "ProviderTimeout" => &labels.timeout,
                "ProviderResponse" | "ProviderResponseMalformed" => &labels.invalid,
                "ProviderConfiguration" => &labels.unavailable,
                "ProviderTransport" => &labels.connection,
                "ContextRetrieval" => &labels.retrieval,
                "PromptPreparation" => &labels.context_preparation,
                "Acceptance" => &labels.acceptance,
                "Internal" => &labels.other,
                _ => return None,
            };
            Some((stage, label))
        });
        let number = |field: &str| {
            line.split_whitespace().find_map(|token| {
                token
                    .strip_prefix(field)?
                    .strip_prefix('=')?
                    .parse::<u64>()
                    .ok()
            })
        };
        let status = provider
            .then(|| number("http_status").or_else(|| number("status")))
            .flatten()
            .filter(|n| !matches!(stage, Some(("ProviderTimeout", _))) && (100..600).contains(n));
        let token = |field: &str| {
            line.split_whitespace()
                .find_map(|s| s.strip_prefix(field)?.strip_prefix('='))
        };
        let rejection = provider
            .then(|| token("rejection_category").and_then(RejectionCategory::from_label))
            .flatten();
        let field = token("rejection_field").and_then(RejectionField::from_label);
        let code = token("rejection_code").and_then(RejectionCode::from_label);
        let phase = (name == "startup")
            .then(|| token("phase"))
            .flatten()
            .and_then(|phase| labels.startup_phases.iter().find(|(id, _)| *id == phase));
        let structured_detail = (name == "generation"
            && line.contains("invalid structured response v3 "))
        .then(|| token("detail"))
        .flatten()
        .and_then(|detail| {
            labels.failure_details.iter().find(|(kind, id, _)| {
                matches!(
                    kind,
                    ProviderFailureDetail::InvalidAnswerJson
                        | ProviderFailureDetail::IncompleteAnswerJson
                        | ProviderFailureDetail::InvalidAnswerSchema
                        | ProviderFailureDetail::MissingAnswer
                ) && *id == detail
            })
        });
        let complete = match token("complete") {
            Some("true") if provider => Some(true),
            Some("false") if provider => Some(false),
            _ => None,
        };
        let finish = token("finish_reason")
            .map(|v| v.trim_matches('"'))
            .filter(|value| {
                provider
                    && matches!(
                        *value,
                        "stop"
                            | "STOP"
                            | "length"
                            | "MAX_TOKENS"
                            | "SAFETY"
                            | "content_filter"
                            | "RECITATION"
                            | "completed"
                            | "tool_calls"
                            | "other"
                    )
            });
        if self.technical {
            let mut output = format!("{prefix} target={name}");
            if let Some((phase, _)) = phase {
                output.push_str(&format!(" phase={phase}"));
            }
            if let Some((stage, _)) = stage {
                output.push_str(&format!(" stage={stage}"));
            }
            if let Some(code) = status {
                output.push_str(&format!(" http_status={code}"));
            }
            if let Some(complete) = complete {
                output.push_str(&format!(" complete={complete}"));
            }
            if let Some(finish) = finish {
                output.push_str(&format!(" finish_reason={finish}"));
            }
            if let Some((_, detail, _)) = structured_detail {
                output.push_str(&format!(" detail={detail}"));
                for field in ["line", "column"] {
                    if let Some(value) = number(field) {
                        output.push_str(&format!(" {field}={value}"));
                    }
                }
            }
            if name == "generation"
                && let Some(request) = query::failed_request_id(line)
            {
                output.push_str(&format!(" request_id={request}"));
            }
            if let Some(reason) = rejection {
                output.push_str(&format!(" rejection_category={}", reason.as_str()));
                if let Some(field) = field {
                    output.push_str(&format!(" rejection_field={}", field.as_str()));
                }
                if let Some(code) = code {
                    output.push_str(&format!(" rejection_code={}", code.as_str()));
                }
            }
            if name != "system" {
                for field in [
                    "elapsed_ms",
                    "delay_ms",
                    "next_attempt",
                    "max_attempts",
                    "elapsed_us",
                    "suppressed",
                ] {
                    if let Some(value) = number(field) {
                        output.push_str(&format!(" {field}={value}"));
                    }
                }
            }
            output
        } else {
            let mut output = format!("{prefix} · {title}");
            let start = output.len();
            row.cells[Column::System as usize] = title;
            if let Some((_, _, caption)) = labels
                .events
                .iter()
                .find(|(source, event, _)| *source == name && line.contains(event))
            {
                output.push_str(&format!(" · {caption}"));
            }
            if let Some((_, phase)) = phase {
                output.push_str(&format!(" · {phase}"));
            }
            if let Some((_, _, reason)) = structured_detail {
                output.push_str(&format!(" · {reason}"));
            }
            if let Some(reason) = rejection {
                output.push_str(&format!(" · {}", labels.rejection(reason)));
                if let Some(field) = field {
                    output.push_str(&format!(" · {}", field.as_str()));
                }
                if let Some(code) = code.filter(|code| code.as_str() != reason.as_str()) {
                    output.push_str(&format!(" ({})", code.as_str()));
                }
            } else if let Some((_, reason)) =
                stage.filter(|(stage, _)| *stage != "ProviderHttp" || status.is_none())
            {
                output.push_str(&format!(" · {reason}"));
            }
            if let Some(code) = status.filter(|code| *code >= 300) {
                if code == 503 && rejection.is_none() {
                    output.push_str(&format!(" · {}", labels.busy));
                } else {
                    output.push_str(&format!(" · HTTP {code}"));
                }
            }
            if provider {
                match finish {
                    Some("MAX_TOKENS" | "length") => {
                        output.push_str(&format!(" · {}", labels.limit))
                    }
                    Some("SAFETY" | "content_filter" | "RECITATION")
                        if rejection != Some(RejectionCategory::ContentPolicy) =>
                    {
                        output.push_str(&format!(" · {}", labels.content_policy))
                    }
                    _ if complete == Some(false)
                        && matches!(stage, Some(("ProviderTransport" | "ProviderTimeout", _))) =>
                    {
                        output.push_str(&format!(" · {}", labels.incomplete))
                    }
                    _ => {}
                }
            }
            if name != "system"
                && let Some(ms) = number("elapsed_ms")
                    .or_else(|| number("elapsed_us").map(|us| us.div_ceil(1000)))
            {
                output.push_str(&format!(" · {ms} {}", labels.ms));
            }
            if provider
                && let (Some(next), Some(total)) = (number("next_attempt"), number("max_attempts"))
            {
                output.push_str(&format!(" · {} {next}/{total}", labels.number));
                if let Some(delay) = number("delay_ms") {
                    output.push_str(&format!(" · {} {delay} {}", labels.retry, labels.ms));
                }
            }
            row.cells[Column::Event as usize] =
                output[start..].trim_start_matches(" · ").to_owned();
            output
        }
    }
    fn project(
        &self,
        document: &mut LogDocument,
        rows: &mut std::collections::VecDeque<Row>,
        change: Projection<'_>,
    ) {
        match change {
            Projection::Reset => {
                document.reset();
                rows.clear();
            }
            Projection::Append { line, issues, .. } if self.issues_only && !is_issue(line) => {
                document.retain_last(issues);
                rows.drain(..rows.len().saturating_sub(issues));
            }
            Projection::Append {
                line,
                retained,
                issues,
            } => {
                let retained = if self.issues_only { issues } else { retained };
                let row = self.row(line);
                document.apply(Projection::Append {
                    line: &row.display,
                    retained,
                    issues,
                });
                rows.push_back(row);
                rows.drain(..rows.len().saturating_sub(retained));
            }
        }
    }
}

#[derive(Default)]
pub(super) struct LogUi {
    pub(super) level_menu: Option<super::shell_route::MountLease>,
    pub(super) rows: std::collections::VecDeque<Row>,
    pub(super) filters: [rune::TextEdit; Column::ALL.len()],
    model: Logs,
    pub(super) search: rune::TextEdit,
    query: query::Query,
    cursor: LogCursor,
    work: Option<(Uuid, FileWork<(LogCursor, LogDelta)>)>,
    document: LogDocument,
    format: Format,
    locale: String,
    revision: u64,
}

impl LogUi {
    pub fn model(&self) -> &Logs {
        &self.model
    }
    pub(super) fn last_failure(&self) -> Option<HttpFailure> {
        if self.model.error().is_some() || self.is_empty() {
            return None;
        }
        self.query.last_failure(&self.format, self.model.lines())
    }
    pub fn set_folder_error(&mut self, error: Option<String>) -> bool {
        self.model.set_folder_error(error)
    }
    pub fn document(&self) -> &AnsiLog {
        self.document.view()
    }
    pub fn is_empty(&self) -> bool {
        self.document().line_count() == 0
    }
    pub fn copy_text(&self) -> String {
        self.query
            .project(&self.format, self.model.lines())
            .join("\n")
    }
    pub fn technical(&self) -> bool {
        self.format.technical
    }
    pub fn issues_only(&self) -> bool {
        self.format.issues_only
    }
    pub(super) fn scope(&self) -> Scope {
        self.query.scope
    }
    pub(super) fn order(&self) -> Order {
        self.query.order
    }
    pub(super) fn filtered(&self) -> bool {
        self.query.active() || self.issues_only()
    }
    pub fn toggle_issues(&mut self) {
        self.filters[Column::Level as usize].clear();
        self.query.filters[Column::Level as usize].clear();
        self.format.issues_only = !self.format.issues_only;
        self.rebuild();
    }
    pub(super) fn set_level(&mut self, value: &str) {
        self.level_menu = None;
        self.format.issues_only = false;
        self.filters[Column::Level as usize].text = value.into();
        self.query.filters[Column::Level as usize] = value.to_lowercase();
        self.rebuild();
    }
    pub(super) fn set_query(&mut self) {
        let needle = self.search.text.trim().to_lowercase();
        let filters = std::array::from_fn(|i| self.filters[i].text.trim().to_lowercase());
        if needle != self.query.needle || filters != self.query.filters {
            self.query.filters = filters;
            self.query.needle = needle;
            self.rebuild();
        }
    }
    pub(super) fn sort(&self) -> Option<(Column, bool)> {
        self.query.sort
    }
    pub(super) fn sort_column(&mut self, column: Column) {
        self.query.sort = match self.query.sort {
            Some((c, true)) if c == column => None,
            Some((c, false)) if c == column => Some((column, true)),
            _ => Some((column, false)),
        };
        self.query.order = Order::Chronological;
        self.rebuild();
    }
    pub(super) fn cycle_scope(&mut self) {
        self.query.cycle_scope();
        self.rebuild();
    }
    pub(super) fn cycle_order(&mut self) {
        self.query.cycle_order();
        self.rebuild();
    }
    pub(super) fn reset_query(&mut self) {
        self.level_menu = None;
        self.search.clear();
        for field in &mut self.filters {
            field.clear();
        }
        self.format.issues_only = false;
        self.query = query::Query::default();
        self.rebuild();
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn toggle(&mut self) {
        self.level_menu = None;
        self.format.technical = !self.format.technical;
        self.rebuild();
    }
    fn rebuild(&mut self) {
        self.refresh_projection();
        self.revision += 1;
    }
    fn refresh_projection(&mut self) {
        self.document.reset();
        self.rows = self.query.rows(&self.format, self.model.lines()).into();
        for (index, row) in self.rows.iter().enumerate() {
            self.document.apply(Projection::Append {
                line: &row.display,
                retained: index + 1,
                issues: self.model.issues(),
            });
        }
    }

    pub fn bind(&mut self, path: PathBuf) {
        if !self.model.bind(path) {
            return;
        }
        self.work = None;
        self.cursor = LogCursor::default();
        self.reset_query();
    }

    pub fn start_read(&mut self, interactive: bool, wake: Option<rune::AppHandle<State>>) -> bool {
        let ticket = Uuid::new_v4();
        let path = match self.model.begin_read(ticket, interactive) {
            ReadPlan::Start(path) => path,
            ReadPlan::Joined => return true,
            ReadPlan::Unchanged => return false,
        };
        let cursor = self.cursor.clone();
        match FileWork::spawn("neuromita-log-read", wake, move || cursor.read(&path)) {
            Ok(work) => {
                self.work = Some((ticket, work));
                interactive
            }
            Err(error) => {
                let loading = self.model.finish_read(ticket).unwrap_or_default();
                self.observe(Err(error)) || loading
            }
        }
    }

    pub fn poll_read(&mut self) -> bool {
        let Some((ticket, result)) = self
            .work
            .as_ref()
            .and_then(|(ticket, work)| work.poll().map(|result| (*ticket, result)))
        else {
            return false;
        };
        self.work = None;
        let Some(loading) = self.model.finish_read(ticket) else {
            return false;
        };
        let delta = result.map(|(cursor, delta)| {
            self.cursor = cursor;
            delta
        });
        self.observe(delta) || loading
    }

    pub fn tick(&mut self, active: bool, now: f64) -> (bool, Option<Duration>) {
        self.model.tick(active, now)
    }

    #[cfg(test)]
    pub(super) fn reading(&self) -> bool {
        self.model.reading()
    }
    #[cfg(test)]
    pub(super) fn scheduled(&self) -> bool {
        self.model.scheduled()
    }

    pub fn observe(&mut self, result: Result<LogDelta, String>) -> bool {
        if self.query.active() {
            let changed = self.model.observe(result, |_| {});
            if changed {
                self.refresh_projection();
            }
            return changed;
        }
        let document = &mut self.document;
        self.model.observe(result, |change| {
            self.format.project(document, &mut self.rows, change)
        })
    }
}

impl State {
    pub(super) fn sync_log_language(&mut self) -> bool {
        if self.log_ui.locale == self.locale.as_str()
            && self.log_ui.format.zone == self.message_timezone()
        {
            return false;
        }
        let labels = Labels::new(|text| self.t(text));
        self.log_ui.format.zone = self.message_timezone();
        self.log_ui.format.labels = labels;
        self.log_ui.locale = self.locale.as_str().into();
        if self.log_ui.model.is_empty() {
            return false;
        }
        self.log_ui.rebuild();
        true
    }
}
pub(super) fn palette(kit: &Kit) -> AnsiPalette {
    let mut palette = AnsiPalette::from_kit(kit);
    palette.default_fg = c(theme::TEXT);
    palette.default_bg = c(theme::PANEL);
    palette.colors[1] = c(theme::DANGER);
    palette.colors[2] = c(theme::SUCCESS);
    palette.colors[3] = c(theme::SETTINGS_WARNING);
    palette.colors[8] = c(theme::SUBTLE);
    palette
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_parameter_is_readable_without_echoing_an_arbitrary_value() {
        let mut f = Format {
            zone: Some(chrono_tz::Europe::Moscow),
            ..Default::default()
        };
        let r = "2026-12-29T21:59:51.164Z WARN neuromita::diagnostics::provider: src/request/diagnostics.rs:42: provider returned unsuccessful HTTP status status=400 elapsed_ms=774 rejection_category=unsupported_parameter rejection_field=response_format rejection_code=invalid_request_error body=private";
        let line = f.line(r);
        for part in [
            "30.12.2026 00:59:51",
            "HTTP 400",
            "774 мс",
            "не поддерживает параметр",
            "response_format",
            "invalid_request_error",
        ] {
            assert!(line.contains(part), "{line}");
        }
        assert!(!line.contains("private"));
        let tampered = r
            .replace("response_format", "secret")
            .replace("invalid_request_error", "sk-private");
        for tech in [false, true] {
            f.technical = tech;
            assert!(!f.line(&tampered).contains("secret"));
            assert!(!f.line(&tampered).contains("private"));
        }
        assert!(f.line(r).contains("rejection_field=response_format"));
    }

    #[test]
    fn filters_and_sort_use_visible_data_only() {
        let f = Format::default();
        let input = [
            "INFO neuromita::diagnostics::desktop: token=private",
            "WARN neuromita::diagnostics::provider: status=400",
            "ERROR neuromita::diagnostics::generation: stage=ProviderResponseMalformed http_status=200 finish_reason=MAX_TOKENS",
            "WARN neuromita::diagnostics::worker: elapsed_ms=100",
        ];
        let mut q = query::Query::default();
        let select = |q: &query::Query| q.project(&f, input.iter().copied());
        q.needle = "private".into();
        assert!(select(&q).is_empty());
        q.needle = "400 запрос".into();
        assert_eq!(select(&q).len(), 1);
        q.needle.clear();
        q.cycle_scope();
        assert_eq!(select(&q).len(), 2);
        q.cycle_order();
        assert!(select(&q)[0].contains("лимите токенов"));
        q.cycle_scope();
        assert!(select(&q)[0].contains("служба"));
        q.cycle_scope();
        q.cycle_order();
        let lines = select(&q);
        assert!(lines[0].starts_with("ERROR"));
        assert!(lines[1].contains("100 мс"));
        assert!(lines[2].contains("HTTP 400"));
        assert!(lines[3].starts_with("INFO"));
        q.cycle_order();
        assert!(!q.active());
    }

    #[test]
    fn combined_filter_tracks_eviction_language_rotation_and_copy() {
        let mut ui = LogUi::default();
        ui.observe(Ok(LogDelta::fixture(
            true,
            "INFO worker\nWARN neuromita::diagnostics::provider: status=429",
        )));
        ui.search = rune::TextEdit::new("ЗапРОС 429");
        ui.set_query();
        ui.cycle_scope();
        ui.cycle_order();
        ui.toggle_issues();
        assert_eq!(ui.document().line_count(), 1);
        assert_eq!(ui.document().plain_text().trim_end(), ui.copy_text());
        ui.toggle();
        assert!(ui.is_empty());
        ui.toggle();
        assert!(!ui.is_empty());
        ui.observe(Ok(LogDelta::fixture(false, &"INFO later\n".repeat(500))));
        assert!(ui.is_empty() && ui.copy_text().is_empty());
        ui.observe(Ok(LogDelta::fixture(
            true,
            "WARN neuromita::diagnostics::provider: status=429\nINFO later",
        )));
        assert_eq!(ui.document().plain_text().trim_end(), ui.copy_text());
        ui.reset_query();
        assert_eq!(ui.document().line_count(), 2);
        assert!(ui.search.text.is_empty() && !ui.issues_only());
    }

    #[test]
    fn startup_phase_is_localized_and_unknown_phase_is_hidden() {
        let line = "WARN neuromita::diagnostics::startup: slow application startup phase phase=providers elapsed_us=2724000 profile=private";
        let mut format = Format::default();
        let simple = format.line(line);
        assert!(simple.contains("Инициализация провайдеров") && simple.contains("2724 мс"));
        assert!(!simple.contains("private"));
        format.technical = true;
        assert!(
            format
                .line(line)
                .contains("phase=providers elapsed_us=2724000")
        );
        assert!(
            !format
                .line(&line.replace("phase=providers", "phase=private"))
                .contains("private")
        );
    }

    #[test]
    fn failure_details_and_request_links_only_expose_known_fields() {
        const ID: &str = "4ea1b8c5-f6cb-4d3e-9682-a3f186020fd4";
        let attempt = r#"2026-12-30T00:00:00Z WARN generation{request_id=ID character=private}: neuromita::diagnostics::attempt: attempt_v1 {"provider":"OpenAI","model":"fixture","number":1,"result":"InvalidResponse","retry_ms":null,"detail":"incomplete_stream","http_status":200}"#
            .replace("request_id=ID", &format!("request_id={ID}"));
        let outcome = format!(
            "WARN neuromita::diagnostics::generation: text generation failed request_id={ID} stage=ProviderResponseMalformed http_status=200 complete=false finish_reason=private body=private"
        );
        let mut format = Format::default();
        assert!(format.line(&attempt).contains("Поток оборвался"));
        assert!(
            format
                .line(&attempt.replace("incomplete_stream", "invalid_stream"))
                .contains("Некорректные данные в потоке")
        );
        assert!(format.line(&outcome).contains("Некорректный ответ"));
        assert!(!format.line(&outcome).contains("Ответ получен не полностью"));
        assert!(!format.line(&attempt).contains(ID));
        format.technical = true;
        let detail = format.line(&attempt);
        assert!(detail.contains("detail=IncompleteStream http_status=200"));
        assert!(detail.contains(ID));
        assert!(format.line(&outcome).contains(&format!("request_id={ID}")));
        assert!(format.line(&outcome).contains("complete=false"));
        assert!(!format.line(&outcome).contains("private"));
        assert!(!detail.contains("private"));

        assert!(
            !format
                .line(&attempt.replace("incomplete_stream", "private"))
                .contains("model=")
        );
        assert!(
            !format
                .line(&outcome.replace(ID, "private"))
                .contains("request_id=")
        );
        assert!(
            !format
                .line(&outcome.replace("stage=", &format!("request_id={ID} stage=")))
                .contains("request_id=")
        );
    }

    #[test]
    fn formatted_attempts_show_and_find_request_ids_in_technical_view() {
        use std::sync::{Arc, Mutex};

        const FIELD_ID: &str = "4ea1b8c5-f6cb-4d3e-9682-a3f186020fd4";
        const SPAN_ID: &str = "ad4b8541-52a1-4658-948b-a2f842162c8e";
        const RETRY: &str = r#"{"provider":"OpenAI","model":"fixture","number":1,"result":{"Http":503},"retry_ms":10}"#;
        const SUCCESS: &str = r#"{"provider":"OpenAI","model":"fixture","number":2,"result":"Success","retry_ms":null}"#;

        #[derive(Clone, Default)]
        struct LogBuffer(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for LogBuffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let output = LogBuffer::default();
        let writer = output.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_target(true)
            .with_file(true)
            .with_line_number(true)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "neuromita::diagnostics::attempt", request_id = %FIELD_ID, "attempt_v1 {RETRY}");
            tracing::info!(target: "neuromita::diagnostics::attempt", request_id = %FIELD_ID, "attempt_v1 {SUCCESS}");
            let span =
                tracing::info_span!("generation", request_id = %SPAN_ID, character = "fixture");
            let _entered = span.enter();
            tracing::warn!(target: "neuromita::diagnostics::attempt", "attempt_v1 {RETRY}");
            tracing::info!(target: "neuromita::diagnostics::attempt", "attempt_v1 {SUCCESS}");
        });

        let log = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("  WARN ") && lines[1].contains("  INFO "));
        assert!(lines[2].contains("  WARN generation{") && lines[3].contains("  INFO generation{"));

        let mut format = Format::default();
        let mut search = query::Query {
            scope: Scope::Requests,
            ..Default::default()
        };
        for id in [FIELD_ID, SPAN_ID] {
            search.needle = id.into();
            format.technical = false;
            assert!(search.project(&format, lines.iter().copied()).is_empty());

            format.technical = true;
            let visible = search.project(&format, lines.iter().copied());
            assert_eq!(visible.len(), 2);
            assert!(
                visible[0]
                    .contains("WARN provider=OpenAI model=fixture attempt=1 result=Http(503)")
            );
            assert!(
                visible[1].contains("INFO provider=OpenAI model=fixture attempt=2 result=Success")
            );
            let request = format!(" request_id={id}");
            assert!(visible.iter().all(|row| row.ends_with(&request)));
        }

        let conflicting = format!("{} request_id={FIELD_ID}", lines[2]);
        assert!(!format.line(&conflicting).contains("request_id="));
        let unrelated = lines[2].replace("generation{", "unrelated{");
        assert!(format.line(&unrelated).contains("attempt=1"));
        assert!(!format.line(&unrelated).contains("request_id="));
    }

    #[test]
    fn structured_parse_projection_keeps_only_safe_detail_and_position() {
        let line = "WARN neuromita::diagnostics::generation: invalid structured response v3 detail=IncompleteAnswerJson line=2 column=3 body=private";
        let mut format = Format::default();
        assert!(format.line(line).contains("Неполный JSON ответа модели"));
        format.technical = true;
        assert!(
            format
                .line(line)
                .contains("detail=IncompleteAnswerJson line=2 column=3")
        );
        assert!(!format.line(line).contains("private"));
        assert!(
            !format
                .line(&line.replace("IncompleteAnswerJson", "private"))
                .contains("column=")
        );
    }

    #[test]
    fn malformed_successful_http_reply_shows_reason_and_local_time() {
        let mut view = Format {
            zone: Some(chrono_tz::Europe::Moscow),
            ..Default::default()
        };
        let line = "2026-12-28T19:39:51.164Z WARN neuromita::diagnostics::generation: text generation failed stage=ProviderResponseMalformed http_status=200 prompt=private";
        let simple = view.line(line);
        assert!(simple.contains("22:39:51"));
        assert!(simple.contains("Некорректный ответ"));
        assert!(!simple.contains("200") && !simple.contains("private"));
        view.technical = true;
        let technical = view.line(line);
        assert!(technical.contains("stage=ProviderResponseMalformed http_status=200"));
        assert!(!technical.contains("private"));
        assert!(
            !view
                .line("WARN neuromita::diagnostics::generation: stage=private")
                .contains("private")
        );
    }

    #[test]
    fn issues_only_follows_raw_evictions_rotation_and_copy() {
        let mut ui = LogUi::default();
        ui.toggle_issues();
        ui.observe(Ok(LogDelta::fixture(
            true,
            "INFO WARN\nWARN first\n2026-12-29T02:00:00Z ERROR second",
        )));
        assert_eq!(ui.model().issues(), 2);
        assert_eq!(ui.document().line_count(), 2);
        assert_eq!(ui.document().plain_text().trim_end(), ui.copy_text());
        ui.toggle();
        assert_eq!(ui.document().line_count(), 2);
        ui.observe(Ok(LogDelta::fixture(false, &"INFO clean\n".repeat(500))));
        assert!(ui.is_empty() && ui.copy_text().is_empty());
        assert_eq!(ui.document().line_count(), 0);
        ui.observe(Ok(LogDelta::fixture(false, "WARN next")));
        assert_eq!(ui.document().line_count(), 1);
        ui.observe(Ok(LogDelta::fixture(true, "INFO restart")));
        assert!(ui.is_empty());
        ui.toggle_issues();
        assert_eq!(ui.document().line_count(), 1);
    }

    #[test]
    fn legacy_timeout_wins_over_stale_http_status() {
        let mut view = Format::default();
        let line = "WARN neuromita::diagnostics::generation: text generation failed stage=ProviderTimeout http_status=503";
        assert!(view.line(line).contains("Истекло"));
        assert!(!view.line(line).contains("503"));
        let retry = "WARN neuromita::diagnostics::provider: provider retry scheduled http_status=503 next_attempt=2 max_attempts=3";
        assert!(view.line(retry).contains("HTTP 503"));
        assert!(view.line(retry).contains("2/3"));
        view.technical = true;
        assert!(!view.line(line).contains("503"));
    }
    #[test]
    fn nested_attempt_in_provider_body_is_not_visible_searchable_or_copied() {
        let mut ui = LogUi::default();
        let line = r#"WARN neuromita::diagnostics::provider: status=400 body=neuromita::diagnostics::attempt: attempt_v1 {"provider":"OpenAI","model":"qa-canary","number":1,"result":"Success","retry_ms":null}"#;
        ui.observe(Ok(LogDelta::fixture(true, line)));
        for _ in 0..2 {
            assert!(ui.copy_text().contains("400"));
            assert!(!ui.copy_text().contains("qa-canary"));
            ui.query.needle = "qa-canary".into();
            assert!(ui.copy_text().is_empty());
            ui.query.needle.clear();
            ui.toggle();
        }
    }

    #[test]
    fn table_handles_non_request_events_and_filters_incoming_lines() {
        let mut ui = LogUi::default();
        let lines = concat!(
            "2027-01-02T10:00:00Z INFO neuromita::diagnostics: src/diagnostics.rs:84: lifecycle boundary stage=gui_start outcome=started\n",
            "2027-01-02T10:00:01Z INFO neuromita::diagnostics::desktop: first conversation snapshot ready phases=private\n",
            "2027-01-02T10:00:02Z INFO neuromita::diagnostics::worker: RVC session initialized session_id=private\n",
            "2027-01-02T10:00:03Z INFO neuromita::diagnostics::capture: ASR restart requested"
        );
        ui.observe(Ok(LogDelta::fixture(true, lines)));
        assert_eq!(ui.rows.len(), 4);
        assert!(ui.rows.iter().all(|r| !r.cell(Column::Event).is_empty()
            && r.cell(Column::Model).is_empty()
            && r.cell(Column::Provider).is_empty()));
        assert!(!ui.copy_text().contains("private"));
        ui.filters[Column::System as usize].text = "прилож".into();
        ui.set_query();
        assert_eq!(ui.rows.len(), 1);
        ui.observe(Ok(LogDelta::fixture(
            false,
            "WARN neuromita::diagnostics::desktop: desktop operation reported a failure",
        )));
        assert_eq!(ui.rows.len(), 2);
        ui.filters[Column::Event as usize].text = "private".into();
        ui.set_query();
        assert!(ui.is_empty() && ui.copy_text().is_empty());
        ui.reset_query();
        assert_eq!(ui.rows.len(), 5);
    }

    #[test]
    fn safe_copy_tracks_mode_append_and_rotation() {
        let mut ui = LogUi::default();
        let first = r#"2026-12-27T13:00:00Z WARN generation{request_id=private}: neuromita::diagnostics::attempt: src/file.rs:42: attempt_v1 {"provider":"OpenAI","model":"org/model-3","number":1,"result":{"Http":503},"retry_ms":450}"#;
        let second = r#"WARN neuromita::diagnostics::attempt: attempt_v1 {"provider":"Gemini","model":"gemini-2","number":2,"result":"Timeout","retry_ms":null}"#;
        ui.observe(Ok(LogDelta::fixture(true, first)));
        let readable = ui.copy_text();
        for value in ["OpenAI", "org/model-3", "Попытка 1", "HTTP 503", "450 мс"] {
            assert!(readable.contains(value));
        }
        assert!(!readable.contains("private"));
        ui.toggle();
        assert!(ui.copy_text().contains("result=Http(503)"));
        ui.observe(Ok(LogDelta::fixture(false, second)));
        assert!(ui.copy_text().contains("attempt=2 result=Timeout"));
        ui.toggle();
        let copy = ui.copy_text();
        let (one, two) = copy.split_once('\n').unwrap();
        assert_eq!(one, readable);
        assert!(two.contains("Gemini") && two.contains("Истекло") && !two.contains("503"));
        ui.observe(Ok(LogDelta::fixture(true,"DEBUG Authorization: Bearer private body=private prompt=private\nWARN neuromita::diagnostics::provider: status=503 url=https://private\n")));
        for _ in 0..2 {
            assert!(!ui.copy_text().contains("private"));
            assert!(!ui.copy_text().contains("Gemini"));
            ui.toggle();
        }
    }
}

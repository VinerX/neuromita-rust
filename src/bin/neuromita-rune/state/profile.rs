use super::State;
use crate::desktop::{settings_kit as sk, settings_state::Tab};
use crate::desktop_common::contracts::{Command, ProfileAction, ProfileResult};
use neuromita::localization::i18n;
use neuromita::presentation::ai_hub_catalog::ComponentStatus;
use rune::{El, FileDialogOptions, col};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PythonGroup {
    Presets,
    Preferences,
    Voice,
    Fish,
    Telegram,
}

impl PythonGroup {
    const ALL: [Self; 5] = [
        Self::Presets,
        Self::Preferences,
        Self::Voice,
        Self::Fish,
        Self::Telegram,
    ];
    fn label(self, s: &State) -> String {
        match self {
            Self::Presets => s.t(i18n("rune.python.presets.folder", "API-пресеты и ключи")),
            Self::Preferences => s.t(i18n("rune.python.preferences", "Общие настройки")),
            Self::Voice => s.t(i18n("rune.python.voice.folder", "Параметры синтеза")),
            Self::Fish => s.t(i18n("rune.python.fish-review", "Fish Audio")),
            Self::Telegram => s.t(i18n("rune.python.telegram-review", "Telegram")),
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Presets => "profile-python-presets",
            Self::Preferences => "profile-python",
            Self::Voice => "profile-python-voice",
            Self::Fish => "profile-python-fish",
            Self::Telegram => "profile-python-telegram",
        }
    }
    fn review(self, path: std::path::PathBuf) -> ProfileAction {
        match self {
            Self::Presets => ProfileAction::CatalogFolder(path),
            Self::Preferences => ProfileAction::PythonFolder(path),
            Self::Voice => ProfileAction::PythonVoiceFolder(path),
            Self::Fish => ProfileAction::FishFolder(path),
            Self::Telegram => ProfileAction::TelegramFolder(path),
        }
    }
}

fn start_groups(s: &mut State, path: std::path::PathBuf) {
    let ui = &mut s.profile_ui;
    ui.folder = Some(path);
    ui.remaining = ui.groups.iter().copied().collect();
    next_group(s);
}

fn next_group(s: &mut State) {
    let ui = &mut s.profile_ui;
    let Some(path) = ui.folder.clone() else {
        return;
    };
    let Some(group) = ui.remaining.pop_front() else {
        return;
    };
    let ticket = Uuid::new_v4();
    ui.active_group = Some(group);
    ui.ticket = Some(ticket);
    ui.preview_id = None;
    ui.credential_epoch = None;
    ui.result = None;
    send(s, ticket, group.review(path));
}

#[derive(Default)]
pub(in crate::desktop) struct ProfileUi {
    ticket: Option<Uuid>,
    result: Option<Result<ProfileResult, String>>,
    preview_id: Option<Uuid>,
    folder: Option<std::path::PathBuf>,
    credential_epoch: Option<u64>,
    groups: std::collections::BTreeSet<PythonGroup>,
    remaining: std::collections::VecDeque<PythonGroup>,
    active_group: Option<PythonGroup>,
}

impl ProfileUi {
    pub(super) fn busy(&self) -> bool {
        self.ticket.is_some()
    }

    pub(super) fn interrupted(&mut self, error: &str) {
        if self.ticket.take().is_some() {
            self.preview_id = None;
            self.credential_epoch = None;
            self.active_group = None;
            self.remaining.clear();
            self.result = Some(Err(error.into()));
        }
    }

    fn begin_file_dialog(&mut self, ticket: Uuid) {
        *self = Self {
            ticket: Some(ticket),
            folder: self.folder.take(),
            ..Default::default()
        };
    }

    pub(super) fn finish(&mut self, ticket: Uuid, result: Result<ProfileResult, String>) -> bool {
        if self.ticket != Some(ticket) {
            return false;
        }
        self.ticket = None;
        self.preview_id = Some(ticket);
        self.result = Some(result);
        true
    }
}

impl State {
    pub(super) fn finish_profile(
        &mut self,
        ticket: Uuid,
        result: Result<ProfileResult, String>,
    ) -> bool {
        if self.profile_ui.ticket != Some(ticket) {
            return false;
        }
        let result = match result {
            Ok(ProfileResult::TelegramDraft(credentials)) => {
                if !self
                    .profile_ui
                    .credential_epoch
                    .take()
                    .is_some_and(|epoch| current(self, epoch))
                {
                    return self
                        .profile_ui
                        .finish(ticket, Err("Telegram import expired".into()));
                }
                self.telegram_ui.import_credentials(credentials);
                Ok(ProfileResult::TelegramPrepared)
            }
            other => other,
        };
        self.profile_ui.finish(ticket, result)
    }
}

fn current(s: &State, epoch: u64) -> bool {
    s.navigation_epoch() == epoch
        && s.mount().settings() == Some(Tab::General)
        && !s.settings_locked()
}

fn send(s: &mut State, ticket: Uuid, action: ProfileAction) {
    if !s.dispatch(Command::Profile(ticket, action)) {
        s.profile_ui.ticket = None;
    }
}

fn status(s: &State, value: ComponentStatus) -> String {
    use ComponentStatus::*;
    match value {
        Installed => s.t(i18n("rune.hub.installed", "Установлено")),
        MissingWorker => s.t(i18n("rune.profile.status.worker-missing", "Нет воркера")),
        MissingWeights => s.t(i18n("rune.profile.status.weights-missing", "Нет весов")),
        MissingVoiceSet => s.t(i18n(
            "rune.profile.status.voice-set-missing",
            "Нет набора голосов",
        )),
        UnsupportedModel => s.t(i18n(
            "rune.profile.status.unsupported-model",
            "Модель не поддерживается",
        )),
        IncompatibleBackend => s.t(i18n(
            "rune.profile.status.incompatible-backend",
            "Бэкенд несовместим",
        )),
        MissingRuntime => s.t(i18n(
            "rune.profile.status.runtime-missing",
            "Нет библиотек бэкенда",
        )),
        InventoryError => s.t(i18n(
            "rune.profile.status.check-failed",
            "Не удалось проверить",
        )),
    }
}

pub(in crate::desktop) fn panel(s: &State) -> El {
    let epoch = s.navigation_epoch();
    let ui = &s.profile_ui;
    let enabled = ui.ticket.is_none() && !s.settings_locked();
    let mut body = col().w_full().gap(8.0);
    for (id, title, export) in [
        (
            "profile-save",
            s.t(i18n("rune.profile.export", "Экспорт настроек")),
            Some(false),
        ),
        (
            "profile-components",
            s.t(i18n(
                "rune.profile.export-components",
                "Экспорт со списком моделей",
            )),
            Some(true),
        ),
        (
            "profile-open",
            s.t(i18n("rune.profile.import-preview", "Предпросмотр импорта")),
            None,
        ),
    ] {
        body = body.child(
            sk::button_enabled(id, title.clone(), None, false, enabled, |v| v.h(38.0))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if !current(s, epoch) || s.profile_ui.ticket.is_some() {
                        tx.live_only();
                        return;
                    }
                    let ticket = Uuid::new_v4();
                    s.profile_ui.begin_file_dialog(ticket);
                    let options = FileDialogOptions {
                        title: title.clone(),
                        file_name: export.map(|_| "preferences.json".into()),
                        ..Default::default()
                    }
                    .filter("JSON", &["json"]);
                    let answer =
                        move |s: &mut State, result: rune::FileDialogResult, _: &mut rune::Tx| {
                            if s.profile_ui.ticket != Some(ticket) {
                                return;
                            }
                            if !current(s, epoch) {
                                s.profile_ui.ticket = None;
                                return;
                            }
                            match result {
                                Ok(Some(path)) => send(
                                    s,
                                    ticket,
                                    match export {
                                        Some(include) => ProfileAction::Export(path, include),
                                        None => ProfileAction::Preview(path),
                                    },
                                ),
                                Ok(None) => s.profile_ui.ticket = None,
                                Err(error) => {
                                    s.profile_ui.finish(ticket, Err(error.to_string()));
                                }
                            }
                        };
                    if export.is_some() {
                        tx.save_file(options, answer)
                    } else {
                        tx.open_file(options, answer)
                    }
                })
                .build(),
        );
    }
    if let Some(folder) = &ui.folder {
        body = body.child(sk::hint(folder.display().to_string()));
        body = body.child(
            sk::button_enabled(
                "profile-folder-reset",
                s.t(i18n("rune.python.folder-change", "Сменить папку")),
                None,
                false,
                enabled,
                |v| v.h(34.0),
            )
            .on_press(move |s: &mut State| {
                if current(s, epoch) && s.profile_ui.ticket.is_none() {
                    s.profile_ui = ProfileUi::default();
                }
            })
            .build(),
        );
    }
    body = body.child(sk::hint(s.t(i18n("rune.python.scope","Отметьте группы. Перед применением каждой группы можно проверить её содержимое и выбрать отдельные настройки."))));
    for group in PythonGroup::ALL {
        body = body.child(sk::labeled_checkbox_for(
            group.id(),
            group.label(s),
            ui.groups.contains(&group),
            enabled,
            move |s: &mut State| {
                if !current(s, epoch) || s.profile_ui.ticket.is_some() {
                    return;
                }
                let ui = &mut s.profile_ui;
                if !ui.groups.remove(&group) {
                    ui.groups.insert(group);
                }
            },
        ));
    }
    let title = if ui.folder.is_none() {
        s.t(i18n("rune.python.folder", "Импортировать из Python"))
    } else {
        s.t(i18n(
            "rune.python.review-groups",
            "Проверить выбранные группы",
        ))
    };
    body = body.child(
        sk::button_enabled(
            "profile-python-import",
            title.clone(),
            None,
            true,
            enabled && !ui.groups.is_empty(),
            |v| v.h(38.0),
        )
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if !current(s, epoch) || s.profile_ui.ticket.is_some() || s.profile_ui.groups.is_empty()
            {
                return;
            }
            let ticket = Uuid::new_v4();
            if let Some(path) = s.profile_ui.folder.clone() {
                start_groups(s, path);
                return;
            }
            s.profile_ui.ticket = Some(ticket);
            tx.open_folder(
                FileDialogOptions {
                    title: title.clone(),
                    ..Default::default()
                },
                move |s: &mut State, result, _| {
                    if s.profile_ui.ticket != Some(ticket) {
                        return;
                    }
                    s.profile_ui.ticket = None;
                    if !current(s, epoch) {
                        return;
                    }
                    match result {
                        Ok(Some(path)) => start_groups(s, path),
                        Ok(None) => {}
                        Err(error) => {
                            s.profile_ui.result = Some(Err(error.to_string()));
                        }
                    }
                },
            );
        })
        .build(),
    );
    if let Some(group) = ui.active_group {
        body = body.child(sk::hint(format!(
            "{} · {}",
            s.t(i18n("rune.python.review-step", "Проверка")),
            group.label(s)
        )));
    }
    if ui.ticket.is_some() {
        body = body.child(sk::hint(s.t(i18n("rune.profile.working", "Обработка…"))));
    }
    match &ui.result {
        Some(Ok(result @ (ProfileResult::CatalogReview(_) | ProfileResult::CatalogApplied(_)))) => {
            let preview = ui.preview_id;
            let (label, actionable) = if let ProfileResult::CatalogReview(review) = result {
                body = body.child(sk::hint(format!(
                    "{} · {} / {} / {}",
                    s.t(i18n(
                        "rune.python.presets.summary",
                        "Новые / несовместимые / с ключами"
                    )),
                    review.added(),
                    review.blocked(),
                    review.keys()
                )));
                for (source, target) in review.mapping() {
                    body = body.child(sk::hint(format!("Python #{source} → Rust #{}", target.0)));
                }
                if review.removed_positions() > 0 {
                    body = body.child(sk::hint(format!(
                        "{} · {}",
                        s.t(i18n(
                            "rune.python.order",
                            "Пропущены устаревшие и повторные позиции в порядке пресетов"
                        )),
                        review.removed_positions()
                    )));
                }
                for (id, fields) in review.notes() {
                    let descriptions: Vec<_> = fields
                        .iter()
                        .map(|field| match *field {
                            "unresolved_fallback" => {
                                s.t(i18n("rune.python.no-fallback", "нет связанного пресета"))
                            }
                            "fallback_model_or_route" => s.t(i18n(
                                "rune.python.custom-fallback",
                                "особый резервный маршрут",
                            )),
                            "known_models" => s.t(i18n("rune.python.cache", "кэш списка моделей")),
                            "sparse_response" => {
                                s.t(i18n("rune.python.sparse", "компактный формат Python"))
                            }
                            "test_url" => {
                                s.t(i18n("rune.python.test-url", "отдельный адрес проверки"))
                            }
                            _ => field.to_string(),
                        })
                        .collect();
                    body = body.child(sk::hint(format!(
                        "#{id} · {} {}",
                        s.t(i18n("rune.python.excluded", "Не переносятся")),
                        descriptions.join(", ")
                    )));
                }
                if !review.skipped_ids().is_empty() {
                    body = body.child(sk::hint(s.t(i18n(
                        "rune.python.presets.skipped-ids",
                        "Пропущены пресеты Python",
                    ))));
                    for &id in review.skipped_ids() {
                        let reason=match review.skip_reason(id) {
                            "oauth"=>s.t(i18n("rune.python.skip.oauth","Пресет ChatGPT Plan пропущен. Rune пока не поддерживает его способ входа. Для других пресетов вход в ChatGPT не нужен.")),
                            "key"=>s.t(i18n("rune.python.skip.key","В исходном пресете нет ключа Gemini.")),
                            "model"=>s.t(i18n("rune.python.skip.model","В исходном пресете не выбрана модель.")),
                            _=>s.t(i18n("rune.python.skip.other","Проверьте протокол и настройки модели.")),
                        };
                        body = body.child(sk::hint(format!("#{id} · {reason}")));
                    }
                }
                if review.mapping().is_empty() {
                    body = body.child(sk::hint(s.t(i18n("rune.python.presets.no-compatible","Нет совместимых пресетов. Проверьте протоколы, ключи и параметры моделей в Python."))));
                } else if review.added() == 0 {
                    body = body.child(sk::hint(s.t(i18n(
                        "rune.python.presets.same",
                        "Все совместимые пресеты уже есть в Rust.",
                    ))));
                }
                if review.keys() > 0 {
                    body = body.child(sk::hint(s.t(i18n("rune.python.presets.note", "При импорте ключи новых пресетов сохранятся в локальном хранилище. Старые пресеты и их ключи сохранятся."))));
                }
                if review.skipped_routes() > 0 {
                    body = body.child(sk::hint(format!(
                        "{} · {}",
                        s.t(i18n("rune.python.presets.skipped", "Пропущено назначений")),
                        review.skipped_routes()
                    )));
                }
                if let Some(active) = review.active() {
                    body = body.child(sk::labeled_checkbox_for(
                        "python-preset-active",
                        format!(
                            "{} #{}",
                            s.t(i18n(
                                "rune.python.presets.active",
                                "Сделать активным пресет Rust"
                            )),
                            active.0
                        ),
                        review.switch_active,
                        enabled,
                        move |s: &mut State| {
                            if !current(s, epoch)
                                || s.profile_ui.preview_id != preview
                                || s.profile_ui.ticket.is_some()
                            {
                                return;
                            }
                            if let Some(Ok(ProfileResult::CatalogReview(r))) =
                                &mut s.profile_ui.result
                            {
                                r.switch_active = !r.switch_active;
                            }
                        },
                    ));
                }
                if !review.assignments().is_empty() {
                    for (actor, target) in review.assignments() {
                        body = body.child(sk::hint(format!(
                            "{} → Rust #{}",
                            actor.as_str(),
                            target.0
                        )));
                    }
                    body = body.child(sk::labeled_checkbox_for(
                        "python-preset-actors",
                        s.t(i18n(
                            "rune.python.presets.actors",
                            "Заменить назначения для перечисленных персонажей во всех типах реплик",
                        )),
                        review.assign_characters,
                        enabled,
                        move |s: &mut State| {
                            if !current(s, epoch)
                                || s.profile_ui.preview_id != preview
                                || s.profile_ui.ticket.is_some()
                            {
                                return;
                            }
                            if let Some(Ok(ProfileResult::CatalogReview(r))) =
                                &mut s.profile_ui.result
                            {
                                r.assign_characters = !r.assign_characters;
                            }
                        },
                    ));
                }
                (
                    s.t(i18n(
                        "rune.python.presets.apply",
                        "Импортировать пресеты с ключами",
                    )),
                    review.actionable(),
                )
            } else {
                body = body.child(sk::hint(s.t(i18n("rune.python.presets.done", "Пресеты сохранены. Отмена доступна до изменения каталога или закрытия этого результата."))));
                (
                    s.t(i18n("rune.python.presets.undo", "Отменить импорт пресетов")),
                    true,
                )
            };
            body = body.child(
                sk::button_enabled(
                    "profile-python-presets-confirm",
                    label,
                    None,
                    true,
                    enabled && actionable,
                    |v| v.h(38.0),
                )
                .on_press(move |s: &mut State| {
                    if !current(s, epoch)
                        || s.profile_ui.preview_id != preview
                        || s.profile_ui.ticket.is_some()
                        || !actionable
                    {
                        return;
                    }
                    let action = match s.profile_ui.result.take() {
                        Some(Ok(ProfileResult::CatalogReview(review))) => {
                            ProfileAction::CatalogApply(review)
                        }
                        Some(Ok(ProfileResult::CatalogApplied(undo))) => {
                            ProfileAction::CatalogUndo(undo)
                        }
                        _ => return,
                    };
                    let ticket = Uuid::new_v4();
                    s.profile_ui.ticket = Some(ticket);
                    send(s, ticket, action);
                })
                .build(),
            );
        }
        Some(Ok(ProfileResult::CatalogReverted)) => {
            body = body.child(sk::hint(s.t(i18n(
                "rune.python.presets.restored",
                "Прежние пресеты и назначения восстановлены.",
            ))))
        }
        Some(Ok(ProfileResult::Preview(revision, _, review))) => {
            let preview = ui.preview_id;
            if let Some(review) = review {
                for (m, state) in &review.models {
                    body = body.child(sk::hint(format!(
                        "{} / {} — {}",
                        m.worker,
                        m.model,
                        status(s, *state)
                    )));
                }
                if let Some((id, state)) = &review.voice_set {
                    body = body.child(sk::hint(format!("VoiceSet {} — {}", id, status(s, *state))));
                }
                if review.models.is_empty() && review.voice_set.is_none() {
                    body = body.child(sk::hint(
                        s.t(i18n("rune.profile.models-empty", "Список моделей пуст")),
                    ));
                }
            } else {
                body = body.child(sk::hint(s.t(i18n(
                    "rune.profile.models-absent",
                    "В профиле нет списка моделей. Сверка недоступна.",
                ))));
            }
            let fresh = s.settings.as_ref().is_some_and(|v| v.revision == *revision);
            if !fresh {
                body = body.child(sk::hint(s.t(i18n(
                    "rune.profile.reopen",
                    "Настройки изменились. Откройте файл заново.",
                ))));
            }
            body = body.child(
                sk::button_enabled(
                    "profile-apply",
                    s.t(i18n("rune.profile.apply", "Применить настройки")),
                    None,
                    true,
                    enabled && fresh,
                    |v| v.h(38.0),
                )
                .on_press(move |s: &mut State| {
                    if !current(s, epoch)
                        || s.profile_ui.preview_id != preview
                        || s.profile_ui.ticket.is_some()
                    {
                        return;
                    }
                    let Some(Ok(ProfileResult::Preview(revision, profile, _))) =
                        s.profile_ui.result.take()
                    else {
                        return;
                    };
                    let ticket = Uuid::new_v4();
                    s.profile_ui.ticket = Some(ticket);
                    send(s, ticket, ProfileAction::Apply(revision, profile));
                })
                .build(),
            );
        }
        Some(Ok(result @ (ProfileResult::PythonReview(_) | ProfileResult::PythonApplied(_)))) => {
            let preview = ui.preview_id;
            let (revision, label, changed) = match result {
                ProfileResult::PythonReview(review) => {
                    body = body.child(sk::hint(format!(
                        "{} · {}",
                        s.t(i18n("rune.python.included", "Совместимые параметры")),
                        review.imported().len()
                    )));
                    if review.is_voice() {
                        body = body.child(sk::hint(s.t(i18n("rune.python.voice.note", "Отметьте параметры F5, Fish Speech или дикторов Silero по языку и персонажу. Справа указаны текущее и новое значения. Для каждой модели выбирается один вариант Python. Синтез и RVC не включаются автоматически."))));
                    }
                    let keys = || review.imported().iter().chain(review.skipped());
                    if keys().any(|k| k == "USE_VOICEOVER" || k == "VOICEOVER_LOCAL_CHAT") {
                        body = body.child(sk::hint(s.t(i18n("rune.python.review.voice", "USE_VOICEOVER управляет голосом в игре. Для чата показано итоговое значение с учётом общего выключателя Python. Для воспроизведения отдельно включите и настройте синтез речи в Rust."))));
                    }
                    if review.imported().iter().any(|k| k == "MEMORY_CAPACITY") {
                        body = body.child(sk::hint(s.t(i18n("rune.memory.profile-review", "Вместимость памяти также задаёт лимит воспоминаний в запросе (минимум 12). Настройка автоматического забывания останется прежней."))));
                    }
                    if review.imported().iter().any(|k| k == "MODEL_MESSAGE_LIMIT") {
                        body = body.child(sk::hint(s.t(i18n("rune.python.review.history-limit", "Лимит активных сообщений действует и при выключенном RAG. Старые сообщения остаются в истории."))));
                    }
                    if keys().any(|k| k.starts_with("RAG_")) {
                        body = body.child(sk::hint(s.t(i18n("rune.python.review.rag", "RAG сохраняет текущий режим поиска Rust. Допустимо 1–75 результатов, 64–1200 символов на результат и 0–3 предыдущие реплики для поиска."))));
                    }
                    let unchanged = review
                        .skipped()
                        .iter()
                        .map(String::as_str)
                        .filter(|k| {
                            matches!(
                                *k,
                                "MEMORY_CAPACITY"
                                    | "MODEL_MESSAGE_LIMIT"
                                    | "RAG_MAX_RESULTS"
                                    | "RAG_CLIP_MAX_CHARS"
                                    | "RAG_QUERY_TAIL_MESSAGES"
                                    | "RAG_QUERY_TAIL_ROLE_FILTER"
                                    | "RAG_QUERY_TAIL_MAX_CHARS"
                                    | "RAG_QUERY_EMBED_MODE"
                                    | "RAG_ENABLED"
                                    | "RAG_SEARCH_HISTORY"
                                    | "RAG_SEARCH_MEMORY"
                                    | "RAG_SEARCH_GRAPH"
                                    | "RAG_VECTOR_SEARCH_ENABLED"
                                    | "VOICEOVER_METHOD"
                                    | "LOCAL_VOICE_LOAD_LAST"
                            )
                        })
                        .collect::<Vec<_>>();
                    if !unchanged.is_empty() {
                        body = body.child(sk::hint(format!(
                            "{} · {}",
                            s.t(i18n(
                                "rune.python.review.unsupported",
                                "Оставлены без изменений"
                            )),
                            unchanged.join(", ")
                        )));
                    }
                    for (index, detail) in review.details().iter().enumerate() {
                        let on = review.selected(index);
                        body = body.child(sk::labeled_checkbox_for(
                            &format!("python-field-{index}"),
                            detail.clone(),
                            on,
                            enabled,
                            move |s: &mut State| {
                                if !current(s, epoch)
                                    || s.profile_ui.preview_id != preview
                                    || s.profile_ui.ticket.is_some()
                                {
                                    return;
                                }
                                if let Some(Ok(ProfileResult::PythonReview(review))) =
                                    &mut s.profile_ui.result
                                {
                                    review.select(index, !on);
                                }
                            },
                        ));
                    }
                    body = body.child(sk::hint(format!(
                        "{} · {}",
                        s.t(i18n("rune.python.skipped", "Пропущено параметров")),
                        review.skipped().len()
                    )));
                    if review.is_voice() && review.imported().is_empty() {
                        body = body.child(sk::hint(s.t(i18n(
                            "rune.python.voice.empty",
                            "Совместимых параметров синтеза не найдено.",
                        ))));
                    } else if !review.changed() {
                        body = body.child(sk::hint(
                            s.t(i18n("rune.python.same", "Нет выбранных изменений.")),
                        ));
                    }
                    (
                        review.revision(),
                        s.t(i18n("rune.python.apply", "Применить выбранный профиль")),
                        review.changed(),
                    )
                }
                ProfileResult::PythonApplied(undo) => {
                    body = body.child(sk::hint(s.t(i18n("rune.python.done", "Настройки применены. Откат доступен до следующего изменения настроек или закрытия этого результата."))));
                    (
                        undo.revision(),
                        s.t(i18n("rune.python.undo", "Отменить импорт")),
                        true,
                    )
                }
                _ => unreachable!(),
            };
            let fresh = s.settings.as_ref().is_some_and(|v| v.revision == revision);
            if !fresh {
                body = body.child(sk::hint(s.t(i18n(
                    "rune.python.stale",
                    "Настройки изменились. Повторите предпросмотр.",
                ))));
            }
            body = body.child(
                sk::button_enabled(
                    "profile-python-confirm",
                    label,
                    None,
                    true,
                    enabled && fresh && changed,
                    |v| v.h(38.0),
                )
                .on_press(move |s: &mut State| {
                    if !current(s, epoch)
                        || s.profile_ui.ticket.is_some()
                        || !changed
                        || s.profile_ui.preview_id != preview
                        || !s.settings.as_ref().is_some_and(|v| v.revision == revision)
                    {
                        return;
                    }
                    let action = match s.profile_ui.result.take() {
                        Some(Ok(ProfileResult::PythonReview(review))) => {
                            ProfileAction::PythonApply(review)
                        }
                        Some(Ok(ProfileResult::PythonApplied(undo))) => {
                            ProfileAction::PythonUndo(undo)
                        }
                        _ => return,
                    };
                    let ticket = Uuid::new_v4();
                    s.profile_ui.ticket = Some(ticket);
                    send(s, ticket, action);
                })
                .build(),
            );
        }
        Some(Ok(result @ (ProfileResult::FishReview(..) | ProfileResult::TelegramReview(_)))) => {
            let preview = ui.preview_id;
            let (label, actionable) = match result {
                ProfileResult::FishReview(review, active) => {
                    body = body.child(sk::hint(format!(
                        "{} {} · {} {}",
                        s.t(i18n("rune.python.fish-added", "Новые")),
                        review.added,
                        s.t(i18n("rune.python.fish-updated", "Будут заменены")),
                        review.updated()
                    )));
                    if review.key_conflicts > 0 {
                        body = body.child(sk::labeled_checkbox_for(
                            "profile-fish-keys",
                            s.t(i18n(
                                "rune.python.fish-keys",
                                "Заменить отличающиеся ключи Fish Audio ключами из Python",
                            )),
                            review.replace_keys,
                            enabled,
                            move |s: &mut State| {
                                if current(s, epoch)
                                    && s.profile_ui.preview_id == preview
                                    && s.profile_ui.ticket.is_none()
                                    && let Some(Ok(ProfileResult::FishReview(review, _))) =
                                        &mut s.profile_ui.result
                                {
                                    review.replace_keys = !review.replace_keys;
                                }
                            },
                        ));
                    }
                    if review.active_differs {
                        body = body.child(sk::labeled_checkbox_for(
                            "profile-fish-active",
                            s.t(i18n(
                                "rune.python.fish-active",
                                "Выбрать активный пресет Python",
                            )),
                            *active,
                            enabled,
                            move |s: &mut State| {
                                if current(s, epoch)
                                    && s.profile_ui.preview_id == preview
                                    && s.profile_ui.ticket.is_none()
                                    && let Some(Ok(ProfileResult::FishReview(_, active))) =
                                        &mut s.profile_ui.result
                                {
                                    *active = !*active;
                                }
                            },
                        ));
                    }
                    (
                        s.t(i18n(
                            "rune.python.fish-apply",
                            "Сохранить пресеты и ключи Fish Audio",
                        )),
                        review.added + review.updated() > 0 || *active,
                    )
                }
                _ => (
                    s.t(i18n("rune.python.telegram-fill", "Заполнить поля Telegram")),
                    true,
                ),
            };
            body = body.child(
                sk::button_enabled(
                    "profile-provider-apply",
                    label,
                    None,
                    true,
                    enabled && actionable,
                    |v| v.h(38.0),
                )
                .on_press(move |s: &mut State| {
                    if !current(s, epoch)
                        || s.profile_ui.preview_id != preview
                        || s.profile_ui.ticket.is_some()
                        || !actionable
                    {
                        return;
                    }
                    let action = match s.profile_ui.result.take() {
                        Some(Ok(ProfileResult::FishReview(review, active))) => {
                            ProfileAction::FishApply(review, active)
                        }
                        Some(Ok(ProfileResult::TelegramReview(review))) => {
                            s.profile_ui.credential_epoch = Some(epoch);
                            ProfileAction::TelegramPrepare(review)
                        }
                        _ => return,
                    };
                    let ticket = Uuid::new_v4();
                    s.profile_ui.ticket = Some(ticket);
                    send(s, ticket, action);
                })
                .build(),
            );
        }
        Some(Ok(ProfileResult::FishApplied)) => {
            body = body.child(sk::hint(s.t(i18n(
                "rune.python.fish-saved",
                "Каталог Fish Audio сохранён.",
            ))))
        }
        Some(Ok(ProfileResult::TelegramPrepared)) => {
            body = body.child(sk::hint(s.t(i18n(
                "rune.python.telegram-prepared",
                "Реквизиты заполнены. Для входа нажмите «Подключить» в настройках Telegram.",
            ))))
        }
        Some(Ok(ProfileResult::TelegramDraft(_))) => unreachable!(),
        Some(Ok(ProfileResult::PythonReverted)) => {
            body = body.child(sk::hint(s.t(i18n(
                "rune.python.reverted",
                "Восстановлены предыдущие настройки.",
            ))))
        }
        Some(Ok(ProfileResult::Applied)) => {
            body = body.child(sk::hint(
                s.t(i18n("rune.profile.saved", "Настройки сохранены")),
            ))
        }
        Some(Ok(ProfileResult::Exported)) => {
            body = body.child(sk::hint(
                s.t(i18n("rune.profile.exported", "Профиль экспортирован")),
            ))
        }
        Some(Err(message)) => body = body.child(sk::hint(message.clone())),
        None => {}
    }
    if let Some(next) = ui.remaining.front().copied() {
        let preview = ui.preview_id;
        body = body.child(
            sk::button_enabled(
                "profile-python-next",
                format!(
                    "{} → {}",
                    s.t(i18n("rune.python.next-group", "Далее")),
                    next.label(s)
                ),
                None,
                false,
                enabled,
                |v| v.h(38.0),
            )
            .on_press(move |s: &mut State| {
                if current(s, epoch)
                    && s.profile_ui.ticket.is_none()
                    && s.profile_ui.preview_id == preview
                    && s.profile_ui.remaining.front() == Some(&next)
                {
                    next_group(s);
                }
            })
            .build(),
        );
    }
    sk::collapsible(
        s,
        "profile-transfer",
        s.t(i18n("rune.profile.transfer", "Перенос настроек")),
        Some(s.t(i18n(
            "rune.profile.transfer-note",
            "Устройства, разрешения и выбор моделей сохранятся. Недостающие компоненты устанавливаются в AI Hub.",
        ))),
        char::from_u32(0xf56f).unwrap(),
        false,
        body,
    )
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn e1_profile_interruption_retires_activity_and_rejects_late_receipt() {
        use crate::desktop::state::activity::Activity;

        let mut state = State::fixture();
        let ticket = Uuid::new_v4();
        state.profile_ui.ticket = Some(ticket);
        state.profile_ui.credential_epoch = Some(1);
        state.profile_ui.remaining.push_back(PythonGroup::Voice);
        state.profile_ui.folder = Some("Settings".into());
        state.profile_ui.groups.insert(PythonGroup::Presets);
        assert!(state.activities().contains(&Some(Activity::Profile)));

        state.interrupt_connection("interrupted");
        assert!(!state.activities().contains(&Some(Activity::Profile)));
        assert!(!state.finish_profile(ticket, Ok(ProfileResult::Exported)));
        let ui = &state.profile_ui;
        assert!(matches!(&ui.result, Some(Err(e)) if e == "interrupted"));
        assert!(ui.credential_epoch.is_none() && ui.remaining.is_empty());
        assert_eq!(ui.folder.as_deref(), Some(std::path::Path::new("Settings")));
        assert!(ui.groups.contains(&PythonGroup::Presets));

        let next = Uuid::new_v4();
        state.profile_ui.begin_file_dialog(next);
        assert!(!state.finish_profile(ticket, Ok(ProfileResult::Exported)));
        assert!(state.finish_profile(next, Ok(ProfileResult::Exported)));
        state.interrupt_connection("stopped");
        assert!(matches!(
            &state.profile_ui.result,
            Some(Ok(ProfileResult::Exported))
        ));
    }

    #[test]
    fn file_dialog_keeps_the_python_folder_but_retires_old_review() {
        let mut ui = ProfileUi {
            folder: Some("Settings".into()),
            preview_id: Some(Uuid::new_v4()),
            credential_epoch: Some(1),
            ..Default::default()
        };
        let ticket = Uuid::new_v4();
        ui.begin_file_dialog(ticket);
        assert_eq!(ui.ticket, Some(ticket));
        assert_eq!(ui.folder.as_deref(), Some(std::path::Path::new("Settings")));
        assert!(ui.preview_id.is_none() && ui.credential_epoch.is_none());
    }
}

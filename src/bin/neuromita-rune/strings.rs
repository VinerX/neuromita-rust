//! Stable localized declarations shared by all Rune views.
use neuromita::localization::{LocalizedText, i18n};

pub fn about_client() -> LocalizedText {
    i18n("rune.about.client", "Приложение для мира MiSide")
}
pub fn about_description() -> LocalizedText {
    i18n(
        "rune.about.description",
        "NeuroMita — лаунчер и приложение для взаимодействия с персонажами MiSide. Он объединяет игру, чат, голосовые модели и настройки в едином интерфейсе.",
    )
}
pub fn about_links() -> LocalizedText {
    i18n("rune.about.links", "Ссылки на проект")
}
pub fn about_main_source() -> LocalizedText {
    i18n("rune.about.main-source", "Исходники NeuroMita")
}
pub fn about_project() -> LocalizedText {
    i18n("rune.about.project", "О проекте")
}
pub fn about_rust_source() -> LocalizedText {
    i18n("rune.about.rust-source", "Rust-версия NeuroMita")
}
pub fn about_subtitle() -> LocalizedText {
    i18n(
        "rune.about.subtitle",
        "Версия клиента, сведения о проекте и полезные ссылки.",
    )
}
pub fn chat_cancel() -> LocalizedText {
    i18n("rune.chat.cancel", "Отменить")
}
pub fn chat_empty() -> LocalizedText {
    i18n("rune.chat.empty", "История пока пуста.")
}
pub fn retrieval_progress(
    stage: neuromita::knowledge::history_selection::RetrievalStage,
) -> LocalizedText {
    use neuromita::knowledge::history_selection::RetrievalStage;
    match stage {
        RetrievalStage::WaitingForModels => {
            i18n("rune.retrieval.time-waiting", "Ожидает модели памяти…")
        }
        RetrievalStage::EmbeddingQuery => i18n("rune.retrieval.time-query", "Анализирует запрос…"),
        RetrievalStage::EmbeddingDocuments => {
            i18n("rune.retrieval.time-documents", "Ищет воспоминания…")
        }
        RetrievalStage::Reranking => {
            i18n("rune.retrieval.time-reranking", "Оценивает воспоминания…")
        }
    }
}
pub fn chat_generating() -> LocalizedText {
    i18n("rune.chat.generating", "Генерация ответа…")
}
pub fn chat_placeholder() -> LocalizedText {
    i18n("rune.chat.placeholder", "Напишите сообщение…")
}
pub fn chat_send() -> LocalizedText {
    i18n("rune.chat.send", "Отправить")
}
pub fn chat_subtitle() -> LocalizedText {
    i18n("rune.chat.subtitle", "Общайтесь с персонажем в чате.")
}
pub fn chat_wait() -> LocalizedText {
    i18n("rune.chat.wait", "Загрузка чата…")
}
pub fn chat_you() -> LocalizedText {
    i18n("rune.chat.you", "Вы")
}
pub fn core_stopped() -> LocalizedText {
    i18n("rune.core.stopped", "Подключение потеряно.")
}
pub fn core_unavailable() -> LocalizedText {
    i18n(
        "rune.core.unavailable",
        "Функция пока недоступна. Дождитесь подключения.",
    )
}
pub fn guide_advanced() -> LocalizedText {
    i18n("rune.guide.advanced", "Расширенное")
}
pub fn guide_basic() -> LocalizedText {
    i18n("rune.guide.basic", "Основное")
}
pub fn guide_close() -> LocalizedText {
    i18n("rune.guide.close", "Пропустить")
}
pub fn guide_finish() -> LocalizedText {
    i18n("rune.guide.finish", "Завершить")
}
pub fn guide_full() -> LocalizedText {
    i18n("rune.guide.full", "Полное")
}
pub fn guide_next() -> LocalizedText {
    i18n("rune.guide.next", "Далее")
}
pub fn guide_prev() -> LocalizedText {
    i18n("rune.guide.prev", "Назад")
}
pub fn guide_title() -> LocalizedText {
    i18n("rune.guide.title", "Руководство")
}
pub fn home_app_status() -> LocalizedText {
    i18n("rune.home.app-status", "ПРИЛОЖЕНИЕ")
}
pub fn home_game_status() -> LocalizedText {
    i18n("rune.home.game-status", "ИГРА")
}
pub fn home_all() -> LocalizedText {
    i18n("rune.home.all", "Все")
}
pub fn home_all_releases() -> LocalizedText {
    i18n("rune.home.all-releases", "Все релизы")
}
pub fn home_badge() -> LocalizedText {
    i18n("rune.home.badge", "ЛАУНЧЕР")
}
pub fn home_busy() -> LocalizedText {
    i18n("rune.home.busy", "Подождите…")
}
pub fn home_external() -> LocalizedText {
    i18n("rune.home.external", "Игра запущена вне лаунчера.")
}
pub fn home_launch_settings() -> LocalizedText {
    i18n("rune.home.launch-settings", "Настройки запуска")
}
pub fn home_more() -> LocalizedText {
    i18n("rune.home.more", "Дополнительно")
}
pub fn home_not_installed() -> LocalizedText {
    i18n("rune.home.not-installed", "Не установлен")
}
pub fn home_play() -> LocalizedText {
    i18n("rune.home.play", "Играть")
}
pub fn home_releases() -> LocalizedText {
    i18n("rune.home.releases", "ПОСЛЕДНИЕ РЕЛИЗЫ")
}
pub fn home_stop() -> LocalizedText {
    i18n("rune.home.stop", "Остановить")
}
pub fn home_subtitle() -> LocalizedText {
    i18n(
        "rune.home.subtitle",
        "Погрузись в MiSide по-новому с NeuroMita.",
    )
}
pub fn home_welcome() -> LocalizedText {
    i18n("rune.home.welcome", "Добро пожаловать!")
}
pub fn hub_empty() -> LocalizedText {
    i18n("rune.hub.empty", "Каталог не содержит доступных пакетов.")
}
pub fn hub_ready() -> LocalizedText {
    i18n("rune.hub.ready", "Модель готова")
}
pub fn hub_remaining() -> LocalizedText {
    i18n(
        "rune.hub.remaining",
        "Установка и полная форма параметров будут перенесены следующим этапом.",
    )
}
pub fn hub_subtitle() -> LocalizedText {
    i18n(
        "rune.hub.subtitle",
        "Найдите и установите модели для голоса, распознавания речи и других задач.",
    )
}
pub fn hub_wait() -> LocalizedText {
    i18n("rune.hub.wait", "Загрузка каталога моделей…")
}
pub fn hub_weights() -> LocalizedText {
    i18n("rune.hub.weights", "Веса установлены")
}
pub fn hub_worker() -> LocalizedText {
    i18n("rune.hub.worker", "Воркер установлен")
}
pub fn launcher_actions_open_folder() -> LocalizedText {
    i18n("launcher.actions.open-folder", "Открыть папку Unity")
}
pub fn launcher_game_queued() -> LocalizedText {
    i18n("launcher.game.queued", "Команда лаунчера принята.")
}
pub fn launcher_install_installed() -> LocalizedText {
    i18n("launcher.install.installed", "Установлен")
}
pub fn nav_hub() -> LocalizedText {
    i18n("rune.nav.hub", "AI Hub")
}
pub fn nav_logs() -> LocalizedText {
    i18n("rune.nav.logs", "Логи")
}
pub fn nav_releases() -> LocalizedText {
    i18n("rune.nav.releases", "Релизы")
}
pub fn nav_sandbox() -> LocalizedText {
    i18n("rune.nav.sandbox", "Песочница")
}
pub fn onboarding_accept() -> LocalizedText {
    i18n("rune.onboarding.accept", "Принимаю")
}
pub fn onboarding_decline() -> LocalizedText {
    i18n("rune.onboarding.decline", "Отказаться и выйти")
}
pub fn onboarding_eula() -> LocalizedText {
    i18n("rune.onboarding.eula", "Лицензионное соглашение")
}
pub fn onboarding_required() -> LocalizedText {
    i18n(
        "rune.onboarding.required",
        "Примите соглашение, чтобы продолжить.",
    )
}
pub fn page_about_title() -> LocalizedText {
    i18n("page.about.title", "О приложении")
}
pub fn page_ai_hub_title() -> LocalizedText {
    i18n("page.ai-hub.title", "Каталог моделей AI Hub")
}
pub fn page_gallery_title() -> LocalizedText {
    i18n("page.gallery.title", "Галерея")
}
pub fn page_home_title() -> LocalizedText {
    i18n("page.home.title", "Главная")
}
pub fn page_logs_title() -> LocalizedText {
    i18n("page.logs.title", "Системные логи")
}
pub fn page_pending() -> LocalizedText {
    i18n("rune.page.pending", "Раздел пока недоступен")
}
pub fn page_pending_detail() -> LocalizedText {
    i18n("rune.page.pending-detail", "Выберите другой раздел в меню.")
}
pub fn page_releases_title() -> LocalizedText {
    i18n("page.releases.title", "Релизы NeuroMita")
}
pub fn page_sandbox_title() -> LocalizedText {
    i18n("page.sandbox.title", "Песочница / Sandbox")
}
pub fn page_settings_title() -> LocalizedText {
    i18n("page.settings.title", "Настройки")
}
pub fn page_wiki_title() -> LocalizedText {
    i18n("page.wiki.title", "Вики")
}
pub fn preview_no_action() -> LocalizedText {
    i18n(
        "rune.preview.no-action",
        "Демонстрационный режим: команда не отправлена.",
    )
}
pub fn refresh() -> LocalizedText {
    i18n("rune.refresh", "Обновить")
}
pub fn releases_empty() -> LocalizedText {
    i18n("rune.releases.empty", "Нет загруженных релизов")
}
pub fn releases_failed() -> LocalizedText {
    i18n("rune.releases.failed", "Не удалось загрузить релизы")
}
pub fn releases_loading() -> LocalizedText {
    i18n("rune.releases.loading", "Загрузка релизов…")
}
pub fn releases_open() -> LocalizedText {
    i18n("rune.releases.open", "Открыть релиз")
}
pub fn releases_subtitle() -> LocalizedText {
    i18n("rune.releases.subtitle", "Официальные релизы NeuroMita.")
}
pub fn settings_auto_save() -> LocalizedText {
    i18n(
        "rune.settings.auto-save",
        "Изменения сохраняются автоматически.",
    )
}
pub fn settings_chat_voice() -> LocalizedText {
    i18n("rune.settings.chat-voice", "Озвучивать в чате")
}
pub fn settings_language() -> LocalizedText {
    i18n("rune.settings.language", "Язык интерфейса")
}
pub fn settings_language_hint() -> LocalizedText {
    i18n(
        "rune.settings.language-hint",
        "Изменения применяются сразу, без перезапуска приложения.",
    )
}
pub fn settings_off() -> LocalizedText {
    i18n("rune.settings.off", "Выключено")
}
pub fn settings_on() -> LocalizedText {
    i18n("rune.settings.on", "Включено")
}
pub fn settings_remaining() -> LocalizedText {
    i18n(
        "rune.settings.remaining",
        "Остальные разделы настроек ещё не перенесены.",
    )
}
pub fn settings_saving() -> LocalizedText {
    i18n("rune.settings.saving", "Сохранение настроек…")
}
pub fn settings_speech() -> LocalizedText {
    i18n("rune.settings.speech", "Речь")
}
pub fn settings_subtitle() -> LocalizedText {
    i18n(
        "rune.settings.subtitle",
        "Общие настройки приложения и язык интерфейса.",
    )
}
pub fn settings_tts() -> LocalizedText {
    i18n("rune.settings.tts", "Использовать озвучку")
}
pub fn sidebar_app() -> LocalizedText {
    i18n("rune.sidebar.app", "ПРИЛОЖЕНИЕ")
}
pub fn sidebar_community() -> LocalizedText {
    i18n("rune.sidebar.community", "СООБЩЕСТВО")
}
pub fn sidebar_launcher() -> LocalizedText {
    i18n("rune.sidebar.launcher", "Лаунчер")
}
pub fn sidebar_resources() -> LocalizedText {
    i18n("rune.sidebar.resources", "РЕСУРСЫ")
}

pub fn hub_all() -> LocalizedText {
    i18n("rune.hub.all", "Все")
}

pub fn hub_tts() -> LocalizedText {
    i18n("rune.hub.tts", "Озвучка")
}

pub fn hub_asr() -> LocalizedText {
    i18n("rune.hub.asr", "Распознавание")
}

pub fn hub_runtime() -> LocalizedText {
    i18n("rune.hub.runtime", "Среда исполнения")
}

pub fn hub_rag() -> LocalizedText {
    i18n("rune.hub.rag", "Память / RAG")
}

pub fn hub_other() -> LocalizedText {
    i18n("rune.hub.other", "Дополнения")
}

pub fn hub_search() -> LocalizedText {
    i18n("rune.hub.search", "Поиск моделей…")
}

pub fn hub_installed_only() -> LocalizedText {
    i18n("rune.hub.installed-only", "Только установленные")
}

pub fn hub_catalog() -> LocalizedText {
    i18n("rune.hub.catalog", "Каталог компонентов")
}

pub fn hub_available() -> LocalizedText {
    i18n("rune.hub.available", "Доступно")
}

pub fn hub_installed() -> LocalizedText {
    i18n("rune.hub.installed", "Установлено")
}

pub fn hub_active() -> LocalizedText {
    i18n("rune.hub.active", "Активно")
}

pub fn hub_open() -> LocalizedText {
    i18n("rune.hub.open", "Параметры")
}

pub fn hub_install() -> LocalizedText {
    i18n("rune.hub.install", "Установить")
}

pub fn hub_back() -> LocalizedText {
    i18n("rune.hub.back", "К каталогу")
}

pub fn hub_models() -> LocalizedText {
    i18n("rune.hub.models", "Модели")
}

pub fn hub_model() -> LocalizedText {
    i18n("rune.hub.model", "Модель")
}

pub fn hub_model_hint() -> LocalizedText {
    i18n(
        "rune.hub.model-hint",
        "Выберите checkpoint для настройки и установки.",
    )
}

pub fn hub_backend() -> LocalizedText {
    i18n("rune.hub.backend", "Бэкенд")
}

pub fn hub_gpu() -> LocalizedText {
    i18n("rune.hub.gpu", "Видеокарта")
}

pub fn hub_automatic() -> LocalizedText {
    i18n("rune.hub.automatic", "Автоматически")
}

pub fn hub_execution() -> LocalizedText {
    i18n("rune.hub.execution", "Параметры исполнения")
}

pub fn hub_execution_hint() -> LocalizedText {
    i18n(
        "rune.hub.execution-hint",
        "Выберите поддерживаемый бэкенд и устройство. Изменения применяются после сохранения.",
    )
}

pub fn hub_not_supported() -> LocalizedText {
    i18n(
        "rune.hub.not-supported",
        "Пакет недоступен на этой платформе.",
    )
}

pub fn hub_no_backend() -> LocalizedText {
    i18n("rune.hub.no-backend", "Нет доступного бэкенда.")
}

pub fn hub_no_models() -> LocalizedText {
    i18n("rune.hub.no-models", "Метаданные не содержат моделей.")
}

pub fn hub_save() -> LocalizedText {
    i18n("rune.hub.save", "Сохранить")
}

pub fn hub_saved() -> LocalizedText {
    i18n("rune.hub.saved", "Настройки сохранены.")
}

pub fn hub_unsaved() -> LocalizedText {
    i18n("rune.hub.unsaved", "Есть несохранённые изменения")
}

pub fn hub_no_changes() -> LocalizedText {
    i18n("rune.hub.no-changes", "Параметры не изменены")
}

pub fn hub_select() -> LocalizedText {
    i18n("rune.hub.select", "Выбрать для работы")
}

pub fn hub_selected() -> LocalizedText {
    i18n("rune.hub.selected", "Выбрана для работы")
}

pub fn hub_reload() -> LocalizedText {
    i18n("rune.hub.reload", "Перезагрузить")
}

pub fn hub_weights_plan() -> LocalizedText {
    i18n("rune.hub.weights-plan", "Проверить план весов")
}

pub fn hub_weights_install() -> LocalizedText {
    i18n("rune.hub.weights-install", "Установить веса")
}

pub fn hub_weights_size() -> LocalizedText {
    i18n("rune.hub.weights-size", "Размер проверенного плана")
}

pub fn hub_weights_local() -> LocalizedText {
    i18n("rune.hub.weights-local", "Локальные файлы весов")
}

pub fn hub_choose_file() -> LocalizedText {
    i18n("rune.hub.choose-file", "Выбрать файл…")
}

pub fn hub_remove_file() -> LocalizedText {
    i18n("rune.hub.remove-file", "Убрать")
}

pub fn hub_required_file() -> LocalizedText {
    i18n("rune.hub.required-file", "Обязательно")
}

pub fn hub_optional_file() -> LocalizedText {
    i18n("rune.hub.optional-file", "Необязательно")
}

pub fn hub_verifying_install() -> LocalizedText {
    i18n("rune.hub.verifying-install", "Проверка установки…")
}

pub fn hub_install_complete() -> LocalizedText {
    i18n(
        "rune.hub.install-complete",
        "Установка подтверждена каталогом.",
    )
}

pub fn hub_install_started() -> LocalizedText {
    i18n("rune.hub.install-started", "Установка запущена.")
}

pub fn hub_working() -> LocalizedText {
    i18n("rune.hub.working", "Выполняется операция…")
}

pub fn hub_stopped() -> LocalizedText {
    i18n("rune.hub.stopped", "Воркер остановлен.")
}

pub fn hub_cancel() -> LocalizedText {
    i18n("rune.hub.cancel", "Отмена")
}

pub fn hub_confirm() -> LocalizedText {
    i18n("rune.hub.confirm", "Подтвердить")
}

pub fn hub_confirm_install() -> LocalizedText {
    i18n("rune.hub.confirm-install", "План установки")
}

pub fn hub_confirm_runtime() -> LocalizedText {
    i18n(
        "rune.hub.confirm-runtime",
        "Установить системную зависимость?",
    )
}

pub fn hub_confirm_execution() -> LocalizedText {
    i18n(
        "rune.hub.confirm-execution",
        "Сохранить параметры? Для применения может потребоваться перезапуск активной модели.",
    )
}

pub fn hub_license() -> LocalizedText {
    i18n("rune.hub.license", "Лицензия NVIDIA")
}

pub fn hub_accept_install() -> LocalizedText {
    i18n("rune.hub.accept-install", "Принять и установить")
}

pub fn hub_rvc_required() -> LocalizedText {
    i18n("rune.hub.rvc-required", "RVC обязателен для этой модели.")
}

pub fn hub_rvc_missing() -> LocalizedText {
    i18n(
        "rune.hub.rvc-missing",
        "RVC нужен только для преобразования голоса персонажа. Silero работает самостоятельно.",
    )
}

pub fn hub_rvc_repair() -> LocalizedText {
    i18n("rune.hub.rvc-repair", "Добавить RVC")
}

pub fn hub_rvc_conversion() -> LocalizedText {
    i18n("rune.hub.rvc-conversion", "Преобразование голоса RVC")
}

pub fn hub_rvc_on() -> LocalizedText {
    i18n("rune.hub.rvc-on", "Включено")
}

pub fn hub_rvc_off() -> LocalizedText {
    i18n("rune.hub.rvc-off", "Выключено")
}

pub fn hub_inference() -> LocalizedText {
    i18n("rune.hub.inference", "Параметры синтеза")
}

pub fn hub_steps() -> LocalizedText {
    i18n("rune.hub.steps", "Шаги синтеза")
}

pub fn hub_seed() -> LocalizedText {
    i18n("rune.hub.seed", "Seed")
}

pub fn hub_token_limit() -> LocalizedText {
    i18n("rune.hub.token-limit", "Максимум токенов")
}

pub fn hub_invalid_number() -> LocalizedText {
    i18n("rune.hub.invalid-number", "Недопустимое числовое значение.")
}

pub fn hub_voices() -> LocalizedText {
    i18n("rune.hub.voices", "Голоса Silero")
}

pub fn hub_character() -> LocalizedText {
    i18n("rune.hub.character", "Персонаж")
}

pub fn hub_speaker() -> LocalizedText {
    i18n("rune.hub.speaker", "Голос")
}

pub fn hub_pitch() -> LocalizedText {
    i18n("rune.hub.pitch", "Высота тона RVC (полутоны)")
}

pub fn hub_status() -> LocalizedText {
    i18n("rune.hub.status", "Состояние")
}

pub fn hub_empty_filter() -> LocalizedText {
    i18n("rune.hub.empty-filter", "Нет компонентов по этому фильтру.")
}

pub fn hub_issue() -> LocalizedText {
    i18n("rune.hub.issue", "Не удалось проверить метаданные")
}

pub fn hub_install_package() -> LocalizedText {
    i18n("rune.hub.install-package", "Установить пакет")
}

pub fn hub_runtime_desc() -> LocalizedText {
    i18n(
        "rune.hub.runtime-desc",
        "Этот компонент нужен некоторым моделям.",
    )
}

pub fn hub_backends() -> LocalizedText {
    i18n("rune.hub.backends", "Бэкенды")
}

pub fn hub_package() -> LocalizedText {
    i18n("rune.hub.package", "Пакет")
}

pub fn hub_model_count() -> LocalizedText {
    i18n("rune.hub.model-count", "Моделей")
}

pub fn hub_selected_count() -> LocalizedText {
    i18n("rune.hub.selected-count", "Выбрано")
}

pub fn hub_not_ready() -> LocalizedText {
    i18n("rune.hub.not-ready", "Требуется установка или настройка")
}

pub fn hub_synthesis() -> LocalizedText {
    i18n("rune.hub.synthesis", "Синтез речи")
}

pub fn hub_recognition() -> LocalizedText {
    i18n("rune.hub.recognition", "Распознавание речи")
}

pub fn hub_semantic() -> LocalizedText {
    i18n("rune.hub.semantic", "Векторный поиск и reranking")
}

pub fn hub_beats() -> LocalizedText {
    i18n("rune.hub.beats", "Анализ ритма аудио")
}

pub fn hub_conversion() -> LocalizedText {
    i18n("rune.hub.conversion", "Преобразование голоса")
}

pub fn hub_preview_data() -> LocalizedText {
    i18n(
        "rune.hub.preview-data",
        "Демонстрационные данные · установки отключены",
    )
}

pub fn hub_runtime_missing() -> LocalizedText {
    i18n(
        "rune.hub.runtime-missing",
        "Установите необходимый компонент в AI Hub.",
    )
}

pub fn hub_pending_catalog() -> LocalizedText {
    i18n("rune.hub.pending-catalog", "Каталог обновляется…")
}

pub fn hub_reviewed() -> LocalizedText {
    i18n("rune.hub.reviewed", "План проверен")
}

pub fn hub_cancel_download() -> LocalizedText {
    i18n("rune.hub.cancel-download", "Отменить загрузку")
}

pub fn hub_file_required() -> LocalizedText {
    i18n("rune.hub.file-required", "Укажите обязательные файлы.")
}

pub fn hub_settings_link() -> LocalizedText {
    i18n("rune.hub.settings-link", "Настройки озвучки")
}

pub fn hub_discard() -> LocalizedText {
    i18n(
        "rune.hub.discard",
        "Отменить несохранённые изменения и вернуться в каталог?",
    )
}

pub fn hub_desc_f5() -> LocalizedText {
    i18n("rune.hub.desc-f5", "Клонирование голоса по короткой записи")
}

pub fn hub_desc_fish() -> LocalizedText {
    i18n("rune.hub.desc-fish", "Клонирование по записи и расшифровке")
}

pub fn hub_desc_omni() -> LocalizedText {
    i18n("rune.hub.desc-omni", "Многоязычное клонирование тембра")
}

pub fn hub_desc_silero() -> LocalizedText {
    i18n(
        "rune.hub.desc-silero",
        "Встроенные голоса · преобразование RVC",
    )
}

pub fn hub_desc_gigaam() -> LocalizedText {
    i18n("rune.hub.desc-gigaam", "Русская речь · декодеры CTC и RNNT")
}

pub fn hub_desc_whisper() -> LocalizedText {
    i18n(
        "rune.hub.desc-whisper",
        "Многоязычное распознавание Large v3",
    )
}

pub fn hub_desc_semantic() -> LocalizedText {
    i18n(
        "rune.hub.desc-semantic",
        "Векторный поиск и переранжирование",
    )
}

pub fn hub_desc_beat() -> LocalizedText {
    i18n("rune.hub.desc-beat", "Удары и первые доли тактов")
}

pub fn hub_desc_rvc() -> LocalizedText {
    i18n("rune.hub.desc-rvc", "Перенос тембра на голос персонажа")
}

pub fn settings_tab_general() -> LocalizedText {
    i18n("rune.settings.tab-general", "Общие")
}

pub fn settings_tab_language() -> LocalizedText {
    i18n("rune.settings.tab-language", "Язык")
}

pub fn settings_tab_api() -> LocalizedText {
    i18n("rune.settings.tab-api", "API")
}

pub fn settings_tab_characters() -> LocalizedText {
    i18n("rune.settings.tab-characters", "Персонажи")
}

pub fn settings_tab_voice() -> LocalizedText {
    i18n("rune.settings.tab-voice", "Озвучка")
}

pub fn settings_tab_asr() -> LocalizedText {
    i18n("rune.settings.tab-asr", "ASR")
}

pub fn settings_tab_engine() -> LocalizedText {
    i18n("rune.settings.tab-engine", "ИИ-движок")
}

pub fn settings_tab_game() -> LocalizedText {
    i18n("rune.settings.tab-game", "Игра")
}

pub fn settings_tab_models() -> LocalizedText {
    i18n("rune.settings.tab-models", "Модели")
}

pub fn settings_tab_images() -> LocalizedText {
    i18n("rune.settings.tab-images", "Изображения")
}

pub fn settings_tab_updates() -> LocalizedText {
    i18n("rune.settings.tab-updates", "Обновления")
}

pub fn settings_tab_data() -> LocalizedText {
    i18n("rune.settings.tab-data", "Сбор данных")
}

pub fn settings_privacy() -> LocalizedText {
    i18n("rune.settings.privacy", "Приватность и чат")
}

pub fn settings_hide_private() -> LocalizedText {
    i18n("rune.settings.hide-private", "Скрывать приватные данные")
}

pub fn settings_structured() -> LocalizedText {
    i18n("rune.settings.structured", "Структурированные сообщения")
}

pub fn settings_brief() -> LocalizedText {
    i18n("rune.settings.brief", "Кратко")
}

pub fn settings_visibility() -> LocalizedText {
    i18n("rune.settings.visibility", "Видимость разделов")
}

pub fn settings_visibility_hint() -> LocalizedText {
    i18n(
        "rune.settings.visibility-hint",
        "Выберите разделы, которые нужны в настройках.",
    )
}

pub fn settings_local_engine() -> LocalizedText {
    i18n("rune.settings.local-engine", "Локальный движок озвучки")
}

pub fn settings_local_model() -> LocalizedText {
    i18n("rune.settings.local-model", "Локальная модель")
}

pub fn settings_voice_set() -> LocalizedText {
    i18n("rune.settings.voice-set", "Набор озвучки персонажей")
}

pub fn settings_preload() -> LocalizedText {
    i18n("rune.settings.preload", "Автозагрузка модели")
}

pub fn settings_lazy() -> LocalizedText {
    i18n("rune.settings.lazy", "Инициализировать при запросе")
}

pub fn settings_output() -> LocalizedText {
    i18n("rune.settings.output", "Вывод и громкость")
}

pub fn settings_volume() -> LocalizedText {
    i18n("rune.settings.volume", "Громкость озвучки")
}

pub fn settings_game_mod() -> LocalizedText {
    i18n("rune.settings.game-mod", "Настройки мода")
}

pub fn settings_game_mod_hint() -> LocalizedText {
    i18n(
        "rune.settings.game-mod-hint",
        "Запросы из игры и локальные разрешения Desktop Mate.",
    )
}

pub fn settings_ignore_requests() -> LocalizedText {
    i18n(
        "rune.settings.ignore-requests",
        "Игнорировать запросы из игры",
    )
}

pub fn settings_ignore_requests_hint() -> LocalizedText {
    i18n(
        "rune.settings.ignore-requests-hint",
        "Блокирует новые запросы GameLink. Сохраняет соединение и уже принятые запросы.",
    )
}

pub fn settings_desktop_allowed() -> LocalizedText {
    i18n(
        "rune.settings.desktop-allowed",
        "Разрешить подключение Desktop Mate",
    )
}

pub fn settings_desktop_watch_allowed() -> LocalizedText {
    i18n(
        "rune.settings.desktop-watch-allowed",
        "Разрешить Desktop Mate видеть экран",
    )
}

pub fn settings_desktop_watch_hint() -> LocalizedText {
    i18n(
        "rune.settings.desktop-watch-hint",
        "Изображение экрана может передаваться модели. Для этого также нужны разрешения на захват экрана и изображения из игры.",
    )
}

pub fn settings_game_voice() -> LocalizedText {
    i18n("rune.settings.game-voice", "Озвучивать в игре")
}

pub fn settings_runtime() -> LocalizedText {
    i18n("rune.settings.runtime", "Состояние модели")
}

pub fn settings_stopped() -> LocalizedText {
    i18n("rune.settings.stopped", "Воркер остановлен")
}

pub fn settings_starting() -> LocalizedText {
    i18n("rune.settings.starting", "Запуск воркера…")
}

pub fn settings_worker_running() -> LocalizedText {
    i18n("rune.settings.worker-running", "Воркер запущен")
}

pub fn settings_ready() -> LocalizedText {
    i18n("rune.settings.ready", "Модель готова")
}

pub fn settings_initialize() -> LocalizedText {
    i18n("rune.settings.initialize", "Инициализировать")
}

pub fn settings_restart() -> LocalizedText {
    i18n("rune.settings.restart", "Перезапустить")
}

pub fn settings_local() -> LocalizedText {
    i18n("rune.settings.local", "Локальная")
}

pub fn settings_no_model() -> LocalizedText {
    i18n(
        "rune.settings.no-model",
        "Нет доступных установленных моделей",
    )
}

pub fn settings_no_voice_set() -> LocalizedText {
    i18n(
        "rune.settings.no-voice-set",
        "Нет установленных наборов озвучки",
    )
}

pub fn settings_open_hub() -> LocalizedText {
    i18n("rune.settings.open-hub", "Настройки моделей в AI Hub")
}

pub fn settings_asr_title() -> LocalizedText {
    i18n("rune.settings.asr-title", "Распознавание речи")
}

pub fn settings_asr_enabled() -> LocalizedText {
    i18n("rune.settings.asr-enabled", "Использовать распознавание")
}

pub fn settings_input_mode() -> LocalizedText {
    i18n("rune.settings.input-mode", "Режим ввода")
}

pub fn settings_radio() -> LocalizedText {
    i18n("rune.settings.radio", "Рация")
}

pub fn settings_continuous() -> LocalizedText {
    i18n("rune.settings.continuous", "Непрерывный")
}

pub fn settings_push_to_talk() -> LocalizedText {
    i18n("rune.settings.push-to-talk", "По удержанию")
}

pub fn settings_instant() -> LocalizedText {
    i18n("rune.settings.instant", "Отправлять сразу")
}

pub fn settings_delayed() -> LocalizedText {
    i18n("rune.settings.delayed", "Отправлять с задержкой")
}

pub fn settings_merge() -> LocalizedText {
    i18n("rune.settings.merge", "Объединять с текстом чата")
}

pub fn settings_pause() -> LocalizedText {
    i18n("rune.settings.pause", "Пауза во время озвучки")
}

pub fn settings_saved() -> LocalizedText {
    i18n("rune.settings.saved", "Настройки сохранены")
}

pub fn settings_waiting() -> LocalizedText {
    i18n("rune.settings.waiting", "Загрузка настроек…")
}

pub fn settings_choices_loading() -> LocalizedText {
    i18n("rune.settings.choices-loading", "Загрузка списка…")
}

pub fn settings_choices_unavailable() -> LocalizedText {
    i18n(
        "rune.settings.choices-unavailable",
        "Не удалось загрузить список",
    )
}

pub fn settings_not_migrated() -> LocalizedText {
    i18n(
        "rune.settings.not-migrated",
        "Этот раздел пока не перенесён в Rune.",
    )
}

pub fn settings_backend_partial() -> LocalizedText {
    i18n(
        "rune.settings.backend-partial",
        "Параметры этого способа озвучки ещё не перенесены.",
    )
}

pub fn settings_failed() -> LocalizedText {
    i18n("rune.settings.failed", "Ошибка сохранения")
}

pub fn settings_json() -> LocalizedText {
    i18n("rune.settings.json", "JSON")
}

// Shared IDs from the original Settings UI; translated by the existing catalog.
pub fn ref_settings_subtitle() -> LocalizedText {
    i18n(
        "settings.subtitle",
        "Все параметры NeuroMita в одном месте: персонажи, голос, модели ИИ, память и обновления.",
    )
}
pub fn ref_settings_general_title() -> LocalizedText {
    i18n("settings.general.title", "Общие настройки")
}
pub fn ref_settings_general_pyqt_description() -> LocalizedText {
    i18n(
        "settings.general.pyqt-description",
        "Базовые параметры интерфейса, приватности, памяти и языка.",
    )
}
pub fn ref_settings_api_heading() -> LocalizedText {
    i18n("settings.api.heading", "Подключение к моделям")
}
pub fn ref_settings_api_subtitle() -> LocalizedText {
    i18n(
        "settings.api.subtitle",
        "Провайдеры, пресеты, ключи и параметры генерации ответов.",
    )
}
pub fn ref_settings_characters_title() -> LocalizedText {
    i18n("settings.characters.title", "Настройки персонажей")
}
pub fn ref_settings_characters_description() -> LocalizedText {
    i18n(
        "settings.characters.description",
        "Профили, шаблоны поведения и история выбранного персонажа.",
    )
}
pub fn ref_voice_title() -> LocalizedText {
    i18n("voice.title", "Настройки озвучки")
}
pub fn ref_voice_subtitle() -> LocalizedText {
    i18n(
        "voice.subtitle",
        "Голоса персонажей, подключение и воспроизведение.",
    )
}
pub fn ref_settings_language_title() -> LocalizedText {
    i18n("settings.language.title", "Язык интерфейса")
}
pub fn ref_settings_language_subtitle() -> LocalizedText {
    i18n(
        "settings.language.subtitle",
        "Выбор языка интерфейса и подключение кастомных переводов.",
    )
}
pub fn ref_asr_title() -> LocalizedText {
    i18n("asr.title", "Настройки микрофона")
}
pub fn ref_asr_description() -> LocalizedText {
    i18n(
        "asr.description",
        "Устройства ввода, распознавание речи и проверка микрофона.",
    )
}
pub fn ref_settings_ai_engine_title() -> LocalizedText {
    i18n("settings.ai-engine.title", "Управление ИИ-движком")
}
pub fn ref_settings_ai_engine_description() -> LocalizedText {
    i18n(
        "settings.ai-engine.description",
        "Аппаратный профиль, модели, режим workers и обслуживание AI-окружений.",
    )
}
pub fn ref_settings_game_title() -> LocalizedText {
    i18n("settings.game.title", "Связь с игрой")
}
pub fn ref_settings_game_subtitle() -> LocalizedText {
    i18n(
        "settings.game.subtitle",
        "Параметры подключения и обмена данными с игрой.",
    )
}
pub fn ref_settings_models_title() -> LocalizedText {
    i18n("settings.models.title", "Модели и поведение")
}
pub fn ref_settings_models_subtitle() -> LocalizedText {
    i18n(
        "settings.models.subtitle",
        "Управление логикой ответа, памятью, мышлением и RAG.",
    )
}
pub fn ref_settings_images_title() -> LocalizedText {
    i18n("settings.images.title", "Изображения и камера")
}
pub fn ref_settings_images_subtitle() -> LocalizedText {
    i18n(
        "settings.images.subtitle",
        "Захват экрана, камера, описание изображений и хранение.",
    )
}
pub fn ref_settings_section_unavailable() -> LocalizedText {
    i18n(
        "settings.section-unavailable",
        "Этот раздел пока недоступен.",
    )
}
pub fn ref_sandbox_header_guide() -> LocalizedText {
    i18n("sandbox.header.guide", "Руководство")
}
pub fn ref_sandbox_header_wiki() -> LocalizedText {
    i18n("sandbox.header.wiki", "Вики")
}
pub fn ref_sandbox_header_home() -> LocalizedText {
    i18n("sandbox.header.home", "На главную")
}
pub fn ref_settings_open_updates() -> LocalizedText {
    i18n("settings.open-updates", "Открыть обновления")
}
pub fn ref_settings_general_visible_sections() -> LocalizedText {
    i18n("settings.general.visible-sections", "Видимые разделы")
}
pub fn ref_settings_general_visible_sections_note() -> LocalizedText {
    i18n(
        "settings.general.visible-sections-note",
        "Включите только те разделы, которыми пользуетесь — остальные спрячутся из настроек и боковой панели.",
    )
}
pub fn ref_settings_general_sandbox_panels() -> LocalizedText {
    i18n("settings.general.sandbox-panels", "Панели песочницы")
}
pub fn ref_settings_general_sandbox_panels_note() -> LocalizedText {
    i18n(
        "settings.general.sandbox-panels-note",
        "Показывайте только нужные панели в правой части Песочницы.",
    )
}
pub fn ref_settings_general_panel_controls_pending() -> LocalizedText {
    i18n(
        "settings.general.panel-controls-pending",
        "Управление видимостью панелей пока не предоставлено Rust-ядром.",
    )
}
pub fn ref_settings_general_privacy() -> LocalizedText {
    i18n("settings.general.privacy", "Приватность")
}
pub fn archive_retention_title() -> LocalizedText {
    i18n(
        "settings.general.archive-retention-title",
        "Срок хранения новых копий",
    )
}
pub fn archive_retention_manual() -> LocalizedText {
    i18n("settings.general.archive-retention-manual", "Бессрочно")
}
pub fn archive_retention_day() -> LocalizedText {
    i18n("settings.general.archive-retention-day", "Сутки")
}
pub fn archive_retention_week() -> LocalizedText {
    i18n("settings.general.archive-retention-week", "7 дней")
}
pub fn archive_retention_month() -> LocalizedText {
    i18n("settings.general.archive-retention-month", "30 дней")
}
pub fn archive_retention_note() -> LocalizedText {
    i18n(
        "settings.general.archive-retention-note",
        "Срок задаётся при записи. По его истечении файл удалится при запуске или очередной ежечасной проверке. Изменение срока не затронет прежние копии.",
    )
}
pub fn request_archive_title() -> LocalizedText {
    i18n(
        "settings.general.request-archive-title",
        "Сохранять подробные запросы на диске",
    )
}
pub fn request_archive_note() -> LocalizedText {
    i18n(
        "settings.general.request-archive-note",
        "В RequestContexts сохраняются промпт, история и ответ модели, до 512 МиБ. Без этой опции последние запросы доступны в памяти. Отключение не удаляет файлы.",
    )
}
pub fn ref_settings_general_hide_private() -> LocalizedText {
    i18n("settings.general.hide-private", "Скрывать приватные данные")
}
pub fn ref_settings_general_hide_private_note() -> LocalizedText {
    i18n(
        "settings.general.hide-private-note",
        "Сохраняет предпочтение маскирования; подключение к отображению секретов ещё требуется.",
    )
}
pub fn ref_settings_general_ipc() -> LocalizedText {
    i18n("settings.general.ipc", "Локальное IPC-управление")
}
pub fn ref_settings_general_ipc_note() -> LocalizedText {
    i18n(
        "settings.general.ipc-note",
        "Локальный IPC принимает только явно разрешённые команды на 127.0.0.1.",
    )
}
pub fn settings_ipc_enabled() -> LocalizedText {
    i18n("settings.general.ipc-enabled", "Разрешить локальное IPC")
}
pub fn settings_ipc_disabled() -> LocalizedText {
    i18n("settings.general.ipc-disabled", "Локальное IPC выключено")
}
pub fn settings_ipc_unavailable() -> LocalizedText {
    i18n(
        "settings.general.ipc-unavailable",
        "Локальный IPC не слушает",
    )
}
pub fn settings_ipc_offline() -> LocalizedText {
    i18n("settings.general.ipc-offline", "Нет подключения к ядру")
}
pub fn settings_tabs_prev() -> LocalizedText {
    i18n("settings.tabs.prev", "Прокрутить вкладки влево")
}
pub fn settings_tabs_next() -> LocalizedText {
    i18n("settings.tabs.next", "Прокрутить вкладки вправо")
}
pub fn ref_settings_general_chat() -> LocalizedText {
    i18n("settings.general.chat", "Настройки чата")
}
pub fn ref_settings_voice_launcher() -> LocalizedText {
    i18n("settings.voice.launcher", "Озвучивать в лаунчере")
}
pub fn ref_settings_voice_game() -> LocalizedText {
    i18n("settings.voice.game", "Озвучивать в игре")
}
pub fn ref_settings_general_state() -> LocalizedText {
    i18n("settings.general.state", "Состояние приложения")
}
pub fn ref_settings_general_description() -> LocalizedText {
    i18n(
        "settings.general.description",
        "Состояние приложения и сохранение параметров.",
    )
}
pub fn ref_settings_core_status() -> LocalizedText {
    i18n("settings.core.status", "Состояние ядра")
}
pub fn ref_settings_core_ready() -> LocalizedText {
    i18n("settings.core.ready", "Ядро работает")
}
pub fn ref_settings_core_starting() -> LocalizedText {
    i18n("settings.core.starting", "Ядро запускается")
}
pub fn ref_settings_core_unavailable() -> LocalizedText {
    i18n("settings.core.unavailable", "Ядро недоступно")
}
pub fn ref_settings_revision() -> LocalizedText {
    i18n("settings.revision", "Версия настроек")
}
pub fn ref_settings_preset_active() -> LocalizedText {
    i18n("settings.preset.active", "Активный пресет")
}
pub fn ref_settings_saved_state() -> LocalizedText {
    i18n("settings.saved-state", "Сохранение")
}
pub fn ref_settings_saved() -> LocalizedText {
    i18n("settings.saved", "Настройки сохранены")
}
pub fn ref_settings_save_failed() -> LocalizedText {
    i18n("settings.save-failed", "Ошибка сохранения")
}
pub fn ref_settings_saving() -> LocalizedText {
    i18n("settings.saving", "Сохранение…")
}
pub fn ref_voice_enabled() -> LocalizedText {
    i18n("voice.enabled", "Использовать озвучку")
}
pub fn ref_voice_on() -> LocalizedText {
    i18n("voice.on", "Озвучка включена")
}
pub fn ref_voice_off() -> LocalizedText {
    i18n("voice.off", "Озвучка выключена")
}
pub fn ref_voice_local() -> LocalizedText {
    i18n("voice.local", "Локальная")
}
pub fn ref_voice_local_title() -> LocalizedText {
    i18n("voice.local.title", "Локальный движок озвучки")
}
pub fn ref_voice_local_description() -> LocalizedText {
    i18n(
        "voice.local.description",
        "Выберите установленную модель и способ её загрузки.",
    )
}
pub fn ref_voice_local_model() -> LocalizedText {
    i18n("voice.local.model", "Локальная модель")
}
pub fn ref_voice_local_choose() -> LocalizedText {
    i18n("voice.local.choose", "Выберите модель")
}
pub fn ref_voice_local_auto() -> LocalizedText {
    i18n("voice.local.auto", "Автозагрузка модели")
}
pub fn ref_voice_local_lazy() -> LocalizedText {
    i18n("voice.local.lazy", "Инициализировать модель при запросе")
}
pub fn ref_voice_local_restart() -> LocalizedText {
    i18n("voice.local.restart", "Перезапустить озвучку")
}
pub fn ref_voice_local_engine() -> LocalizedText {
    i18n("voice.local.engine", "Настройки ИИ-движка")
}
pub fn ref_voice_local_status_title() -> LocalizedText {
    i18n("voice.local.status-title", "Состояние модели")
}
pub fn ref_voice_local_status_hint() -> LocalizedText {
    i18n(
        "voice.local.status-hint",
        "Готовность выбранной модели к синтезу.",
    )
}
pub fn ref_voice_local_ready() -> LocalizedText {
    i18n("voice.local.ready", "Модель готова")
}
pub fn ref_voice_local_not_ready() -> LocalizedText {
    i18n("voice.local.not-ready", "Требуется инициализация")
}
pub fn ref_voice_local_initialize() -> LocalizedText {
    i18n("voice.local.initialize", "Инициализировать")
}
pub fn ref_voice_local_model_hint() -> LocalizedText {
    i18n(
        "voice.local.model-hint",
        "Параметры синтеза и голоса — в настройках выбранной модели.",
    )
}
pub fn ref_voice_output_title() -> LocalizedText {
    i18n("voice.output.title", "Вывод и громкость")
}
pub fn ref_voice_output_volume() -> LocalizedText {
    i18n("voice.output.volume", "Громкость озвучки")
}
pub fn ref_voice_output_chat() -> LocalizedText {
    i18n("voice.output.chat", "Озвучивать в чате")
}
pub fn ref_voice_telegram_title() -> LocalizedText {
    i18n("voice.telegram.title", "Подключение Telegram")
}
pub fn ref_voice_telegram_description() -> LocalizedText {
    i18n(
        "voice.telegram.description",
        "Синтез через выбранного Telegram-бота.",
    )
}
pub fn ref_voice_telegram_auto() -> LocalizedText {
    i18n("voice.telegram.auto", "Автоподключение Telegram")
}
pub fn ref_voice_telegram_connect() -> LocalizedText {
    i18n("voice.telegram.connect", "Подключиться к Telegram")
}
pub fn ref_voice_telegram_status_title() -> LocalizedText {
    i18n("voice.telegram.status-title", "Состояние подключения")
}
pub fn ref_voice_telegram_disconnected() -> LocalizedText {
    i18n("voice.telegram.disconnected", "Telegram не подключён")
}
pub fn ref_voice_telegram_hint() -> LocalizedText {
    i18n(
        "voice.telegram.hint",
        "При первом подключении Telegram запросит код входа.",
    )
}
pub fn ref_voice_api_title() -> LocalizedText {
    i18n("voice.api.title", "Профиль API озвучки")
}
pub fn ref_voice_api_description() -> LocalizedText {
    i18n(
        "voice.api.description",
        "Подключение к провайдеру и голоса персонажей.",
    )
}
pub fn ref_voice_api_test_title() -> LocalizedText {
    i18n("voice.api.test-title", "Проверка голоса")
}
pub fn ref_voice_api_test_hint() -> LocalizedText {
    i18n(
        "voice.api.test-hint",
        "Прослушайте голос выбранного персонажа.",
    )
}
pub fn ref_settings_language_select_description() -> LocalizedText {
    i18n(
        "settings.language.select.description",
        "Выбор языка интерфейса приложения.",
    )
}
pub fn ref_settings_language_custom() -> LocalizedText {
    i18n("settings.language.custom", "Кастомные переводы")
}
pub fn ref_settings_language_custom_desc() -> LocalizedText {
    i18n(
        "settings.language.custom.desc",
        "Внешние JSON-локали подключаются из папки языков после перезапуска.",
    )
}
pub fn ref_settings_language_custom_help() -> LocalizedText {
    i18n(
        "settings.language.custom.help",
        "Для добавления языка поместите файл <код>.json в каталог локализации. Ключ _name задаёт название языка. Перезапустите приложение.",
    )
}
pub fn ref_settings_language_folder() -> LocalizedText {
    i18n("settings.language.folder", "Открыть папку с языками")
}
pub fn ref_settings_language_load_error() -> LocalizedText {
    i18n(
        "settings.language.folder.load-error",
        "Не удалось загрузить пользовательские переводы",
    )
}
pub fn ref_settings_language_folder_error() -> LocalizedText {
    i18n(
        "settings.language.folder.error",
        "Не удалось открыть папку с языками",
    )
}

pub fn ref_voice_active_model() -> LocalizedText {
    i18n("rune.voice.active-model", "Активна модель {model}")
}

pub fn ref_voice_api_sample() -> LocalizedText {
    i18n(
        "voice.api.sample",
        "Привет! Я Мита. Давай проверим, как звучит мой голос.",
    )
}

pub fn ref_voice_telegram_service() -> LocalizedText {
    i18n("voice.telegram.service", "Канал/Сервис")
}

pub fn ref_voice_telegram_wait() -> LocalizedText {
    i18n("voice.telegram.wait", "Макс. ожидание (сек)")
}

pub fn ref_voice_telegram_interval() -> LocalizedText {
    i18n("voice.telegram.interval", "Мин. интервал запросов (сек)")
}

pub fn ref_voice_telegram_api() -> LocalizedText {
    i18n("voice.telegram.api", "Настройки Telegram API")
}

pub fn ref_voice_telegram_api_id() -> LocalizedText {
    i18n("voice.telegram.api-id", "api_id из my.telegram.org")
}

pub fn ref_voice_telegram_hash() -> LocalizedText {
    i18n("voice.telegram.hash", "api_hash из my.telegram.org")
}

pub fn ref_voice_telegram_phone() -> LocalizedText {
    i18n("voice.telegram.phone", "Номер телефона")
}

pub fn ref_voice_api_profile() -> LocalizedText {
    i18n("voice.api.profile", "Профиль")
}

pub fn ref_voice_api_choose() -> LocalizedText {
    i18n("voice.api.choose", "Выберите профиль")
}

pub fn ref_voice_api_key() -> LocalizedText {
    i18n("voice.api.key", "API ключ")
}

pub fn ref_voice_api_key_hint() -> LocalizedText {
    i18n("voice.api.key-hint", "Ключ провайдера")
}

pub fn ref_voice_api_model() -> LocalizedText {
    i18n("voice.api.model", "Модель")
}

pub fn ref_voice_api_model_choose() -> LocalizedText {
    i18n("voice.api.model-choose", "Выберите модель")
}

pub fn ref_voice_api_usage() -> LocalizedText {
    i18n(
        "voice.api.usage",
        "Бесплатные и платные модели зависят от выбранного провайдера.",
    )
}

pub fn ref_voice_api_speed() -> LocalizedText {
    i18n("voice.api.speed", "Скорость")
}

pub fn ref_voice_api_all() -> LocalizedText {
    i18n("voice.api.all", "Все персонажи")
}

pub fn ref_voice_api_test_button() -> LocalizedText {
    i18n("voice.api.test-button", "Проверить и прослушать")
}

pub fn ref_voice_api_paid() -> LocalizedText {
    i18n(
        "voice.api.paid",
        "Проверка отправляет текст провайдеру. Платные модели расходуют баланс API.",
    )
}

pub fn ref_voice_api_default_voice() -> LocalizedText {
    i18n("voice.api.default-voice", "Общий голос")
}

pub fn ref_voice_api_characters() -> LocalizedText {
    i18n("voice.api.characters", "Голоса персонажей")
}

pub fn ref_voice_api_unknown() -> LocalizedText {
    i18n("voice.api.unknown", "Не выбран")
}

pub fn ref_voice_api_voice_catalog() -> LocalizedText {
    i18n(
        "voice.api.voice-catalog",
        "Где искать голос? Каталог провайдера",
    )
}

pub fn ref_voice_api_voice_id() -> LocalizedText {
    i18n("voice.api.voice-id", "Идентификатор голоса")
}

pub fn ref_voice_invalid_number() -> LocalizedText {
    i18n(
        "rune.voice.invalid-number",
        "Некорректное числовое значение",
    )
}

pub fn ref_voice_telegram_code() -> LocalizedText {
    i18n("rune.voice.telegram-code", "Код Telegram")
}

pub fn ref_voice_telegram_code_hint() -> LocalizedText {
    i18n("rune.voice.telegram-code-hint", "Код подтверждения")
}

pub fn ref_voice_telegram_confirm_code() -> LocalizedText {
    i18n("rune.voice.telegram-confirm-code", "Подтвердить код")
}

pub fn ref_voice_telegram_password() -> LocalizedText {
    i18n("rune.voice.telegram-password", "Пароль 2FA")
}

pub fn ref_voice_telegram_password_hint() -> LocalizedText {
    i18n(
        "rune.voice.telegram-password-hint",
        "Пароль двухфакторной защиты",
    )
}

pub fn ref_voice_telegram_confirm_password() -> LocalizedText {
    i18n("rune.voice.telegram-confirm-password", "Подтвердить пароль")
}

pub fn ref_voice_telegram_disconnect() -> LocalizedText {
    i18n("rune.voice.telegram-disconnect", "Отключиться")
}

pub fn ref_voice_api_profile_name() -> LocalizedText {
    i18n("rune.voice.api-profile-name", "Название профиля")
}

pub fn ref_voice_api_save() -> LocalizedText {
    i18n("rune.voice.api-save", "Сохранить профиль и ключ")
}

pub fn ref_voice_api_cancel() -> LocalizedText {
    i18n("rune.voice.api-cancel", "Отменить проверку")
}

pub fn ref_voice_show_secret() -> LocalizedText {
    i18n("rune.voice.show-secret", "Показать значение")
}

pub fn ref_voice_hide_secret() -> LocalizedText {
    i18n("rune.voice.hide-secret", "Скрыть значение")
}

pub fn ref_voice_profile_add() -> LocalizedText {
    i18n("rune.voice.profile-add", "Добавить профиль")
}

pub fn ref_voice_profile_delete() -> LocalizedText {
    i18n("rune.voice.profile-delete", "Удалить профиль")
}

pub fn ref_voice_tabs_prev() -> LocalizedText {
    i18n("rune.voice.tabs-prev", "Предыдущие персонажи")
}

pub fn ref_voice_tabs_next() -> LocalizedText {
    i18n("rune.voice.tabs-next", "Следующие персонажи")
}

pub fn ref_asr_invalid_number() -> LocalizedText {
    i18n(
        "rune.asr.invalid-number",
        "Некорректное значение параметра распознавания",
    )
}

pub fn ref_asr_radio() -> LocalizedText {
    i18n("rune.asr.radio", "Рация — включать кнопкой")
}

pub fn ref_asr_continuous() -> LocalizedText {
    i18n("rune.asr.continuous", "Слушать постоянно")
}

pub fn ref_asr_push_to_talk() -> LocalizedText {
    i18n("rune.asr.push-to-talk", "Нажать для разговора")
}

pub fn ref_asr_unavailable_model() -> LocalizedText {
    i18n("rune.asr.unavailable-model", "Выбранная модель недоступна")
}

pub fn ref_asr_refresh_models() -> LocalizedText {
    i18n("rune.asr.refresh-models", "Обновить модели распознавания")
}

pub fn ref_asr_refresh_devices() -> LocalizedText {
    i18n("rune.asr.refresh-devices", "Обновить устройства ввода")
}

pub fn ref_asr_device_choose() -> LocalizedText {
    i18n("asr.device.choose", "Выберите устройство ввода")
}

pub fn ref_asr_models_choose() -> LocalizedText {
    i18n("asr.models.choose", "Выберите модель распознавания")
}

pub fn ref_asr_ptt() -> LocalizedText {
    i18n("asr.ptt", "Удерживайте для записи")
}

pub fn ref_asr_status_unavailable() -> LocalizedText {
    i18n("asr.status.unavailable", "—")
}

pub fn ref_asr_active() -> LocalizedText {
    i18n("asr.active", "Распознавание речи")
}

pub fn ref_asr_recognition_enabled() -> LocalizedText {
    i18n("asr.recognition.enabled", "Распознавание включено")
}

pub fn ref_asr_recognition_disabled() -> LocalizedText {
    i18n("asr.recognition.disabled", "Распознавание выключено")
}

pub fn ref_asr_status() -> LocalizedText {
    i18n("asr.status", "Статус")
}

pub fn ref_asr_restart() -> LocalizedText {
    i18n("asr.restart", "Перезапустить")
}

pub fn ref_asr_recognizer() -> LocalizedText {
    i18n("asr.recognizer", "Модель распознавания")
}

pub fn ref_asr_models_empty() -> LocalizedText {
    i18n("asr.models.empty", "Нет установленных моделей")
}

pub fn ref_asr_catalog() -> LocalizedText {
    i18n("asr.catalog", "Каталог моделей")
}

pub fn ref_asr_input_device() -> LocalizedText {
    i18n("asr.input-device", "Устройство ввода")
}

pub fn ref_asr_device_empty() -> LocalizedText {
    i18n("asr.device.empty", "Нет доступных устройств")
}

pub fn ref_asr_audio_backend() -> LocalizedText {
    i18n("asr.audio-backend", "Аудиобэкенд")
}

pub fn ref_asr_behavior() -> LocalizedText {
    i18n("asr.behavior", "Поведение и отправка")
}

pub fn ref_asr_instant() -> LocalizedText {
    i18n("asr.instant", "Мгновенная отправка")
}

pub fn ref_asr_instant_note() -> LocalizedText {
    i18n("asr.instant.note", "Отправлять распознанный текст сразу.")
}

pub fn ref_asr_delay() -> LocalizedText {
    i18n("asr.delay", "Отправлять с паузой")
}

pub fn ref_asr_delay_note() -> LocalizedText {
    i18n(
        "asr.delay.note",
        "Новая речь или печать перезапускает отсчёт.",
    )
}

pub fn ref_asr_pause() -> LocalizedText {
    i18n("asr.pause", "Пауза до отправки")
}

pub fn ref_asr_pause_note() -> LocalizedText {
    i18n("asr.pause.note", "В секундах")
}

pub fn ref_asr_merge_chat() -> LocalizedText {
    i18n("asr.merge-chat", "Добавлять текст из чата")
}

pub fn ref_asr_merge_chat_note() -> LocalizedText {
    i18n(
        "asr.merge-chat.note",
        "Объединять речь с текстом в поле ввода.",
    )
}

pub fn ref_asr_pause_speaking() -> LocalizedText {
    i18n(
        "asr.pause-speaking",
        "Приостанавливать распознавание, пока Мита говорит",
    )
}

pub fn ref_asr_pause_speaking_note() -> LocalizedText {
    i18n(
        "asr.pause-speaking.note",
        "Не распознавать речь во время ответа Миты.",
    )
}

pub fn ref_asr_input_mode() -> LocalizedText {
    i18n("asr.input-mode", "Режим ввода")
}

pub fn ref_asr_input_mode_note() -> LocalizedText {
    i18n(
        "asr.input-mode.note",
        "Способ активации распознавания речи.",
    )
}

pub fn asr_search_generic() -> LocalizedText {
    i18n("rune.search.generic", "Поиск…")
}

pub fn asr_search_devices() -> LocalizedText {
    i18n("rune.search.devices", "Поиск устройств…")
}

pub fn asr_search_languages() -> LocalizedText {
    i18n("rune.search.languages", "Поиск языков…")
}

pub fn asr_recognition_mode() -> LocalizedText {
    i18n("rune.asr.recognition-mode", "Режим распознавания")
}

pub fn asr_recognition_batch() -> LocalizedText {
    i18n("rune.asr.recognition-batch", "Обычный")
}

pub fn asr_recognition_streaming() -> LocalizedText {
    i18n("rune.asr.recognition-streaming", "Потоковый")
}

pub fn asr_confirm_streamed_text() -> LocalizedText {
    i18n(
        "rune.asr.confirm-streamed-text",
        "Подтверждать распознанный текст",
    )
}
pub fn asr_confirm_streamed_text_note() -> LocalizedText {
    i18n(
        "rune.asr.confirm-streamed-text-note",
        "В потоковом режиме подтверждённый текст добавляется в поле сообщения.",
    )
}

pub fn asr_recognition_streaming_note() -> LocalizedText {
    i18n(
        "rune.asr.recognition-streaming-note",
        "Потоковый режим показывает текст до завершения фразы.",
    )
}

pub fn asr_recognition_unsupported() -> LocalizedText {
    i18n(
        "rune.asr.recognition-unsupported",
        "Модель не поддерживает потоковое распознавание.",
    )
}

pub fn asr_recognition_unknown() -> LocalizedText {
    i18n(
        "rune.asr.recognition-unknown",
        "Включите модель, чтобы проверить поддержку потокового режима.",
    )
}

pub fn ref_asr_parameters() -> LocalizedText {
    i18n("asr.parameters", "Параметры распознавания")
}

pub fn ref_asr_language() -> LocalizedText {
    i18n("asr.language", "Язык распознавания")
}

pub fn ref_asr_language_choose() -> LocalizedText {
    i18n("asr.language.choose", "Выберите модель распознавания")
}

pub fn ref_asr_language_note() -> LocalizedText {
    i18n(
        "asr.language.note",
        "Язык сохраняется отдельно для каждой модели.",
    )
}

pub fn ref_asr_sample_rate() -> LocalizedText {
    i18n("asr.sample-rate", "Частота дискретизации")
}

pub fn ref_asr_sample_rate_note() -> LocalizedText {
    i18n("asr.sample-rate.note", "Фиксированная частота: 16000 Гц.")
}

pub fn ref_asr_chunk() -> LocalizedText {
    i18n("asr.chunk", "Размер чанка")
}

pub fn ref_asr_chunk_note() -> LocalizedText {
    i18n("asr.chunk.note", "Размер аудиоблока в сэмплах.")
}

pub fn ref_asr_threshold() -> LocalizedText {
    i18n("asr.threshold", "Порог голосовой активности")
}

pub fn ref_asr_threshold_note() -> LocalizedText {
    i18n("asr.threshold.note", "Порог голосовой активности.")
}

pub fn ref_asr_silence() -> LocalizedText {
    i18n("asr.silence", "Тишина (сек)")
}

pub fn ref_asr_silence_note() -> LocalizedText {
    i18n(
        "asr.silence.note",
        "Пауза для окончания фразы. Менее 0,4 с может обрезать речь.",
    )
}

pub fn ref_asr_pre_buffer() -> LocalizedText {
    i18n("asr.pre-buffer", "Предбуфер (сек)")
}

pub fn ref_asr_pre_buffer_note() -> LocalizedText {
    i18n("asr.pre-buffer.note", "Аудио до начала речи.")
}

pub fn ref_asr_max_speech() -> LocalizedText {
    i18n("asr.max-speech", "Макс. речь (сек)")
}

pub fn ref_asr_max_speech_note() -> LocalizedText {
    i18n(
        "asr.max-speech.note",
        "Максимальная длительность одной фразы.",
    )
}

pub fn ref_asr_min_speech() -> LocalizedText {
    i18n("asr.min-speech", "Мин. речь (сек)")
}

pub fn ref_asr_min_speech_note() -> LocalizedText {
    i18n(
        "asr.min-speech.note",
        "Отсеивать щелчки и короткие звуки. 0 — отключить.",
    )
}

pub fn ref_asr_apply() -> LocalizedText {
    i18n("asr.apply", "Применить")
}

pub fn ref_asr_reset() -> LocalizedText {
    i18n("asr.reset", "Сбросить")
}

pub fn ref_asr_microphone_level() -> LocalizedText {
    i18n("asr.microphone-level", "Уровень микрофона")
}

pub fn ref_asr_monitor_note() -> LocalizedText {
    i18n(
        "asr.monitor.note",
        "Во время теста вы слышите себя. Распознавание временно приостановлено.",
    )
}

pub fn ref_asr_monitor_stop() -> LocalizedText {
    i18n("asr.monitor.stop", "Остановить тест")
}

pub fn ref_asr_monitor_start() -> LocalizedText {
    i18n("asr.monitor.start", "Проверить микрофон")
}

pub fn ref_asr_monitor_no_device() -> LocalizedText {
    i18n(
        "asr.monitor.no-device",
        "Устройство для проверки не выбрано",
    )
}

pub fn ref_asr_session_stopped() -> LocalizedText {
    i18n("rune.asr.session-stopped", "Микрофон остановлен")
}

pub fn ref_asr_session_starting() -> LocalizedText {
    i18n("rune.asr.session-starting", "Запуск микрофона")
}

pub fn ref_asr_session_listening() -> LocalizedText {
    i18n("rune.asr.session-listening", "Микрофон слушает")
}

pub fn ref_asr_session_stopping() -> LocalizedText {
    i18n("rune.asr.session-stopping", "Остановка микрофона")
}

pub fn ref_asr_capture_recovering() -> LocalizedText {
    i18n(
        "rune.asr.capture-recovering",
        "Распознавание восстанавливается. Микрофон не отключён.",
    )
}
pub fn ref_asr_capture_rearm() -> LocalizedText {
    i18n(
        "rune.asr.capture-rearm",
        "Распознавание недоступно. Переинициализируйте ASR перед новой записью.",
    )
}
pub fn ref_asr_worker_timeout() -> LocalizedText {
    i18n(
        "rune.asr.worker-timeout",
        "Воркер распознавания речи не ответил вовремя",
    )
}
pub fn ref_asr_worker_failed() -> LocalizedText {
    i18n(
        "rune.asr.worker-failed",
        "Ошибка воркера распознавания речи",
    )
}
pub fn ref_asr_diagnostic_log() -> LocalizedText {
    i18n(
        "rune.asr.diagnostic-log",
        "Подробности в журнале приложения (UserData/logs по умолчанию).",
    )
}

pub fn ref_asr_session_failed() -> LocalizedText {
    i18n("rune.asr.session-failed", "Ошибка микрофона")
}

pub fn api_search() -> LocalizedText {
    i18n("settings.presets.search", "Поиск пресетов...")
}
pub fn api_add() -> LocalizedText {
    i18n("settings.preset.add", "+ Добавить пресет")
}
pub fn api_empty() -> LocalizedText {
    i18n("settings.preset.empty", "Нет сохранённых пресетов")
}
pub fn api_empty_hint() -> LocalizedText {
    i18n(
        "settings.preset.empty-hint",
        "Создайте пресет для подключения модели",
    )
}
pub fn api_active() -> LocalizedText {
    i18n("settings.preset.active-short", "Активен")
}
pub fn api_provider_missing() -> LocalizedText {
    i18n("settings.preset.provider-missing", "Провайдер не выбран")
}
pub fn api_check() -> LocalizedText {
    i18n("settings.preset.check", "Проверить")
}
pub fn api_connection() -> LocalizedText {
    i18n("settings.preset.connection", "Подключение")
}
pub fn api_generation() -> LocalizedText {
    i18n("settings.preset.generation", "Параметры генерации")
}
pub fn api_name() -> LocalizedText {
    i18n("settings.api-preset.name", "Название пресета")
}
pub fn api_template() -> LocalizedText {
    i18n("settings.preset.template", "Шаблон / провайдер")
}
pub fn api_documentation() -> LocalizedText {
    i18n("settings.preset.documentation", "Документация")
}
pub fn api_url() -> LocalizedText {
    i18n("settings.preset.url", "Ссылка API")
}
pub fn api_model() -> LocalizedText {
    i18n("settings.api-preset.model", "Модель")
}
pub fn api_key() -> LocalizedText {
    i18n("settings.api-preset.key-label", "API ключ")
}
pub fn api_reserve_keys() -> LocalizedText {
    i18n("settings.preset.reserve-keys", "Резервные ключи")
}
pub fn api_reserve_keys_disabled() -> LocalizedText {
    i18n(
        "settings.preset.reserve-keys-disabled",
        "Резервные ключи пока не поддерживаются текущим API-ядром.",
    )
}
pub fn api_fallbacks() -> LocalizedText {
    i18n("settings.preset.reserve-providers", "Резервные провайдеры")
}
pub fn api_fallbacks_disabled() -> LocalizedText {
    i18n(
        "settings.preset.reserve-providers-disabled",
        "Цепочки провайдеров пока не поддерживаются текущим API-ядром.",
    )
}
pub fn api_deletion_default() -> LocalizedText {
    i18n("settings.preset.deletion-default", "Выбран по умолчанию")
}
pub fn api_deletion_reply() -> LocalizedText {
    i18n("settings.preset.deletion-reply", "Ответ")
}
pub fn api_deletion_reaction() -> LocalizedText {
    i18n("settings.preset.deletion-reaction", "Реакция")
}
pub fn api_deletion_initiative() -> LocalizedText {
    i18n("settings.preset.deletion-initiative", "Инициатива")
}
pub fn api_deletion_direct() -> LocalizedText {
    i18n("settings.preset.deletion-direct", "напрямую")
}
pub fn api_deletion_inherited() -> LocalizedText {
    i18n("settings.preset.deletion-inherited", "по умолчанию")
}
pub fn api_deletion_fallbacks() -> LocalizedText {
    i18n(
        "settings.preset.deletion-fallbacks",
        "Удалится из резервных маршрутов",
    )
}
pub fn api_deletion_move() -> LocalizedText {
    i18n(
        "settings.preset.deletion-move",
        "Назначения перейдут на пресет",
    )
}
pub fn api_deletion_clear() -> LocalizedText {
    i18n(
        "settings.preset.deletion-clear",
        "Нет настроенной замены. Назначения будут сброшены.",
    )
}
pub fn api_deletion_consent() -> LocalizedText {
    i18n(
        "settings.preset.deletion-consent",
        "Я понимаю последствия удаления пресета",
    )
}
pub fn api_deletion_last() -> LocalizedText {
    i18n(
        "settings.preset.deletion-last",
        "Чтобы продолжить общение, потребуется настроить новый пресет.",
    )
}
pub fn api_delete_confirm() -> LocalizedText {
    i18n(
        "settings.preset.delete-confirm",
        "Удалить выбранный пресет? Это действие нельзя отменить.",
    )
}
pub fn api_format() -> LocalizedText {
    i18n("settings.preset.format", "Формат параметров: ")
}
pub fn api_import() -> LocalizedText {
    i18n("settings.preset.import", "Импорт JSON")
}
pub fn api_export() -> LocalizedText {
    i18n("settings.preset.export", "Экспорт JSON")
}
pub fn api_customize() -> LocalizedText {
    i18n("settings.preset.customize", "Настроить параметры")
}
pub fn api_params_note() -> LocalizedText {
    i18n(
        "settings.preset.params-presenter",
        "Параметры принадлежат этому пресету. Поддерживаемые поля передаются ядром; остальные недоступны.",
    )
}
pub fn api_choose() -> LocalizedText {
    i18n("settings.preset.choose", "Выберите пресет слева")
}
pub fn api_choose_hint() -> LocalizedText {
    i18n(
        "settings.preset.choose-hint",
        "Или нажмите «Добавить пресет», чтобы создать новый",
    )
}
pub fn api_url_placeholder() -> LocalizedText {
    i18n("settings.preset.url-placeholder", "Адрес API")
}
pub fn api_model_placeholder() -> LocalizedText {
    i18n("settings.preset.model-placeholder", "Название модели")
}
pub fn api_key_placeholder() -> LocalizedText {
    i18n("settings.preset.key-placeholder", "Введите API ключ")
}
pub fn api_models_link() -> LocalizedText {
    i18n("settings.preset.models-link", "Список моделей")
}
pub fn api_key_link() -> LocalizedText {
    i18n("settings.preset.key-link", "Получить ключ")
}
pub fn api_not_configured() -> LocalizedText {
    i18n("settings.preset.not-configured", "Не настроен")
}
pub fn api_unsaved() -> LocalizedText {
    i18n(
        "settings.preset.unsaved",
        "Есть несохранённые изменения. Сохранить перед переходом?",
    )
}
pub fn api_save_switch() -> LocalizedText {
    i18n("settings.preset.save-and-switch", "Сохранить и перейти")
}
pub fn api_discard_switch() -> LocalizedText {
    i18n("settings.preset.discard-and-switch", "Не сохранять")
}
pub fn api_no_template() -> LocalizedText {
    i18n("settings.preset.no-template", "Без шаблона")
}
pub fn api_toggle_key() -> LocalizedText {
    i18n("settings.preset.toggle-key", "Показать/скрыть ключ")
}
pub fn api_vision_direct() -> LocalizedText {
    i18n("rune.api.vision.direct", "Вернуть кадры основной модели")
}
pub fn api_vision_assign() -> LocalizedText {
    i18n(
        "rune.api.vision.assign",
        "Отправлять кадры сюда для описания",
    )
}
pub fn api_use() -> LocalizedText {
    i18n("settings.preset.use", "Сделать активным")
}
pub fn api_save() -> LocalizedText {
    i18n("settings.save", "Сохранить")
}
pub fn api_delete() -> LocalizedText {
    i18n("settings.delete", "Удалить")
}
pub fn api_cancel() -> LocalizedText {
    i18n("sandbox.cancel", "Отменить")
}
pub fn api_new() -> LocalizedText {
    i18n("settings.preset.new", "Создать пресет")
}
pub fn api_move_up() -> LocalizedText {
    i18n("rune.api.move-up", "Переместить выше")
}
pub fn api_move_down() -> LocalizedText {
    i18n("rune.api.move-down", "Переместить ниже")
}
pub fn api_actions() -> LocalizedText {
    i18n("rune.api.actions", "Действия с пресетом")
}
pub fn api_invalid() -> LocalizedText {
    i18n(
        "rune.api.invalid",
        "Проверьте название, адрес API, модель и числовые параметры.",
    )
}
pub fn api_check_unavailable() -> LocalizedText {
    i18n(
        "rune.api.check-unavailable",
        "Проверка подключения и получение списка моделей сейчас недоступны.",
    )
}
pub fn api_advanced() -> LocalizedText {
    i18n("rune.api.advanced", "Расширенные настройки подключения")
}
pub fn api_advanced_note() -> LocalizedText {
    i18n(
        "rune.api.advanced-note",
        "Формат API и обработка сообщений перед отправкой.",
    )
}
pub fn api_pipeline_unavailable() -> LocalizedText {
    i18n(
        "rune.api.pipeline-unavailable",
        "Сейчас нельзя изменить обработку сообщений. Сохранённые настройки продолжат действовать.",
    )
}
pub fn api_request_format() -> LocalizedText {
    i18n("rune.api.request-format", "Формат запроса")
}
pub fn api_pipeline() -> LocalizedText {
    i18n("rune.api.pipeline", "Обработка сообщений")
}
pub fn api_unavailable() -> LocalizedText {
    i18n("rune.api.unavailable", "Сейчас недоступно.")
}
pub fn api_routing() -> LocalizedText {
    i18n("rune.api.routing", "Маршрутизация OpenRouter")
}
pub fn api_no_matches() -> LocalizedText {
    i18n("rune.api.no-matches", "Нет подходящих пресетов")
}
pub fn api_send_parameter() -> LocalizedText {
    i18n("rune.api.send-parameter", "Отправлять параметр")
}
pub fn api_saving() -> LocalizedText {
    i18n("rune.api.saving", "Сохранение…")
}
pub fn api_cancel_edit() -> LocalizedText {
    i18n("rune.api.cancel-edit", "Отменить")
}
pub fn api_request_url() -> LocalizedText {
    i18n("rune.api.request-url", "Шаблон запроса")
}
pub fn api_subscription() -> LocalizedText {
    i18n("rune.api.subscription", "Подписка")
}
pub fn api_unsupported() -> LocalizedText {
    i18n("rune.api.unsupported", "Не поддерживается ядром")
}
pub fn api_test_url() -> LocalizedText {
    i18n("rune.api.test-url", "URL проверки (необязательно)")
}
pub fn api_load_models() -> LocalizedText {
    i18n("rune.api.load-models", "Получить модели")
}
pub fn api_reserve_note() -> LocalizedText {
    i18n(
        "rune.api.reserve-note",
        "Используются при недоступности основного ключа",
    )
}
pub fn api_reserve_provider_note() -> LocalizedText {
    i18n(
        "rune.api.reserve-provider-note",
        "Используются при недоступности основного провайдера",
    )
}
pub fn api_credential_unavailable() -> LocalizedText {
    i18n(
        "rune.api.credential-unavailable",
        "Ключ недоступен. Ссылка сохранится, пока вы не введёте новый ключ.",
    )
}
pub fn api_conflict() -> LocalizedText {
    i18n(
        "rune.api.conflict",
        "Пресет изменился. Отмените свои правки, чтобы загрузить актуальную версию.",
    )
}

pub fn api_check_cancel() -> LocalizedText {
    i18n("rune.api.check-cancel", "Отменить проверку")
}

pub fn api_checking() -> LocalizedText {
    i18n("rune.api.checking", "Проверка…")
}

pub fn api_check_failed() -> LocalizedText {
    i18n("rune.api.check-failed", "Ошибка подключения")
}

pub fn api_check_success() -> LocalizedText {
    i18n("rune.api.check-success", "Подключение успешно")
}

pub fn api_include_paid() -> LocalizedText {
    i18n("rune.api.include-paid", "Включать платные")
}

pub fn api_context_length() -> LocalizedText {
    i18n("rune.api.context-length", "Контекст")
}

pub fn api_model_use() -> LocalizedText {
    i18n("rune.api.model-use", "Выбрать")
}

pub fn api_models_copy() -> LocalizedText {
    i18n("rune.api.models-copy", "Копировать видимое")
}

pub fn unity_retry() -> LocalizedText {
    i18n("rune.game.retry", "Повторить ответ")
}
pub fn unity_retry_unavailable() -> LocalizedText {
    i18n(
        "rune.game.retry-unavailable",
        "Не удалось повторить ответ. Проверьте подключение игры и текущий диалог.",
    )
}

pub fn api_close() -> LocalizedText {
    i18n("rune.api.close", "Закрыть")
}

pub fn api_models_loaded() -> LocalizedText {
    i18n("rune.api.models-loaded", "Загруженные модели")
}

pub fn pipeline_steps() -> LocalizedText {
    i18n(
        "rune.api.pipeline-steps",
        "Шаги выполняются сверху вниз перед отправкой сообщений.",
    )
}
pub fn pipeline_add() -> LocalizedText {
    i18n("rune.api.pipeline-add", "Добавить шаг")
}
pub fn pipeline_help() -> LocalizedText {
    i18n("rune.api.pipeline-help", "Пояснение выбранного шага")
}
pub fn pipeline_order() -> LocalizedText {
    i18n("rune.api.pipeline-order", "Порядок обработки")
}
pub fn pipeline_remove() -> LocalizedText {
    i18n("rune.api.pipeline-remove", "Удалить шаг")
}
pub fn pipeline_empty() -> LocalizedText {
    i18n(
        "rune.api.pipeline-empty",
        "Дополнительная обработка отключена. Сообщения отправляются без преобразований.",
    )
}
pub fn pipeline_reset() -> LocalizedText {
    i18n("rune.api.pipeline-reset", "По умолчанию")
}
pub fn pipeline_apply() -> LocalizedText {
    i18n("rune.api.pipeline-apply", "Применить")
}
pub fn pipeline_cancel() -> LocalizedText {
    i18n("rune.api.pipeline-cancel", "Отмена")
}
pub fn pipeline_summary() -> LocalizedText {
    i18n("rune.api.pipeline-summary", "Шагов обработки")
}
pub fn transform_title(kind: neuromita::generation::MessageTransformKind) -> LocalizedText {
    use neuromita::generation::MessageTransformKind::*;
    match kind {
        NormalizeSystemMessages => i18n(
            "rune.api.transform.normalize-system-messages.title",
            "Одна системная инструкция, контекст на своих местах",
        ),
        MergeSystemMessages => i18n(
            "rune.api.transform.merge-system-messages.title",
            "Объединить системные сообщения",
        ),
        EnsureLastMessageUser => i18n(
            "rune.api.transform.ensure-last-message-user.title",
            "Завершить диалог сообщением пользователя",
        ),
        SystemToUserPrefix => i18n(
            "rune.api.transform.system-to-user-prefix.title",
            "Перенести системный контекст",
        ),
        EnsureAlternatingRoles => i18n(
            "rune.api.transform.ensure-alternating-roles.title",
            "Чередовать роли в диалоге",
        ),
        SystemMessagesToUser => i18n(
            "rune.api.transform.system-messages-to-user.title",
            "system_messages_to_user",
        ),
        TrailingSystemToUserPrefix => i18n(
            "rune.api.transform.trailing-system-to-user-prefix.title",
            "trailing_system_to_user_prefix",
        ),
    }
}
pub fn transform_description(kind: neuromita::generation::MessageTransformKind) -> LocalizedText {
    use neuromita::generation::MessageTransformKind::*;
    match kind {
        NormalizeSystemMessages => i18n(
            "rune.api.transform.normalize-system-messages.description",
            "Объединяет начальные системные инструкции. Последующие системные блоки становятся сообщениями пользователя с меткой [SYSTEM INFO], сохраняя своё место в диалоге.",
        ),
        MergeSystemMessages => i18n(
            "rune.api.transform.merge-system-messages.description",
            "Объединяет последовательные системные сообщения в начале диалога.",
        ),
        EnsureLastMessageUser => i18n(
            "rune.api.transform.ensure-last-message-user.description",
            "Добавляет сообщение «.», если последнее сообщение принадлежит ассистенту.",
        ),
        SystemToUserPrefix => i18n(
            "rune.api.transform.system-to-user-prefix.description",
            "Добавляет системные сообщения в начало первого сообщения пользователя.",
        ),
        EnsureAlternatingRoles => i18n(
            "rune.api.transform.ensure-alternating-roles.description",
            "Объединяет соседние сообщения одной роли: пользователь и ассистент чередуются.",
        ),
        SystemMessagesToUser => i18n(
            "rune.api.transform.system-messages-to-user.description",
            "system_messages_to_user",
        ),
        TrailingSystemToUserPrefix => i18n(
            "rune.api.transform.trailing-system-to-user-prefix.description",
            "trailing_system_to_user_prefix",
        ),
    }
}
pub fn transform_help(kind: neuromita::generation::MessageTransformKind) -> LocalizedText {
    use neuromita::generation::MessageTransformKind::*;
    match kind {
        NormalizeSystemMessages => i18n(
            "rune.api.transform.normalize-system-messages.help",
            "Одна системная инструкция, контекст на своих местах\n\nЧто меняется: начальные служебные инструкции для Миты объединяются в одно системное сообщение. Служебные блоки после начала переписки — например, текущее время и состояние игры — становятся сообщениями пользователя с меткой [SYSTEM INFO] и остаются рядом с той репликой, к которой относятся.\n\nКогда включать: если локальная модель или сервер принимает только одно системное сообщение в начале и выдаёт ошибку «System message must be at the beginning». Подходит и для диалога с историей.\n\nПример: инструкции 1 + инструкции 2 → одна инструкция; после старого ответа «сейчас 18:00» → служебное сообщение пользователя на том же месте, перед новым вопросом. Порядок реплик и изображения сохраняются. Соседние сообщения пользователя этот шаг не объединяет.",
        ),
        MergeSystemMessages => i18n(
            "rune.api.transform.merge-system-messages.help",
            "Объединить системные сообщения\n\nЧто меняется: несколько системных сообщений подряд в самом начале запроса объединяются в одно. Это служебные инструкции для модели: персонаж, правила поведения и формат ответа.\n\nКогда включать: если сервер требует одну начальную инструкцию вместо нескольких отдельных блоков.\n\nПример: «ты Мита» + «отвечай в заданном формате» → одно системное сообщение с обоими текстами.\n\nСистемные блоки после начала переписки остаются на своих местах и сохраняют системную роль. Если сервер запрещает такие блоки, выберите «Одна системная инструкция, контекст на своих местах».",
        ),
        EnsureLastMessageUser => i18n(
            "rune.api.transform.ensure-last-message-user.help",
            "Завершить диалог сообщением пользователя\n\nЧто меняется: если запрос заканчивается ответом модели, в конец добавляется короткое сообщение пользователя «.». Если последнее сообщение уже от пользователя или имеет другую роль, ничего не добавляется.\n\nКогда включать: если сервер отказывается продолжать диалог, который заканчивается ответом модели.\n\nПример: вопрос игрока → ответ Миты становится: вопрос игрока → ответ Миты → сообщение пользователя «.».\n\nЭто техническая реплика, а не реальное сообщение игрока. При заданном параметре шага вместо точки используется указанный текст.",
        ),
        SystemToUserPrefix => i18n(
            "rune.api.transform.system-to-user-prefix.help",
            "Перенести системный контекст\n\nЧто меняется: все системные сообщения, включая блоки после истории, собираются и добавляются в начало первого сообщения пользователя с меткой [SYSTEM CONTEXT]. Отдельных системных сообщений не остаётся.\n\nКогда включать: если провайдер не принимает системную роль и инструкции приходится передавать внутри обычного сообщения пользователя.\n\nПример: «ты Мита» + вопрос игрока «привет» → одно сообщение пользователя с инструкцией и приветствием.\n\nВ диалоге с историей даже текущее время и состояние игры переместятся к первой старой реплике. Чтобы сохранить положение текущего контекста, выберите «Одна системная инструкция, контекст на своих местах».",
        ),
        EnsureAlternatingRoles => i18n(
            "rune.api.transform.ensure-alternating-roles.help",
            "Чередовать роли в диалоге\n\nЧто меняется: соседние сообщения одной роли объединяются в одно, сохраняя порядок их содержимого. Несколько реплик пользователя подряд становятся одной; несколько ответов модели подряд — тоже одной.\n\nКогда включать: если сервер требует чередования сообщений пользователя и модели. Также полезно после шага, который превращает служебные блоки в сообщения пользователя.\n\nПример: пользователь «время 18:00» → пользователь «привет» → ответ Миты становится: одно сообщение пользователя с обоими текстами → ответ Миты. Изображения сохраняются.\n\nСистемная роль не заменяется пользовательской. Если нужны оба преобразования, сначала добавьте перенос системных блоков, а затем этот шаг.",
        ),
        SystemMessagesToUser => i18n(
            "rune.api.transform.system-messages-to-user.help",
            "system_messages_to_user",
        ),
        TrailingSystemToUserPrefix => i18n(
            "rune.api.transform.trailing-system-to-user-prefix.help",
            "trailing_system_to_user_prefix",
        ),
    }
}

pub fn api_reserve_hint() -> LocalizedText {
    i18n(
        "rune.api.reserve-hint",
        "Используются по очереди, если основной ключ упёрся в лимит или ошибку. По одному ключу в строке.",
    )
}
pub fn api_distribute() -> LocalizedText {
    i18n("rune.api.distribute", "Всегда распределять")
}
pub fn api_reserve_add() -> LocalizedText {
    i18n("rune.api.reserve-add", "Добавить ключ")
}
pub fn api_reserve_remove() -> LocalizedText {
    i18n("rune.api.reserve-remove", "Удалить ключ")
}
pub fn api_reserve_show_all() -> LocalizedText {
    i18n("rune.api.reserve-show-all", "Показать/скрыть все ключи")
}
pub fn api_reserve_missing() -> LocalizedText {
    i18n("rune.api.reserve-missing", "Ключ недоступен")
}
pub fn api_reserve_count() -> LocalizedText {
    i18n("rune.api.reserve-count", "ключей")
}
pub fn api_fallback_hint() -> LocalizedText {
    i18n(
        "rune.api.fallback-hint",
        "Если основной провайдер недоступен, запросы пойдут по этой цепочке сверху вниз. Каждый резерв использует настройки своего пресета.",
    )
}
pub fn api_fallback_preset() -> LocalizedText {
    i18n("rune.api.fallback-preset", "Пресет")
}
pub fn api_fallback_remove() -> LocalizedText {
    i18n("rune.api.fallback-remove", "Удалить резерв")
}
pub fn api_fallback_add() -> LocalizedText {
    i18n("rune.api.fallback-add", "Добавить резерв")
}

pub fn routing_note() -> LocalizedText {
    i18n(
        "rune.api.routing-note",
        "Управляет выбором upstream-провайдеров только для OpenRouter.",
    )
}
pub fn routing_enabled() -> LocalizedText {
    i18n("rune.api.routing-enabled", "Включить provider routing")
}
pub fn routing_tail_system() -> LocalizedText {
    i18n("rune.api.routing-tail-system", "Хвостовой system → user")
}
pub fn routing_order() -> LocalizedText {
    i18n("rune.api.routing-order", "Приоритет провайдеров")
}
pub fn routing_only() -> LocalizedText {
    i18n("rune.api.routing-only", "Только эти провайдеры")
}
pub fn routing_ignore() -> LocalizedText {
    i18n("rune.api.routing-ignore", "Игнорировать провайдеров")
}
pub fn routing_quantizations() -> LocalizedText {
    i18n("rune.api.routing-quantizations", "Квантизации")
}
pub fn routing_sort() -> LocalizedText {
    i18n("rune.api.routing-sort", "Сортировка")
}
pub fn routing_default() -> LocalizedText {
    i18n("rune.api.routing-default", "По умолчанию")
}
pub fn routing_price() -> LocalizedText {
    i18n("rune.api.routing-price", "Цена")
}
pub fn routing_latency() -> LocalizedText {
    i18n("rune.api.routing-latency", "Латентность")
}
pub fn routing_throughput() -> LocalizedText {
    i18n("rune.api.routing-throughput", "Пропускная способность")
}
pub fn routing_data_collection() -> LocalizedText {
    i18n("rune.api.routing-data-collection", "Сбор данных")
}
pub fn routing_allow() -> LocalizedText {
    i18n("rune.api.routing-allow", "Разрешить")
}
pub fn routing_deny() -> LocalizedText {
    i18n("rune.api.routing-deny", "Запретить")
}
pub fn routing_fallbacks() -> LocalizedText {
    i18n(
        "rune.api.routing-fallbacks",
        "Разрешить резервные провайдеры",
    )
}
pub fn routing_require_parameters() -> LocalizedText {
    i18n("rune.api.routing-require-parameters", "Требовать параметры")
}
pub fn routing_zdr() -> LocalizedText {
    i18n("rune.api.routing-zdr", "Только ZDR")
}

pub fn models_id() -> LocalizedText {
    i18n("rune.api.models-id", "Model")
}
pub fn models_type() -> LocalizedText {
    i18n("rune.api.models-type", "Тип")
}
pub fn models_input() -> LocalizedText {
    i18n("rune.api.models-input", "Input")
}
pub fn models_output() -> LocalizedText {
    i18n("rune.api.models-output", "Output")
}
pub fn models_cache_read() -> LocalizedText {
    i18n("rune.api.models-cache-read", "Cache read")
}
pub fn models_cache_write() -> LocalizedText {
    i18n("rune.api.models-cache-write", "Cache write")
}
pub fn models_latency() -> LocalizedText {
    i18n("rune.api.models-latency", "Latency")
}
pub fn models_speed() -> LocalizedText {
    i18n("rune.api.models-speed", "Tok/s")
}
pub fn models_free() -> LocalizedText {
    i18n("rune.api.models-free", "Free")
}
pub fn models_paid() -> LocalizedText {
    i18n("rune.api.models-paid", "Paid")
}
pub fn models_showing() -> LocalizedText {
    i18n("rune.api.models-showing", "Показано {shown} из {total}")
}
pub fn models_preview() -> LocalizedText {
    i18n(
        "rune.api.models-preview",
        "Предпросмотр: демонстрационные данные",
    )
}
pub fn models_search() -> LocalizedText {
    i18n("rune.api.models-search", "Поиск...")
}

pub fn characters_prompt_missing() -> LocalizedText {
    i18n(
        "rune.characters.prompt-missing",
        "Сохранённый набор отсутствует в каталоге.",
    )
}

pub fn characters_history_open() -> LocalizedText {
    i18n("rune.characters.history-open", "Открыть историю")
}

pub fn characters_history_note() -> LocalizedText {
    i18n(
        "rune.characters.history-note",
        "Просмотр истории выбранного персонажа",
    )
}

pub fn characters_history_pending() -> LocalizedText {
    i18n(
        "rune.characters.history-pending",
        "Импорт истории Timeline пока недоступен. Экспорт текста не является архивом для восстановления.",
    )
}

pub fn characters_history_loading() -> LocalizedText {
    i18n("rune.characters.history-loading", "Загрузка истории…")
}

pub fn characters_history_empty() -> LocalizedText {
    i18n("rune.characters.history-empty", "История пока пуста.")
}

pub fn characters_history_user() -> LocalizedText {
    i18n("rune.characters.history-user", "Пользователь")
}

pub fn characters_history_assistant() -> LocalizedText {
    i18n("rune.characters.history-assistant", "Персонаж")
}

pub fn characters_history_system() -> LocalizedText {
    i18n("rune.characters.history-system", "Система")
}

pub fn characters_history_older() -> LocalizedText {
    i18n("rune.characters.history-older", "Раньше")
}

pub fn characters_history_newer() -> LocalizedText {
    i18n("rune.characters.history-newer", "Позже")
}

pub fn characters_conflict() -> LocalizedText {
    i18n(
        "rune.characters.conflict",
        "Профиль изменился. Отмените свои правки, чтобы загрузить актуальную версию.",
    )
}

pub fn characters_unsaved() -> LocalizedText {
    i18n("rune.characters.unsaved", "Есть несохранённые изменения")
}

pub fn memory_export() -> LocalizedText {
    i18n("rune.memory.export", "Выгрузить память")
}

pub fn memory_import() -> LocalizedText {
    i18n("rune.memory.import", "Загрузить память")
}

pub fn memory_note() -> LocalizedText {
    i18n(
        "rune.memory.note",
        "Просмотр и редактирование сохранённых воспоминаний персонажа.",
    )
}

pub fn memory_select() -> LocalizedText {
    i18n(
        "rune.memory.select",
        "Выберите воспоминание или добавьте новое.",
    )
}

pub fn memory_no_recall() -> LocalizedText {
    i18n("rune.memory.no-recall", "Воспоминание не найдено.")
}

pub fn memory_pending() -> LocalizedText {
    i18n("rune.memory.pending", "Выполняется операция…")
}

pub fn memory_exported() -> LocalizedText {
    i18n("rune.memory.exported", "Архив памяти сохранён.")
}

pub fn memory_import_preview() -> LocalizedText {
    i18n(
        "rune.memory.import-preview",
        "Предварительный просмотр импорта",
    )
}

pub fn memory_new_records() -> LocalizedText {
    i18n("rune.memory.new-records", "Новые")
}

pub fn memory_identical_records() -> LocalizedText {
    i18n("rune.memory.identical-records", "Совпадающие")
}

pub fn memory_import_scope() -> LocalizedText {
    i18n(
        "rune.memory.import-scope",
        "Импортируются только воспоминания. История и связи графа не переносятся.",
    )
}

pub fn memory_refresh() -> LocalizedText {
    i18n("rune.memory.refresh", "Обновить")
}

pub fn history_export() -> LocalizedText {
    i18n("rune.characters.history-export", "Экспорт текста")
}

pub fn history_edit() -> LocalizedText {
    i18n("rune.characters.history-edit", "Редактирование сообщения")
}

pub fn history_hide() -> LocalizedText {
    i18n("rune.characters.history-hide", "Скрыть сообщение")
}

pub fn history_hide_note() -> LocalizedText {
    i18n(
        "rune.characters.history-hide-note",
        "Сообщение будет скрыто только для выбранного персонажа.",
    )
}

pub fn history_revise_note() -> LocalizedText {
    i18n(
        "rune.characters.history-revise-note",
        "Изменение применяется только к представлению выбранного персонажа. Исходное событие сохранится.",
    )
}

pub fn history_clear() -> LocalizedText {
    i18n("rune.characters.history-clear", "Очистить историю")
}

pub fn history_exported() -> LocalizedText {
    i18n(
        "rune.characters.history-exported",
        "Текстовая проекция истории сохранена. Это не архив для восстановления Timeline.",
    )
}

pub fn memory_maintenance_note() -> LocalizedText {
    i18n(
        "memory.maintenance.note",
        "Действия применяются только к выбранному персонажу. Изменения требуют предварительного просмотра.",
    )
}

pub fn memory_maintenance_open() -> LocalizedText {
    i18n("memory.maintenance.open", "Обслуживание памяти и графа")
}

pub fn memory_capacity_target() -> LocalizedText {
    i18n("memory.capacity.target", "Цель активных фактов (1–256)")
}

pub fn memory_capacity_note() -> LocalizedText {
    i18n(
        "memory.capacity.note",
        "Разовое сокращение: сначала забываются менее приоритетные факты. Защищённые и критические факты сохраняются.",
    )
}

pub fn memory_maintenance_preview() -> LocalizedText {
    i18n("memory.maintenance.preview", "Предпросмотр")
}

pub fn memory_graph_note() -> LocalizedText {
    i18n(
        "memory.graph.note",
        "Граф: выберите активную запись памяти. Очистка удаляет только извлечённые связи, не текст памяти.",
    )
}

pub fn memory_graph_clear() -> LocalizedText {
    i18n("memory.graph.clear", "Очистить связи")
}

pub fn memory_graph_reindex() -> LocalizedText {
    i18n("memory.graph.reindex", "Перестроить связи")
}

pub fn memory_graph_unavailable() -> LocalizedText {
    i18n(
        "memory.graph.unavailable",
        "Перестроение недоступно: не подключён GraphExtractor.",
    )
}

pub fn memory_capacity_active() -> LocalizedText {
    i18n("memory.capacity.active", "Активные факты")
}

pub fn memory_capacity_forget() -> LocalizedText {
    i18n("memory.capacity.forget", "Будут забыты")
}

pub fn memory_graph_empty() -> LocalizedText {
    i18n("memory.graph.empty", "Нет извлечённых связей")
}

pub fn engine_hardware() -> LocalizedText {
    i18n("rune.engine.hardware", "Устройство и ускорение")
}
pub fn engine_hardware_detail() -> LocalizedText {
    i18n(
        "rune.engine.hardware-detail",
        "Видеокарта и backend, доступные установленным AI-моделям.",
    )
}
pub fn engine_detecting() -> LocalizedText {
    i18n(
        "rune.engine.detecting",
        "Определяем видеокарту и доступное ускорение…",
    )
}
pub fn engine_no_gpu() -> LocalizedText {
    i18n("rune.engine.no-gpu", "Видеокарта не обнаружена")
}
pub fn engine_hardware_unavailable() -> LocalizedText {
    i18n(
        "rune.engine.hardware-unavailable",
        "Аппаратный профиль недоступен",
    )
}
pub fn engine_refresh() -> LocalizedText {
    i18n("rune.engine.refresh", "Обновить аппаратный профиль")
}
pub fn engine_components() -> LocalizedText {
    i18n("rune.engine.components", "Модели и компоненты")
}
pub fn engine_components_detail() -> LocalizedText {
    i18n(
        "rune.engine.components-detail",
        "Установка и удаление моделей TTS, ASR, RAG и их зависимостей.",
    )
}
pub fn engine_open_hub() -> LocalizedText {
    i18n("rune.engine.open-hub", "Открыть AI Hub")
}
pub fn engine_catalog_wait() -> LocalizedText {
    i18n("rune.engine.catalog-wait", "Ожидаем каталог AI Hub…")
}
pub fn engine_backends() -> LocalizedText {
    i18n(
        "rune.engine.backends",
        "Совместимые способы запуска моделей",
    )
}
pub fn engine_backend_none() -> LocalizedText {
    i18n(
        "rune.engine.backend-none",
        "Совместимость ещё не подтверждена.",
    )
}
pub fn engine_dependency_missing() -> LocalizedText {
    i18n("rune.engine.dependency-missing", "Требуются зависимости")
}
pub fn engine_process_mode() -> LocalizedText {
    i18n("rune.engine.process-mode", "Режим процессов")
}
pub fn engine_process_detail() -> LocalizedText {
    i18n(
        "rune.engine.process-detail",
        "Как запускаются локальные модели.",
    )
}
pub fn engine_native_mode() -> LocalizedText {
    i18n("rune.engine.native-mode", "Раздельный запуск моделей")
}
pub fn engine_native_detail() -> LocalizedText {
    i18n(
        "rune.engine.native-detail",
        "Модели запускаются отдельно. Этот режим не нужно настраивать.",
    )
}
pub fn engine_unavailable() -> LocalizedText {
    i18n("rune.engine.unavailable", "Недоступно")
}
pub fn engine_runtime_wait() -> LocalizedText {
    i18n("rune.engine.runtime-wait", "Загрузка состояния моделей…")
}
pub fn engine_ready_count() -> LocalizedText {
    i18n("rune.engine.ready-count", "Готовых сервисов: {count}")
}
pub fn engine_not_observed() -> LocalizedText {
    i18n("rune.engine.not-observed", "Нет сведений")
}
pub fn engine_worker_failed() -> LocalizedText {
    i18n("rune.engine.worker-failed", "Ошибка")
}
pub fn engine_knowledge_workers() -> LocalizedText {
    i18n("rune.engine.knowledge-workers", "Поиск памяти и RAG")
}
pub fn engine_knowledge_detail() -> LocalizedText {
    i18n(
        "rune.engine.knowledge-detail",
        "Показывает, готов ли поиск по памяти и документам.",
    )
}
pub fn engine_maintenance() -> LocalizedText {
    i18n("rune.engine.maintenance", "Обслуживание AI-пакетов")
}
pub fn engine_cleanup_detail() -> LocalizedText {
    i18n(
        "rune.engine.cleanup-detail",
        "Освобождает место после незавершённых установок и удаляет ненужные компоненты.",
    )
}
pub fn engine_cleanup_scope() -> LocalizedText {
    i18n(
        "rune.engine.cleanup-scope",
        "Очистка не удаляет установленные модели и файлы, которые им нужны.",
    )
}
pub fn engine_cleanup_review() -> LocalizedText {
    i18n(
        "rune.engine.cleanup-review",
        "Удалить неиспользуемые компоненты и временные файлы?",
    )
}
pub fn engine_cleanup_running() -> LocalizedText {
    i18n("rune.engine.cleanup-running", "Выполняется очистка…")
}
pub fn engine_cleanup_empty() -> LocalizedText {
    i18n(
        "rune.engine.cleanup-empty",
        "Нет неиспользуемых компонентов или временных файлов.",
    )
}
pub fn engine_cleanup_done() -> LocalizedText {
    i18n(
        "rune.engine.cleanup-done",
        "Удалено файлов и временных каталогов: {count}",
    )
}
pub fn engine_cleanup_blocked() -> LocalizedText {
    i18n(
        "rune.engine.cleanup-blocked",
        "Очистка недоступна во время операций AI Hub.",
    )
}
pub fn engine_stale() -> LocalizedText {
    i18n(
        "rune.engine.stale",
        "Не удалось обновить сведения. Показаны последние доступные данные.",
    )
}

pub fn standard_updates_desc() -> LocalizedText {
    i18n(
        "rune.settings.updates-desc",
        "Проверьте, есть ли новая версия, и скачайте её.",
    )
}
pub fn standard_data_desc() -> LocalizedText {
    i18n("rune.settings.data-desc", "Сбор данных для дообучения.")
}
pub fn settings_tab_mcp() -> LocalizedText {
    i18n("rune.settings.tab-mcp", "MCP")
}
pub fn standard_mcp_desc() -> LocalizedText {
    i18n("rune.settings.mcp-desc", "Model Context Protocol")
}

pub fn hub_recipe_package_only() -> LocalizedText {
    i18n("rune.hub.recipe-package-only", "Только пакет")
}

pub fn hub_recipe_rvc() -> LocalizedText {
    i18n("rune.hub.recipe-rvc", "Добавить RVC v2 (рекомендуется)")
}

pub fn hub_recipe_recommended() -> LocalizedText {
    i18n("rune.hub.recipe-recommended", "Рекомендуется")
}

pub fn hub_recipe_required() -> LocalizedText {
    i18n("rune.hub.recipe-required", "Обязательно")
}

pub fn hub_recipe_preparing() -> LocalizedText {
    i18n("rune.hub.recipe-preparing", "Загрузка пакета воркера")
}
pub fn hub_recipe_cached() -> LocalizedText {
    i18n("rune.hub.recipe-cached", "Архив получен")
}
pub fn hub_recipe_discover() -> LocalizedText {
    i18n("rune.hub.recipe-discover", "Получить план RVC")
}
pub fn hub_recipe_discover_hint() -> LocalizedText {
    i18n(
        "rune.hub.recipe-discover-hint",
        "Сначала проверим пакет RVC. Затем вы сможете выбрать модели для установки.",
    )
}
pub fn hub_recipe_retry() -> LocalizedText {
    i18n("rune.hub.recipe-retry", "Пересчитать план")
}

pub fn hub_voice_sets() -> LocalizedText {
    i18n("rune.hub.voice-sets", "Наборы голосов")
}
pub fn hub_voice_set_import() -> LocalizedText {
    i18n("rune.hub.voice-set-import", "Импорт TAR")
}

pub fn hub_recipe_info() -> LocalizedText {
    i18n("rune.hub.recipe-info", "Информация")
}

pub fn hub_recipe_preparing_short() -> LocalizedText {
    i18n("rune.hub.recipe-preparing-short", "Подготовка")
}

pub fn hub_recipe_resources() -> LocalizedText {
    i18n("rune.hub.recipe-resources", "Доустановка ресурсов")
}

pub fn hub_recipe_discover_short() -> LocalizedText {
    i18n("rune.hub.recipe-discover-short", "Подготовка RVC")
}

pub fn hub_recipe_installing() -> LocalizedText {
    i18n("rune.hub.recipe-installing", "Установка")
}

pub fn hub_recipe_cancelling() -> LocalizedText {
    i18n("rune.hub.recipe-cancelling", "Отмена…")
}

pub fn hub_recipe_failed() -> LocalizedText {
    i18n("rune.hub.recipe-failed", "Ошибка установки")
}

pub fn hub_recipe_cancelled() -> LocalizedText {
    i18n("rune.hub.recipe-cancelled", "Отменено")
}

pub fn hub_recipe_selected() -> LocalizedText {
    i18n("rune.hub.recipe-selected", "Выбрано")
}

pub fn hub_recipe_add() -> LocalizedText {
    i18n("rune.hub.recipe-add", "Добавить")
}

pub fn hub_recipe_model_select_hint() -> LocalizedText {
    i18n(
        "rune.hub.recipe-model-select-hint",
        "Выберите модели из списка. Повторный выбор снимает отметку.",
    )
}

pub fn hub_recipe_info_hint() -> LocalizedText {
    i18n(
        "rune.hub.recipe-info-hint",
        "После проверки пакета появится список моделей и размер загрузки.",
    )
}

pub fn hub_recipe_resume_hint() -> LocalizedText {
    i18n(
        "rune.hub.recipe-resume-hint",
        "Проверенные файлы сохраняются и могут быть использованы повторно.",
    )
}

pub fn hub_recipe_background_hint() -> LocalizedText {
    i18n(
        "rune.hub.recipe-background-hint",
        "Можно закрыть окно. Установка продолжится в фоне; отмена доступна на карточке.",
    )
}

pub fn hub_recipe_close() -> LocalizedText {
    i18n("rune.hub.recipe-close", "Закрыть")
}

pub fn hub_recipe_later() -> LocalizedText {
    i18n("rune.hub.recipe-later", "Позже")
}

pub fn hub_recipe_install_selected() -> LocalizedText {
    i18n("rune.hub.recipe-install-selected", "Установить выбранное")
}

pub fn hub_recipe_new_release() -> LocalizedText {
    i18n("rune.hub.recipe-new-release", "Новый релиз")
}

pub fn hub_recipe_update() -> LocalizedText {
    i18n("rune.hub.recipe-update", "Обновить")
}
pub fn hub_check_updates() -> LocalizedText {
    i18n("rune.hub.check-updates", "Проверить обновления")
}
pub fn hub_updates_checked() -> LocalizedText {
    i18n("rune.hub.updates-checked", "Проверка обновлений завершена")
}
pub fn hub_remove_worker() -> LocalizedText {
    i18n("rune.hub.remove-worker", "Удалить воркер")
}
pub fn hub_remove_resources() -> LocalizedText {
    i18n("rune.hub.remove-resources", "Удалить ресурсы модели")
}
pub fn hub_remove_worker_warning() -> LocalizedText {
    i18n(
        "rune.hub.remove-worker-warning",
        "Воркер будет остановлен. Его файлы и ресурсы всех его моделей будут удалены. Общие библиотеки и наборы голосов сохранятся.",
    )
}
pub fn hub_remove_resources_warning() -> LocalizedText {
    i18n(
        "rune.hub.remove-resources-warning",
        "Ресурсы выбранной модели будут удалены. Файлы воркера и ресурсы других моделей сохранятся.",
    )
}
pub fn hub_removed() -> LocalizedText {
    i18n("rune.hub.removed", "Удалено.")
}
pub fn hub_stop_worker() -> LocalizedText {
    i18n("rune.hub.stop-worker", "Остановить воркер")
}
pub fn hub_update_stops_worker() -> LocalizedText {
    i18n(
        "rune.hub.update-stops-worker",
        "Обновление остановит работающие модели этого пакета.",
    )
}
pub fn hub_update_weights() -> LocalizedText {
    i18n(
        "rune.hub.update-weights",
        "Часть весов отсутствует или отличается от новой поставки. При подтверждении установятся официальные файлы. Сохраните свои изменения перед обновлением.",
    )
}

pub fn hub_recipe_rvc_optional() -> LocalizedText {
    i18n("rune.hub.recipe-rvc-optional", "Добавить RVC v2")
}

pub fn hub_recipe_manual() -> LocalizedText {
    i18n("rune.hub.recipe-manual", "Локальные файлы")
}

pub fn hub_recipe_no_models() -> LocalizedText {
    i18n("rune.hub.recipe-no-models", "Выбрать модели")
}

pub fn hub_recipe_cancel_question() -> LocalizedText {
    i18n("rune.hub.recipe-cancel-question", "Отменить установку?")
}

pub fn hub_recipe_cancel_warning() -> LocalizedText {
    i18n(
        "rune.hub.recipe-cancel-warning",
        "Текущая загрузка остановится. Проверенные файлы сохранятся, установку можно будет продолжить позже.",
    )
}

pub fn hub_recipe_keep() -> LocalizedText {
    i18n("rune.hub.recipe-keep", "Продолжить")
}

pub fn hub_recipe_cancel_action() -> LocalizedText {
    i18n("rune.hub.recipe-cancel-action", "Отменить установку")
}

pub fn hub_resources_tab() -> LocalizedText {
    i18n("rune.hub.resources-tab", "Ресурсы")
}
pub fn hub_model_resources() -> LocalizedText {
    i18n("rune.hub.model-resources", "Веса модели")
}
pub fn hub_service_selection() -> LocalizedText {
    i18n("rune.hub.service-selection", "Использование модели")
}
pub fn hub_weights_missing() -> LocalizedText {
    i18n("rune.hub.weights-missing", "Веса не установлены")
}
pub fn hub_apply() -> LocalizedText {
    i18n("rune.hub.apply", "Применить")
}
pub fn hub_not_installed() -> LocalizedText {
    i18n("rune.hub.not-installed", "Не установлен")
}
pub fn hub_gpu_unselectable() -> LocalizedText {
    i18n(
        "rune.hub.gpu-unselectable",
        "Для этой модели нельзя выбрать устройство.",
    )
}

pub fn hub_gpu_unavailable() -> LocalizedText {
    i18n("rune.hub.gpu-unavailable", "Нет доступного устройства")
}

pub fn home_update_available() -> LocalizedText {
    i18n(
        "rune.home.update-available",
        "Доступно обновление {version}",
    )
}

pub fn worker_pending_model() -> LocalizedText {
    i18n("rune.worker.pending-model", "Подготавливается: {model}")
}

pub fn worker_recovery_progress() -> LocalizedText {
    i18n(
        "rune.worker.recovery-progress",
        "Попыток восстановления: {attempted}/{maximum}",
    )
}

pub fn worker_recovery_exhausted() -> LocalizedText {
    i18n(
        "rune.worker.recovery-exhausted",
        "Восстановление исчерпано ({attempted}/{maximum})",
    )
}

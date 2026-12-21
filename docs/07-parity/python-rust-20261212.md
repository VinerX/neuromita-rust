# Матрица паритета Python -> Rust

Ревизия матрицы: 2026-12-12.
Rust: `6c20454b` (ветка `codex/parity-matrix-20261212`, вершина Артёма на 10 декабря).
Python: `5124a7c3` (`codex/consolidated-20261212`).
Корпус требований: `docs/06-design-input/feature-traceability.md` (baseline `38172493`).
Метод и обоснование: `reports/web-consult/2026-12-12-parity-method.md`.

## 1. Правила

Единица учёта — требование (REQ), не capability и не Rust-модуль. Строка матрицы описывает
наблюдаемое поведение, включая ошибки, и указывает, чем это поведение доказано.

Уровни доказательства:

| Уровень | Значение |
| --- | --- |
| E0 | Не исследовано |
| E1 | Структура существует: найден тип, метод, модуль |
| E2 | Поведение подтверждено кодом: прослежен production-путь с обработкой ошибок |
| E3 | Контрактный тест пройден на этой ревизии |
| E4 | Интеграционный тест пройден с реальными подсистемами, хранилищем и адаптерами |
| E5 | Сквозная приёмка через UI, Unity или целевое окружение |

E2 не равно E3. Наличие теста в дереве не равно его прохождению. Исходный срез 12 декабря содержал уровни E0–E2. Для более поздних проверок указываем дату и конкретный сценарий.

Disposition: `Equivalent` (тот же контракт), `Redesigned` (другая реализация, тот же
контракт), `IntentionalChange` (поведение изменено осознанно), `Deferred`, `Removed`,
`Unknown` (недостаточно доказательств).

Показатели ведутся раздельно: охват инвентаризации, подтверждённый паритет, готовность
P0 к переходу. Процент закрытых REQ не является готовностью.

## 2. Дельта-аудит Python `38172493..5124a7c3`

251 коммит, 290 файлов, +25581/-2381 строк в `src`. Корпус аудита эти изменения не
описывает. Ниже — то, что появилось и требует строк в матрице.

| Область | Новые модули Python | Следствие для матрицы |
| --- | --- | --- |
| Timeline как домен | `domain/timeline/{models,projections,archive,restoration,rules,ports,errors,assets,time}.py`, `infrastructure/timeline/{sqlite,character_state,context,bootstrap,restoration,schema,unity_sessions}.py`, `services/{session_timeline,timeline_runtime,conversation_timeline,timeline_history_queries,timeline_context,timeline_assets}.py` | Python пришёл к собственной модели веток, причинных связей и проекций. Rust `SessionTimeline` уже ближе к этому, чем старый аудит: переносить Python timeline не нужно |
| Восстановление сессий | `services/session_restoration.py`, `modules/session_snapshot.py`, `managers/session_state_participants.py` | Появился протокол снимка с участниками (character runtime, model context, games, catalogs), validate/apply, transition и recover |
| Unity-сессии | `services/unity_sessions.py` (947 строк), `infrastructure/timeline/unity_sessions.py` | Каталог сессий, DesktopSandboxScope, HardcoreActorMemory, bind/reset памяти актёра, desktop hardcore view/reply, readiness, prepare/commit/abort/reconnect, branch policy admission |
| Барьер состояния | `core/state_barrier.py` | Тикеты, exclusive/access, poison/invalidate/recovered, StateLease. Аналог fencing для устаревших операций |
| Квитанции действий | `managers/action_receipt_ledger.py`, `game_connections/handlers/actions/action_receipt.py` | Долговременные квитанции действий с нормализованным статусом |
| Hardcore | `domain/hardcore_chat.py`, `services/hardcore_task_lease.py`, `game_connections/hardcore_dialogue_wire.py`, `handlers/actions/timeline.py`, `desktop_state.py` | Отдельный контракт диалога и аренды задачи, точный gameplay-контекст обязателен для реакции |
| Desktop | `controllers/desktop_watch_controller.py`, `core/desktop_context.py`, `core/desktop_watch.py` | Отдельный канал наблюдения рабочего стола и его контекст |
| Рабочее состояние | `domain/working_state.py`, `utils/cognitive_effect_notes.py` | Ограниченное рабочее состояние и заметки к эффектам |
| Skills | `services/skill_catalog.py`, `managers/skill_catalog_registry.py`, `managers/skill_session_manager.py`, `managers/tools/builtin/load_skill.py`, `services/tool_prompt.py` | Каталог навыков, сессия навыка, загрузка по требованию |
| RAG ONNX | `handlers/ai_engine/rag_onnx.py`, `managers/rag/{indexing,local_backend,onnx_artifacts,request_timeouts}.py`, `services/{rag_continuity,rag_presentation}.py` | Локальный ONNX-бэкенд, таймауты, непрерывность и представление результатов |
| Новые режимы контента | `characters/{novel,cartridge}.py`, `domain/{novel,roleplay,cartridge_catalog,character_runtime_profile}.py`, `services/cartridge_prompt.py` | Novel, roleplay и cartridge как отдельные домены |

Вывод: 51 REQ из корпуса нужно перепроверить на актуальность, а перечисленные области
добавить как новые требования. Ниже матрица P0 с новыми идентификаторами `NEW-*`;
привязка к существующим `REQ-*` из корпуса указана там, где она однозначна.

Принятые решения по расхождениям (2026-12-12):

- Silent/L1 считается Removed. `ReactionMode` в Rust не добавляется, `ReactRequest`
  остаётся единственным семантическим запросом реакции. Legacy-значение уровня на границе
  приёма получает явную ошибку, молчаливое приведение к Answer запрещено.
- Замена service locator на статические `*Api` — Redesigned, а не отсутствие паритета.
- Удаление Python-режима не считается потерей, если продуктовое поведение сохранено.

## 3. Приоритеты

| Подсистема | Приоритет | Обоснование |
| --- | --- | --- |
| Идентичность персонажей и экземпляров | P0.1 | Основа изоляции памяти и Hardcore |
| Сессии, ветки, сохранения | P0.2 | Определяет принадлежность событий |
| GameLink и протокол Unity | P0.3 | Без этого Rust не заменит Python |
| Диалог и субъективный контекст | P0.4 | Основной игровой цикл |
| Эффекты состояния | P0.5 | Диалог должен менять мир |
| Hardcore | P0.6 | Необратимость и изоляция |
| Реакции и команды | P0.7 | Автономность Мит |
| Пресеты и настройки | P0 | Один рабочий маршрут |
| Память и история | P0 | Последовательность диалога |
| RAG, граф, embeddings | P1 | После изоляции контекста |
| GUI и диагностика | P0 минимум, P1 остальное | Управление и просмотр ответов |
| TTS, ASR, голос | P1 | Не блокируют текстовое ядро |
| Перенос данных пользователя | P1, до миграции | Обязателен перед cutover |
| Установка моделей | P1/P2 | Rust владеет lifecycle Python workers |
| Внешние интеграции | P2 | Не блокируют замену бэкенда |

## 3.1. Сводка на 2026-12-12

| Статус | Строк |
| --- | --- |
| Реализовано | 15 |
| Частично | 6 |
| Отсутствует | 18 |
| Неизвестно | 17 |
| Всего | 56 |

Готовность P0 не достигнута. Блокирующие строки: NEW-ID-001 (идентичность экземпляра),
NEW-SES-007 (изоляция Sandbox и Hardcore), NEW-GL-002 и NEW-GL-003 (долговечная
повторная доставка), NEW-DLG-002 (инструкция вместе с сообщением).

## 4. P0.1 Идентичность и владение состоянием

Детальный аудит владельцев состояния: `docs/07-parity/identity-ownership-audit-20261212.md`
(коммит `055c6593e`). Шаблонными остаются настройки, пресеты, голоса и отображение; владельцем
изменяемого состояния должен стать экземпляр.

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| NEW-ID-001 | Шаблон персонажа и владелец памяти — разные идентичности. Состояние принадлежит экземпляру (session, actor, template) | `docs/unity-session-protocol.md`, `domain/dialogue_identity.py` | `CharacterId` — закрытый enum девяти шаблонов, `src/identity.rs:7-27`. Экземпляра нет | Отсутствует | E1 | Unknown | Два экземпляра одного шаблона в одной сессии дают разные истории | NEW-SES-001 |
| NEW-ID-002 | Поколение памяти (epoch) растёт при смерти и сбросе | `services/unity_sessions.py` HardcoreActorMemory, `reset_actor_memory` | Нет | Отсутствует | E0 | Unknown | Ответ старого поколения отклоняется | NEW-HC-002 |
| NEW-ID-003 | Сброс памяти идемпотентен по `death_id`, повтор не создаёт второй сброс | `services/unity_sessions.py:320` | Нет | Отсутствует | E0 | Unknown | Повторная доставка смерти не меняет состояние дважды | NEW-GL-002 |
| NEW-ID-004 | Запрос, начатый до сброса поколения, отклоняется до коммита, до озвучивания и до отправки команды | `core/state_barrier.py`, `SessionTimelineRuntime.assert_current` | `timeline/mod.rs:438` `assert_knowledge_turn`, `ProviderDispatchFence` | Частично | E2 | Redesigned | Сценарий 8: нет изменений памяти, голоса и команд | NEW-HC-001 |
| NEW-ID-005 | Аудитория сообщения адресуется экземплярам, а не шаблонам | `domain/timeline/projections.py`, `observer_ids` | `ConversationAudience` хранит `BTreeSet<CharacterId>`, `src/timeline/conversation.rs:36-40` | Частично | E2 | Unknown | Приватная реплика одного экземпляра не видна второму | NEW-ID-001 |
| NEW-ID-006 | Два экземпляра одного шаблона сосуществуют в одной сессии | Каталог Unity-сессий, `services/unity_sessions.py` | Нет | Отсутствует | E0 | Unknown | Сценарий 7 | NEW-ID-001 |

## 5. P0.2 Сессии, ветки, сохранения

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| REQ-HIST-001 | Выбор ветки явный и долговременный, переключение не теряет события | `services/timeline_runtime.py:activate`, `SessionTimeline.fork` | `SessionTimeline::select_branch` `timeline/mod.rs:620`, `storage/sqlite.rs:1630` | Реализовано | E2 | Equivalent | Переключение переживает перезапуск | - |
| NEW-SES-002 | Checkpoint создаёт точку восстановления, fork создаёт дочернюю ветку | `services/session_timeline.py:checkpoint/fork`, `domain/timeline/archive.py` | `fork_and_select_checkpoint` `timeline/mod.rs:663`, `storage/sqlite.rs:339` | Реализовано | E2 | Equivalent | Checkpoint и fork в одной транзакции | - |
| NEW-SES-003 | Устаревшая голова и ABA-выбор отклоняются без мутации | `core/state_barrier.py` ticket/`StateLease` | Тест `checkpoint_fork_rejects_stale_head_and_aba_selection_without_mutation` `storage/sqlite.rs:2421` | Реализовано | E2 | Redesigned | Тест в наборе `cargo test --locked --offline` | - |
| NEW-SES-004 | Снимок сессии собирается из участников с validate/apply | `managers/session_state_participants.py`, `modules/session_snapshot.py` | Не исследовано | Неизвестно | E0 | Unknown | Восстановление после сбоя без потери состояния участника | NEW-SES-005 |
| NEW-SES-005 | Переход между сессиями проходит admission, паузу и recover | `services/session_restoration.py:_transition/_paused/recover` | Не исследовано | Неизвестно | E0 | Unknown | Прерванный переход не оставляет полусостояние | NEW-SES-004 |
| NEW-SES-006 | История отдаётся страницами с привязкой к голове ветки | `services/timeline_history_queries.py:page/page_before/count/contains` | `view.rs:161` `page`, `domain/messages.rs:246` `page` | Реализовано | E2 | Equivalent | Страница не показывает событие после головы | NEW-SES-002 |
| NEW-SES-007 | Sandbox и Hardcore — разные пространства данных в одном Core | `DesktopSandboxScope`, `HardcoreActorMemory` в `services/unity_sessions.py` | Нет | Отсутствует | E0 | Unknown | Сценарий 9 | NEW-ID-001 |

## 6. P0.3 GameLink и протокол Unity

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| REQ-UNITY-001 | Транспорт игры принимает запрос, отвечает и повторяет доставку | `game_connections/`, `UnityRetryStore` | `game_link.rs` (сессии и receipts), `server.rs` | Частично | E2 | Redesigned | Таблица входящих и исходящих сообщений | - |
| NEW-GL-002 | Принятый результат повторно доставляется после обрыва и перезапуска без второго вызова LLM и второго эффекта | `UnityRetryStore`, `managers/action_receipt_ledger.py` | `receipts: HashMap<Uuid, ...>` в памяти, `game_link.rs:166-172` | Отсутствует | E1 | Unknown | Сценарий 11 | NEW-GL-003 |
| NEW-GL-003 | Стабильный идентификатор операции разрешается в InProgress/Committed/RetryAllowed/Rejected | `ChatController::_retry_unity_request` | Нет | Отсутствует | E0 | Unknown | Повтор запроса идемпотентен | NEW-GL-002 |
| NEW-GL-004 | Квитанции действий хранятся с нормализованным статусом и дедупликацией | `managers/action_receipt_ledger.py`, `handlers/actions/action_receipt.py` | Не исследовано | Неизвестно | E0 | Unknown | Повторное исполнение действия не дублируется | NEW-GL-002 |
| NEW-GL-005 | Hardcore-реакция требует точного gameplay-контекста, иначе запрос отклоняется | `game_connections/hardcore_dialogue_wire.py`, `handlers/actions/create_task.py:462-468` | Не исследовано | Неизвестно | E0 | Unknown | Реакция без контекста получает явную ошибку | NEW-HC-005 |
| NEW-GL-006 | Канал desktop state и наблюдения рабочего стола | `handlers/actions/desktop_state.py`, `controllers/desktop_watch_controller.py`, `core/desktop_context.py` | Не исследовано | Неизвестно | E0 | Unknown | Наблюдение не попадает в игровое состояние | NEW-SES-007 |
| NEW-GL-007 | Значение `react_level=Silent` от старого клиента не приводит молча к Answer | `core/request_policy.py:56-130` (legacy), `chat_controller.py:310` | Поля нет; реакция всегда идёт по `react_template.txt` | Отсутствует | E2 | Removed | Явная ошибка протокола либо отсутствие поля в контракте | - |

## 7. P0.4 Диалог и контекст

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| REQ-TURN-001 | Reply использует субъективную историю персонажа и завершает turn один раз | `core/chat_api.py:reply`, `ChatController` | `MessageHandler::process`, `PromptPreparation`, `LlmConversation` | Реализовано | E2 | Equivalent | Сценарий 1 | - |
| NEW-DLG-002 | Reply принимает дополнительную системную инструкцию вместе с сообщением | `ChatAPI.reply(user_input, system_input)` | `ReplyRequest::guidance` возвращает пустую строку, `src/request/model.rs:112-114` | Отсутствует | E2 | Unknown | Сценарий 2 | - |
| NEW-DLG-003 | Временные системные сведения читаются при сборке промпта и потребляются при принятии ответа | `ModelController::_on_add_temporary_system_info` | Нет контракта в пути `ReplyRequest` -> `PromptPreparation` -> `LlmConversation` | Отсутствует | E1 | Unknown | Сценарий 14 | NEW-DLG-002 |
| NEW-DLG-004 | Инициативная реплика персонажа | `ChatAPI.initiate` | `TurnIntent::Initiate`, `src/interaction.rs:50-55` | Реализовано | E2 | Equivalent | Сценарий 5 | - |
| NEW-DLG-005 | Реакция с полной семантикой ответа | `resolve_policy` ветка `react_level=2` | `TurnIntent::React`, `react_template.txt` `prompt_preparation.rs:76` | Реализовано | E2 | Equivalent | Сценарий 4 | - |
| NEW-DLG-006 | Режимы GameMaster observe и command | Python `ca26cd26`, `create_task.py` и `prompt_controller.py` | [Проверка #32 от 21 декабря](game-master-acceptance.md), `request::unity_service` | Частично | E3 | Unknown | Rune и Unity Play Mode проверили приватность, адресатов, повтор и отзыв при смене сцены. У ручной команды нет найденного отправителя Unity. Полная игровая сессия отдельно | NEW-DLG-007 |
| NEW-DLG-007 | Переход источника сообщения (приложение или игра) сохраняется в контексте | `ChatController::_resolve_player_message_source_transition` | Не исследовано | Неизвестно | E0 | Unknown | Смена источника не меняет смысл реплики | - |
| NEW-DLG-008 | Скрытые подсказки игрока передаются отдельным типом источника | `PromptBuildRequest.hidden_user_context` | Не исследовано | Неизвестно | E0 | Unknown | Подсказка не попадает в видимую историю | - |
| NEW-DLG-009 | Контекст мира не содержит чужих локаций | `ModelController`, строки 1698-1710 | Не исследовано | Неизвестно | E0 | Unknown | Персонаж не знает недоступную локацию | NEW-ID-005 |
| NEW-DLG-010 | Reasoning и реплика стримятся раздельно, служебный JSON не утекает | `StructuredJsonStreamFilter` | Не исследовано | Неизвестно | E0 | Unknown | В чат не попадает служебный JSON | - |

## 8. P0.5 Эффекты состояния

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| REQ-TURN-004 | Structured response парсится, неподдерживаемые поля отклоняются | `ModelController::_process_structured_output` | `StructuredResponse::parse`, `ensure_supported_effects` `src/generation/structured.rs:429-447` | Реализовано | E2 | Redesigned | Неподдерживаемое поле даёт ошибку, а не тихий пропуск | - |
| NEW-EFF-002 | Описание изображения применяется как метаданные наблюдения | `ModelController`, 2864-2871 | Поле отклоняется `structured.rs:434` | Отсутствует | E2 | Unknown | Описание связано с сообщением, не с командой | NEW-EFF-006 |
| NEW-EFF-003 | Entities и relations попадают в граф знаний | `ModelController`, 2916-2929 | Поле отклоняется `structured.rs:436-437` | Отсутствует | E2 | Unknown | Граф обновляется один раз на turn | NEW-EFF-006 |
| NEW-EFF-004 | Custom fields попадают в пользовательские переменные | `ModelController` | Поле отклоняется `structured.rs:438` | Отсутствует | E2 | Unknown | Переменная меняется до Finished | NEW-EFF-006 |
| NEW-EFF-005 | Скрытые секреты не раскрываются и обрабатываются отдельно | `ModelController` | Поле отклоняется `structured.rs:435` | Отсутствует | E2 | Unknown | Секрет не попадает в историю | NEW-EFF-006 |
| NEW-EFF-006 | Возможности ответа вычисляются из исполнителей, пресета, режима и авторизации | `services/structured_response_capabilities.py` | Нет | Отсутствует | E0 | Unknown | Схема запроса не обещает неисполняемое | - |
| REQ-TURN-005 | Эффекты коммитятся до Finished | `managers/conversation_event_writer.py` | `handler.rs:600-656` accept -> mark_applied -> finish | Реализовано | E2 | Equivalent | Отмена до коммита не оставляет эффектов | NEW-ID-004 |
| NEW-EFF-007 | Ограниченное рабочее состояние и заметки к эффектам | `domain/working_state.py`, `utils/cognitive_effect_notes.py` | Не исследовано | Неизвестно | E0 | Unknown | Рабочее состояние не растёт без границ | - |

## 9. P0.6 Hardcore

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| NEW-HC-001 | Старт и завершение Hardcore проходят admission и branch policy | `services/unity_sessions.py:_end_hardcore/_admit_branch_policy/hardcore_readiness` | Не исследовано | Неизвестно | E0 | Unknown | Завершение сессии не оставляет активных запросов | NEW-SES-007 |
| NEW-HC-002 | Память актёра привязывается, читается и сбрасывается по владельцу | `bind_actor_memory`, `actor_memory_access`, `assert_actor_memory`, `reset_actor_memory` | Нет | Отсутствует | E0 | Unknown | Сброс памяти виден только владельцу | NEW-ID-002 |
| NEW-HC-003 | Desktop-представление и ответ проверяют владельца и ревизию | `desktop_hardcore_revision_current`, `desktop_hardcore_reply_owner_current` | Нет | Отсутствует | E0 | Unknown | Ответ не принимается после смены владельца | NEW-ID-004 |
| NEW-HC-004 | Аренда задачи Hardcore не допускает второй параллельный ход | `services/hardcore_task_lease.py` | Не исследовано | Неизвестно | E0 | Unknown | Второй ход отклоняется | NEW-HC-001 |
| NEW-HC-005 | Реакция в Hardcore требует точного gameplay-контекста | `handlers/actions/create_task.py:462-468` | Не исследовано | Неизвестно | E0 | Unknown | Реакция без контекста отклоняется | NEW-GL-005 |
| NEW-HC-006 | Смерть во время генерации: ответ отклоняется, стриминг прекращается | `core/state_barrier.py`, `SessionTimelineRuntime.cancel_character` | Частично: `assert_knowledge_turn` `timeline/mod.rs:438` | Частично | E2 | Unknown | Сценарий 8: игрок не получает реплику погибшего | NEW-ID-004 |

## 10. P0.7 Реакции и команды

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| NEW-RCT-001 | Реакция пишет историю, озвучивается и стримится как ответ | `resolve_policy` ветка L2 | `ReactRequest` как `GenerationCommand`, `src/request/model.rs:177-198` | Частично | E2 | Equivalent | Реакция видна в истории и озвучена | NEW-DLG-005 |
| NEW-RCT-002 | Уровня Silent нет; запрос с ним не превращается молча в Answer | `request_policy.py:56-130` (legacy) | Уровня нет | Реализовано | E2 | Removed | Явный отказ протокола либо отсутствие поля | NEW-GL-007 |
| NEW-RCT-003 | Игровые команды из структурированного ответа исполняются один раз | `ModelController`, game actions | `StructuredResponse::game_actions` `structured.rs:444` | Частично | E2 | Unknown | Повторная доставка не исполняет команду дважды | NEW-GL-004 |
| NEW-RCT-004 | Напоминания инициируют реакцию персонажа | `ReminderManager` | `reminders/service.rs:589` `ReactRequest` | Реализовано | E2 | Equivalent | Срабатывание после перезапуска | NEW-RCT-001 |

## 11. P0 Пресеты, память, история

| REQ | Контракт | Python evidence | Rust evidence | Статус | E | Disposition | Gate | Deps |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| REQ-API-001 | Пресет выбирается по персонажу и намерению (reply/react/initiate) | `presets/`, `ModelController` выбор пресета | `settings/model.rs:711-717` | Реализовано | E2 | Equivalent | Разные пресеты на разные намерения | - |
| NEW-PRE-002 | Нет молчаливой подстановки пресета при отсутствии настройки | `resolve_policy` возвращает явные значения | Требование AGENTS.md; проверка не выполнена | Неизвестно | E0 | Unknown | Отсутствие пресета даёт ошибку | REQ-API-001 |
| NEW-PRE-003 | Один актуальный формат dev-настроек без исторических миграций | - | `settings/model.rs`, `SettingsApi` | Реализовано | E2 | Redesigned | Несовместимый файл не перезаписывается молча | - |
| NEW-PRE-004 | Голосовые вкладки и ASR получают данные из read model презентера | Python `microphone_settings`, voice settings | Slint-вкладки; адаптер не готов | Неизвестно | E0 | Unknown | Вкладка не хранит каталог моделей | - |
| REQ-MEM-001 | Долговременная память с областью персонажа | `MemoryManager`, `managers/memory_manager.py` | `CharacterMemories`, `timeline/memory_operations.rs` | Реализовано | E2 | Equivalent | Память одного персонажа не видна другому | NEW-ID-001 |
| NEW-MEM-002 | Триггеры основной памяти (например, код 23) не зависят от семантического RAG | `ModelController`, 1669-1683 | Не исследовано | Неизвестно | E0 | Unknown | Отключённый RAG не отменяет запись памяти | REQ-MEM-001 |
| NEW-MEM-003 | Удаление памяти обратимо, backup восстанавливается | `MemoryManager` purge | `memory_purge.rs:173` `restore_memory_backup` | Реализовано | E2 | Equivalent | Восстановление после переоткрытия БД | REQ-MEM-001 |
| NEW-MEM-004 | Отозванный факт не попадает в RAG-контекст | `services/rag_continuity.py` | Не исследовано | Неизвестно | E0 | Unknown | Сценарий 15 | NEW-MEM-003 |

## 12. P1 и P2 (охват, без детализации)

| Область | Приоритет | Первый шаг |
| --- | --- | --- |
| RAG, граф, embeddings, ONNX-бэкенд | P1 | Инвентаризация `handlers/ai_engine/rag_onnx.py`, `managers/rag/*`, `services/rag_*` |
| TTS, ASR, голосовые очереди | P1 | Сверить `audio_controller.py` и voice settings с Rust-презентерами |
| Skills и tool prompt | P1 | `services/skill_catalog.py`, `managers/skill_session_manager.py` |
| Novel, roleplay, cartridge | P1 | `domain/{novel,roleplay,cartridge_catalog}.py` |
| Desktop watch | P1 | `core/desktop_watch.py`, `controllers/desktop_watch_controller.py` |
| Перенос данных пользователя | P1 | Формат БД и portable transfer до cutover |
| Установка моделей и AI Hub | P1/P2 | Rust владеет lifecycle Python workers |
| Внешние интеграции, Telegram | P2 | После замены игрового бэкенда |

## 13. Дифференциальный корпус приёмки (16 сценариев)

Общий fixture: история, персонажи, настройки, игровые события, фиксированный ответ LLM.
Прогон в Python `5124a7c3` и Rust, сравнение семантики: доступные факты, аудитория,
эффекты, статусы, состояние после выполнения, отсутствие дублей. Текст промпта не
сравнивается дословно, сравниваются обязательные свойства.

| # | Сценарий | Приоритет | Закрывает REQ |
| --- | --- | --- | --- |
| 1 | Обычный Reply с историей | P0 | REQ-TURN-001 |
| 2 | Reply с дополнительной системной инструкцией | P0 | NEW-DLG-002 |
| 3 | Legacy Silent-реакция: явный отказ, реплики нет | P0 | NEW-GL-007, NEW-RCT-002 |
| 4 | Answer-реакция с историей | P0 | NEW-DLG-005, NEW-RCT-001 |
| 5 | Инициативная реплика Миты | P0 | NEW-DLG-004 |
| 6 | Диалог нескольких Мит с ограниченной аудиторией | P0 | NEW-ID-005 |
| 7 | Два экземпляра одного типа Миты | P0 | NEW-ID-001, NEW-ID-006 |
| 8 | Смерть персонажа во время генерации | P0 | NEW-ID-004, NEW-HC-006 |
| 9 | Изоляция Sandbox и Hardcore | P0 | NEW-SES-007 |
| 10 | Отмена до коммита эффектов | P0 | REQ-TURN-005 |
| 11 | Обрыв соединения после коммита | P0 | NEW-GL-002, NEW-GL-003 |
| 12 | Повтор неудачного запроса без дубля | P0 | NEW-GL-003, NEW-RCT-003 |
| 13 | Ошибка TTS после генерации | P1 | NEW-RCT-001 |
| 14 | Потребление временного контекста | P1 | NEW-DLG-003 |
| 15 | RAG с отозванным фактом памяти | P1 | NEW-MEM-004 |
| 16 | Регенерация с сохранением чужих событий | P1 | NEW-SES-002, NEW-ID-005 |

Нумерация 1-16 соответствует D01-D16 в
`reports/web-consult/2026-12-12-parity-method-addendum.md`. Там для каждого сценария
указаны fixture, что именно сравнивается, инвариант и тип oracle (PythonReference,
ProductContract, ArchitectureInvariant). Сценарий 3 использует ProductContract: удалённая
Silent-реакция должна быть отклонена, даже если Python её ещё исполняет.

Fixture общий и нейтральный: `case_id`, `initial_state`, `settings`, `timeline`,
`request`, `provider_script`, `fault_schedule`, `expected`. Rust не читает внутренние
Python fixtures и не запускает Python внутри `cargo test`. Предлагаемое размещение:
`tests/parity/fixtures/dialogue/` и `tests/dialogue_parity.rs`.

## 14. Открытые вопросы

1. Допустима ли одновременная работа Sandbox и Hardcore в одном процессе, или достаточно
   безопасного переключения. Ответ меняет архитектуру сильнее, чем переключатель в GUI.
2. Закрыт 2026-12-12: `react_level=Silent` от старого клиента отклоняется явной ошибкой
   протокола (`unsupported_reaction_mode` либо существующий `invalid_command`), молчаливого
   приведения к Answer нет. См. `reports/web-consult/2026-12-12-parity-method-addendum.md`.
3. Требуется ли временный системный контекст в текущем Unity-протоколе, или он остался
   только в Python-сценариях.
4. Нужен ли доступ к актуальному приватному Unity-протоколу для сверки GameLink.

## 15. Журнал

| Дата | Изменение |
| --- | --- |
| 2026-12-12 | Создана матрица: дельта-аудит 251 коммита, 51 строка P0, 16 сценариев приёмки |
| 2026-12-12 | Добавлен аудит владельцев состояния, коммит `055c6593e` |
| 2026-12-12 | Silent/L1 закрыт как Removed, вопрос 2 открытых вопросов снят |

# Матрица паритета Python -> Rust

Текущая проверка #317 от 21 декабря находится в разделе 16. Ниже приведена исходная ревизия от 12 декабря.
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

## 16. Контрольный реестр [#317](https://github.com/Atm4x/neuromita-rust/issues/317) на 21 декабря

Эта таблица обновляет функциональный срез. Строки NEW и сводка выше сохраняют исходную оценку 12 декабря. Их нельзя использовать для подсчёта текущей готовности. В частности, контракты экземпляров и эпох с тех пор проверялись в `tests/unity_directed_reply/instances.rs`.

Сверены исходное описание и дополнение от 1 декабря. Ветка тестеров [Python releases](https://github.com/Atm4x/NeuroMita/tree/168850d43ccc29cb61c0ec21875d87fd4c2dc302) на 21 декабря совпадает с дополнением. Python consolidated `ca26cd26` служит отдельным источником совместимости. Unity `81ed738c2`, Rust `879e9ae27`, обновление Roleplay `af806928f`. Все пути Python отсчитываются от `src/`. «Отсутствует» означает, что соответствующий рабочий маршрут не найден при сверке, включая настройки и обработчики. Статус относится к результату целиком. Частичное покрытие отдельного контракта не означает приёмку в сборке.

| Функция Python | Статус | Что найдено в Rust | Какая проверка остаётся для #95 и #442 |
| --- | --- | --- | --- |
| 1. Skills on demand · `services/skill_catalog.py` | Частично | Rune → Настройки → Модели → Навыки, режим по запросу и отдельное разрешение. `generation/tools.rs` ограничивает запрос двумя ID, `game_context/skills.rs` проверяет ID, размер и доступность. Значения по умолчанию и предыдущая проверка Rune описаны в [плейтесте](playtest-20261220.md). | Включить инструмент, получить настоящий вызов, проверить следующую реплику без старого тела, перейти в другую комнату и повторить с тем же ID. E2E-04/05/08. |
| 2. Scene Mechanics v2 · `controllers/prompt_controller.py` | Частично | `game_link/unity.rs` принимает каталог. `game_context/unity_prompt.rs` выводит доступные инструкции при выключенных инструментах, пропуск тела обозначает явно. В v2 исключён повтор сырого списка в JSON. Без версии остаётся старый формат. | В игре сравнить v2 и старый клиент, включая недоступный объект и смену области навыков. E2E-05/09. |
| 3. Schema/native tools · `services/native_tool_calls.py` | Частично | `generation/tools.rs` формирует схему и native definitions, проверяет имя и аргументы. `generation/live_multimodal.rs` проверяет отмену перед продолжением и однократность медиа. | Снять запросы реального провайдера при невалидном вызове, лимите глубины и повторе. Проверить отсутствие побочного действия Unity. E2E-07/09/12. |
| 4. Action Receipts · `managers/action_receipt_ledger.py` | Частично | `game_link/unity/delivery.rs` и `timeline/mod.rs` записывают результат. `generation/conversation.rs` применяет последнюю последовательность к исходному ответу в приватной проекции. | Провести действие через очередь, начало и каждый конечный статус, повторить старый seq, переподключиться и проверить второго наблюдателя. E2E-03/07/10. |
| 5. Working State · `domain/working_state.py` | Частично | `timeline/character_projection.rs` восстанавливает состояние на выбранный момент, `generation/conversation.rs` использует фокус отдельно от памяти. Есть проверка SQLite и сброса. | Проверить пустое намерение, переключение ветки и отсутствие утечек после перезапуска в интерфейсе. E2E-08/10. |
| 6. Описания изображений · `utils/Testing/test_history_image_descriptions.py` | Частично | При наличии описания Rust заменяет один старый кадр текстом в видимой истории. Приоритет получает последний снимок игрока. Проверки ниже. | Проверить живую сессию и закрепление. Для текстовой модели добавлено отдельное назначение Vision. Проверить на реальных моделях, в том числе при длинной серии кадров. E2E-03/06/10. |
| 7. Эффекты и отношения · `utils/cognitive_effect_notes.py` | Частично | `game_context/unity_prompt.rs` учитывает наблюдателей, текущий эффект, изменения и последствия. Паритет первой встречи не подтверждён. | Сравнить первую и повторную встречу с неосведомлённым свидетелем. Действующую модель отношений сохранить. E2E-03/05. |
| 8. Просмотр контекста · `utils/Testing/test_context_viewer_groups.py` | Частично | Rune различает группы контекста, см. [сравнение с Python](playtest-20261220.md). | Сопоставить временную инструкцию, старый tool-result и ошибку с фактическим запросом в Rune. E2E-06/09. |
| 9. Голос и доставка · `utils/Testing/test_voice_task_result_delivery.py` | Частично | GameLink обрабатывает обновления задачи и повтор при reconnect. [Парный тест](game-master-acceptance.md) проверяет управляющий ответ без речи. | В Unity Play Mode проверены вопрос игрока, один финал Kind, звук Silero и оба субтитра через TCP. Отмена проверена на уровне показа. Остаются отказ провайдера в игре и штатная игровая сцена. E2E-02/07/12. |
| 10. Crazy StagesExperimental · `services/mita_stages.py` | Неприменимо к основному профилю | В Python включается отдельным выбором Crazy → StagesExperimental. Граф 12 стадий в Rust не подтверждён. | Для экспериментального пресета остаются переходы, таймеры и ручной предпросмотр. Не включать автоматически. |
| 11. Нулевая память и канон | Частично | `memory/mod.rs` содержит SeedFromPrompt и SeedIsland, защиту записей от перезаписи. | Повторить установку и обновление канона, проверить retirement прежних сидов и сохранность пользовательских фактов на копии. E2E-10/13. |
| 12. Относительная хронология · `managers/lore_timeline.py` | Частично | Разбор AGE_BEFORE_START, общая точка отсчёта по истории мира, 34 датированных факта, относительный возраст при выдаче RAG. | Сверить перенос системного якоря из исходной Python-базы на согласованной копии и ответы живой модели. E2E-10/13. |
| 13. Лексический RAG | Частично | `knowledge/scoped_fts.rs`, `graph_retrieval.rs`, выбор лексического поиска без эмбеддингов. Поиск по именам семи персонажей на русском и английском в тексте, сущностях и связях. | Сверить выдачу и источники на кириллице, алиасах и графе до и после миграции, проверить настройки Rune. E2E-06/10/11. |
| 14. Удержание темы RAG | Частично | При совместном поиске Memory и History в обычном Reply окно ссылок живёт в очереди Миты. Rune настраивает срок, число источников и убывание веса. Обновляется после принятия ответа. См. `knowledge/continuity.rs`, `tests/rag_history_generation.rs`. | Проверить откат на копии и семантический поиск с реальной моделью. Исходный вопрос добавляется к короткому продолжению при доступном окне. Остаётся удержание отдельных связей графа. E2E-03/08/10. |
| 15. Roleplay · `domain/roleplay.py` | Частично | [Rune, обработка реплики, проверка истории и речи](roleplay-acceptance.md) на `af806928f`. Режимы off/subtle/expressive/full, отдельное поведение GameMaster и совместимость со старой поставкой. | Подтвердить в игре с моделью и синтезатором, включая полностью невербальный ответ, отказ и отмену. E2E-06/12. |
| 16. Interim tool speech · services/interim_tool_speech.py | Частично | Обычная Unity v3 получает текст вступлений структурированных вызовов перед финальными сегментами в одном ответе. Тот же текст передаётся на синтез. Проверка TCP в tests/unity_directed_reply.rs. | Оба режима проверены через TCP с реальным Silero v5_ru. Единый ответ прошёл Unity Play Mode с субтитрами. В текущей Unity отдельные сообщения не запрошены. E2E-02/07/12. |
| 17. Roster и Timeline · `services/dialogue_roster_context.py` | Частично | В `game_link/unity.rs` проверяется точный адресат, в `tests/unity_directed_reply/instances.rs` есть повтор после reconnect и отзыв при смерти. | Сравнить два экземпляра одного шаблона и стороннего наблюдателя, проверить provenance и отсутствие дублирования текущего события. E2E-02/03/08. |

Для [#95](https://github.com/Atm4x/neuromita-rust/issues/95) фиксировать действие, исходное состояние, операцию Core, результат, сохранение, ошибку, повтор и перезапуск. Номера E2E указывают маршруты [#442](https://github.com/Atm4x/neuromita-rust/issues/442), которые нужно пройти в запущенной игре и Rune. Контрактные прогоны не закрывают эти маршруты и не разрешают миграцию профиля.

### Проверка контракта Skills

На исходниках `879e9ae27` выполнено `cargo test --locked --offline -j1 --lib -- --test-threads=2`. Прошли 1 082, ошибок 0, пропущено 20. SHA-256 журнала `nm21-skill-final.log` — `5F5560911D23E1D69E7B0661FA14A89A16CC6314C01D0EACD13D2BB92E8C5254`. Сохраняются два предупреждения о неиспользуемых методах в `cartridge_runtime.rs`. Среди прошедших тестов также `unity_receipt_uses_latest_sequence_on_the_original_reply_and_stays_private`, `working_state_replays_from_sqlite_and_resets_at_historical_anchor` и `native_tool_completion_yields_to_owner_cancellation_before_followup_request`. В этом запуске проверялась библиотека без бинарных целей и внешних интеграционных наборов.

В [Python releases](https://github.com/Atm4x/NeuroMita/blob/168850d43ccc29cb61c0ec21875d87fd4c2dc302/src/services/skill_catalog.py) один навык по умолчанию ограничен 4 000 символов. В рабочей ветке `ca26cd26` лимит увеличен до 20 000. Rust сохраняет 20 000. Общее ограничение eager в `controllers/prompt_controller.py` остаётся 12 000. При выключенной загрузке по запросу контракт v2 включает инструкции доступных механик непосредственно в контекст.

- `scene_skills_recheck_each_turn_and_keep_unrelated_and_shared_instructions` проверяет входной пакет GameLink. Общий навык остаётся доступен второй активной механике. При смене доступности между ходами старое тело пропадает. Коллизия статусов и неизвестное состояние закрывают доступ. Независимый навык и старый контракт сохраняются. Сырой снимок остаётся в памяти, но в промпте v2 нет второго, противоречивого списка.
- `scene_skills_follow_the_selected_loading_mode_and_scope` проверяет скрытое пианино в каталоге, ответ на прямой запрос по ID, eager и fallback с выключенными инструментами. `game_skill_bodies_remain_on_demand_and_preserve_twenty_thousand_characters` проверяет дедупликацию и длину в символах.
- В первом прогоне нового теста проверялся исходный JSON вместо результата `unity_prompt::dynamic_sections`, который использует Sandbox. В итоговом тесте отдельно проверяются обе стороны преобразования.
- При исполнении #95 повторить сценарий в Rune после перезапуска, в #442 зафиксировать ID запроса и подтверждение действия из игры. Подмена статуса в тестовом пакете проверяет входной контракт, не доказывает фактическое исполнение.

### Различия рабочего Python

При сравнении `168850d4..ca26cd26` не менялись `domain/roleplay.py`, `domain/working_state.py`, `services/interim_tool_speech.py`, `services/dialogue_roster_context.py`, `services/native_tool_calls.py`, `managers/action_receipt_ledger.py`, `managers/lore_timeline.py` и `utils/cognitive_effect_notes.py`. Это сравнение конкретных файлов, оно не охватывает все вызывающие модули. В `Common/roleplay_actions.script` рабочая ветка уточняет частоту жестов и реакцию на повторы. В Rust с `af806928f` общая JSON-схема и правила Crazy учитывают принятый режим. В off используется поведение рабочего Python, удаляющего описания жестов до обработки реплики.

### История изображений · #317

В `generation/live_multimodal.rs` отбор происходит в пределах видимой истории конкретного наблюдателя. Варианты `manual`, `detailed`, `normal`, `brief` проверяются по порядку, затем прочие строки и `image_description`. Описание заменяет одно изображение на его месте. Исходные данные Timeline сохраняются. Ревизия с новым содержимым сбрасывает предыдущие описания в проекции данного наблюдателя.

В Rune можно оставить от нуля до четырёх последних сообщений с изображениями. Как в Python по умолчанию, сохраняется последний снимок игрока либо последний кадр любого источника, если снимка игрока нет. Текущая цель и текущее наблюдение сохраняют исходные вложения. Серии кадров, сообщения с аудио или файлами и кадры без описания продолжают проходить через штатный отбор. Ограничения на байты и четыре исторических изображения сохраняются.

- `history_uses_one_visible_caption_and_keeps_player_and_active_frames` проверяет порядок текста, выбор описания, камеру, второго наблюдателя и правку.
- `live_sse_historical_edit_hide_reset_and_fork_preserve_exact_media_snapshot` сверяет тело запроса к локальному HTTP-серверу для Gemini, Chat Completions и Responses.
- `python_disclosure_survives_sqlite_reopen_and_idempotent_rebind` и тест в памяти проверяют видимость варианта описания на разных срезах родительской и дочерней веток, включая сброс и повторное раскрытие.

#### Создание описаний

В настройках диалога Rune переключатель «Описания кадров в истории» соответствует Python `IMAGE_INLINE_DESCRIPTION` и по умолчанию выключен. Число сохраняемых сообщений с кадрами задаётся независимо, поэтому оно действует и для импортированной истории. Верхняя граница совпадает с лимитом исторических изображений Rust. Нулевое значение допускает замену любого старого кадра при наличии описания. Оно не отключает отправку текущего кадра.

Core фиксирует настройки при допуске запроса. Для одного текущего изображения без описания Core запрашивает необязательное поле `image_description` в финальном JSON. При нескольких текущих визуальных источниках, серии кадров, смешанных вложениях, в Hardcore, Novel и у GameMaster поле не предлагается. Промежуточный вызов инструмента не может сохранить описание. При отсутствии разрешённой цели прежняя проверка неподдерживаемых полей остаётся в силе. Пустое описание или текст длиннее 2 048 символов отбрасываются без потери реплики.

Модель не задаёт идентификатор события. При приёмке Core сверяет видимость сообщения и содержимое с кадром на момент запроса. Изменение для одного наблюдателя и ответ записываются вместе. В инспекторе изображений Rune поле видно в деталях записи. Проверки `image_description_follows_accepted_visible_frame_only` и `live_provider_payloads_contain_image_once_and_observer_never_sees_binary` используют синтетические данные и локальный HTTP-сервер.

Отдельный режим Python `IMAGE_DESCRIPTION_ENABLED` с другим провайдером для основной модели без Vision пока не перенесён. Переключатель не выдаёт разрешения на захват экрана и не включает дополнительную отправку изображений другому сервису.

### Относительная хронология · #317

Для `SEED_RAG_MEMORY` суффикс `AGE_BEFORE_START 6mo` перед `ENTITIES` задаёт возраст события до начала мира. Поддержаны дни, недели, месяцы по 30 дней и годы по 365 дней. Интервал от 1 дня до 100 лет. Недопустимая аннотация останавливает разбор до записи. Для обычной памяти и островов отношений дата автоматически не назначается.

При первом датированном факте Core использует самое раннее уже записанное время реплики игрока или персонажа в доступной ветке, исключая нулевые и будущие значения. Если реплик ещё нет, используется текущее время. Точка отсчёта записана вместе с возрастом в `MemoryRecord.lore_date`. Последующие персонажи используют первую зафиксированную дату из общего префикса событий. Видимость самих фактов остаётся личной. Время поступления записи и исходный текст не меняются. При выдаче выбранного факта возраст увеличивается на прошедшее время, включая время вне игры. В запрос добавляется только относительное описание. При откате применяется история до точки ветвления.

В `Prompts/Common/CharacterSeeds` находятся 34 датированные строки из локального Python. Распределение по персонажам — Crazy 11, Kind 10, Mila 4, Cappie 3, Creepy 2, ShortHair 2, Sleepy 2. Существующий флаг `SEED_CHARACTER_MEMORIES` в конфигурации набора управляет инициализацией. По умолчанию Rust оставляет его выключенным. Старые неизменённые сценарии обновляются в снимке по списку `portable-9f079bc44.sha256`. Пользовательские файлы на диске не переписываются.

Для старой базы Python с отдельным `lore_world_anchor_utc_v1` ещё требуется сверить точное значение при переносе. Приближение по первой реплике может отличаться после очистки старой истории. Миграция рабочего профиля не выполнялась.

### Политика удержания темы в Rune · 21.12.2026

В настройках моделей раскройте RAG и выберите согласованный режим поиска. Для Keyword и FTS используется лексический поиск без модели эмбеддингов, для Vector и Fusion нужна модель. При несовместимой паре Rune подсказывает, как выбрать режим. Переключатель «Удерживать тему при уточнениях» относится к совместной выдаче истории и памяти, независимо от добавления последних реплик к запросу.

| Ключ профиля внутри history_generation.continuity | Python | По умолчанию | Диапазон Rust |
|---|---|---|---|
| enabled | RAG_CONTINUITY_ENABLED | true | true или false |
| turns | RAG_CONTINUITY_TURNS | 4 | 1–20 с учётом исходного хода |
| max_records | RAG_CONTINUITY_MAX_RECORDS | 4 | 1–8 |
| decay_percent | RAG_CONTINUITY_DECAY × 100 | 70 | 10–95 |

Профиль без блока continuity использует значения по умолчанию. С такими значениями блок при записи опускается. Отключение сохраняет пользовательские числа. После изменения политики прежние ссылки не участвуют в следующем ответе. Поиск новых совпадений работает и при отключённом удержании.

В Python можно указать до 20 ссылок, в Rust предел совместной выдачи равен 8. При переносе большего значения или дробных процентов потребуется отметить ограничение точности в отчёте переноса. Автоматическая конвертация профиля здесь не выполняется.

### Отдельная модель для описания кадров · 21.12.2026

В Rune откройте «Настройки» → API, сохраните пресет с поддержкой изображений и в его меню выберите «Отправлять кадры сюда для описания». В карточке появится отметка Vision. Это одно назначение для каталога. Оно не меняет основную модель или индивидуальные назначения Мит. Для отключения выберите «Вернуть кадры основной модели». Перед удалением выбранного пресета снимите назначение. У старых каталогов отдельного назначения нет.

Выбор получателя не разрешает захват экрана, камеры или рабочего стола. При отдельном назначении кадры текущего сообщения игрока и текущего личного наблюдения обрабатываются раздельно. Кадры одного события описываются в исходном порядке за один запрос. Поставщик описания получает инструкцию и изображения, без текста игрока, реплик, подсказок персонажа, памяти и инструментов. Повтор HTTP-запроса ограничен настройками этого же пресета. Для кадров не выбирается резервный пресет. Если описание недоступно, ход завершается ошибкой. При смене ревизии каталога до завершения описания результат отбрасывается.

Основная модель получает текст описания как недоверенные данные внутри соответствующего сообщения. Исторические изображения с описанием заменяются текстом. Для прочих старых кадров используется пометка о пропуске. Настройка хранения недавних исходных кадров применяется при прямой доставке. Отдельная настройка записи описаний в историю по-прежнему нужна для сохранения описания после принятия ответа. Допускается только одно актуальное изображение с однозначным источником. Серия кадров остаётся контекстом хода. Аудио без изображений использует обычный кодек. Смешанные вложения с файлом или аудио в одном событии с изображением отклоняются. Для Hardcore, GameMaster и Novel внешнее описание текущих изображений недоступно, автоматической пересылки основной модели нет.

Проверки включают локальные HTTP-ответы Gemini, OpenAI Chat и Responses, отзыв назначения до и во время запроса, перезапуск Rune с тестовым каталогом, отдельный контроль удаления пресета и проверку порядка кадров. Качество описаний, живой игровой клиент и доступы конкретной установки требуют отдельного прогона.

### 21 декабря. Промежуточная речь инструментов

Совместимость с Python `ca26cd26` проверяется на границе GameLink. В `create_task` только верхнеуровневый флаг `interim_tool_speech: true` включает отдельные сообщения. В Hardcore он запрещён. У текущей Unity флага нет, поэтому сохраняется один финальный ответ со вступлениями. Для клиента с флагом после PENDING каждое непустое очищенное вступление структурированного вызова получает пару `dialogue_interim` с фазами `pending` и `ready`. Обе содержат UID задачи, `opener_id` из UID и глубины вызова, текст. В ready передаётся путь к WAV. При отключённой озвучке, ошибке, пустом тексте после удаления ремарок или готовности финального текста до завершения синтеза путь пустой. Синтез финальной реплики остаётся штатным.

Очередь принадлежит запросу, ограничена глубиной вызовов и опустошается при чтении. Перед отправкой проверяются исходное соединение, текущий владелец, адресат и доступ к ходу. Промежуточная речь не содержит аргументов инструмента или игровых действий, не изменяет статус и не переиздаётся по запросу сохранённого результата. Отдельного подтверждения получения нет. При разрыве соединения промежуточную реплику можно пропустить. Повторно предъявляемый финал содержит только окончательный ответ.

Для отдельного вступления применяются голос, персонаж, громкость и фильтр ремарок основного запроса. Подготовка звука начинается после проверки адресата и отправки pending. При готовности основного текста незавершённый синтез вступления отменяется. Перед выдачей ready повторно проверяется доступ. Это необязательная озвучка, которая не меняет принятие ответа.

Проверки `tool_opener_voice_failure_keeps_final_audio_and_no_replay` и `stalled_tool_opener_voice_yields_to_final_answer` используют управляемый провайдер и проверяют содержимое WAV. Для локальной проверки задать `NEUROMITA_TEST_SILERO_ROOT` на отдельный каталог с копией `AIData/WorkerPackages/silero-tts` 1.0.1 и весами v5_ru. Запустить `cargo test --locked --offline --test unity_directed_reply live_silero_tool_openers -- --ignored --nocapture`. Настройки в памяти, backend flex (CPU), автозагрузка. 21 декабря получены и прослушаны три раздельных WAV и единый WAV обычного клиента. Провайдер текста тестовый, калькулятор и синтез реальные. Этот тест задерживает финальную генерацию до ready, чтобы проверить раздельные файлы. Частота успешной озвучки до быстрого финала в живой игре не измерена.

### 21 декабря. Парный тест Unity и Silero

С отдельной копией пакета, как в предыдущем разделе, запустить `cargo test --locked --offline --test unity_directed_reply unity_silero_play_mode -- --ignored --nocapture`. Требуется sqlite-system. Тест создаёт уникальную SQLite-базу в тестовом каталоге и выводит `UNITY_SILERO_PORT`. В течение 120 с запустить `DialogueCombatDecisionWirePlayModeTests.RustSileroPlayerTurn` в редакторе Unity с `NEUROMITA_TEST_GAMELINK_PORT` из вывода, `NEUROMITA_TEST_OFFLINE=1` и `NEUROMITA_EDITOR_SAVE_ROOT` на отдельный временный каталог в TEMP. Затем убрать переменные. Приёмка требует успеха с обеих сторон. Один только Rust-тест проверяет историю без проверки воспроизведения.

В двух запусках работали настоящие NetworkController, GameLink, калькулятор, локальный Silero и AudioSource Kind. Текстовый провайдер детерминированный. Пара сообщений «Сколько два плюс три?» и «Сейчас проверю. Пять.» сохранилась один раз. В Unity обе части текста напечатались при активном аудио. Временная база в памяти режим совместных сессий Unity не поддерживает. Для проверки использована изолированная сцена с игровыми префабами. Прогон сборки и проверка визуального размещения остаются отдельно.

### 21 декабря. Исходный вопрос при продолжении темы

В совместном поиске обычного Reply очередь хранит идентификатор видимого вопроса и его возраст. После принятого ответа короткое уточнение может повторно найти факты, даже когда изначальная выдача была пустой. При смене ветки, персонажа, эпохи, политики, автора вопроса или разрыве цепочки ответов перенос сбрасывается. Вклад исходного вопроса ограничен активной историей, сроком удержания, фильтром ролей, числом реплик и лимитом символов. Вопрос занимает один слот. Ноль сообщений и фильтр только ответов Миты запрещают добавление исходного вопроса. Из хранилища извлекаются только актуальные записи.

В `followup_uses_original_question_for_new_facts_within_the_authorized_tail` новый факт добавляется перед третьим ходом, затем проверяются кириллица, английское уточнение, Keyword, FTS, исключение по ролям и истечение срока. Python ca26cd26 при «Кварцит → А потом? → Tell me more» добавляет «Кварцит» на обоих уточнениях. Rust намеренно строже при явной смене темы и ограничении доступной истории.

### 21 декабря. Имена в памяти и графе

Для Keyword и FTS сопоставляются русские падежные формы и английские имена семи персонажей из Python. Дополнительное написание используется только при ранжировании разрешённых записей. Сохранённое содержимое, исходная история и текст для модели остаются без добавленных ключей. Проверки охватывают теги фактов, связи, смену персонажа и различие между «Милан» и «Мила». Сравнение весов с Python и поиск по перенесённой базе остаются отдельными проверками.

### 21 декабря. Стартовые знания Python

В набор мира добавлены 14 фактов из `cartridges_and_exploits.script` под общими переключателями SEED_INITIAL_MEMORIES и SEED_WORLD_LORE. В личные наборы SEED_CHARACTER_MEMORIES добавлены 10 фактов Доброй, 3 Коротковолосой, 2 Кепочки и 2 Милы. Все 31 предназначены для поиска. Значения по умолчанию и исходные отношения сохранены. Обновление стандартных файлов использует отпечатки исходных текстов и действует в снимке запроса.

По сравнению текстов SEED_RAG_MEMORY вне StagesExperimental остаются 37 личных фактов Безумной (проверить раскрытие тайны), 42 отличия описаний комнат и 6 отличий сведений о мире и Митах. Разные тексты могут описывать одно событие. Перед обновлением сохранённых фактов проверить снятие устаревших версий на копии.

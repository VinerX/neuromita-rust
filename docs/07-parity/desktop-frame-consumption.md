# Кто читает кадр Desktop

Статическая трассировка Rust от базы `4b31594cc`. Ссылки на строки учитывают изменения R3.

**Байты из `Worker.latest` никто не читает в рабочем коде.** Из буфера наружу выходит только признак наличия кадра. Он ничего не говорит о доставке изображения.

## Путь кадра

1. [Core](../../src/app.rs#L1456) создаёт общий [Hub с источником Screen](../../src/game_link/desktop/hub.rs#L163). [Настройки и подписки](../../src/game_link/desktop/hub.rs#L114) определяют, нужен ли один общий worker.
2. [VideoCapture](../../src/video_capture.rs#L175) выбирает gdigrab. [Выход MJPEG](../../src/video_capture.rs#L260) упаковывается в [CapturedJpeg](../../src/video_capture.rs#L69). [Адаптер](../../src/game_link/desktop/hub.rs#L25) запрашивает один кадр. [Worker](../../src/game_link/desktop/hub.rs#L92) проверяет отмену под блокировкой и заменяет `latest` результатом. Ошибка даёт `None`. [Drop](../../src/game_link/desktop/hub.rs#L69) отменяет задачу и очищает буфер.
3. [State::watching](../../src/game_link/desktop/hub.rs#L151) вызывает `is_some()`. [Lease::observing](../../src/game_link/desktop/hub.rs#L216) дополнительно проверяет подписку конкретного клиента. [Session::runtime](../../src/game_link/desktop.rs#L133) пишет этот bool в `world.desktop_state.watching_screen`, если клиент прислал состояние.
4. [Создание хода](../../src/game_link/desktop.rs#L246) передаёт контекст в [обе ветки Turn::submit](../../src/game_link/desktop/turn.rs#L72). Для обычного Unity Sandbox [dynamic_sections](../../src/game_context/unity_prompt.rs#L479) включает эти поля в JSON блока `LIVE GAME SNAPSHOT`. [Сборщик сообщений](../../src/generation/conversation.rs#L741) добавляет текст. Вложение из буфера Desktop не создаётся.

## Отзыв первой подписки и ACK

При доступном кадре, неизменных разрешениях и двух подписчиках A и B вызов [A.watch(false)](../../src/game_link/desktop/hub.rs#L205) удаляет A. [State::release](../../src/game_link/desktop/hub.rs#L144) сохраняет worker для B. Возвращаемое значение `true` отражает общий `state.watching()`. В этот момент `A.observing() == false`, `B.observing() == true`. После отзыва B общий результат становится `false`.

- [Обработчик DesktopState](../../src/game_link/desktop.rs#L211) передаёт результат без преобразования в [desktop_state_ack.watching](../../src/game_link/desktop.rs#L182). [serve](../../src/game_link/desktop.rs#L367) отправляет ответ A. Поэтому A может получить `watching: true` после отписки, хотя в контексте его следующего хода будет `watching_screen: false`.
- [Обработчик изменения настроек](../../src/game_link/desktop.rs#L342) игнорирует результат `watch`. Отдельного ACK в этой ветке нет.

[Регрессия](../../src/game_link/desktop/hub/frame_tests.rs#L76) фиксирует значения на границе Hub. Отправка ACK прослежена по Rust-коду. Реакция внешнего клиента не проверялась.

## Отдельный путь вложений

[ConversationPresenter](../../src/app.rs#L1480) вызывает [собственный capture](../../src/presentation/conversation.rs#L945) и получает `CapturePreview`. Его байты используют [предпросмотр Rune](../../src/bin/neuromita-rune/sandbox_state.rs#L137) через [модель представления](../../src/bin/desktop-common/capture.rs#L128) и [подготовка явного вложения](../../src/presentation/conversation.rs#L1029). Общая конфигурация FFmpeg не даёт им доступа к `Worker.latest`.

## Минимальный следующий шаг

Если нужен только индикатор, достаточно хранить факт успешного последнего захвата и сразу освобождать JPEG. Если появится утверждённый локальный потребитель изображения, чтение стоит ограничить методом конкретного Lease с проверкой подписки, актуальных разрешений, активного Sandbox и поколения worker. Не выдавать общий буфер и не использовать ACK как разрешение. Эти варианты не реализованы. Политика, ACK и передача данных модели не менялись.

Для будущего прогона в полной копии с зависимостями подходит `cargo test --locked --offline --lib game_link::desktop::hub::frame_tests`. Синтетический источник возвращает метки в памяти. Тесты не вызывают FFmpeg.

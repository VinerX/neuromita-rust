use super::GuideTarget;

pub(super) struct Step {
    pub target: GuideTarget,
    pub ru: &'static str,
    pub en: &'static str,
}

macro_rules! step {
    ($target:ident, $ru:literal, $en:literal) => {
        Step {
            target: GuideTarget::$target,
            ru: $ru,
            en: $en,
        }
    };
}

pub(super) fn steps(id: &str) -> &'static [Step] {
    match id {
        "welcome" => &[
            step!(
                Api,
                "Для общения с Митой сначала настройте пресет языковой модели. Выберите подходящий уровень руководства и нажмите «Далее».",
                "Configure a language-model preset before chatting with Mita. Choose a guide level and select Next."
            ),
            step!(
                Sandbox,
                "После настройки проверьте общение в Песочнице. Дополнительные разделы руководства расскажут об озвучке, голосовом вводе, памяти и изображениях.",
                "Try chatting in Sandbox after configuration. The additional guide sections cover speech, voice input, memory and images."
            ),
        ],
        "preset" => &[
            step!(
                Api,
                "Создайте API-пресет кнопкой «Добавить пресет». Выберите шаблон или собственного провайдера, заполните необходимые поля подключения и ключ, если он требуется.",
                "Add an API preset. Choose a template or custom provider, then fill in the required connection fields and key if needed."
            ),
            step!(
                Api,
                "Нажмите «Проверить», выберите модель, сохраните пресет и сделайте его активным. При необходимости назначьте его нужному персонажу.",
                "Check the connection, choose a model, save and activate the preset. Assign it to the relevant character if needed."
            ),
            step!(
                Sandbox,
                "Выберите персонажа и отправьте пробное сообщение.",
                "Select a character and send a test message."
            ),
        ],
        "voiceover" => &[
            step!(
                Voice,
                "Включите озвучку и выберите Telegram, локальный синтез или API. Для Telegram настройте доступ к соответствующей службе.",
                "Enable speech and choose Telegram, local synthesis or API. For Telegram, configure access to its service."
            ),
            step!(
                Hub,
                "Для локальной озвучки установите подходящий воркер, модель и набор голосов персонажей через AI Hub. RVC используется только при необходимости.",
                "For local speech, install a suitable worker, model and character voice set through AI Hub. RVC is optional."
            ),
            step!(
                Voice,
                "Выберите установленную локальную модель и набор голосов. Для API вместо этого настройте профиль провайдера, ключ, модель и голос персонажа; сохраните профиль.",
                "Select the installed local model and voice set. For API speech, configure the provider profile, key, model and character voice, then save the profile."
            ),
        ],
        "microphone" => &[
            step!(
                Hub,
                "Установите воркер ASR и поддерживаемую модель распознавания речи через AI Hub.",
                "Install an ASR worker and supported speech-recognition model through AI Hub."
            ),
            step!(
                Asr,
                "Выберите установленную модель, аудиобэкенд и устройство ввода. Включите микрофон после проверки доступности устройства.",
                "Select an installed model, audio backend and input device. Enable the microphone after checking device availability."
            ),
            step!(
                Asr,
                "Настройте параметры распознавания и способ отправки распознанного текста. Проверьте голосовой ввод в Песочнице.",
                "Configure recognition parameters and how recognized text is submitted. Test voice input in Sandbox."
            ),
        ],
        "memoryrag" => &[
            step!(
                Models,
                "В разделе «Модели» откройте «RAG и эмбеддинги» и выберите режим поиска по истории, например Keyword или FTS. Настройте число результатов и окно активных сообщений.",
                "In Models, open RAG and embeddings and choose a history retrieval mode, such as Keyword or FTS. Configure the result limit and active-message window."
            ),
            step!(
                Characters,
                "В настройках персонажа откройте его память. Здесь можно проверять сохранённые факты, а также управлять записями через нативный редактор.",
                "Open the character's memory in character settings. Inspect saved facts and manage records through the native editor."
            ),
        ],
        "memoryvector" => &[
            step!(
                Hub,
                "Для векторного поиска установите поддерживаемую embedding-модель через AI Hub. Reranker подключается отдельно, если он требуется.",
                "Install a supported embedding model through AI Hub for vector search. Configure a reranker separately if needed."
            ),
            step!(
                Models,
                "Проверьте, что embedding-модель отображается в разделе «RAG и эмбеддинги». После настройки нативной модели доступны режимы Vector и Fusion.",
                "Check that an embedding model is shown in RAG and embeddings. Vector and Fusion modes become available when a native model is configured."
            ),
        ],
        "memorygraph" => &[
            step!(
                Characters,
                "Откройте память нужного персонажа и просмотр графа. В графе отображаются связи и доступные источники их происхождения.",
                "Open the character's memory and graph browser to inspect relationships and available evidence."
            ),
            step!(
                Characters,
                "Используйте поиск и просмотр соседних сущностей. Операции обслуживания графа выполняются отдельно через подтверждение; просмотр не удаляет воспоминания.",
                "Search and inspect neighboring entities. Graph maintenance uses separate confirmed operations; browsing does not delete memories."
            ),
        ],
        "screencapture" => &[
            step!(
                Sandbox,
                "Нажмите «Прикрепить», чтобы выбрать файл или сделать снимок экрана. Нужна модель с поддержкой изображений.",
                "Choose Attach to add a file or take a screenshot. An image-capable model is required."
            ),
            step!(
                Sandbox,
                "Проверьте снимок в черновике. Он отправится модели только после нажатия «Отправить».",
                "Review the image in your draft. It reaches the model only when you choose Send."
            ),
        ],
        "camera" => &[
            step!(
                Images,
                "В настройках камеры обновите список устройств и выберите нужную веб-камеру.",
                "Refresh the camera list and select your webcam."
            ),
            step!(
                Sandbox,
                "В Песочнице нажмите «Прикрепить», выберите веб-камеру и проверьте кадр перед отправкой.",
                "Choose Attach in Sandbox, then take and review a webcam snapshot before sending."
            ),
        ],
        "cameradependencies" => &[
            step!(
                Images,
                "Нативный захват экрана и веб-камеры использует FFmpeg. Если источник недоступен, проверьте наличие FFmpeg и доступ приложения к устройству. Устанавливать Python или OpenCV для этого не нужно.",
                "Native screen and webcam capture uses FFmpeg. If a source is unavailable, check FFmpeg and device access. Python and OpenCV are not required for this path."
            ),
            step!(
                Images,
                "Камера Миты (FrameRecorder) — отдельный игровой источник. Её разрешения относятся к кадрам от совместимого Unity-клиента через GameLink, а не к вашей веб-камере.",
                "Mita camera (FrameRecorder) is a separate in-game source. Its permissions govern frames from a compatible Unity client over GameLink, not your webcam."
            ),
        ],
        "models" => &[
            step!(
                Api,
                "Выберите API-пресет и откройте параметры генерации. Температура и Top-P управляют выбором токенов, а максимальное число токенов ограничивает длину ответа.",
                "Select an API preset and open generation parameters. Temperature and Top-P control token sampling; the maximum token count limits response length."
            ),
            step!(
                Api,
                "Настраивайте штрафы повторения и параметры рассуждений только при поддержке выбранного провайдера и модели. Сохраните изменения пресета.",
                "Adjust repetition penalties and reasoning parameters only when supported by the selected provider and model. Save the preset changes."
            ),
            step!(
                Sandbox,
                "Проверьте ответ персонажа. Если результат не подходит, скорректируйте параметры в том же пресете.",
                "Test a character response. If necessary, adjust the same preset."
            ),
        ],
        "sandbox" => &[
            step!(
                Sandbox,
                "Выберите персонажа и отправьте пробное сообщение. В инспекторе доступны сведения о сессии, действиях и отладке.",
                "Select a character and send a test message. The inspector exposes session information, actions and debugging."
            ),
            step!(
                Sandbox,
                "Откройте последний запрос в отладке, чтобы проверить контекст, запрос, ответ и сведения об использовании токенов. Доступные диагностические данные очищаются от секретов.",
                "Open the last request in Debug to inspect context, request, response and token usage. Available diagnostic data is redacted."
            ),
            step!(
                Characters,
                "История, память и инспектор данных доступны через настройки персонажа.",
                "History, memory and the data inspector are available in character settings."
            ),
            step!(
                Logs,
                "На странице логов можно просмотреть сообщения нативного приложения и ошибки.",
                "The Logs page shows native application messages and errors."
            ),
        ],
        "final" => &[
            step!(
                Home,
                "Для игры используйте лаунчер на главной странице: установите доступную Unity-версию или запустите уже установленную игру.",
                "Use the launcher on Home to install the available Unity release or start the installed game."
            ),
            step!(
                Sandbox,
                "Для общения в чате откройте Песочницу, выберите Миту и отправьте сообщение. Настроенный пресет будет использован согласно настройкам персонажа.",
                "For chat, open Sandbox, choose Mita and send a message. The configured preset is used according to the character's settings."
            ),
        ],
        _ => &[],
    }
}

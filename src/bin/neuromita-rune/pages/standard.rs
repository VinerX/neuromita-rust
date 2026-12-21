//! Standard settings pages; all writable controls address the existing Core owners.
use super::super::{settings_kit as sk, standard_state::{Number, ModelsEdit, StandardSurface, McpIntent}, features::standard_controls::{ControlEdit, MinigameField}, state::{Page,State}, strings, theme::*};
use neuromita::{localization::i18n, presentation::{ReleaseLoadState}, settings::{AppSettings,HistoryGenerationMode,HistoryQueryRole}, updater::check::{NativeUpdateResult as U,NativeDownloadResult as D}};
use rune::{El,col,row};
mod reminders;
mod beats;
mod web_tools;
pub(super) mod dataset;

fn local(s:&State,ru:&str,en:&str)->String{if s.locale.as_str()=="ru"{ru.into()}else{en.into()}}
fn section(s:&State,key:&'static str,title:String,description:String,icon:char,open:bool,body:El)->El{sk::collapsible(s,key,title,Some(description),icon,open,body)}
fn note(s:&State,ru:&str,en:&str)->El{sk::hint(local(s,ru,en))}
fn button(s:&State,key:&str,title:String,enabled:bool,action:impl Fn(&mut State)+'static)->El{sk::button_enabled(key,title,None,false,enabled&&(s.preview||s.engine_live()), std::convert::identity).on_press(move|s:&mut State|if enabled&&(s.preview||s.engine_live()){action(s)}).build()}
pub(super) fn control_toggle(s:&State,key:&str,title:String,description:Option<String>,on:bool,enabled:bool,surface:StandardSurface,edit:ControlEdit)->El {
    let stamp=s.standard_stamp(surface);
    let mut copy=col().grow(1.0).min_w(0.0).gap(2.0).child(sk::ink(title.clone()).wrap());
    if let Some(description)=description { copy=copy.child(sk::hint(description)); }
    row().w_full().min_h(26.0).items_center().gap(10.0).child(copy)
        .child(sk::switch_control(key,title,on,enabled&&s.standard_editable(),move|s|s.standard_control_at(stamp,edit)))
}
fn models_toggle(s:&State,key:&str,title:String,on:bool,enabled:bool,edit:ModelsEdit)->El {
    let stamp=s.standard_stamp(edit.surface());
    row().w_full().min_h(26.0).items_center().gap(10.0).child(sk::ink(title.clone()).grow(1.0).wrap())
        .child(sk::switch_control(key,title,on,enabled&&s.standard_editable(),move|s|s.models_edit_at(stamp,edit)))
}
pub(super) fn number(s:&State,f:Number,title:String)->El{
    let Some(read)=s.number_read(f)else{return sk::hint(s.t(strings::settings_waiting()));};
    let stamp=read.stamp;
    row().w_full().min_h(40.0).gap(10.0).items_center().child(sk::ink(title.clone()).grow(1.0).wrap())
        .child(sk::spinbox_scoped(read.editor,f.key(),&title,read.enabled,move|s:&mut State|s.standard_number_editor_at(stamp,f),move|s:&mut State,step|s.standard_number_at(stamp,f,step)))
}
fn dialogue_limit(s: &State, values: &AppSettings, field: Number, ru: &str, en: &str) -> El {
    let (min, max, _) = field.bounds();
    let title = format!("{} ({min}–{max})", local(s, ru, en));
    let control = col().w_full().child(number(s, field, title));
    let Some(read) = s.number_read(field) else { return control; };
    if !s.standard_editable() || !field.has_dialogue_draft(&read.editor.text, values) {
        return control;
    }
    let current = field.value(values);
    let hint = if read.enabled {
        local(s, &format!("Сейчас в настройках {current}. Нажмите Enter, чтобы применить ввод."),
            &format!("Current setting is {current}. Press Enter to apply your edit."))
    } else {
        local(s, &format!("В настройках осталось {current}. Ввод не применён."),
            &format!("The setting remains {current}. Your edit has not been applied."))
    };
    control.child(sk::hint(hint))
}

pub fn game(s:&State,v:&AppSettings)->El{
    let policy = v.minigames;
    let mut games = col().w_full().gap(8.0);
    for (field,key,ru,en) in [
        (MinigameField::Enabled,"minigames-enable","Включить игры","Enable games"),
        (MinigameField::Unity,"minigames-unity","Разрешить запуск игр при подключённом Unity","Allow new games while Unity is connected"),
        (MinigameField::Chess,"minigames-chess","Шахматы","Chess"),
        (MinigameField::SeaBattle,"minigames-sea","Морской бой","Sea Battle"),
    ] {
        let observed=field.checked(&policy);
        games=games.child(control_toggle(s,key,local(s,ru,en),None,observed,field.available(&policy),StandardSurface::Minigames,ControlEdit::Minigame{field,observed}));
    }
    let game_binding = s.settings_section_read("game-minigames", true).binding;
    let selection = s.selection;
    let owner = s.selection.map(|selection| s.t(neuromita::character::character_definition(selection.character).name));
    games=games.child(note(s,"Разрешения ограничивают новые партии. Уже начатые партии можно продолжать и завершать.","Permissions restrict new matches. Existing matches can still be played or closed."))
        .child(sk::value_row(local(s,"Персонаж Sandbox","Sandbox character"),owner.unwrap_or_else(||"—".into())))
        .child(row().w_full().gap(10.0)
            .child(button(s,"game-chess-open",local(s,"Шахматы","Chess"),s.engine_live()&&s.selection.is_some(),move|s|s.open_game_at(super::super::game_windows::Kind::Chess,game_binding,selection)))
            .child(button(s,"sea-open",local(s,"Морской бой","Sea Battle"),s.engine_live()&&s.selection.is_some(),move|s|s.open_game_at(super::super::game_windows::Kind::SeaBattle,game_binding,selection))));
    col().w_full().gap(12.0)
        .child(section(
            s, "game-mod", s.t(strings::settings_game_mod()),
            s.t(strings::settings_game_mod_hint()), '\u{f0b0}', true,
            col().gap(8.0)
                .child(control_toggle(s, "game-voice", s.t(strings::settings_game_voice()),
                    None, v.voice.in_game, true, StandardSurface::GameMod,
                    ControlEdit::GameVoice { observed: v.voice.in_game }))
                .child(control_toggle(s, "game-ignore-requests", s.t(strings::settings_ignore_requests()),
                    Some(s.t(strings::settings_ignore_requests_hint())), v.game_link.ignore_requests, true,
                    StandardSurface::GameMod, ControlEdit::IgnoreRequests { observed: v.game_link.ignore_requests }))
                .child(control_toggle(s, "desktop-allowed", s.t(strings::settings_desktop_allowed()),
                    None, v.game_link.desktop_allowed, true, StandardSurface::GameMod,
                    ControlEdit::DesktopAllowed { observed: v.game_link.desktop_allowed }))
                .child(control_toggle(s, "desktop-watch-allowed", s.t(strings::settings_desktop_watch_allowed()),
                    Some(s.t(strings::settings_desktop_watch_hint())), v.game_link.desktop_watch_allowed, true,
                    StandardSurface::GameMod, ControlEdit::DesktopWatchAllowed { observed: v.game_link.desktop_watch_allowed }))
        ))
        .child(section(s,"game-dialogues",local(s,"Диалоги","Dialogues"),local(s,"Автоматические разговоры персонажей и продолжения.","Automatic character dialogue and continuations."),'\u{f086}',false,col().gap(8.0)
            .child(control_toggle(s,"dialogue-automatic",local(s,"Автодиалоги между персонажами","Automatic dialogues between characters"),Some(local(s,"Разрешать Unity планировать следующие ходы после ответа Миты.","Allow Unity to schedule follow-up turns after a Mita reply.")),v.dialogue.automatic,true,StandardSurface::Dialogue,ControlEdit::AutomaticDialogue{observed:v.dialogue.automatic}))
            .child(dialogue_limit(s, v, Number::DialogueRounds, "Минимум кругов разговора", "Minimum conversation rounds"))
            .child(dialogue_limit(s, v, Number::DialogueChainTurns, "Предельное число ходов в цепочке", "Maximum turns in chain"))
            .child(note(s, "Круг задаёт по одному ходу каждой активной Мите. Прямые обращения между Митами могут добавить ходы. Общий предел включает первый ответ и завершает цепочку даже посреди круга. При 1 следующего автоматического хода нет.",
                "Each round aims for one turn per active Mita. Direct addresses can add turns. The chain limit includes the first reply and can end a round early. At 1, no automatic turn follows."))
            .child(dialogue_limit(s, v, Number::DialogueContinuations, "Продолжения одной Миты подряд", "Consecutive continuations by one Mita"))
            .child(note(s, "В Sandbox продолжения одной реплики считаются отдельно от ходов. 0 отключает продолжения, но другие Миты по-прежнему могут ответить. Выключение автодиалогов не запрещает продолжения.",
                "In Sandbox, continuations of a reply are counted separately from turns. At 0, other Mitas can still reply. Disabling automatic dialogue does not disable continuations."))))
        .child(section(s,"game-minigames",local(s,"Игры","Games"),local(s,"Включение и выбор доступных мини-игр с Митой.","Enable and choose available minigames with Mita."),'\u{f11b}',true,games))
        .child(section(s,"game-beat",local(s,"Бит-синхронизация","Beat synchronization"),local(s,"Синхронизация покачивания головы Миты с битами музыки.","Synchronize Mita's head movement with music beats."),'\u{f001}',false,beats::view(s,&v.beats)))
}
fn tools(s:&State,v:&AppSettings)->El{
    use super::super::features::web::ToolToggle;
    let p=&v.tools;let mut body=col().gap(8.0);
    for (field,key,ru,en) in [
        (ToolToggle::Enabled,"models-tools-enable","Вызов инструментов","Tool calls"),
        (ToolToggle::Calculator,"models-calculator","Калькулятор","Calculator"),
        (ToolToggle::MemorySearch,"models-memory-search","Поиск воспоминаний","Memory search"),
        (ToolToggle::WebSearch,"models-web-search","Поиск в интернете","Web search"),
        (ToolToggle::WebReader,"models-web-reader","Чтение страниц","Web reader"),
    ] {
        let observed=field.checked(p);
        body=body.child(models_toggle(s,key,local(s,ru,en),observed,field.available(p),ModelsEdit::Tools{field,observed}));
    }
    body.child(number(s,Number::ToolDepth,local(s,"Макс. глубина цепочки тулов","Maximum tool chain depth"))).child(sk::value_row(local(s,"Напоминания","Reminders"),local(s,if v.reminders.enabled{"Включено"}else{"Выключено"},if v.reminders.enabled{"Enabled"}else{"Disabled"}))).child(note(s,"Поиск и чтение требуют настроенного HTTPS endpoint и списка разрешённых хостов.","Search and reading require a configured HTTPS endpoint and explicit host allowlist."))
}

fn skills(s: &State, tools: &neuromita::generation::ToolSettings) -> El {
    use neuromita::generation_contract::SkillLoadingMode;
    use super::super::features::web::ToolToggle;

    let field = ToolToggle::LoadSkill;
    let observed = field.checked(tools);
    let stamp = s.standard_stamp(StandardSurface::Skills);
    let mode = tools.skill_loading_mode;
    let options = [
        (SkillLoadingMode::OnDemand, "models-skills-on-demand", "По запросу", "On demand"),
        (SkillLoadingMode::Eager, "models-skills-eager", "Всегда в промпте", "Always in prompt"),
    ];
    col().gap(8.0)
        .child(row().w_full().gap(6.0).children(options.into_iter().map(|(next, key, ru, en)| {
            sk::button_enabled(key, local(s, ru, en), None, mode == next,
                s.standard_editable() && mode != next, std::convert::identity)
                .on_press(move |s: &mut State| s.models_edit_at(stamp, ModelsEdit::SkillMode { observed: mode, next }))
                .build()
        })))
        .child(models_toggle(s, "models-skills-load", local(s, "Разрешить load_skill", "Enable load_skill"),
            observed, field.available(tools), ModelsEdit::Tools { field, observed }))
        .child(note(s,
            "Unity передаёт навыки текущей сцены. Загрузка по запросу требует включённых инструментов.",
            "Unity supplies skills for the active scene. On-demand loading requires tool calls."))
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
        if reranker { knowledge.reranker.as_ref().map(|rank| &rank.model) } else { Some(&knowledge.embedding) }
    });
    let models = s.model_catalog().knowledge_choices(service);
    let current = models.iter().find(|choice| Some(&choice.reference) == selected);
    let Some(picker)=s.knowledge_picker_read(service) else { return rune::el(); };
    let stamp=picker.stamp;
    let options = models.iter().map(|choice| ComboboxOption::new(&choice.key, &choice.title)).collect::<Vec<_>>();
    let loading = sk::worker_choices_loading(s);
    let trigger_key = format!("{key}-value-trigger");
    let trigger = if loading {
        sk::loading_field_trigger(s, &trigger_key)
    } else {
        let value = current.map(|choice| choice.title.clone()).unwrap_or_else(|| {
            if models.is_empty() && s.model_catalog().catalog_observation().error().is_some() {
                s.t(strings::settings_choices_unavailable())
            } else if let Some(selected) = selected {
                selected.model_id.clone()
            } else if models.is_empty() {
                local(s, "Нет установленных моделей", "No installed models")
            } else {
                s.t(strings::ref_voice_local_choose())
            }
        });
        sk::field_trigger(s, &trigger_key, value, None)
    };
    sk::field_row(title.into(), crate::desktop::components::scoped_combobox::View {
        key, title:title.into(), search:local(s,"Поиск моделей","Search models"), empty:s.t(strings::hub_empty_filter()),
        current:current.map(|choice|choice.key.clone()), options, trigger, width:300.0, max_height:280.0,
        disabled:!picker.enabled, render_option:None,
    }.build(picker.picker, move|s:&mut State|s.knowledge_picker_at(stamp,service), move|s:&mut State,id,_| {
        if let Some(choice)=models.iter().find(|choice|choice.key==id) { s.choose_knowledge_model(stamp,service,&choice.reference); }
    }, &super::super::theme::kit(), layer))

}

fn knowledge_policy(s: &State, selection: &neuromita::settings::NativeKnowledgeSelection) -> El {
    use neuromita::retrieval_contract::FusionMode;
    let stamp = s.standard_stamp(StandardSurface::Rag);
    let enabled = s.standard_editable() && !s.hub.busy();
    let modes = [
        (FusionMode::VectorOnly, "vector", "Векторный", "Vector"),
        (FusionMode::Union, "union", "Объединение", "Union"),
        (FusionMode::Intersect { min_methods: 2, require_vector: true }, "intersect", "Пересечение", "Intersection"),
        (FusionMode::TwoStage, "two-stage", "Два этапа", "Two-stage"),
        (FusionMode::Rrf { k: 60 }, "rrf", "RRF", "RRF"),
    ];
    let mut body = col().w_full().gap(8.0)
        .child(sk::ink(local(s, "Стратегия объединения результатов", "Result fusion strategy")))
        .child(row().w_full().gap(6.0).children(modes.into_iter().map(|(fusion, key, ru, en)| {
            let selected = std::mem::discriminant(&selection.fusion) == std::mem::discriminant(&fusion);
            let expected = selection.clone();
            let next = neuromita::settings::NativeKnowledgeSelection { fusion, ..selection.clone() };
            sk::button_enabled(&format!("rag-fusion-{key}"), local(s, ru, en), None, selected, enabled && !selected, std::convert::identity)
                .on_press(move |s: &mut State| s.configure_knowledge_at(stamp, &expected, next.clone())).build()
        })))
        .child(number(s, Number::RagCache, local(s, "Размер кеша эмбеддингов", "Embedding cache entries")));
    match selection.fusion {
        FusionMode::Rrf { .. } => {
            body = body.child(number(s, Number::RagRrfK, local(s, "Константа ранжирования RRF", "RRF rank constant")));
        }
        FusionMode::Intersect { min_methods, require_vector } => {
            let expected = selection.clone();
            let next = neuromita::settings::NativeKnowledgeSelection {
                fusion: FusionMode::Intersect { min_methods, require_vector: !require_vector },
                ..selection.clone()
            };
            let title = local(s, "Требовать совпадение в векторном поиске", "Require a vector match");
            body = body
                .child(number(s, Number::RagMinMethods, local(s, "Минимум совпавших методов", "Minimum matching methods")))
                .child(row().w_full().items_center().gap(10.0)
                    .child(sk::ink(title.clone()).grow(1.0).wrap())
                    .child(sk::switch_control("rag-require-vector", title, require_vector, enabled,
                        move |s| s.configure_knowledge_at(stamp, &expected, next.clone()))));
        }
        _ => {}
    }
    if selection.reranker.is_some() {
        let expected = selection.clone();
        let next = neuromita::settings::NativeKnowledgeSelection { reranker: None, ..selection.clone() };
        body = body
            .child(number(s, Number::RagRerankWeight, local(s, "Вес reranker (0–1)", "Reranker weight (0–1)")))
            .child(number(s, Number::RagRerankLimit, local(s, "Кандидатов для reranker", "Reranker candidates")))
            .child(button(s, "rag-disable-reranker", local(s, "Отключить reranker", "Disable reranker"), enabled,
                move |s| s.configure_knowledge_at(stamp, &expected, next.clone())));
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
        local(s, "Настраивать хвост запроса RAG", "Customize the RAG query tail"),
        configured,
        enabled,
        ModelsEdit::QueryTailEnabled { observed: configured },
    ));
    if let Some(tail) = history.query_tail {
        let options = [
            (HistoryQueryRole::Player, "player", "Игрок", "Player"),
            (HistoryQueryRole::Conversation, "conversation", "Игрок и Мита", "Player and Mita"),
            (HistoryQueryRole::Assistant, "assistant", "Мита", "Mita"),
        ];
        body = body
            .child(number(s, Number::RagTailMessages, local(s, "Недавние реплики в запросе", "Recent messages in query")))
            .child(number(s, Number::RagTailChars, local(s, "Символов на реплику", "Characters per message")))
            .child(sk::ink(local(s, "Чьи реплики добавлять", "Which messages to include")))
            .child(row().w_full().gap(6.0).children(options.into_iter().map(|(role, key, ru, en)| {
                let stamp = s.standard_stamp(StandardSurface::Rag);
                let selected = role == tail.role;
                let edit = ModelsEdit::QueryTailRole { observed: tail.role, next: role };
                sk::button_enabled(
                    &format!("rag-tail-{key}"), local(s, ru, en), None, selected,
                    enabled && s.standard_editable() && tail.messages > 0 && !selected,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| s.models_edit_at(stamp, edit))
                .build()
            })));
    }
    body
}

pub fn models(s:&State,v:&AppSettings,layer:&mut Vec<El>)->El{
    let history=v.history_generation;let stamp=s.standard_stamp(StandardSurface::Rag);let modes=[(HistoryGenerationMode::Off,"Off"),(HistoryGenerationMode::Keyword,"Keyword"),(HistoryGenerationMode::Fts,"FTS"),(HistoryGenerationMode::Vector,"Vector"),(HistoryGenerationMode::Fusion,"Fusion")];
    let rag=col().gap(8.0).child(sk::ink(local(s,"Режим поиска по истории","History retrieval mode"))).child(row().gap(6.0).children(modes.into_iter().map(|(mode,title)|{let available=s.standard_editable()&&super::super::features::knowledge::KnowledgeFeature::mode_available(mode,history.mode,v.native_knowledge.0.is_some());sk::button_enabled(&format!("models-rag-{title}"),title.into(),None,mode==history.mode,available, std::convert::identity).on_press(move|s:&mut State|if available{s.knowledge_mode_at(stamp,history.mode,mode);}).build()})))
        .child(number(s,Number::Results,local(s,"Макс. результатов RAG","Maximum RAG results")))
        .child(number(s,Number::Content,local(s,"Символов на результат","Characters per result")))
        .child(number(s,Number::Window,local(s,"Активные сообщения","Active messages")))
        .child(history_query_tail(s, v))
        .child(knowledge_model(s, v, neuromita::ai_runtime::AiService::Embedding, layer))
        .child(knowledge_model(s, v, neuromita::ai_runtime::AiService::Reranker, layer))
        .child(v.native_knowledge.0.as_ref().map(|selection| knowledge_policy(s, selection)).unwrap_or_else(rune::el))
        .child(if s.hub.busy() { note(s, "Применение модели или параметров…", "Applying model or settings…") }
            else if let Some(error) = &s.hub.error { sk::hint(error.clone()) } else { rune::el() })
        .child(button(s,"models-open-hub","AI Hub".into(),true,|s|s.navigate(Page::AiHub)));
    col().w_full().gap(12.0)
        .child(section(s,"models-request",local(s,"Поведение запросов","Request behavior"),local(s,"Поведение запросов и работа инструментов. Параметры генерации — в API-пресете.","Request behavior and tools. Generation parameters belong to API presets."),'\u{f085}',true,tools(s,v)))
        .child(section(s, "models-skills", local(s, "Навыки (Skills)", "Skills"),
            local(s, "Инструкции для игровых механик текущей сцены.", "Instructions for active scene mechanics."),
            '\u{f12e}', true, skills(s, &v.tools)))
        .child(section(s,"models-reactions",local(s,"Настройки реакций","Reaction settings"),local(s,"Провайдеры Reply, React и Initiate назначаются персонажу.","Reply, React and Initiate providers are assigned per character."),'\u{f0e7}',false,button(s,"models-open-characters",local(s,"Настроить персонажей","Configure characters"),true,|s|s.select_settings_tab(super::super::settings_state::Tab::Section(neuromita::settings::SettingsArea::Characters)))))
        .child(section(s,"models-memory",local(s,"Память","Memory"),local(s,"Управление тем, что персонаж запоминает.","Manage what the character remembers."),'\u{f004}',true,col().gap(8.0).child(models_toggle(s,"models-dedup",local(s,"Дедуп при добавлении","Deduplicate on add"),v.memory.model_add_dedup_enabled,true,ModelsEdit::MemoryDedup{observed:v.memory.model_add_dedup_enabled})).child(note(s,"Только воспоминания, предложенные моделью; ручной редактор не затрагивается.","Only model-proposed memories are affected; manual edits are unchanged.")).child(number(s,Number::Dedup,local(s,"Порог дедупа (0.5–1.0)","Dedup threshold (0.5–1.0)")))))
        .child(section(s,"models-web",local(s,"Веб-инструменты","Web tools"),local(s,"Адрес поиска и разрешённые домены чтения.","Search endpoint and allowed reader domains."),'\u{f0ac}',false,web_tools::view(s,&v.tools)))
        .child(section(s,"models-reminders",local(s,"Напоминания","Reminders"),local(s,"Планирование и локальное время.","Scheduling and local time."),'\u{f0f3}',false,reminders::view(s,&v.reminders)))
        .child(section(s,"models-rag",local(s,"RAG и эмбеддинги","RAG and embeddings"),local(s,"Поиск по истории и подключённые семантические модели.","History retrieval and configured semantic models."),'\u{f1c0}',true,rag))
}
fn camera_selector(s:&State,v:&AppSettings,ready:bool,layer:&mut Vec<El>)->El {
    use rune_kit::ComboboxOption;
    let inventory=s.capture_view();
    let receipt=inventory.map(|v|v.camera_inventory);
    let epoch=s.navigation_epoch();
    let mount=s.camera_surface_epoch();
    let mut options=vec![ComboboxOption::new("none",local(s,"Не выбрана","Not selected"))];
    if let Some(view)=inventory {
        for (index,name) in view.cameras.iter().enumerate() {
            let duplicates=view.cameras.iter().filter(|n|*n==name).count();
            let title=if duplicates>1 {format!("{name} ({})",index+1)}else{name.clone()};
            options.push(ComboboxOption::new(index.to_string(),title));
        }
    }
    let selected=v.capture.camera.device_id.as_deref();
    let index=selected.and_then(|id|inventory.and_then(|view|view.camera_index(id)));
    let current=index.map(|i|i.to_string()).or_else(||selected.is_none().then(||"none".into()));
    let shown=index.and_then(|i|options.get(i+1)).map(|o|o.label.clone()).unwrap_or_else(||local(s,if selected.is_some(){"Выбранная камера недоступна"}else{"Не выбрана"},if selected.is_some(){"Selected camera unavailable"}else{"Not selected"}));
    let enabled=ready&&s.camera_picker_enabled(epoch)&&receipt.is_some();
    crate::desktop::components::scoped_combobox::View {
        key: "capture-camera", title: local(s,"Камера","Camera"),
        search: s.t(strings::asr_search_devices()), empty: s.t(strings::hub_empty_filter()),
        current, options, trigger: sk::field_trigger(s,"capture-camera-value",shown,None).w_full(),
        width: 300.0, max_height: 240.0, disabled: !enabled, render_option: None,
    }.build(s.camera_picker_binding(),
        move|s:&mut State|s.camera_picker_at(epoch,mount,receipt?),
        move|s:&mut State,id,_|{
            let Some(inventory)=receipt else {return;};
            let index=if id=="none" { None } else { let Ok(i)=id.parse::<usize>() else {return;}; Some(i) };
            s.choose_camera_at(epoch,mount,inventory,index);
        },&sk::form_kit(),layer)
}
pub fn images(s:&State,v:&AppSettings,layer:&mut Vec<El>)->El{
    let cap=s.capture_view();let ready=s.camera_controls_ready();
    let epoch=s.navigation_epoch();
    let mount=s.camera_surface_epoch();
    use super::super::features::standard_controls::GameCameraField;
    let camera_policy=v.capture.game_camera;
    let camera_enabled = v.capture.effective_game_camera().enabled;
    let screen = col().gap(8.0)
        .child(control_toggle(s,"images-screen-allowed",local(s,"Разрешить снимки экрана","Allow screenshots"),None,v.capture.screen_allowed,true,StandardSurface::Screen,ControlEdit::Screen{observed:v.capture.screen_allowed}))
        .child(control_toggle(s, "images-screen-on-send", local(s, "Прикладывать снимок экрана к сообщению", "Attach a screenshot when sending"),
            Some(local(s, "При отправке текста из песочницы свежий снимок передаётся выбранной модели.", "When you send text from Sandbox, a fresh screenshot is sent to the selected model.")),
            v.capture.screen_on_send, v.capture.screen_allowed, StandardSurface::Screen, ControlEdit::ScreenOnSend { observed: v.capture.screen_on_send }))
        .child(number(s,Number::ScreenQuality,local(s,"Качество JPEG (%)","JPEG quality (%)")))
        .child(number(s,Number::ScreenWidth,local(s,"Макс. ширина кадра","Maximum frame width")))
        .child(number(s,Number::ScreenHeight,local(s,"Макс. высота кадра","Maximum frame height")));
    let camera=col().gap(8.0)
        .child(control_toggle(s,"images-webcam-allowed",local(s,"Разрешить снимки камеры","Allow webcam snapshots"),None,v.capture.webcam_allowed,true,StandardSurface::Webcam,ControlEdit::Webcam{observed:v.capture.webcam_allowed}))
        .child(sk::field_row(local(s,"Камера","Camera"),camera_selector(s,v,ready,layer)))
        .child(number(s,Number::WebcamQuality,local(s,"Качество JPEG (%)","JPEG quality (%)")))
        .child(number(s,Number::WebcamWidth,local(s,"Макс. ширина кадра","Maximum frame width")))
        .child(number(s,Number::WebcamHeight,local(s,"Макс. высота кадра","Maximum frame height")))
        .child(button(s,"images-refresh-cameras",local(s,"Обновить список","Refresh list"),ready,move|s|s.refresh_cameras_at(epoch,mount)))
        .children(cap.filter(|v|!v.status.is_empty()).map(|v|sk::hint(&v.status)));
    let game_camera=col().gap(8.0)
        .child(control_toggle(s,"game-images-enable",local(s,"Разрешить игровые изображения","Allow game images"),None,v.capture.game_images_allowed,true,StandardSurface::GameCamera,ControlEdit::GameImages{observed:v.capture.game_images_allowed}))
        .child(control_toggle(s,"game-camera-enable",local(s,"Камера Миты","Mita camera"),None,camera_policy.enabled,v.capture.game_images_allowed,StandardSurface::GameCamera,ControlEdit::GameCamera{field:GameCameraField::Enabled,observed:camera_policy.enabled}))
        .child(control_toggle(s,"game-camera-continuous",local(s,"Непрерывный захват","Continuous capture"),None,camera_policy.continuous,camera_enabled,StandardSurface::GameCamera,ControlEdit::GameCamera{field:GameCameraField::Continuous,observed:camera_policy.continuous}))
        .child(control_toggle(s,"game-camera-on-demand",local(s,"Снимки по запросу","On-demand snapshots"),None,camera_policy.on_demand,camera_enabled,StandardSurface::GameCamera,ControlEdit::GameCamera{field:GameCameraField::OnDemand,observed:camera_policy.on_demand}))
        .child(number(s, Number::GameCameraInterval, local(s, "Интервал захвата (мс)", "Capture interval (ms)")))
        .child(number(s, Number::GameCameraBuffer, local(s, "Макс. кадров в буфере", "Maximum buffered frames")))
        .child(number(s, Number::GameCameraFrames, local(s, "Макс. кадров на запрос", "Maximum frames per request")))
        .child(number(s, Number::GameCameraQuality, local(s, "Качество JPEG (%)", "JPEG quality (%)")));
    col().w_full().gap(12.0)
        .child(section(s,"images-screen",local(s,"Экран","Screen"),local(s,"Параметры снимков экрана в Песочнице.","Screenshot options in Sandbox."),'\u{f108}',true,screen))
        .child(section(s,"images-camera",local(s,"Веб-камера","Webcam"),local(s,"Устройство для ручного кадра в Песочнице.","Device for manual snapshots in Sandbox."),'\u{f030}',true,camera))
        .child(section(s,"images-mita",local(s,"Игровые изображения","Game images"),local(s,"Кадры телевизора и камера Миты.","TV frames and Mita camera."),'\u{f03d}',false,game_camera))
}
fn update_status(s:&State,r:&Result<U,String>)->String{match r{Ok(U::NotPublished)=>local(s,"Обновление пока не опубликовано.","No update has been published."),Ok(U::UnsupportedPlatform)=>local(s,"Платформа не поддерживается.","Unsupported platform."),Ok(U::NoCompatibleArtifact{tag})=>format!("{tag}: {}",local(s,"нет проверяемого пакета для этой платформы","no verifiable package for this platform")),Ok(U::UncomparableVersion{tag})=>format!("{tag}: {}",local(s,"версия несопоставима","version cannot be compared")),Ok(U::Current{tag})=>format!("{tag}: {}",local(s,"версия актуальна","up to date")),Ok(U::OlderPublished{tag})=>format!("{tag}: {}",local(s,"релиз старее установленного","published release is older")),Ok(U::Available{tag,asset_name})=>format!("{tag} · {asset_name}"),Err(e)=>e.clone()}}
pub fn updates(s:&State)->El{
    use crate::desktop::{features::releases::Surface, release_state::ReleaseIntent};
    let Some(feed)=s.release_read(Surface::Updates) else { return rune::el(); };
    let binding=feed.binding;
    use crate::desktop::features::native_update::{Action, Operation};
    let u=s.updater_read();
    let scope=u.scope;
    let status=if matches!(u.pending,Some(Operation::Prepare(_))){local(s,"Подготовка проверенного пакета…","Preparing verified package…")}else if matches!(u.pending,Some(Operation::Check(_))){local(s,"Проверка релиза…","Checking release…")}else if matches!(u.pending,Some(Operation::Download(_))){local(s,"Проверенное скачивание…","Downloading and verifying…")}else{u.checked.map(|r|update_status(s,r)).unwrap_or_else(||local(s,"Проверка ещё не выполнялась.","Not checked yet."))};
    let mut native=col().gap(8.0).child(sk::value_row(local(s,"Установленная версия","Installed version"),format!("v{}",neuromita::version::VERSION))).child(sk::operation_feedback("updates-check-feedback", Some((status, MUTED)))).child(row().gap(8.0).child(button(s,"updates-check",local(s,"Проверить обновления","Check for updates"),u.can_check,move|s|s.updater_action(scope,Action::Check))).child(button(s,"updates-download",local(s,"Скачать","Download"),u.can_download,move|s|s.updater_action(scope,Action::Download))));
    native=native.child(sk::operation_feedback("updates-download-feedback", u.download.map(|result| (match result{Ok(D::Verified{tag,asset_name,size,..})=>format!("{tag} · {asset_name} · {size} B — {}",local(s,"Скачано и проверено. Можно установить.","Downloaded and verified. Ready to install.")),Ok(D::NotEligible(r))=>update_status(s,&Ok(r.clone())),Err(e)=>e.clone()}, if result.is_err() { DANGER } else { MUTED }))));
    native=native.child(button(s,"updates-install",local(s,"Установить и перезапустить","Install and restart"),u.can_install&&u.review.is_none(),move|s|s.updater_action(scope,Action::Review)));
    if let Some(D::Verified{tag,asset_name,size,..}) = u.review {
        native=native.child(sk::hint(format!("{tag} · {asset_name} · {size} B"))).child(note(s,"Чтобы установить обновление, приложение закроется. Сохраните незавершённые изменения. Продолжить?","The app will close to install the update. Save any unfinished work. Continue?"))
            .child(row().gap(8.0).child(button(s,"updates-install-confirm",local(s,"Подтвердить","Confirm"),u.can_install,move|s|s.updater_action(scope,Action::Confirm))).child(button(s,"updates-install-cancel",local(s,"Отмена","Cancel"),true,move|s|s.updater_action(scope,Action::Cancel))));
    }
    native=native.child(sk::operation_feedback("updates-install-feedback",
        u.error.map(|error| (error.to_owned(), DANGER))));
    let mut releases=col().gap(8.0).child(row().gap(8.0).child(sk::button_enabled("updates-feed-refresh",local(s,"Обновить список","Refresh list"),None,false,feed.can_refresh,std::convert::identity).on_press(move|s:&mut State,tx:&mut rune::Tx|s.release_intent(binding,ReleaseIntent::Refresh,tx)).build()).child(sk::button_enabled("updates-feed-open",local(s,"Все релизы","All releases"),None,false,feed.can_browse,std::convert::identity).on_press(move|s:&mut State,tx:&mut rune::Tx|s.release_intent(binding,ReleaseIntent::BrowseAll,tx)).build()));
    releases = releases.child(sk::operation_feedback("updates-feed-feedback",
        match feed.state {
            ReleaseLoadState::Failed(error) => Some((error.to_string(), DANGER)),
            _ => None,
        }));
    for r in feed.records.iter(){let id=r.id.clone();releases=releases.child(row().key(format!("updates-release-row-{}",r.id)).gap(8.0).items_center().child(sk::ink(&r.title).grow(1.0).wrap()).child(sk::hint(&r.date)).child(sk::button(&format!("updates-release-{}",r.id),s.t(strings::releases_open()),None,false, std::convert::identity).on_press(move|s:&mut State,tx: &mut rune::Tx|s.release_intent(binding,ReleaseIntent::Open(&id),tx)).build()));}
    col().w_full().gap(12.0).child(section(s,"updates-native",local(s,"Обновление приложения","App update"),local(s,"Проверка, скачивание и установка новой версии.","Check for, download, and install a new version."),'\u{f2f1}',true,native.child(note(s,"Если папка данных перенесена, обновите приложение вручную.","If you moved the app’s data folder, update the app manually.")))).child(section(s,"updates-feed",local(s,"История релизов","Release history"),local(s,"Лента релизов проекта.","Project release feed."),'\u{f1da}',true,releases))
}
pub fn mcp(s:&State)->El{
    use super::super::features::mcp::Field;
    let read=s.mcp_read();
    let binding=read.binding;
    let mut body=col().w_full().gap(10.0);
    for (field,key,name,on) in [(Field::Enabled,"mcp-enable",s.t(i18n("settings.mcp.enable", "Включить MCP")),read.enabled),(Field::Write,"mcp-write",s.t(i18n("settings.mcp.write", "Разрешить изменение данных")),read.write),(Field::Content,"mcp-content",s.t(i18n("settings.mcp.content", "Разрешить чтение содержимого")),read.content)]{
        body=body.child(row().w_full().min_h(30.0).items_center().child(sk::ink(name.clone()).grow(1.0).wrap()).child(sk::switch_control(key,name,on,read.editable,move|s|s.mcp_toggle(binding,field,on))));
        if matches!(field,Field::Enabled){body=body.child(sk::field_row("HTTP URL".into(),sk::line_edit_opt(read.endpoint,"mcp-endpoint","HTTP URL","http://127.0.0.1:8766/mcp".into(),read.editable,move|s:&mut State|s.mcp_editor(binding))));}
    }
    if let Some(v)=read.status {let endpoint=v.endpoint.clone();body=body.child(row().w_full().items_center().gap(8.0).child(sk::status_pill("mcp-status",format!("{} {}",if v.active{s.t(i18n("settings.mcp.active", "Активен"))}else{s.t(i18n("settings.mcp.inactive", "Неактивен"))},v.endpoint),if v.active{SUCCESS}else{MUTED}).grow(1.0).min_w(0.0)).child(sk::button_enabled("mcp-copy",local(s,"Копировать URL","Copy URL"),None,false,!v.endpoint.is_empty(),std::convert::identity).on_press(move|s:&mut State,tx:&mut rune::Tx|s.mcp_intent(binding,McpIntent::Copy(endpoint.clone()),tx)).build()));}
    body=body.child(sk::operation_feedback("mcp-operation-feedback",read.status.and_then(|status|status.error.as_ref()).map(|error|(error.to_string(),DANGER))));
    if read.conflict {body=body.child(note(s,"Настройки MCP изменены извне. Обновите черновик.","MCP settings changed externally. Reload the draft."));}
    if !read.valid {body=body.child(note(s,"Допустим HTTP loopback IP с явным портом и путём.","Use an HTTP loopback IP with an explicit port and path."));}
    body.child(row().gap(8.0).child(sk::button_enabled("mcp-reset",local(s,"Сбросить","Reset"),None,false,read.can_reset,std::convert::identity).on_press(move|s:&mut State,tx:&mut rune::Tx|s.mcp_intent(binding,McpIntent::Reset,tx)).build()).child(sk::button_enabled("mcp-apply",s.t(i18n("settings.mcp.apply", "Применить")),None,true,read.can_save,std::convert::identity).on_press(move|s:&mut State,tx:&mut rune::Tx|s.mcp_intent(binding,McpIntent::Save,tx)).build()))
}
pub fn data(s:&State)->El{col().w_full().gap(12.0).child(section(s,"dataset",local(s,"Сбор данных","Data collection"),local(s,"Наборы данных для дообучения.","Datasets for fine-tuning."),'\u{f1c0}',true,dataset::view(s)))}

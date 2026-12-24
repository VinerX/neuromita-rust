use super::{HistoryGenerationMode, Number, State, i18n};

pub(super) fn mode(s: &State, mode: HistoryGenerationMode) -> String {
    s.t(match mode {
        HistoryGenerationMode::Off => i18n("rune.help.off", "Старые реплики не ищутся специально. Это не удаляет историю и не отключает всю память Миты."),
        HistoryGenerationMode::KeywordFts => i18n("rune.help.keyword-fts","Объединяет совпадения по ключевым словам и полнотекстовому индексу в истории и памяти. Модель поиска не нужна."),
        HistoryGenerationMode::Keyword => i18n("rune.help.keyword", "Ищет слова из текущего разговора в старых репликах. Подходит для имён и конкретных названий. Модель поиска не нужна."),
        HistoryGenerationMode::Fts => i18n("rune.help.fts", "Полнотекстовый поиск по индексу слов. Помогает найти фразу, если помнишь её формулировку."),
        HistoryGenerationMode::Vector => i18n("rune.help.vector", "Ищет близкие по смыслу реплики, даже если слова отличаются. Нужна модель Embedding."),
        HistoryGenerationMode::Fusion | HistoryGenerationMode::VectorFts | HistoryGenerationMode::VectorKeywordFts => i18n("rune.help.fusion", "Совмещает поиск по словам и по смыслу. Подходит, когда важны и точные имена, и общий смысл разговора. Нужна модель Embedding."),
    })
}

pub(super) fn number(s: &State, field: Number) -> Option<String> {
    Some(s.t(match field {
        Number::Window => i18n("rune.help.window", "Сколько недавних сообщений оставить в разговоре при поиске по архиву. Это число сообщений, не пар вопрос–ответ. Более старые реплики можно найти через RAG."),
        Number::Results => i18n("rune.help.results", "Сколько найденных фрагментов можно добавить в запрос. Чем больше фрагментов, тем больше места занимает память."),
        Number::Content => i18n("rune.help.content", "Ограничивает длину каждого найденного фрагмента в запросе. Оригинал в истории остаётся целым."),
        Number::RagCache => i18n("rune.help.ragcache", "Сколько уже рассчитанных векторов хранить для повторного поиска. Увеличение кеша расходует больше оперативной памяти."),
        Number::RagRerankWeight => i18n("rune.help.ragrerankweight", "Насколько вторая модель влияет на итоговый порядок найденных фрагментов. Чем выше значение, тем больше её влияние."),
        Number::RagRerankLimit => i18n("rune.help.ragreranklimit", "Сколько кандидатов повторно проверить. Больший список может улучшить отбор, но увеличивает время ответа."),
        Number::RagRrfK => i18n("rune.help.ragrrfk", "RRF объединяет списки по месту каждого результата. Чем меньше число, тем сильнее преимущество первых мест."),
        Number::RagMinMethods => i18n("rune.help.ragminmethods", "Сколько способов поиска должны независимо найти фрагмент, чтобы он прошёл отбор."),
        Number::RagTailMessages => i18n("rune.help.ragtailmessages", "Сколько последних реплик использовать для поиска. Это помогает понять короткие ответы вроде «а потом?»."),
        Number::RagTailChars => i18n("rune.help.ragtailchars", "Сколько символов недавнего разговора использовать для поиска. История не меняется."),
        _ => return None,
    }))
}

pub(super) fn policy(s: &State, mode: neuromita::retrieval_contract::FusionMode) -> String {
    use neuromita::retrieval_contract::FusionMode;
    s.t(match mode {
        FusionMode::VectorOnly => i18n("rune.help.policy-vectoronly", "Только совпадения по смыслу, в порядке векторного поиска."),
        FusionMode::Union => i18n("rune.help.policy-union", "Берёт совпадения из всех списков. Достаточно одного метода поиска."),
        FusionMode::Intersect { .. } => i18n("rune.help.policy-intersect", "Оставляет фрагменты, найденные несколькими способами. Полезно, если лишних результатов много."),
        FusionMode::TwoStage | FusionMode::TwoStageOrUnion => i18n("rune.help.policy-twostage", "Сначала отбирает совпадения по смыслу. Подключённая вторая модель может уточнить их порядок."),
        FusionMode::Rrf { .. } => i18n("rune.help.policy-rrf", "Сравнивает позиции в списках. Фрагмент, найденный несколькими способами, может подняться выше."),
    })
}

pub(super) fn model(s: &State, reranker: bool) -> String {
    s.t(if reranker {
        i18n("rune.help.reranker", "Повторно читает лучшие совпадения и уточняет их порядок перед отправкой Мите. Может замедлить ответ.")
    } else {
        i18n("rune.help.embedding", "Эта модель превращает текст в числа для сравнения по смыслу. Она не пишет ответы Миты.")
    })
}

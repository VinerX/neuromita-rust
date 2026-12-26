use super::*;
use crate::desktop::standard_state::{RetrievalProfileAction as Action, StandardStamp};
pub(super) fn panel(s: &State, v: &AppSettings, stamp: StandardStamp) -> El {
    let current = v.history_generation;
    let draft = s.rag_name();
    let name = draft.text.trim().to_owned();
    let editable = s.standard_editable();
    let save = editable
        && v.retrieval_profiles
            .with_new_profile(&name, current)
            .is_some();
    let native = v.native_knowledge.0.as_ref();
    let mut combinations = row().gap(6.0);
    for (id, label, mode, links, rerank) in [
        (
            "lexical",
            String::from("Keyword + FTS"),
            HistoryGenerationMode::KeywordFts,
            false,
            false,
        ),
        (
            "links",
            s.t(i18n("rune.rag.links", "Граф")).to_string(),
            HistoryGenerationMode::KeywordFts,
            true,
            false,
        ),
        (
            "vector",
            String::from("+ Vector"),
            HistoryGenerationMode::VectorKeywordFts,
            false,
            false,
        ),
        (
            "rerank",
            String::from("+ Vector + reranker"),
            HistoryGenerationMode::VectorKeywordFts,
            false,
            true,
        ),
    ] {
        let next = neuromita::settings::HistoryGenerationSettings {
            mode,
            use_relations: links,
            inline_graph: links,
            use_reranker: rerank,
            use_rrf: false,
            ..current
        };
        let available = editable
            && current != next
            && (!mode.vector()
                || native.is_some_and(|models| !rerank || models.reranker.is_some()));
        combinations = combinations.child(
            sk::button_enabled(
                &format!("rag-combination-{id}"),
                label,
                None,
                current == next,
                available,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                if available {
                    s.knowledge_policy_at(stamp, current, next);
                }
            })
            .build(),
        );
    }
    let mut panel = col().gap(6.0)
        .child(sk::ink(s.t(i18n("rune.rag.combinations","Сочетания методов"))))
        .child(combinations)
        .child(sk::hint(s.t(i18n("rune.rag.quick-help","Основа — Keyword + FTS без RRF. «Граф» включает поиск и извлечение связей из новых воспоминаний. Для Vector и reranker сначала выберите модели ниже. Источники и лимиты сохранятся."))).wrap());
    for (index, (title, &saved)) in v.retrieval_profiles.0.iter().enumerate() {
        let active = saved == current;
        let loadable =
            editable && !active && (!saved.mode.vector() || v.native_knowledge.0.is_some());
        let load = title.clone();
        let remove = title.clone();
        panel = panel.child(
            row()
                .gap(6.0)
                .child(
                    sk::button_enabled(
                        &format!("rag-profile-load-{index}"),
                        title.clone(),
                        None,
                        active,
                        loadable,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.rag_profiles_at(stamp, current, &load, Action::Load(saved))
                    })
                    .build(),
                )
                .child(
                    sk::button_enabled(
                        &format!("rag-profile-delete-{index}"),
                        s.t(i18n("rune.standard.rag-profiles.delete", "Удалить")),
                        None,
                        false,
                        editable,
                        std::convert::identity,
                    )
                    .on_press(move |s: &mut State| {
                        s.rag_profiles_at(stamp, current, &remove, Action::Remove(saved))
                    })
                    .build(),
                ),
        );
    }
    let label = s.t(i18n(
        "rune.standard.rag-profiles.search-profile",
        "Профиль поиска",
    ));
    panel.child(sk::field_row(label.clone(),sk::line_edit_opt(draft,"rag-profile-name",&label,s.t(i18n("rune.standard.rag-profiles.profile-name", "Название профиля")),editable,move |s:&mut State|s.rag_name_at(stamp))))
        .child(sk::button_enabled("rag-profile-save",s.t(i18n("rune.standard.rag-profiles.save-current-search-settings", "Сохранить текущие параметры поиска")),None,false,save,std::convert::identity)
        .on_press(move|s:&mut State|s.rag_profiles_at(stamp,current,&name,Action::Save)).build())
        .child(sk::hint(s.t(i18n("rune.standard.rag-profiles.description", "Профиль хранит методы поиска, лимиты, контекст запроса и продолжение темы. Модели выбираются отдельно."))).wrap())
}

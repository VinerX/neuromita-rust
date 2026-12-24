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
    let mut panel = col().gap(6.0);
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
                        local(s, "Удалить", "Delete"),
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
    let label = local(s, "Профиль поиска", "Search profile");
    panel.child(sk::field_row(label.clone(),sk::line_edit_opt(draft,"rag-profile-name",&label,local(s,"Название профиля","Profile name"),editable,move |s:&mut State|s.rag_name_at(stamp))))
        .child(sk::button_enabled("rag-profile-save",local(s,"Сохранить текущие параметры поиска","Save current search settings"),None,false,save,std::convert::identity)
        .on_press(move|s:&mut State|s.rag_profiles_at(stamp,current,&name,Action::Save)).build())
        .child(sk::hint(local(s,"Профиль хранит методы поиска, лимиты, контекст запроса и продолжение темы. Модели выбираются отдельно.","Profiles store retrieval methods, limits, query context and topic continuity. Models are selected separately." )).wrap())
}

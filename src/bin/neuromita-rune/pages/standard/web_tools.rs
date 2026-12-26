use super::{El, State, col, i18n, row, sk};
use crate::desktop::standard_state::{WebEditor, WebIntent};
use neuromita::generation::ToolSettings;

pub(super) fn view(s: &State, tools: &ToolSettings) -> El {
    let read = s.web_read(tools);
    let binding = read.binding;
    col().gap(8.0)
        .child(sk::field_row(s.t(i18n("rune.standard.web-tools.https-search-endpoint", "HTTPS endpoint поиска")),sk::line_edit_opt(read.endpoint,"web-search-endpoint","HTTPS endpoint","https://search.example.org/search".into(),read.editable,move|s:&mut State|s.web_editor(binding,WebEditor::Endpoint))))
        .child(sk::field_row(s.t(i18n("rune.standard.web-tools.allowed-domains", "Разрешённые домены")),sk::line_edit_opt(read.hosts,"web-reader-hosts","Allowed domains","example.org, docs.example.org".into(),read.editable,move|s:&mut State|s.web_editor(binding,WebEditor::Hosts))))
        .child(sk::hint(s.t(i18n("rune.standard.web-tools.domains-help", "Домены указываются через запятую. Пустое поле отключает соответствующий инструмент. Сохранение не отправляет сетевой запрос."))))
        .children(read.validation.as_ref().err().map(sk::hint))
        .children(read.conflict.then(||sk::hint(s.t(i18n("rune.standard.web-tools.conflict", "Конфигурация изменена извне. Обновите черновик.")))))
        .child(row().gap(8.0)
            .child(sk::button_enabled("web-config-reset",s.t(i18n("rune.standard.reset", "Сбросить")),None,false,read.can_reset, std::convert::identity).on_press(move|s:&mut State|s.web_intent(binding,WebIntent::Reset)).build())
            .child(sk::button_enabled("web-config-save",s.t(i18n("rune.standard.web-tools.save", "Сохранить")),None,true,read.can_save, std::convert::identity).on_press(move|s:&mut State|s.web_intent(binding,WebIntent::Save)).build()))
}

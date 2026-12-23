use super::{El, State, col, local, note, row, sk};
use crate::desktop::standard_state::{WebEditor, WebIntent};
use neuromita::generation::ToolSettings;

pub(super) fn view(s: &State, tools: &ToolSettings) -> El {
    let read = s.web_read(tools);
    let binding = read.binding;
    col().gap(8.0)
        .child(sk::field_row(local(s,"HTTPS endpoint поиска","HTTPS search endpoint"),sk::line_edit_opt(read.endpoint,"web-search-endpoint","HTTPS endpoint","https://search.example.org/search".into(),read.editable,move|s:&mut State|s.web_editor(binding,WebEditor::Endpoint))))
        .child(sk::field_row(local(s,"Разрешённые домены","Allowed domains"),sk::line_edit_opt(read.hosts,"web-reader-hosts","Allowed domains","example.org, docs.example.org".into(),read.editable,move|s:&mut State|s.web_editor(binding,WebEditor::Hosts))))
        .child(note(s,"Домены указываются через запятую. Пустое поле отключает соответствующий инструмент. Сохранение не отправляет сетевой запрос.","Separate domains with commas. An empty field disables its tool. Saving does not issue a network request."))
        .children(read.validation.as_ref().err().map(|error|sk::hint(error)))
        .children(read.conflict.then(||note(s,"Конфигурация изменена извне. Обновите черновик.","Configuration changed externally. Reload the draft.")))
        .child(row().gap(8.0)
            .child(sk::button_enabled("web-config-reset",local(s,"Сбросить","Reset"),None,false,read.can_reset, std::convert::identity).on_press(move|s:&mut State|s.web_intent(binding,WebIntent::Reset)).build())
            .child(sk::button_enabled("web-config-save",local(s,"Сохранить","Save"),None,true,read.can_save, std::convert::identity).on_press(move|s:&mut State|s.web_intent(binding,WebIntent::Save)).build()))
}

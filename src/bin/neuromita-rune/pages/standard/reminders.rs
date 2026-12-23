use super::{El, ModelsEdit, StandardSurface, State, col, local, models_toggle, note, row, sk};
use crate::desktop::{features::reminders::PolicyEdit, standard_state::ReminderIntent};
use neuromita::{
    reminders::{AmbiguousPolicy, NonexistentPolicy},
    settings::RemindersSettings,
};

pub(super) fn view(s: &State, values: &RemindersSettings) -> El {
    let ready = s.standard_editable();
    let stamp = s.standard_stamp(StandardSurface::Reminders);
    let read = s.reminder_read(values);
    let binding = read.binding;
    col().gap(8.0)
        .child(models_toggle(s,"reminders-enabled",local(s,"Включить напоминания","Enable reminders"),values.enabled,true,ModelsEdit::Reminders(PolicyEdit::Enabled{observed:values.enabled})))
        .child(sk::field_row(local(s,"Часовой пояс (IANA)","Time zone (IANA)"),sk::line_edit_opt(read.zone,"reminders-zone","IANA","Europe/Moscow".into(),read.editable,move|s:&mut State|s.reminder_editor(binding))))
        .child(row().gap(8.0).child(sk::button_enabled("reminders-zone-save",local(s,"Сохранить пояс","Save time zone"),None,false,read.can_save, std::convert::identity).on_press(move|s:&mut State|s.reminder_intent(binding,ReminderIntent::Save)).build())
            .child(sk::button_enabled("reminders-zone-host",local(s,"Системный пояс","System time zone"),None,false,read.editable, std::convert::identity).on_press(move|s:&mut State|s.reminder_intent(binding,ReminderIntent::SystemZone)).build()))
        .children(read.conflict.then(||row().gap(8.0).child(note(s,"Часовой пояс изменён извне. Обновите черновик.","Time zone changed externally. Reload the draft.")).child(sk::button_enabled("reminders-zone-reset",local(s,"Сбросить","Reset"),None,false,read.can_reset,std::convert::identity).on_press(move|s:&mut State|s.reminder_intent(binding,ReminderIntent::Reset)).build())))
        .children(read.invalid.then(||note(s,"Введите действительное имя часового пояса IANA.","Enter a valid IANA time-zone name.")))
        .child(sk::ink(local(s,"Повторяющееся местное время","Ambiguous local time")))
        .child(row().gap(6.0).children([(AmbiguousPolicy::Earliest,"early","Первое","Earlier"),(AmbiguousPolicy::Latest,"late","Второе","Later")].into_iter().map(|(policy,key,ru,en)|{let edit=PolicyEdit::Ambiguous{observed:values.policy.ambiguous,desired:policy};sk::button_enabled(&format!("reminders-ambiguous-{key}"),local(s,ru,en),None,values.policy.ambiguous==policy,ready, std::convert::identity).on_press(move|s:&mut State|s.models_edit_at(stamp,ModelsEdit::Reminders(edit))).build()})))
        .child(sk::ink(local(s,"Несуществующее местное время","Nonexistent local time")))
        .child(row().gap(6.0).children([(NonexistentPolicy::ShiftForward,"shift","Сдвинуть вперёд","Shift forward"),(NonexistentPolicy::Reject,"reject","Отклонить","Reject")].into_iter().map(|(policy,key,ru,en)|{let edit=PolicyEdit::Nonexistent{observed:values.policy.nonexistent,desired:policy};sk::button_enabled(&format!("reminders-nonexistent-{key}"),local(s,ru,en),None,values.policy.nonexistent==policy,ready, std::convert::identity).on_press(move|s:&mut State|s.models_edit_at(stamp,ModelsEdit::Reminders(edit))).build()})))
        .child(note(s,"Политика применяется при расчёте местного времени напоминаний; сохранённые события Timeline не переписываются.","The policy applies when resolving local reminder times; existing Timeline events are not rewritten."))
}

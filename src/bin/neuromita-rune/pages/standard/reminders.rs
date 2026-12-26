use super::{El, ModelsEdit, StandardSurface, State, col, i18n, models_toggle, row, sk};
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
        .child(models_toggle(s,"reminders-enabled",s.t(i18n("rune.standard.reminders.enable-reminders", "Включить напоминания")),values.enabled,true,ModelsEdit::Reminders(PolicyEdit::Enabled{observed:values.enabled})))
        .child(sk::field_row(s.t(i18n("rune.standard.reminders.time-zone-iana", "Часовой пояс (IANA)")),sk::line_edit_opt(read.zone,"reminders-zone","IANA","Europe/Moscow".into(),read.editable,move|s:&mut State|s.reminder_editor(binding))))
        .child(row().gap(8.0).child(sk::button_enabled("reminders-zone-save",s.t(i18n("rune.standard.reminders.save-time-zone", "Сохранить пояс")),None,false,read.can_save, std::convert::identity).on_press(move|s:&mut State|s.reminder_intent(binding,ReminderIntent::Save)).build())
            .child(sk::button_enabled("reminders-zone-host",s.t(i18n("rune.standard.reminders.system-time-zone", "Системный пояс")),None,false,read.editable, std::convert::identity).on_press(move|s:&mut State|s.reminder_intent(binding,ReminderIntent::SystemZone)).build()))
        .children(read.conflict.then(||row().gap(8.0).child(sk::hint(s.t(i18n("rune.standard.reminders.zone-conflict", "Часовой пояс изменён извне. Обновите черновик.")))).child(sk::button_enabled("reminders-zone-reset",s.t(i18n("rune.standard.reset", "Сбросить")),None,false,read.can_reset,std::convert::identity).on_press(move|s:&mut State|s.reminder_intent(binding,ReminderIntent::Reset)).build())))
        .children(read.invalid.then(||sk::hint(s.t(i18n("rune.standard.reminders.invalid-zone", "Введите действительное имя часового пояса IANA.")))))
        .child(sk::ink(s.t(i18n("rune.standard.reminders.ambiguous-local-time", "Повторяющееся местное время"))))
        .child(row().gap(6.0).children([(AmbiguousPolicy::Earliest, "early", s.t(i18n("rune.standard.reminders.earlier", "Первое"))),(AmbiguousPolicy::Latest, "late", s.t(i18n("rune.standard.reminders.later", "Второе")))].into_iter().map(|(policy,key, title)|{let edit=PolicyEdit::Ambiguous{observed:values.policy.ambiguous,desired:policy};sk::button_enabled(&format!("reminders-ambiguous-{key}"),title,None,values.policy.ambiguous==policy,ready, std::convert::identity).on_press(move|s:&mut State|s.models_edit_at(stamp,ModelsEdit::Reminders(edit))).build()})))
        .child(sk::ink(s.t(i18n("rune.standard.reminders.nonexistent-local-time", "Несуществующее местное время"))))
        .child(row().gap(6.0).children([(NonexistentPolicy::ShiftForward, "shift", s.t(i18n("rune.standard.reminders.shift-forward", "Сдвинуть вперёд"))),(NonexistentPolicy::Reject, "reject", s.t(i18n("rune.standard.reminders.reject", "Отклонить")))].into_iter().map(|(policy,key, title)|{let edit=PolicyEdit::Nonexistent{observed:values.policy.nonexistent,desired:policy};sk::button_enabled(&format!("reminders-nonexistent-{key}"),title,None,values.policy.nonexistent==policy,ready, std::convert::identity).on_press(move|s:&mut State|s.models_edit_at(stamp,ModelsEdit::Reminders(edit))).build()})))
        .child(sk::hint(s.t(i18n("rune.standard.reminders.policy-description", "Политика применяется при расчёте местного времени напоминаний; сохранённые события Timeline не переписываются."))))
}

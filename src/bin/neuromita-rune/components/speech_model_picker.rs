//! Shared ASR/TTS model selector. The State adapter binds the mounted component to live choices.
use super::scoped_combobox;
use crate::desktop::{settings_kit as sk, state::State, strings as tr, theme::kit};
use neuromita::ai_runtime::AiService;
use rune::{El, col};
use rune_kit::ComboboxOption;

pub(in crate::desktop) fn view(s: &State, service: AiService, layer: &mut Vec<El>) -> El {
    let projection = s.speech_model_picker(service);
    let pending = projection.pending.as_ref();
    let selected = projection.current();
    let current = selected.map(|m| m.variant_key());
    let models = &projection.choices;
    let title = s.t(if service == AiService::Asr {
        tr::ref_asr_recognizer()
    } else {
        tr::ref_voice_local_model()
    });
    let empty = models.is_empty();
    let loading = projection.loading;
    let choices = models
        .iter()
        .map(|choice| {
            ComboboxOption::new(
                &choice.model.key,
                match &choice.badge {
                    Some(b) => format!("{} · {b}", choice.model.title),
                    None => choice.model.title.clone(),
                },
            )
        })
        .collect::<Vec<_>>();
    let shown = models
        .iter()
        .find(|choice| Some(&choice.model.key) == current.as_ref());
    let (shown, badge) = shown
        .map(|choice| (choice.model.title.clone(), choice.badge.clone()))
        .unwrap_or((
            s.t(if service == AiService::Asr {
                if selected.is_some() {
                    tr::ref_asr_unavailable_model()
                } else if empty {
                    tr::ref_asr_models_empty()
                } else {
                    tr::ref_asr_models_choose()
                }
            } else {
                tr::ref_voice_local_choose()
            }),
            None,
        ));
    let key = if service == AiService::Tts {
        "settings-tts-model"
    } else {
        "settings-asr-model"
    };
    let trigger_key = format!("{key}-value-trigger");
    let trigger = if loading {
        sk::loading_field_trigger(s, &trigger_key)
    } else if pending.is_some() {
        sk::busy_field_trigger(&trigger_key, shown, badge)
    } else {
        let value = if projection.unavailable {
            s.t(tr::settings_choices_unavailable())
        } else {
            shown
        };
        sk::field_trigger(s, &trigger_key, value, badge)
    };
    let Some(binding) = s.speech.model_picker(service) else {
        return col();
    };
    let epoch = s.navigation_epoch();
    let search = s.t(tr::hub_search());
    col()
        .gap(6.0)
        .w_full()
        .child(sk::hint(title.clone()))
        .child(
            scoped_combobox::View {
                key,
                title,
                search,
                empty: s.t(tr::hub_empty_filter()),
                current,
                options: choices,
                trigger,
                width: 360.0,
                max_height: 280.0,
                disabled: s.settings_locked() || empty || loading || pending.is_some(),
                render_option: None,
            }
            .build(
                binding,
                move |s: &mut State| s.speech_model_combo_at(epoch, service),
                move |s: &mut State, id, _| s.choose_speech_model_at(epoch, service, id),
                &kit(),
                layer,
            ),
        )
}

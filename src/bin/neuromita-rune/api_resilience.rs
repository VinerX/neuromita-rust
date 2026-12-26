//! Local editor drafts for explicitly configured credential and provider failover.
use super::api_state::{ApiSection, FallbackIntent, ReserveIntent};
use super::{settings_kit as sk, state::State, strings as tr, theme::*};
#[cfg(test)]
use neuromita::generation::FallbackPreset;
use neuromita::generation::{MAX_FALLBACKS, MAX_RESERVE_KEYS, PresetId};
use rune::{El, col, el, row};
use rune_kit::headless::SelectOption;

fn tool_button(
    key: &str,
    title: String,
    icon: char,
    color: &str,
    size: f32,
    enabled: bool,
) -> rune_kit::headless::Button {
    rune_kit::headless::Button::new(
        el().key(key)
            .size(size, size)
            .center()
            .radius(5.0)
            .hover_fill(c(SETTINGS_BUTTON_HOVER))
            .child(sk::glyph(icon, 12.0, if enabled { color } else { MUTED })),
    )
    .label(title)
    .disabled(!enabled)
}

pub(super) fn reserve_section(s: &State, enabled: bool) -> El {
    let draft = s.api_resilience_read();
    let binding = s.api_section_binding(ApiSection::Reserve);
    let distributed = draft.distribute();
    let count = draft.keys().iter().filter(|r| r.present()).count();
    let mut body = col()
        .w_full()
        .gap(4.0)
        .child(sk::hint(s.t(tr::api_reserve_hint())));
    let distribute = row()
        .key("api-reserve-distribute")
        .items_center()
        .gap(8.0)
        .h(32.0)
        .child(
            el().size(18.0, 18.0)
                .radius(4.0)
                .border(1.0, c(SETTINGS_FIELD_BORDER))
                .fill(c(if draft.distribute() {
                    ACCENT
                } else {
                    SETTINGS_FIELD
                }))
                .center()
                .children(
                    draft
                        .distribute()
                        .then(|| sk::glyph('\u{f00c}', 11.0, TEXT)),
                ),
        )
        .child(sk::ink(s.t(tr::api_distribute())));
    body = body.child(
        rune_kit::headless::Checkbox::new(draft.distribute(), distribute)
            .label(s.t(tr::api_distribute()))
            .disabled(!enabled)
            .on_toggle(move |s: &mut State| {
                s.api_reserve_intent(binding, ReserveIntent::Distribute(distributed));
            })
            .build(),
    );
    for key in draft.keys() {
        let id = key.id;
        let revealed = key.value.is_revealed();
        let missing =
            key.original.as_ref().is_some_and(|r| r.key.is_none()) && key.value.is_empty();
        let input = sk::secret_line(
            &key.value,
            &format!("api-reserve-key-{id}"),
            &s.t(tr::api_key()),
            s.t(if missing {
                tr::api_reserve_missing()
            } else {
                tr::api_key()
            }),
            enabled,
            sk::SecretFieldGeometry::Api,
            move |s: &mut State| s.api_reserve_key_at(binding, id),
        );
        body = body.child(
            row()
                .key(format!("api-reserve-row-{id}"))
                .w_full()
                .gap(6.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(input))
                .child(
                    tool_button(
                        &format!("api-reserve-eye-{id}"),
                        s.t(tr::api_toggle_key()),
                        if key.value.is_revealed() {
                            '\u{f070}'
                        } else {
                            '\u{f06e}'
                        },
                        MUTED,
                        24.0,
                        enabled,
                    )
                    .on_press(move |s: &mut State| {
                        s.api_reserve_intent(binding, ReserveIntent::Reveal(id, revealed));
                    })
                    .build(),
                )
                .child(
                    tool_button(
                        &format!("api-reserve-remove-{id}"),
                        s.t(tr::api_reserve_remove()),
                        '\u{f00d}',
                        ACCENT,
                        22.0,
                        enabled,
                    )
                    .on_press(move |s: &mut State| {
                        s.api_reserve_intent(binding, ReserveIntent::Remove(id));
                    })
                    .build(),
                ),
        );
    }
    let all_revealed =
        !draft.keys().is_empty() && draft.keys().iter().all(|row| row.value.is_revealed());
    body = body.child(
        row()
            .w_full()
            .items_center()
            .gap(6.0)
            .child(
                sk::button_enabled(
                    "api-reserve-add",
                    s.t(tr::api_reserve_add()),
                    Some('\u{f067}'),
                    false,
                    enabled && draft.keys().len() < MAX_RESERVE_KEYS,
                    std::convert::identity,
                )
                .on_press(move |s: &mut State| {
                    s.api_reserve_intent(binding, ReserveIntent::Add);
                })
                .build(),
            )
            .child(
                tool_button(
                    "api-reserve-show-all",
                    s.t(tr::api_reserve_show_all()),
                    if all_revealed { '\u{f070}' } else { '\u{f06e}' },
                    MUTED,
                    24.0,
                    enabled && !draft.keys().is_empty(),
                )
                .on_press(move |s: &mut State| {
                    s.api_reserve_intent(binding, ReserveIntent::RevealAll(all_revealed));
                })
                .build(),
            ),
    );
    let title = format!(
        "{}{}",
        s.t(tr::api_reserve_keys()),
        if s.api_reserve_dirty() { "*" } else { "" }
    );
    sk::collapsible_trailing(
        s,
        sk::CollapsibleHeader {
            key: "api-reserve-keys",
            title,
            subtitle: Some(s.t(tr::api_reserve_note())),
            icon: '\u{f084}',
            default_open: false,
        },
        Some(label(
            format!("{} {}", count, s.t(tr::api_reserve_count())),
            11.0,
            400.0,
            MUTED,
        )),
        body,
    )
}

pub(super) fn fallback_section(s: &State, enabled: bool, layer: &mut Vec<El>) -> El {
    let draft = s.api_resilience_read();
    let binding = s.api_section_binding(ApiSection::Fallback);
    let popup = draft.popup_epoch();

    let mut body = col()
        .w_full()
        .gap(4.0)
        .child(sk::hint(s.t(tr::api_fallback_hint())));
    for (i, f) in draft.fallbacks().iter().enumerate() {
        let id = f.id;
        let title = s
            .api_fallback_choices(Some(id))
            .find(|(preset, _, _)| *preset == f.preset)
            .map(|(_, name, _)| name.to_owned())
            .unwrap_or_else(|| format!("#{}", f.preset.0));
        let previous = i
            .checked_sub(1)
            .and_then(|i| draft.fallbacks().get(i))
            .map(|row| row.id);
        let next = draft.fallbacks().get(i + 1).map(|row| row.id);
        let key = format!("api-fallback-menu-{id}");
        let current = f.preset.0.to_string();
        let options = s
            .api_fallback_choices(Some(id))
            .filter(|(_, _, available)| *available)
            .map(|(preset, name, _)| SelectOption::new(preset.0.to_string(), name));
        let select = sk::form_select(
            &key,
            sk::field_trigger(s, &key, title.clone(), None).h(40.0),
            s.t(tr::api_fallback_preset()),
            Some(&current),
            options,
            enabled,
            220.0,
        )
        .current_label(Some(title))
        .open(draft.open() == Some(id))
        .on_toggle(move |s: &mut State| {
            s.api_fallback_intent(binding, FallbackIntent::Toggle(popup, id));
        })
        .on_close(move |s: &mut State| {
            s.api_fallback_intent(binding, FallbackIntent::Close(popup, id));
        })
        .on_choose(move |s: &mut State, value, _| {
            let Ok(value) = value.parse::<u32>() else {
                return;
            };
            s.api_fallback_intent(binding, FallbackIntent::Choose(popup, id, PresetId(value)));
        });
        body = body.child(
            row()
                .key(format!("api-fallback-row-{id}"))
                .w_full()
                .items_center()
                .gap(6.0)
                .child(col().grow(1.0).min_w(0.0).child(select.build(layer)))
                .child(
                    tool_button(
                        &format!("api-fallback-up-{id}"),
                        s.t(tr::api_move_up()),
                        '\u{f062}',
                        TEXT,
                        22.0,
                        enabled && i > 0,
                    )
                    .on_press(move |s: &mut State| {
                        if let Some(neighbour) = previous {
                            s.api_fallback_intent(binding, FallbackIntent::Move(id, neighbour, -1));
                        }
                    })
                    .build(),
                )
                .child(
                    tool_button(
                        &format!("api-fallback-down-{id}"),
                        s.t(tr::api_move_down()),
                        '\u{f063}',
                        TEXT,
                        22.0,
                        enabled && i + 1 < draft.fallbacks().len(),
                    )
                    .on_press(move |s: &mut State| {
                        if let Some(neighbour) = next {
                            s.api_fallback_intent(binding, FallbackIntent::Move(id, neighbour, 1));
                        }
                    })
                    .build(),
                )
                .child(
                    tool_button(
                        &format!("api-fallback-remove-{id}"),
                        s.t(tr::api_fallback_remove()),
                        '\u{f00d}',
                        ACCENT,
                        22.0,
                        enabled,
                    )
                    .on_press(move |s: &mut State| {
                        s.api_fallback_intent(binding, FallbackIntent::Remove(id));
                    })
                    .build(),
                ),
        );
    }
    let available = s
        .api_fallback_choices(None)
        .find(|(_, _, available)| *available)
        .map(|(id, _, _)| id);
    body = body.child(
        row().w_full().child(
            sk::button_enabled(
                "api-fallback-add",
                s.t(tr::api_fallback_add()),
                Some('\u{f067}'),
                false,
                enabled && available.is_some() && draft.fallbacks().len() < MAX_FALLBACKS,
                std::convert::identity,
            )
            .on_press(move |s: &mut State| {
                if let Some(id) = available {
                    s.api_fallback_intent(binding, FallbackIntent::Add(id));
                }
            })
            .build(),
        ),
    );
    sk::collapsible(
        s,
        "api-fallbacks",
        s.t(tr::api_fallbacks()),
        Some(s.t(tr::api_reserve_provider_note())),
        '\u{f074}',
        false,
        body,
    )
}

#[cfg(test)]
mod tests {
    use crate::desktop::features::presets::resilience::ResilienceDraft;
    use neuromita::{
        generation::{CredentialReference, ReserveKeyEdit, SecretKey},
        presentation::ReserveKeyView,
    };

    #[test]
    fn secret_reserve_presence_dirty_and_reference_semantics() {
        let mut record = super::super::api_state::fixture().records.remove(0);
        record.reserve_keys = vec![
            ReserveKeyView {
                reference: CredentialReference::Local("fixture-resolved".into()),
                key: Some(SecretKey::new("fixture-key")),
            },
            ReserveKeyView {
                reference: CredentialReference::Local("fixture-missing".into()),
                key: None,
            },
        ];
        let mut draft = ResilienceDraft::default();
        draft.load(Some(&record));
        assert!(!draft.keys_dirty(&record));
        draft.push_key(None);
        assert!(!draft.keys_dirty(&record));
        let empty = draft.keys()[2].id;
        draft.key_mut(empty).unwrap().value.replace_str("   ");
        assert!(!draft.keys_dirty(&record));
        let first = draft.keys()[0].id;
        draft
            .key_mut(first)
            .unwrap()
            .value
            .replace_str(" fixture-key ");
        assert!(!draft.keys_dirty(&record));
        draft
            .key_mut(first)
            .unwrap()
            .value
            .replace_str("fixture-new");
        assert!(draft.keys_dirty(&record));
        let value = draft.edit(None, Some(&[])).unwrap();
        assert!(
            matches!(&value.reserve_keys[0], ReserveKeyEdit::Replace(key) if key.expose() == "fixture-new")
        );
        assert!(
            matches!(&value.reserve_keys[1], ReserveKeyEdit::Keep(reference) if *reference == record.reserve_keys[1].reference)
        );
        assert_eq!(value.reserve_keys.len(), 2);
        let removed = draft.keys()[0].id;
        draft.remove_key(removed);
        assert!(draft.key_mut(removed).is_none());
        assert!(draft.keys_dirty(&record));
        draft.load(Some(&record));
        assert!(draft.key_mut(removed).is_none());
        assert!(!draft.keys_dirty(&record));
    }
}

#[cfg(test)]
#[test]
fn native_fallback_select_preserves_unique_configured_choices() {
    use rune::{Env, Key, KeyEvent, Runtime};
    let mut state = State::fixture();
    state.settings = Some(super::settings_state::fixture());
    let mut catalog = super::api_state::fixture();
    catalog
        .records
        .iter_mut()
        .find(|r| r.id == PresetId(5))
        .unwrap()
        .configured = false;
    state.api_ui.observe(catalog);
    state.api_ui.select(PresetId(1));
    state.api_ui.draft.resilience.push_fallback(FallbackPreset {
        preset_id: PresetId(2),
    });
    state.api_ui.draft.resilience.push_fallback(FallbackPreset {
        preset_id: PresetId(3),
    });
    let id = state.api_ui.draft.resilience.fallbacks()[0].id;
    state.navigate(super::state::Page::Settings);
    state.select_settings_tab(super::settings_state::Tab::Section(
        neuromita::settings::SettingsArea::Api,
    ));
    state.settings_ui.expanded.insert("api-fallbacks", true);
    let mut rt = Runtime::new(state, super::view, (1440.0, 900.0), Env::new(true, 1.0));
    let settle = |rt: &mut Runtime<State>| {
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    };
    settle(&mut rt);
    let trigger = format!("api-fallback-menu-{id}-trigger");
    rt.update(|_, tx| {
        tx.scroll_into_view(trigger.clone());
        tx.focus(trigger.clone(), true);
    });
    settle(&mut rt);
    let press = |rt: &mut Runtime<State>, key| {
        rt.key(KeyEvent {
            key,
            mods: Default::default(),
        });
        settle(rt);
    };
    press(&mut rt, Key::Down);
    assert_eq!(rt.state.api_ui.draft.resilience.open(), Some(id));
    for unavailable in [1, 3, 5] {
        assert!(
            rt.find(&format!("api-fallback-menu-{id}-option-{unavailable}"))
                .is_none()
        );
    }
    press(&mut rt, Key::Down);
    assert_eq!(
        rt.presented_focus_key(),
        Some(format!("api-fallback-menu-{id}-option-4").as_str())
    );
    press(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.api_ui.draft.resilience.values(),
        vec![
            FallbackPreset {
                preset_id: PresetId(4)
            },
            FallbackPreset {
                preset_id: PresetId(3)
            }
        ]
    );
    assert!(rt.state.api_ui.draft.resilience.open().is_none());
    assert_eq!(rt.presented_focus_key(), Some(trigger.as_str()));
}

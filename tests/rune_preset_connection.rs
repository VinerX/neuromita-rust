//! The real connection editor, with Rune editing primitives but without the renderer.
#![cfg(feature = "rune-ui")]
#![allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/presets/mod.rs"]
mod presets;

use neuromita::{
    generation::{
        CredentialReference, MessageTransformKind, PresetId, ReserveKeyEdit, SecretKey,
        openrouter_routing::{MaxPrice, OpenRouterRouting, ProviderSort},
    },
    presentation::{PresetView, PresetsPresenter, ReserveKeyView},
};
use presets::{
    connection::{ConnectionDraft, Field},
    resilience::ResilienceDraft,
    routing::{Choice, Field as RoutingField, RoutingDraft},
};

fn record(id: u32, template: &'static str) -> PresetView {
    let t = PresetsPresenter::template(template).unwrap();
    let provider = PresetsPresenter::providers()
        .into_iter()
        .find(|p| p.id == template)
        .unwrap();
    PresetView {
        parameters: None,
        id: PresetId(id),
        configured: true,
        name: format!("Preset {id}"),
        model: provider.default_model.into(),
        provider: template,
        endpoint: t.endpoint,
        credential: "env:FIXTURE_API_KEY".into(),
        api_key: None,
        reserve_keys: Vec::new(),
        distribute_keys: false,
        fallbacks: Vec::new(),
        routing: (template == "openrouter").then(Default::default),
        credential_error: None,
        output_token_wire_key: "max_tokens",
        template_id: template,
        send_temperature: t.send_temperature,
        send_max_output_tokens: t.send_max_output_tokens,
        temperature: t.temperature,
        max_output_tokens: t.max_output_tokens,
        timeout_ms: t.timeout_ms,
        stream: false,
        max_retries: 2,
        transforms: t.protocol.base_transforms(),
        advanced_values: Default::default(),
    }
}

#[test]
fn connection_reload_and_provider_aba_retire_fields_preserving_credential_reference() {
    let original = record(1, "ollama");
    let mut draft = ConnectionDraft::default();
    draft.load(Some(original.clone()));
    assert!(!draft.dirty());
    let epoch = draft.epoch();
    draft
        .field_edit(epoch, Field::Name)
        .unwrap()
        .replace_text("Renamed");
    assert!(draft.dirty());
    let edit = draft
        .edit(Some(original.id), Some(std::slice::from_ref(&original)))
        .unwrap();
    assert!(edit.key.is_none());
    assert_eq!(
        edit.connection.unwrap().credential,
        Some(CredentialReference::parse("env:FIXTURE_API_KEY").unwrap())
    );
    draft.key.replace_str("replacement");
    assert!(
        draft
            .edit(Some(original.id), Some(std::slice::from_ref(&original)))
            .unwrap()
            .key
            .is_some()
    );
    draft.load(Some(original.clone()));
    assert!(draft.field_edit(epoch, Field::Name).is_none());
    let epoch = draft.epoch();
    draft.choose_template("openrouter", Some("fixture-model"));
    draft.choose_template("ollama", Some("llama3.1"));
    assert!(draft.field_edit(epoch, Field::Model).is_none());
    assert!(draft.field_edit(draft.epoch(), Field::Key).is_none());
    draft.set(
        Field::Endpoint,
        "https://localhost:9000/proxy/v1/chat/completions",
    );
    draft.normalize_local_paste();
    assert_eq!(draft.value(Field::Scheme), "s");
    assert_eq!(draft.value(Field::Endpoint), "localhost:9000/proxy");
    assert_eq!(
        draft.endpoint().as_deref(),
        Some("https://localhost:9000/proxy/v1/chat/completions")
    );
}

#[test]
fn pipeline_is_transactional_and_old_dialog_or_row_cannot_reenter() {
    let mut draft = ConnectionDraft::default();
    draft.load(Some(record(4, "ollama")));
    let before = draft.transforms.clone();
    draft.open_pipeline();
    let mount = draft.epoch();
    let row = draft.pipeline_dialog.as_ref().unwrap().epoch();
    let dialog = draft.pipeline_edit(mount, row).unwrap();
    dialog.choose(MessageTransformKind::EnsureAlternatingRoles);
    assert!(draft.pipeline_edit(mount, row).is_none());
    let row = draft.pipeline_dialog.as_ref().unwrap().epoch();
    draft.pipeline_edit(mount, row).unwrap().add();
    assert_eq!(draft.transforms, before);
    assert!(draft.field_edit(mount, Field::Name).is_none());
    draft.retire();
    assert_eq!(draft.transforms, before);
    draft.open_pipeline();
    assert!(draft.pipeline_edit(mount, row).is_none());
    let dialog = draft.pipeline_dialog.as_mut().unwrap();
    dialog.choose(MessageTransformKind::EnsureAlternatingRoles);
    dialog.add();
    draft.accept_pipeline();
    assert!(draft.pipeline_dialog.is_none());
    assert!(
        draft
            .transforms
            .iter()
            .any(|t| t.kind() == MessageTransformKind::EnsureAlternatingRoles)
    );
}

#[test]
fn invalid_pipeline_choice_does_not_consume_current_popup() {
    let mut draft = ConnectionDraft::default();
    draft.load(Some(record(4, "ollama")));
    draft.open_pipeline();
    let dialog = draft.pipeline_dialog.as_mut().unwrap();
    dialog.choice_select.toggle();
    let popup = dialog.choice_select.epoch();
    let row = dialog.epoch();
    dialog.choose_at(popup, "not-a-transform");
    assert!(dialog.choice_select.is_open());
    assert_eq!(dialog.epoch(), row);
    let kind = dialog.available().next().unwrap();
    dialog.choose_at(popup, kind.id());
    assert!(!dialog.choice_select.is_open());
    assert_eq!(dialog.choice, Some(kind));
    assert_ne!(dialog.epoch(), row);
}

#[test]
fn routing_popup_reopening_rejects_stale_choice_and_preserves_unedited_policy() {
    let original = OpenRouterRouting {
        order: vec!["together".into()],
        max_price: MaxPrice {
            audio: Some(0.15),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut draft = RoutingDraft::default();
    draft.load(Some(&original));
    assert!(!draft.dirty(Some(&original)));
    let picker = draft.picker_mut(Choice::Sort);
    picker.toggle_at(picker.epoch());
    let old = picker.epoch();
    picker.close_at(old);
    picker.toggle_at(picker.epoch());
    let current = picker.epoch();
    draft.choose_at(Choice::Sort, old, 1);
    assert!(draft.picker(Choice::Sort).is_open());
    assert!(draft.edit().unwrap().sort.is_none());
    draft.choose_at(Choice::Sort, current, 99);
    assert!(draft.picker(Choice::Sort).is_open());
    draft.choose_at(Choice::Sort, current, 2);
    assert!(!draft.picker(Choice::Sort).is_open());
    assert_eq!(draft.edit().unwrap().sort, Some(ProviderSort::Latency));
    draft
        .field_mut(RoutingField::Order)
        .unwrap()
        .replace_text("groq, together, groq");
    draft
        .field_mut(RoutingField::Prompt)
        .unwrap()
        .replace_text("0,05");
    let policy = draft.edit().unwrap();
    assert_eq!(policy.order, ["groq", "together"]);
    assert_eq!(policy.max_price.audio, Some(0.15));
    assert_eq!(policy.max_price.prompt, Some(0.05));
    draft
        .field_mut(RoutingField::Prompt)
        .unwrap()
        .replace_text("-1");
    assert!(draft.edit().is_err());
}

#[test]
fn fallback_admission_uses_current_catalog_and_consumes_only_current_popup() {
    let mut catalog = vec![
        record(1, "gemini"),
        record(2, "ollama"),
        record(3, "openrouter"),
        record(4, "compatible"),
    ];
    let mut draft = ResilienceDraft::default();
    let selected = Some(PresetId(1));
    draft.add_fallback(PresetId(1), selected, &catalog);
    draft.add_fallback(PresetId(2), selected, &catalog);
    draft.add_fallback(PresetId(2), selected, &catalog);
    draft.add_fallback(PresetId(3), selected, &catalog);
    assert_eq!(draft.fallbacks().len(), 2);
    let id = draft.fallbacks()[0].id;
    draft.toggle_popup(draft.popup_epoch(), id);
    let old = draft.popup_epoch();
    draft.close_popup(old, id);
    draft.toggle_popup(draft.popup_epoch(), id);
    let current = draft.popup_epoch();
    draft.choose_fallback(old, id, PresetId(4), selected, &catalog);
    assert_eq!(draft.open(), Some(id));
    draft.choose_fallback(current, id, PresetId(3), selected, &catalog);
    assert_eq!(draft.fallbacks()[0].preset, PresetId(2));
    catalog[3].configured = false;
    draft.choose_fallback(current, id, PresetId(4), selected, &catalog);
    assert_eq!(draft.fallbacks()[0].preset, PresetId(2));
    catalog[3].configured = true;
    draft.choose_fallback(current, id, PresetId(4), selected, &catalog);
    assert_eq!(draft.fallbacks()[0].preset, PresetId(4));
    assert_eq!(draft.open(), None);
    draft.choose_fallback(current, id, PresetId(2), selected, &catalog);
    assert_eq!(draft.fallbacks()[0].preset, PresetId(4));
}

#[test]
fn reserve_credentials_preserve_unresolved_references_and_retire_removed_rows() {
    let mut original = record(1, "gemini");
    original.reserve_keys = vec![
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
    draft.load(Some(&original));
    assert!(!draft.dirty(&original));
    let first = draft.keys()[0].id;
    draft
        .key_mut(first)
        .unwrap()
        .value
        .replace_str(" fixture-key ");
    assert!(!draft.dirty(&original));
    draft
        .key_mut(first)
        .unwrap()
        .value
        .replace_str("replacement");
    let edit = draft
        .edit(Some(original.id), Some(std::slice::from_ref(&original)))
        .unwrap();
    assert!(
        matches!(&edit.reserve_keys[0], ReserveKeyEdit::Replace(key) if key.expose()=="replacement")
    );
    assert!(
        matches!(&edit.reserve_keys[1], ReserveKeyEdit::Keep(reference) if *reference==original.reserve_keys[1].reference)
    );
    draft.remove_key(first);
    draft.load(Some(&original));
    assert!(draft.key_mut(first).is_none());
}

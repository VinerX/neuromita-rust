use super::*;
use crate::remote_voice::{RemoteVoiceAdmin, RemoteVoiceStore};
use serde_json::json;
use std::{fs, sync::Arc};
use uuid::Uuid;

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("provider-import-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("Settings")).unwrap();
        Self(path)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn catalog(version: u8) -> serde_json::Value {
    json!({"version":version,"active_id":"fish_audio_default","presets":[{
        "id":"fish_audio_default","name":"Fixture","speed":1.25,"api_key":"fixture-marker",
        "character_voices":[{"character_id":"Kind","voice_id":"A".repeat(32)}]
    }]})
}

#[test]
fn legacy_versions_merge_by_id_and_preserve_credentials() {
    for version in 1..=3 {
        let input = catalog(version);
        let bytes = serde_json::to_vec(&input).unwrap();
        let (first, _, added, updated) = merged(&bytes, &RemoteVoiceConfig::default()).unwrap();
        assert_eq!((added, updated), (0, 1));
        assert_eq!(first.presets[0].speed_percent, 125);
        assert_eq!(
            first.presets[0].character_voice_ids[&CharacterId::Kind],
            "a".repeat(32)
        );
        let mut blank = input;
        blank["presets"][0]["api_key"] = json!("");
        let (again, _, added, updated) =
            merged(&serde_json::to_vec(&blank).unwrap(), &first).unwrap();
        assert_eq!((added, updated), (0, 0));
        assert_eq!(again.presets[0].api_key, "fixture-marker");
    }
}

#[test]
fn malformed_or_duplicate_catalog_never_produces_a_partial_plan() {
    let mut input = catalog(3);
    let same = input["presets"][0].clone();
    input["presets"].as_array_mut().unwrap().push(same);
    assert!(
        merged(
            &serde_json::to_vec(&input).unwrap(),
            &RemoteVoiceConfig::default()
        )
        .is_err()
    );
    let mut input = catalog(3);
    input["presets"][0]["character_voices"][0]["character_id"] = json!("fixture-private");
    let error = merged(
        &serde_json::to_vec(&input).unwrap(),
        &RemoteVoiceConfig::default(),
    )
    .err()
    .unwrap();
    assert!(!error.contains("fixture"));
}

#[test]
fn fish_apply_checks_source_and_revision_and_repeat_is_noop() {
    let root = Folder::new();
    let file = root.0.join("Settings/remote_voice.json");
    let target = root.0.join("remote_voice.rust.json");
    fs::write(&file, catalog(3).to_string()).unwrap();
    let owner = RemoteVoicePresenter::new(Arc::new(
        RemoteVoiceAdmin::new(RemoteVoiceStore {
            path: target.clone(),
        })
        .unwrap(),
    ));
    let review = || FishReview::inspect(root.0.clone(), &owner).unwrap();
    let stale = review();
    fs::write(&file, catalog(2).to_string()).unwrap();
    assert!(stale.apply(&owner, false).is_err());
    assert!(!target.exists());
    let stale = review();
    review().apply(&owner, false).unwrap();
    assert!(stale.apply(&owner, false).is_err());
    let revision = owner.snapshot().revision;
    review().apply(&owner, false).unwrap();
    assert_eq!(owner.snapshot().revision, revision);
    assert!(owner.snapshot().presets[0].credential_present);
    assert!(
        !serde_json::to_string(&owner.snapshot())
            .unwrap()
            .contains("fixture-marker")
    );
}

#[test]
fn telegram_prepares_only_complete_reviewed_fields() {
    let root = Folder::new();
    let file = root.0.join("Settings/settings.json");
    let input = json!({"NM_TELEGRAM_API_ID":17,"NM_TELEGRAM_API_HASH":"fixture-hash",
        "NM_TELEGRAM_PHONE":"fixture-phone","TG_AUTOCONNECT":true});
    fs::write(&file, input.to_string()).unwrap();
    let review = TelegramReview::inspect(root.0.clone()).unwrap();
    let valid = TelegramReview::inspect(root.0.join("Settings"))
        .unwrap()
        .into_credentials()
        .unwrap();
    assert_eq!(valid.api_id, "17");
    fs::write(file, r#"{"NM_TELEGRAM_PHONE":"fixture-phone"}"#).unwrap();
    assert!(review.into_credentials().is_err());
    assert!(
        !TelegramReview::inspect(root.0.clone())
            .err()
            .unwrap()
            .contains("fixture-phone")
    );
}

#[test]
fn fish_names_count_characters_instead_of_encoded_bytes() {
    let mut source = catalog(3);
    for length in [80, 128, 129] {
        let name = "Я".repeat(length);
        source["presets"][0]["name"] = json!(name);
        let result = merged(
            &serde_json::to_vec(&source).unwrap(),
            &RemoteVoiceConfig::default(),
        );
        if length <= 128 {
            assert_eq!(result.unwrap().0.presets[0].name, name);
        } else {
            assert!(result.is_err());
        }
    }
}

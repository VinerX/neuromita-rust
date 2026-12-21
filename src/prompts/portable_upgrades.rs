//! In-memory upgrades for unedited files installed by earlier portable builds.
//! Fingerprints use the same newline normalization as captured prompt sources.
use super::{MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_FILE_BYTES, MAX_SNAPSHOT_FILES, PromptError};
use ring::digest::{SHA256, digest};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

const ORIGINALS: &str = include_str!("portable-26cca3cb7.sha256");
const ROLEPLAY: &str = "Common/roleplay_actions.script";
const TEXT_POLICY: &str = "Common/roleplay_text_policy.script";

pub(super) fn apply(
    root: &Path,
    files: &mut BTreeMap<PathBuf, Arc<str>>,
) -> Result<(), PromptError> {
    for line in ORIGINALS.lines() {
        let (expected, path) = line.split_once("  ").expect("bundled prompt fingerprint");
        let Some(current) = files.get_mut(&root.join(path)) else {
            continue;
        };
        let hash = digest(&SHA256, current.as_bytes());
        let fingerprint: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        if fingerprint == expected {
            *current = super::portable_bundle::source(path)?;
        }
    }
    // A newly seeded character may also reference a shared file absent in an older profile.
    for path in [ROLEPLAY, TEXT_POLICY] {
        let key = root.join(path);
        if !files.contains_key(&key) {
            let include = format!("/{}>]", path.rsplit('/').next().unwrap());
            if files.values().any(|text| text.contains(&include)) {
                files.insert(key, super::portable_bundle::source(path)?);
            }
        }
    }
    if files.len() > MAX_SNAPSHOT_FILES
        || files
            .values()
            .any(|text| text.len() > MAX_SNAPSHOT_FILE_BYTES)
        || files.values().map(|text| text.len()).sum::<usize>() > MAX_SNAPSHOT_BYTES
    {
        return Err(PromptError::Dsl(
            "upgraded prompt snapshot exceeds size limit".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{identity::CharacterId, prompts::PromptCatalog, settings::RoleplayMode};

    #[test]
    fn roleplay_portable_upgrade_preserves_disk_and_custom_dialogue() {
        let dir = std::env::temp_dir().join(format!("roleplay-upgrade-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let catalog = PromptCatalog::open_portable(&dir).unwrap();
        let path = catalog.root().join("Common/Dialogue.txt");
        let old = include_str!("../../Prompts/Common/Dialogue.txt")
            .split_once('\n')
            .unwrap()
            .1;
        std::fs::write(&path, old).unwrap();
        let script = catalog.root().join(ROLEPLAY);
        std::fs::remove_file(&script).unwrap();
        let render = || {
            let snapshot = catalog
                .capture(CharacterId::Crazy, Some("Default"))
                .unwrap()
                .unwrap();
            snapshot
                .render_turn(BTreeMap::new(), "main_template.txt", RoleplayMode::Full)
                .unwrap()
                .0
                .stable
                .join("\n")
        };
        assert!(render().contains("[Roleplay Actions]\n"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        assert!(!script.exists());
        std::fs::write(&path, "CustomDialogueMarker").unwrap();
        let custom = render();
        assert!(custom.contains("CustomDialogueMarker"));
        assert!(!custom.contains("[Roleplay Actions]\n"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "CustomDialogueMarker"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

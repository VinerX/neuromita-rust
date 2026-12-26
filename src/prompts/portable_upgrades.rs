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
const ROLEPLAY_ORIGINALS: &str = include_str!("portable-roleplay-9f079bc44.sha256");
const LORE_ORIGINALS: &str = include_str!("portable-9f079bc44.sha256");
const WORLD_ORIGINALS: &str = include_str!("portable-world-f7d54b486.sha256");
const KNOWLEDGE_ORIGINALS: &str = include_str!("portable-lore-525c0b8cc.sha256");
const SECRET_ORIGINALS: &str = include_str!("portable-secret-8420f31e0.sha256");
const ROOM_ORIGINALS: &str = include_str!("portable-rooms-35bc6ab2c.sha256");
const KIND_ORIGINALS: &str = include_str!("portable-kind-a08c02e7c.sha256");
const MEMORY_ORIGINALS: &str = include_str!("portable-memories-5b9b0f1f7.sha256");
const ROLEPLAY: &str = "Common/roleplay_actions.script";
const TEXT_POLICY: &str = "Common/roleplay_text_policy.script";

pub(super) fn apply(
    root: &Path,
    files: &mut BTreeMap<PathBuf, Arc<str>>,
) -> Result<(), PromptError> {
    for line in [
        ORIGINALS,
        LORE_ORIGINALS,
        ROLEPLAY_ORIGINALS,
        WORLD_ORIGINALS,
        ROOM_ORIGINALS,
        SECRET_ORIGINALS,
        KNOWLEDGE_ORIGINALS,
        KIND_ORIGINALS,
        MEMORY_ORIGINALS,
        include_str!("portable-events-dca04a44.sha256"),
    ]
    .into_iter()
    .flat_map(str::lines)
    {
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
    // Legacy profiles can lack Ghost, TwoD or any shared seeds. Supply only
    // files actually referenced by the captured character's scripts/templates.
    for id in crate::identity::CharacterId::ALL {
        if id == crate::identity::CharacterId::GameMaster {
            continue;
        }
        let shared = format!("Common/CharacterSeeds/{id}.script");
        let key = root.join(&shared);
        if files.contains_key(&key) {
            continue;
        }
        let run = format!("RUN ../../../{shared}");
        let include = format!("[<../../{shared}>]");
        let directory = root.join(id.as_str());
        if files.iter().any(|(path, text)| {
            path.starts_with(&directory)
                && text.lines().any(|line| {
                    let line = line.trim();
                    line == run || line == include
                })
        }) {
            files.insert(key, super::portable_bundle::source(&shared)?);
        }
    }
    let lore = "Common/InitialMemories/cartridges_and_exploits.script";
    if !files.contains_key(&root.join(lore))
        && files
            .get(&root.join("Common/world_knowledge.script"))
            .is_some_and(|text| {
                text.lines().any(|line| {
                    line.trim() == "RUN ./InitialMemories/cartridges_and_exploits.script"
                })
            })
    {
        files.insert(root.join(lore), super::portable_bundle::source(lore)?);
    }
    let main = "TwoD/Default/main_template.txt";
    let reaction = "TwoD/Default/react_template.txt";
    if let Some(current) = files.get(&root.join(main))
        && !files.contains_key(&root.join(reaction))
        && current == &super::portable_bundle::source(main)?
    {
        files.insert(
            root.join(reaction),
            super::portable_bundle::source(reaction)?,
        );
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
    fn kind_piano_upgrades_default_and_lite_without_overwriting_custom_seeds() {
        let dir = std::env::temp_dir().join(format!("kind-piano-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let catalog = PromptCatalog::open_portable(&dir).unwrap();
        let path = catalog.root().join("Common/CharacterSeeds/Kind.script");
        let old = include_str!("../../tests/fixtures/kind_seed_a08c02e7c.script").trim_end();
        std::fs::write(&path, old).unwrap();
        for profile in ["Default", "Lite"] {
            let snapshot = catalog
                .capture(CharacterId::Kind, Some(profile))
                .unwrap()
                .unwrap();
            let mut vars = BTreeMap::new();
            vars.insert("SEED_CHARACTER_MEMORIES".into(), serde_json::json!(true));
            let initialization = snapshot
                .render_turn(vars, "main_template.txt", RoleplayMode::Off)
                .unwrap()
                .0
                .initialization;
            assert!(
                initialization.iter().any(|item| matches!(item,
                    crate::prompts::PromptInitializationDeclaration::Memory { content, .. }
                        if content.contains("пианино")
                )),
                "{profile}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        }
        let custom = format!("{old}\n// custom");
        std::fs::write(&path, &custom).unwrap();
        for profile in ["Default", "Lite"] {
            let snapshot = catalog
                .capture(CharacterId::Kind, Some(profile))
                .unwrap()
                .unwrap();
            let mut vars = BTreeMap::new();
            vars.insert("SEED_CHARACTER_MEMORIES".into(), serde_json::json!(true));
            let initialization = snapshot
                .render_turn(vars, "main_template.txt", RoleplayMode::Off)
                .unwrap()
                .0
                .initialization;
            assert!(
                !initialization.iter().any(|item| matches!(item,
                    crate::prompts::PromptInitializationDeclaration::Memory { content, .. }
                        if content.contains("пианино")
                )),
                "{profile}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), custom);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_lore_is_supplied_only_for_a_referenced_script() {
        let root = Path::new("Prompts");
        let lore = root.join("Common/InitialMemories/cartridges_and_exploits.script");
        let mut files = BTreeMap::new();
        apply(root, &mut files).unwrap();
        assert!(!files.contains_key(&lore));
        files.insert(
            root.join("Common/world_knowledge.script"),
            Arc::from("RUN ./InitialMemories/cartridges_and_exploits.script"),
        );
        apply(root, &mut files).unwrap();
        assert!(files.contains_key(&lore));
        files.insert(lore.clone(), Arc::from("custom lore"));
        apply(root, &mut files).unwrap();
        assert_eq!(&*files[&lore], "custom lore");
    }

    #[test]
    fn missing_reaction_is_supplied_only_for_stock_twod_templates() {
        let root = Path::new("Prompts");
        let main = "TwoD/Default/main_template.txt";
        let reaction = root.join("TwoD/Default/react_template.txt");
        let mut files = BTreeMap::from([(
            root.join(main),
            super::super::portable_bundle::source(main).unwrap(),
        )]);
        apply(root, &mut files).unwrap();
        assert!(files[&reaction].contains("game_link_reaction"));
        files.insert(reaction.clone(), Arc::from("custom reaction"));
        apply(root, &mut files).unwrap();
        assert_eq!(&*files[&reaction], "custom reaction");
        files.remove(&reaction);
        files.insert(root.join(main), Arc::from("custom main"));
        apply(root, &mut files).unwrap();
        assert!(!files.contains_key(&reaction));
    }

    #[test]
    fn dated_lore_upgrades_unmodified_seeds_without_writing_the_profile() {
        let dir = std::env::temp_dir().join(format!("lore-upgrade-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let catalog = PromptCatalog::open_portable(&dir).unwrap();
        let seed = catalog
            .root()
            .join("Kind/Default/Scripts/character_seed.script");
        let old = include_str!("../../tests/fixtures/kind_wrapper_9f079bc44.script").trim_end();
        std::fs::write(&seed, old).unwrap();
        let shared = catalog.root().join("Common/CharacterSeeds/Kind.script");
        std::fs::remove_file(&shared).unwrap();
        let render = || {
            let snapshot = catalog
                .capture(CharacterId::Kind, Some("Default"))
                .unwrap()
                .unwrap();
            let mut vars = BTreeMap::new();
            vars.insert("SEED_CHARACTER_MEMORIES".into(), serde_json::json!(true));
            snapshot
                .render_turn(vars, "main_template.txt", RoleplayMode::Off)
                .unwrap()
                .0
                .initialization
        };
        let dated = |items: &[crate::prompts::PromptInitializationDeclaration]| {
            items
                .iter()
                .filter(|item| {
                    matches!(item, crate::prompts::PromptInitializationDeclaration::Memory {
                days_before_start: Some(_), rag_only: true, content, ..
            } if !content.contains("AGE_BEFORE_START"))
                })
                .count()
        };
        assert_eq!(dated(&render()), 42);
        assert_eq!(std::fs::read_to_string(&seed).unwrap(), old);
        assert!(!shared.exists());
        std::fs::write(&seed, format!("{old}\n// custom")).unwrap();
        assert_eq!(dated(&render()), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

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

use std::{collections::BTreeMap, path::PathBuf};

use neuromita::{character::CharacterId, prompts::PromptCatalog};
use ring::digest::{SHA256, digest};
use serde_json::Value;

fn fingerprint(value: &str) -> String {
    let normalized = value.replace("\r\n", "\n");
    let normalized = normalized.trim_end();
    digest(&SHA256, normalized.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn supplied_prompt_corpus_renders_and_matches_python_reference() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let directory = project.join("tests/fixtures/prompt-corpus");
    let root = project.join("Prompts");
    let reference: Value = serde_json::from_slice(
        &std::fs::read(directory.join("python_reference_sha256.json")).unwrap(),
    )
    .unwrap();
    let expected = reference["sets"].as_object().unwrap();
    let differences = reference["known_python_semantics_differences"]
        .as_object()
        .unwrap();
    let catalog = PromptCatalog::new(root);
    let mut total = 0;
    let mut matches = 0;
    for character in CharacterId::ALL {
        for info in catalog.list(character).unwrap() {
            let name = format!("{character}/{}", info.name);
            let expected = &expected[&name];
            assert!(!expected.is_null(), "unregistered prompt set {name}");
            let snapshot = catalog
                .capture(character, Some(&info.name))
                .unwrap()
                .unwrap();
            let rendered = snapshot
                .render(BTreeMap::new(), "main_template.txt")
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(
                !rendered.stable.is_empty(),
                "{name} rendered no stable instructions"
            );
            let stable = rendered
                .stable
                .iter()
                .map(|s| fingerprint(s))
                .collect::<Vec<_>>();
            let context = rendered
                .context
                .iter()
                .map(|s| fingerprint(s))
                .collect::<Vec<_>>();
            let python_stable: Vec<String> =
                serde_json::from_value(expected["stable"].clone()).unwrap();
            let python_context: Vec<String> =
                serde_json::from_value(expected["context"].clone()).unwrap();
            assert_eq!(
                stable.len(),
                python_stable.len(),
                "{name}: stable segment count"
            );
            assert_eq!(
                context.len(),
                python_context.len(),
                "{name}: context segment count"
            );
            if !differences.contains_key(&name) {
                assert_eq!(stable, python_stable, "{name}: stable segment content");
                assert_eq!(context, python_context, "{name}: context segment content");
                matches += 1;
            }
            total += 1;
        }
    }
    assert_eq!(total, 32, "uploaded corpus set coverage changed");
    assert_eq!(matches, 22, "Python/Rust exact-match coverage changed");
}

#[test]
fn supplied_prompt_corpus_preserves_embedded_json_and_local_scope() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts");
    let catalog = PromptCatalog::new(root);
    let crazy = catalog
        .capture(CharacterId::Crazy, Some("Default"))
        .unwrap()
        .unwrap()
        .render(BTreeMap::new(), "main_template.txt")
        .unwrap();
    let text = crazy.stable.join("\n");
    assert!(text.contains(r#""intents": [{"type": "intent.type", "payload": {}}]"#));
    assert!(
        crazy
            .context
            .iter()
            .any(|text| text.contains("Love: 1/100"))
    );
    let json_set = catalog
        .capture(CharacterId::Crazy, Some("DefaultJson"))
        .unwrap()
        .unwrap()
        .render(BTreeMap::new(), "main_template.txt")
        .unwrap();
    assert!(
        json_set
            .stable
            .iter()
            .any(|text| text.starts_with("Current context:"))
    );
}

#[test]
fn supplied_prompt_corpus_all_seed_paths_are_interpretable() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts");
    let catalog = PromptCatalog::new(root);
    let flags = [
        "SEED_INITIAL_MEMORIES",
        "SEED_CHARACTER_MEMORIES",
        "SEED_WORLD_LORE",
        "SEED_ROOMS_LORE",
        "SEED_MITAS_LORE",
        "SEED_ENTITY_LINKS",
    ];
    for character in CharacterId::ALL {
        let mut baseline = None;
        for info in catalog.list(character).unwrap() {
            let variables = flags
                .iter()
                .map(|flag| ((*flag).to_owned(), Value::Bool(true)))
                .collect();
            let snapshot = catalog
                .capture(character, Some(&info.name))
                .unwrap()
                .unwrap();
            let rendered = snapshot
                .render(variables, "main_template.txt")
                .unwrap_or_else(|error| panic!("{character}/{} seed: {error}", info.name));
            if character != CharacterId::GameMaster {
                // Initialization order varies with the template, the complete
                // multiset of facts, sources, islands and links must agree.
                let mut declarations: Vec<_> = rendered
                    .initialization
                    .iter()
                    .map(|d| format!("{d:?}"))
                    .collect();
                declarations.sort();
                let expected = baseline.get_or_insert_with(|| declarations.clone());
                assert_eq!(
                    expected.len(),
                    declarations.len(),
                    "{character}/{}",
                    info.name
                );
                for (a, b) in expected.iter().zip(declarations) {
                    assert_eq!(a, &b, "{character}/{}", info.name);
                }
            }
        }
    }
}

#[test]
fn supplied_postdsl_rules_match_python_reference() {
    use neuromita::{generation::StructuredResponse, prompts::PostDslProgram};
    use serde_json::{Map, json};

    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = project.join("tests/fixtures/prompt-corpus");
    let reference: Value =
        serde_json::from_slice(&std::fs::read(root.join("python_postdsl_reference.json")).unwrap())
            .unwrap();
    let sample = reference["text_input"].as_str().unwrap();
    let mut total = 0;
    for (name, expected) in reference["sets"].as_object().unwrap() {
        let script = std::fs::read_to_string(
            project
                .join("Prompts")
                .join(name)
                .join("PostScripts/main_rules.postscript"),
        )
        .unwrap();
        let program = PostDslProgram::parse(&script, BTreeMap::new()).unwrap();
        let mut vars = BTreeMap::from([
            ("Love".into(), json!(5)),
            ("attitude".into(), json!(60)),
            ("boredom".into(), json!(20)),
            ("stress".into(), json!(10)),
            ("secretExposed".into(), json!(false)),
        ]);
        let mut response = StructuredResponse::spoken(sample);
        if name == "Crazy/Default" || name == "Crazy/DefaultJson" {
            response.custom_fields = Some(Map::from_iter([
                ("love_change".into(), json!(2.0)),
                ("secret_trial".into(), json!(true)),
            ]));
        }
        let result = program
            .apply(response.segments, response.custom_fields, &vars)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        vars.extend(result.variables);
        assert_eq!(
            fingerprint(&result.segments[0].text),
            expected["text_sha256"],
            "{name}: Python PostDSL text mismatch"
        );
        assert_eq!(
            serde_json::to_value(vars).unwrap(),
            expected["variables"],
            "{name}: Python PostDSL variable mismatch"
        );
        total += 1;
    }
    assert_eq!(total, 9);
}

#[test]
fn supplied_custom_params_apply_real_formulas_and_boolean_fields() {
    use neuromita::generation::StructuredResponse;
    use serde_json::{Map, json};

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts");
    let catalog = PromptCatalog::new(root);
    for name in ["By_mactep_kot_new_mini", "By_mactep_kot_new_mini_Json"] {
        let snapshot = catalog
            .capture(CharacterId::Crazy, Some(name))
            .unwrap()
            .unwrap();
        let program = snapshot.post_dsl().unwrap();
        let mut response = StructuredResponse::spoken("Hello");
        response.custom_fields = Some(Map::from_iter([
            ("love_change".into(), json!(2.0)),
            ("secret_trial".into(), json!(true)),
        ]));
        let vars = BTreeMap::from([("Love".into(), json!(5))]);
        let result = program
            .apply(response.segments, response.custom_fields, &vars)
            .unwrap();
        assert_eq!(result.variables["Love"], json!(7.0));
        assert_eq!(result.variables["secret_trial"], json!(true));
    }
}

#[test]
fn crazy_keeps_private_lore_and_switches_persona_once() {
    use neuromita::prompts::PromptInitializationDeclaration;
    let catalog = PromptCatalog::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
    for preset in ["Default", "Lite"] {
        let snapshot = catalog
            .capture(CharacterId::Crazy, Some(preset))
            .unwrap()
            .unwrap();
        let base = catalog.root().join("Crazy").join(preset);
        let mut variables = BTreeMap::from([
            ("SEED_CHARACTER_MEMORIES".into(), Value::Bool(true)),
            ("secretExposedFirst".into(), Value::Bool(false)),
        ]);
        for (exposed, transition) in [(false, false), (true, true), (true, false)] {
            variables.insert("SEED_ENTITY_LINKS".into(), Value::Bool(exposed));
            variables.insert("secretExposed".into(), Value::Bool(exposed));
            let out = snapshot
                .render(variables.clone(), "main_template.txt")
                .unwrap();
            let text = out.stable.join("\n");
            let path = if exposed {
                "Main/mainCrazy.txt"
            } else {
                "Main/main.txt"
            };
            let persona = std::fs::read_to_string(base.join(path))
                .unwrap()
                .replace("\r\n", "\n");
            let event = std::fs::read_to_string(base.join("Events/SecretExposed.txt"))
                .unwrap()
                .replace("\r\n", "\n");
            assert!(text.contains(persona.trim()), "{preset} {path}");
            assert_eq!(
                text.matches(event.trim()).count(),
                usize::from(transition),
                "{preset}"
            );
            let guard = out
                .initialization
                .iter()
                .filter(|d| {
                    matches!(d,
                        PromptInitializationDeclaration::Memory { content, rag_only: false, .. }
                            if content.starts_with("Ты помнишь свою жестокость")
                    )
                })
                .count();
            assert_eq!(guard, 1, "{preset}");
            assert_eq!(out.initialization.iter().filter(|d| matches!(d,
                PromptInitializationDeclaration::Relation { subject, .. } if subject == "Цифровой игрок"
            )).count(), usize::from(exposed));
            variables.extend(out.variable_updates);
        }
    }
}

#[test]
fn dated_lore_is_character_scoped_and_opt_in() {
    use neuromita::prompts::PromptInitializationDeclaration;
    let catalog = PromptCatalog::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
    for (character, expected) in [
        (CharacterId::Crazy, 47),
        (CharacterId::Kind, 42),
        (CharacterId::Mila, 28),
        (CharacterId::Cappie, 33),
        (CharacterId::Creepy, 26),
        (CharacterId::ShortHair, 36),
        (CharacterId::Sleepy, 34),
        (CharacterId::Ghost, 9),
        (CharacterId::TwoD, 15),
    ] {
        for info in catalog.list(character).unwrap() {
            let set = info.name.as_str();
            let snapshot = catalog.capture(character, Some(set)).unwrap().unwrap();
            for enabled in [false, true] {
                let vars =
                    BTreeMap::from([("SEED_CHARACTER_MEMORIES".into(), Value::Bool(enabled))]);
                let output = snapshot.render(vars, "main_template.txt").unwrap();
                let mut count = 0;
                for item in output.initialization {
                    if let PromptInitializationDeclaration::Memory {
                        content,
                        days_before_start,
                        rag_only,
                        ..
                    } = item
                    {
                        assert!(!content.contains("AGE_BEFORE_START"));
                        if let Some(days) = days_before_start {
                            assert!(rag_only && days > 0);
                            count += 1;
                        }
                    }
                }
                assert_eq!(
                    count,
                    if enabled { expected } else { 0 },
                    "{character}/{set}"
                );
            }
        }
    }
}

#[test]
fn room_lore_follows_both_switches_and_stays_out_of_visible_memory() {
    use neuromita::prompts::PromptInitializationDeclaration;
    let catalog = PromptCatalog::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
    let expected: Vec<_> = include_str!("../Prompts/Common/InitialMemories/rooms_knowledge.script")
        .lines()
        .filter_map(|line| line.strip_prefix("SEED_RAG_MEMORY Normal | "))
        .map(|line| line.split_once(" ENTITIES ").unwrap().0)
        .collect();
    assert_eq!(expected.len(), 44);
    for actor in [CharacterId::Kind, CharacterId::Crazy] {
        for set in ["Default", "Lite"] {
            let snapshot = catalog.capture(actor, Some(set)).unwrap().unwrap();
            for (initial, rooms) in [(false, false), (true, false), (false, true), (true, true)] {
                let output = snapshot
                    .render(
                        BTreeMap::from([
                            ("SEED_INITIAL_MEMORIES".into(), Value::Bool(initial)),
                            ("SEED_ROOMS_LORE".into(), Value::Bool(rooms)),
                        ]),
                        "main_template.txt",
                    )
                    .unwrap();
                let mut found = Vec::new();
                for item in &output.initialization {
                    if let PromptInitializationDeclaration::Memory {
                        content,
                        rag_only,
                        priority,
                        ..
                    } = item
                    {
                        assert!(!content.starts_with("A digital wall safe in the Basement"));
                        if expected.contains(&content.as_str()) {
                            assert!(*rag_only && priority.eq_ignore_ascii_case("normal"));
                            found.push(content.as_str());
                        }
                    }
                }
                if initial && rooms {
                    assert_eq!(found, expected, "{actor} {set}");
                } else {
                    assert!(found.is_empty(), "{actor} {set}");
                }
            }
        }
    }
}

#[test]
fn world_facts_require_both_switches_and_stay_out_of_visible_memory() {
    use neuromita::prompts::PromptInitializationDeclaration;
    let catalog = PromptCatalog::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
    let expected = include_str!("../Prompts/Common/InitialMemories/cartridges_and_exploits.script")
        .lines()
        .filter_map(|line| line.strip_prefix("SEED_RAG_MEMORY "))
        .map(|line| {
            line.split_once('|')
                .unwrap()
                .1
                .split(" ENTITIES ")
                .next()
                .unwrap()
                .trim()
        })
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 14);
    for actor in [CharacterId::Kind, CharacterId::Crazy] {
        let snapshot = catalog.capture(actor, Some("Default")).unwrap().unwrap();
        for (initial, world) in [(false, false), (true, false), (false, true), (true, true)] {
            let output = snapshot
                .render(
                    BTreeMap::from([
                        ("SEED_INITIAL_MEMORIES".into(), Value::Bool(initial)),
                        ("SEED_WORLD_LORE".into(), Value::Bool(world)),
                    ]),
                    "main_template.txt",
                )
                .unwrap();
            for fact in &expected {
                let found = output
                    .initialization
                    .iter()
                    .filter_map(|item| match item {
                        PromptInitializationDeclaration::Memory {
                            content, rag_only, ..
                        } if content.as_str() == *fact => Some(*rag_only),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    found,
                    vec![true; usize::from(initial && world)],
                    "{actor} {fact}"
                );
            }
        }
    }
}

#[test]
fn personal_knowledge_is_opt_in_and_visible_only_to_its_owner() {
    use neuromita::prompts::PromptInitializationDeclaration;
    let catalog = PromptCatalog::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
    let mut facts = BTreeMap::new();
    for actor in CharacterId::ALL {
        if actor == CharacterId::GameMaster {
            continue;
        }
        let path = catalog
            .root()
            .join(format!("Common/CharacterSeeds/{actor}.script"));
        let source = std::fs::read_to_string(path).unwrap();
        for line in source.lines().filter(|l| l.starts_with("SEED_RAG_MEMORY ")) {
            let (_, body) = line.split_once('|').unwrap();
            let (body, entities) = body.split_once(" ENTITIES ").unwrap();
            assert!(!entities.trim().is_empty());
            let fact = body
                .split(" AGE_BEFORE_START ")
                .next()
                .unwrap()
                .trim()
                .to_owned();
            assert!(
                facts.insert(fact.clone(), actor).is_none(),
                "duplicate: {fact}"
            );
        }
        assert_eq!(
            facts.values().filter(|&&id| id == actor).count(),
            100,
            "{actor}"
        );
    }
    assert_eq!(facts.len(), 900);
    for actor in CharacterId::ALL {
        for set in catalog.list(actor).unwrap() {
            let snapshot = catalog.capture(actor, Some(&set.name)).unwrap().unwrap();
            for enabled in [false, true] {
                let output = snapshot
                    .render(
                        BTreeMap::from([("SEED_CHARACTER_MEMORIES".into(), Value::Bool(enabled))]),
                        "main_template.txt",
                    )
                    .unwrap();
                let mut found = std::collections::BTreeSet::new();
                for item in &output.initialization {
                    if let PromptInitializationDeclaration::Memory {
                        content,
                        rag_only,
                        entities,
                        ..
                    } = item
                        && let Some(owner) = facts.get(content)
                    {
                        assert_eq!(*owner, actor, "{actor}/{}: {content}", set.name);
                        assert!(*rag_only && !entities.is_empty());
                        assert!(found.insert(content), "repeated: {content}");
                    }
                }
                let expected = if enabled && actor != CharacterId::GameMaster {
                    100
                } else {
                    0
                };
                assert_eq!(
                    found.len(),
                    expected,
                    "{actor}/{} enabled={enabled}",
                    set.name
                );
                let visible = output.system_text();
                assert!(
                    !facts.keys().any(|fact| visible.contains(fact)),
                    "{actor}/{}",
                    set.name
                );
            }
        }
    }
}

#[test]
fn old_world_include_is_upgraded_in_memory_without_changing_user_files() {
    use neuromita::prompts::PromptInitializationDeclaration;
    let dir = std::env::temp_dir().join(format!("nm-world-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let catalog = PromptCatalog::open_portable(&dir).unwrap();
    let world = catalog.root().join("Common/world_knowledge.script");
    let child = catalog
        .root()
        .join("Common/InitialMemories/cartridges_and_exploits.script");
    let original = include_str!("fixtures/world_knowledge_f7d54b486.script");
    assert!(!original.contains("cartridges_and_exploits"));
    std::fs::write(&world, original).unwrap();
    std::fs::remove_file(&child).unwrap();
    let has_fact = || {
        let vars = BTreeMap::from([
            ("SEED_INITIAL_MEMORIES".into(), Value::Bool(true)),
            ("SEED_WORLD_LORE".into(), Value::Bool(true)),
        ]);
        let snapshot = catalog
            .capture(CharacterId::Kind, Some("Default"))
            .unwrap()
            .unwrap();
        snapshot.render(vars, "main_template.txt").unwrap().initialization.iter().any(|item| {
            matches!(item, PromptInitializationDeclaration::Memory { content, rag_only: true, .. }
                if content.starts_with("Игроки обычно устойчивее"))
        })
    };
    assert!(has_fact());
    assert_eq!(std::fs::read_to_string(&world).unwrap(), original);
    assert!(!child.exists());
    std::fs::write(
        &world,
        format!(
            "{original}
// custom
"
        ),
    )
    .unwrap();
    assert!(!has_fact());
    std::fs::remove_dir_all(dir).unwrap();
}

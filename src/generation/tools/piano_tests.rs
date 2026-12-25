use super::*;
use serde_json::json;

fn piano_request(state: &str, settings: &ToolSettings) -> String {
    let runtime = GameRuntimeContext {
        executor: GameExecutor::Unity,
        world: serde_json::from_value(json!({
            "prompt_contract_version": 2,
            "scene_mechanics": [
                {"mechanic": "easel", "state": "available"},
                {"mechanic": "piano_performance", "state": state, "preload": true}
            ]
        }))
        .unwrap(),
        skills: serde_json::from_value(json!([
            {"id": "easel", "title": "Easel", "description": "", "body": "paint!".repeat(3000)},
            {"id": "piano_performance", "title": "Piano", "description": "",
             "body": "piano.performance | actor.walk_to_target | MIDI keys 48–72"}
        ]))
        .unwrap(),
        ..Default::default()
    };
    ToolAvailability::for_turn(
        settings,
        CharacterId::Kind,
        GameExecutor::Unity,
        Some(&runtime),
    )
    .skill_sections()
    .join("\n")
}

#[test]
fn piano_instructions_reach_first_request_even_after_a_large_skill() {
    let mut settings = ToolSettings {
        load_skill: true,
        ..Default::default()
    };
    let first = piano_request("available", &settings);
    assert!(first.contains("[SKILLS]"));
    assert!(!first.contains("paint!"));
    settings.load_skill = false;
    let fallback = piano_request("available", &settings);
    settings.skill_loading_mode = SkillLoadingMode::Eager;
    let eager = piano_request("available", &settings);
    for prompt in [first, fallback, eager] {
        assert_eq!(prompt.matches("piano.performance").count(), 1);
        assert!(prompt.contains("actor.walk_to_target | MIDI keys 48–72"));
    }
}

#[test]
fn piano_preload_cannot_override_missing_or_unavailable_state() {
    let settings = ToolSettings {
        load_skill: true,
        ..Default::default()
    };
    for state in ["missing", "unavailable"] {
        let prompt = piano_request(state, &settings);
        assert!(!prompt.contains("piano.performance"));
        assert!(!prompt.contains("MIDI keys"));
        assert!(!prompt.contains("[LOADED SKILLS]"));
    }
}

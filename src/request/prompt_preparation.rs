use std::{collections::BTreeMap, sync::Arc};

use serde_json::Value;

use thiserror::Error;

use crate::{
    character::{CharacterContext, CharacterError, CharacterHandle},
    generation::PreparedPrompt,
    identity::RequestId,
    interaction::TurnIntent,
    prompts::{PostDslProgram, PromptError, PromptSetSnapshot, RenderedPrompt},
    timeline::{ContextPosition, selection::TimelineAdmission},
};

#[derive(Debug, Error)]
pub(crate) enum PromptPreparationError {
    #[error(transparent)]
    Character(#[from] CharacterError),
    #[error(transparent)]
    Catalog(#[from] PromptError),
    #[error("prompt initialization: {0}")]
    Initialization(String),
    #[error("prompt filesystem task: {0}")]
    FileTask(String),
}

pub(crate) struct PreparedCharacterTurn {
    pub context: CharacterContext,
    pub prompt: Option<PreparedPrompt>,
    pub post_dsl: Option<PostDslProgram>,
    pub variable_updates: BTreeMap<String, Value>,
}

#[derive(Clone, Default)]
pub(crate) struct PromptPreparation;

impl PromptPreparation {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Builds a character-owned context, applies declarative seed commands via
    /// the character's Timeline owner, and renders the provider-neutral prompt.
    /// The catalog never mutates a character or stores canonical memory.
    // The request-admission tuple must remain explicit at this owner boundary.
    #[expect(
        clippy::too_many_arguments,
        reason = "keep typed request admission explicit"
    )]
    pub(crate) async fn prepare(
        &self,
        character: &CharacterHandle,
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
        admission: TimelineAdmission,
        roleplay: crate::settings::RoleplayMode,
        captured: Option<Arc<PromptSetSnapshot>>,
    ) -> Result<PreparedCharacterTurn, PromptPreparationError> {
        let mut context = character
            .prepare(request, Arc::clone(&guidance), intent, at, admission)
            .await?;
        // The selected program was captured at admission. Execution never
        // observes later changes to config, templates, or PostDSL files.
        let Some(captured) = captured else {
            return Ok(PreparedCharacterTurn {
                context,
                prompt: None,
                post_dsl: None,
                variable_updates: BTreeMap::new(),
            });
        };
        let variables = context.variables.clone();
        let (rendered, post_dsl) = tokio::task::spawn_blocking(move || {
            captured.render_turn(variables, "main_template.txt", roleplay)
        })
        .await
        .map_err(|error| PromptPreparationError::FileTask(error.to_string()))??;
        if !rendered.initialization.is_empty() {
            if !matches!(at, ContextPosition::Latest) {
                return Err(PromptPreparationError::Initialization(
                    "initialization is forbidden at a historical context".into(),
                ));
            }
            let commands = super::prompt_initialization::commands(&rendered.initialization)
                .map_err(PromptPreparationError::Initialization)?;
            let (updated, _) = character
                .initialize_and_prepare(request, guidance, intent, at, admission, commands)
                .await?;
            context = updated;
        }
        // Stage nonlocal SET in the request snapshot for LLM and PostDSL.
        // Only accepted replies persist it through the Timeline owner.
        let variable_updates = rendered.variable_updates.clone();
        context.variables.extend(variable_updates.clone());
        Ok(PreparedCharacterTurn {
            context,
            prompt: Some(convert(rendered)),
            post_dsl,
            variable_updates,
        })
    }
}

fn convert(rendered: RenderedPrompt) -> PreparedPrompt {
    PreparedPrompt::new(rendered.set_name, rendered.stable, rendered.context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        character::{CharacterId, CharacterRegistry},
        identity::RequestId,
        prompts::PromptCatalog,
        timeline::SessionTimeline,
    };
    use std::{fs, sync::Mutex};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn full_stock_lore_commits_once_without_consuming_active_fact_slots() {
        use crate::memory::{MAX_MEMORY_EDIT_CHANGES, MemoryKind};
        let catalog =
            PromptCatalog::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
        let flags = [
            "SEED_INITIAL_MEMORIES",
            "SEED_CHARACTER_MEMORIES",
            "SEED_WORLD_LORE",
            "SEED_ROOMS_LORE",
            "SEED_MITAS_LORE",
            "SEED_ENTITY_LINKS",
            "CANONICAL_MISIDE_STORY",
        ];
        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        for id in CharacterId::ALL {
            if id == CharacterId::GameMaster {
                continue;
            }
            let character = registry.get(id).unwrap();
            let vars = flags
                .iter()
                .map(|key| ((*key).to_owned(), Value::Bool(true)))
                .collect();
            let snapshot = catalog.capture(id, Some("Default")).unwrap().unwrap();
            let rendered = snapshot.render(vars, "main_template.txt").unwrap();
            let commands =
                super::super::prompt_initialization::commands(&rendered.initialization).unwrap();
            let count = commands
                .iter()
                .filter(|cmd| {
                    matches!(
                        cmd,
                        crate::memory::MemoryCommand::SeedFromPrompt { rag_only: true, .. }
                    )
                })
                .count();
            assert!(count >= 100);
            if id == CharacterId::Crazy {
                assert!(commands.len() > MAX_MEMORY_EDIT_CHANGES);
                let before = character.memories().await.unwrap();
                assert!(
                    character
                        .edit_memories(before, commands.clone())
                        .await
                        .is_err()
                );
                assert!(character.memories().await.unwrap().records().is_empty());
            }
            for first in [true, false] {
                let admission = {
                    let timeline = timeline.lock().unwrap();
                    timeline.admission(id, timeline.selection()).unwrap()
                };
                let (context, changed) = character
                    .initialize_and_prepare(
                        RequestId::new(),
                        "hello".into(),
                        TurnIntent::Initiate,
                        ContextPosition::Latest,
                        admission,
                        commands.clone(),
                    )
                    .await
                    .unwrap();
                assert_eq!(changed, first, "{id}");
                let after = character.memories().await.unwrap();
                let rag = after
                    .records()
                    .iter()
                    .filter(|m| m.kind == MemoryKind::RagOnly)
                    .collect::<Vec<_>>();
                assert_eq!(rag.len(), count, "{id}");
                // The character projection feeds retrieval. Only its shortlist can
                // become visible to the model, not the entire RAG candidate pool.
                assert_eq!(
                    context
                        .memories
                        .iter()
                        .filter(|m| m.kind == MemoryKind::RagOnly)
                        .count(),
                    count
                );
                let off = crate::knowledge::memory_context::lexical_selected_ids(
                    &context.memories,
                    "Мита кольцо портал кофе",
                );
                assert!(rag.iter().all(|m| !off.contains(&m.id)));
            }
        }
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn react_uses_selected_personality_with_or_without_legacy_template() {
        let root = std::env::temp_dir().join(format!("neuro-react-{}", uuid::Uuid::new_v4()));
        let set = root.join("Crazy/Imported");
        fs::create_dir_all(&set).unwrap();
        fs::write(
            set.join("main_template.txt"),
            "[<identity.txt>]\n[<@state.txt>]",
        )
        .unwrap();
        fs::write(set.join("identity.txt"), "Imported personality").unwrap();
        fs::write(set.join("state.txt"), "Current behavior").unwrap();

        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        let character = registry.get(CharacterId::Crazy).unwrap();
        let cause = crate::identity::EventId::new();
        timeline
            .lock()
            .unwrap()
            .observe(CharacterId::Crazy, cause, Arc::from("door opened"))
            .unwrap();
        for legacy_template in [false, true] {
            if legacy_template {
                fs::write(set.join("react_template.txt"), "Short reaction").unwrap();
            }
            let admission = {
                let timeline = timeline.lock().unwrap();
                timeline
                    .admission(CharacterId::Crazy, timeline.selection())
                    .unwrap()
            };
            let result = PromptPreparation::new()
                .prepare(
                    &character,
                    RequestId::new(),
                    "event".into(),
                    TurnIntent::React(cause),
                    ContextPosition::Latest,
                    admission,
                    Default::default(),
                    PromptCatalog::new(&root)
                        .capture(CharacterId::Crazy, Some("Imported"))
                        .unwrap(),
                )
                .await
                .unwrap();
            let prompt = result.prompt.unwrap();
            assert_eq!(prompt.stable.as_ref(), &[Arc::from("Imported personality")]);
            assert_eq!(prompt.dynamic.as_ref(), &[Arc::from("Current behavior")]);
        }
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn initializes_through_character_owner_and_renders_from_refreshed_context() {
        let root = std::env::temp_dir().join(format!("neuro-prep-{}", uuid::Uuid::new_v4()));
        let set = root.join("Crazy/Default");
        fs::create_dir_all(&set).unwrap();
        fs::write(
            set.join("config.json"),
            r#"{"variables":{"attitude":5,"player_name":"Guest"}}"#,
        )
        .unwrap();
        fs::write(
            set.join("main_template.txt"),
            "[<identity.txt>]\n[<@state.script>]\n[<init.script>]",
        )
        .unwrap();
        fs::write(set.join("identity.txt"), "Player [{player_name}]").unwrap();
        fs::write(
            set.join("state.script"),
            "IF attitude < 40 THEN\n RETURN 'bad'\nELSE\n RETURN 'good'\nENDIF",
        )
        .unwrap();
        fs::write(
            set.join("init.script"),
            "SEED_MEMORY High | First prompt fact ENTITIES Mita\n",
        )
        .unwrap();

        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        let character = registry.get(CharacterId::Crazy).unwrap();
        let operation = PromptPreparation::new();
        let guidance: Arc<str> = "message from player".into();
        let admission = {
            let timeline = timeline.lock().unwrap();
            timeline
                .admission(CharacterId::Crazy, timeline.selection())
                .unwrap()
        };
        let result = operation
            .prepare(
                &character,
                RequestId::new(),
                Arc::clone(&guidance),
                TurnIntent::Initiate,
                ContextPosition::Latest,
                admission,
                Default::default(),
                PromptCatalog::new(&root)
                    .capture(CharacterId::Crazy, None)
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            result.context.variables["CURRENT_INPUT"],
            "message from player"
        );
        assert_eq!(result.context.variables["attitude"], 60.0);
        assert!(
            result
                .context
                .memories
                .iter()
                .any(|m| m.content == "First prompt fact")
        );
        assert_eq!(
            result.prompt.as_ref().unwrap().stable.as_ref(),
            &[Arc::from("Player Guest")]
        );
        assert_eq!(
            result.prompt.as_ref().unwrap().dynamic.as_ref(),
            &[Arc::from("good")]
        );
        assert_eq!(
            result.context.prompt.as_ref(),
            crate::character::character_definition(CharacterId::Crazy).prompt
        );
        let conversation =
            crate::generation::LlmConversation::from_context_with_memory(&result.context, &None);
        let segments = conversation.system_segments(&result.context, result.prompt.as_ref());
        assert!(segments.iter().any(|segment| segment == "Player Guest"));
        assert!(!segments.iter().any(|segment| segment == "good"));
        assert!(
            !segments
                .iter()
                .any(|segment| segment.contains("Отвечай от лица"))
        );
        let legacy = conversation.system_segments(&result.context, None);
        assert_eq!(legacy.len(), 1);
        assert!(legacy[0].contains(result.context.prompt.as_ref()));

        let admission = {
            let timeline = timeline.lock().unwrap();
            timeline
                .admission(CharacterId::Crazy, timeline.selection())
                .unwrap()
        };
        let second = operation
            .prepare(
                &character,
                RequestId::new(),
                guidance,
                TurnIntent::Initiate,
                ContextPosition::Latest,
                admission,
                Default::default(),
                PromptCatalog::new(&root)
                    .capture(CharacterId::Crazy, Some("Default"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(result.context.memories, second.context.memories);
        assert_eq!(result.context.anchor, second.context.anchor);
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn historical_context_cannot_initialize_memory() {
        let root = std::env::temp_dir().join(format!("neuro-prep-{}", uuid::Uuid::new_v4()));
        let set = root.join("Crazy/Default");
        fs::create_dir_all(&set).unwrap();
        fs::write(set.join("main_template.txt"), "[<init.script>]").unwrap();
        fs::write(
            set.join("init.script"),
            "SEED_MEMORY High | Historical seed\n",
        )
        .unwrap();
        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        let character = registry.get(CharacterId::Crazy).unwrap();
        let (admission, at) = {
            let timeline = timeline.lock().unwrap();
            (
                timeline
                    .admission(CharacterId::Crazy, timeline.selection())
                    .unwrap(),
                ContextPosition::At(timeline.anchor()),
            )
        };
        let result = PromptPreparation::new()
            .prepare(
                &character,
                RequestId::new(),
                "".into(),
                TurnIntent::Initiate,
                at,
                admission,
                Default::default(),
                PromptCatalog::new(&root)
                    .capture(CharacterId::Crazy, None)
                    .unwrap(),
            )
            .await;
        assert!(matches!(
            result,
            Err(PromptPreparationError::Initialization(_))
        ));
        assert!(character.memories().await.unwrap().records().is_empty());
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn bad_prompt_does_not_change_character_memory() {
        let root = std::env::temp_dir().join(format!("neuro-prep-{}", uuid::Uuid::new_v4()));
        let set = root.join("Crazy/Default");
        fs::create_dir_all(&set).unwrap();
        fs::write(
            set.join("main_template.txt"),
            "[<init.script>]\n[<missing.txt>]",
        )
        .unwrap();
        fs::write(
            set.join("init.script"),
            "SEED_MEMORY High | Do not commit\n",
        )
        .unwrap();
        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        let character = registry.get(CharacterId::Crazy).unwrap();
        let admission = {
            let timeline = timeline.lock().unwrap();
            timeline
                .admission(CharacterId::Crazy, timeline.selection())
                .unwrap()
        };
        let result = PromptPreparation::new()
            .prepare(
                &character,
                RequestId::new(),
                "".into(),
                TurnIntent::Initiate,
                ContextPosition::Latest,
                admission,
                Default::default(),
                PromptCatalog::new(&root)
                    .capture(CharacterId::Crazy, None)
                    .unwrap(),
            )
            .await;
        assert!(matches!(result, Err(PromptPreparationError::Catalog(_))));
        assert!(character.memories().await.unwrap().records().is_empty());
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn nonlocal_set_is_staged_but_not_committed_before_acceptance() {
        let root = std::env::temp_dir().join(format!("neuro-set-{}", uuid::Uuid::new_v4()));
        let set = root.join("Crazy/Default");
        fs::create_dir_all(&set).unwrap();
        fs::write(set.join("config.json"), r#"{"variables":{"Love":0}}"#).unwrap();
        fs::write(set.join("main_template.txt"), "[<init.script>]").unwrap();
        fs::write(set.join("init.script"), "SET Love = 8\nRETURN str(Love)\n").unwrap();
        fs::create_dir_all(set.join("PostScripts")).unwrap();
        fs::write(
            set.join("PostScripts/main_rules.postscript"),
            "RULE love\n MATCH FIELD \"love_change\"\n ACTIONS\n  SET Love = Love + love_change\n END_ACTIONS\nEND_RULE\n",
        )
        .unwrap();
        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        let character = registry.get(CharacterId::Crazy).unwrap();
        let admission = {
            let timeline = timeline.lock().unwrap();
            timeline
                .admission(CharacterId::Crazy, timeline.selection())
                .unwrap()
        };
        let initial_anchor = timeline.lock().unwrap().anchor();
        let prepared = PromptPreparation::new()
            .prepare(
                &character,
                RequestId::new(),
                "".into(),
                TurnIntent::Initiate,
                ContextPosition::Latest,
                admission,
                Default::default(),
                PromptCatalog::new(&root)
                    .capture(CharacterId::Crazy, None)
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            prepared.variable_updates.get("Love"),
            Some(&serde_json::json!(8))
        );
        assert_eq!(
            prepared.context.variables.get("Love"),
            Some(&serde_json::json!(8))
        );
        assert_eq!(
            prepared.prompt.as_ref().unwrap().stable.as_ref(),
            &[Arc::from("8")]
        );
        let mut response = crate::generation::StructuredResponse::spoken("Hello");
        response.custom_fields = Some(serde_json::Map::from_iter([(
            "love_change".into(),
            serde_json::json!(1),
        )]));
        let applied = prepared
            .post_dsl
            .as_ref()
            .unwrap()
            .apply(
                response.segments,
                response.custom_fields,
                &prepared.context.variables,
            )
            .unwrap();
        assert_eq!(applied.variables["Love"], serde_json::json!(9));
        assert_eq!(timeline.lock().unwrap().anchor(), initial_anchor);
        assert!(
            !character
                .debug_variables()
                .await
                .unwrap()
                .contains_key("Love")
        );
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }
}

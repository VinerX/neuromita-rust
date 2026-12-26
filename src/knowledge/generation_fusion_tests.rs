use super::*;
use crate::{
    character::{CharacterContext, GenerationFocus, ReactionCause},
    generation::LlmConversation,
    identity::EventId,
    interaction::TurnIntent,
    knowledge::history_selection::Decision,
    memory::{MemoryId, MemoryPriority},
    settings::{
        AppSettings, HistoryGenerationMode, HistoryGenerationSettings, HistoryQueryRole,
        HistoryQueryTail, MemoryProfile,
    },
    timeline::{
        ContextAnchor,
        conversation::{ConversationMessage, ConversationSpeaker, append_conversation_message},
        domain::{AppendGuard, BranchId, EventKind, SessionId, TimelineStore},
        selection::{TimelineSelection, TimelineTurn},
        view::TimelineMessageQueries,
    },
};

fn corpus() -> (CharacterContext, EventId) {
    use ConversationSpeaker::{Character, Player};
    let actor = CharacterId::Crazy;
    let other = CharacterId::Kind;
    let mut store = TimelineStore::new();
    let branch = BranchId::new();
    store.create_session(SessionId::new(), branch).unwrap();
    let mut add = |speaker, text: &str, listener| {
        let head = store.branch(branch).unwrap().head_sequence;
        let message = ConversationMessage::new(
            format!("profile-{head}"),
            speaker,
            serde_json::json!(text),
            [listener],
        );
        let id = message.id;
        append_conversation_message(
            &mut store,
            branch,
            head,
            AppendGuard {
                selection_generation: 1,
                context: None,
                accepted_reply_revision: None,
            },
            message,
        )
        .unwrap();
        id
    };
    add(Player, "Кварцит север", actor);
    for index in 1..105 {
        add(Player, &format!("Кварцит архив {index}"), actor);
    }
    add(Player, "Кварцит hidden", other);
    add(Character(other), "foreign", actor);
    add(Character(actor), "assistant", actor);
    add(Player, "  ", actor);
    add(Player, &"Кварцит север ".repeat(75), actor);
    let current = add(Player, &"событие ".repeat(140), actor);
    let view = TimelineMessageQueries::capture(&store, branch, actor, None).unwrap();
    assert_eq!(view.messages().len(), 110);
    let mut context = CharacterContext {
        character_id: actor,
        variables: Default::default(),
        description: "описание".into(),
        prompt: "".into(),
        runtime_context: None,
        state: Default::default(),
        working_state: Default::default(),
        memories: vec![MemoryRecord::fact(
            MemoryId::new(),
            MemoryPriority::Normal,
            "Кварцит факт",
        )],
        memory_relations: Vec::new(),
        memory_islands: Vec::new(),
        game: None,
        reminders: Vec::new(),
        current_input: "длинный ввод 🧭 ".repeat(180).into(),
        focus: GenerationFocus {
            intent: TurnIntent::Reply(current),
            reaction: Some(ReactionCause {
                event_id: current,
                kind: EventKind::PlayerMessage,
                description: Some("原因 ".repeat(300).into()),
            }),
        },
        anchor: ContextAnchor {
            branch_id: branch.0,
            through: view.through,
        },
        turn: TimelineTurn::fixture(
            TimelineSelection {
                branch_id: branch,
                generation: 1,
            },
            actor,
            view.through,
            0,
            Some(current),
        ),
        view,
        game_key: None,
        game_guard: None,
        player_relationship: Default::default(),
    };
    context.working_state.focus = "focus ".repeat(150);
    (context, current)
}

fn policy() -> HistoryGenerationSettings {
    HistoryGenerationSettings {
        mode: HistoryGenerationMode::Keyword,
        query_tail: Some(HistoryQueryTail {
            messages: 1,
            role: HistoryQueryRole::Player,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn python_profiles_share_one_history_corpus_and_account_for_every_query_character() {
    let (corpus, current) = corpus();
    let visible = corpus.view.messages();
    for (profile, active, limit, candidates, history_count) in [
        (MemoryProfile::Optimized, 20, 20, 32, 19),
        (MemoryProfile::Balanced, 35, 50, 50, 49),
        (MemoryProfile::Large, 50, 75, 60, 60),
    ] {
        let context = corpus.clone();
        let mut settings = AppSettings::initial_profile();
        settings.history_generation = policy();
        profile.apply(&mut settings);
        assert_eq!(MemoryProfile::detect(&settings), Some(profile));
        let policy = settings.history_generation;
        policy.validate().unwrap();
        let window = HistoryWindow::for_retrieval(&context.view, Some(current), policy);
        let (query, compact, budget) = LlmConversation::history_query(
            &context,
            &window,
            Some(current),
            policy.query_tail,
            None,
        );
        assert!(compact.is_none());
        let retrieval = GenerationRetrieval::new(&context, &window, &query, policy);
        let (_, without_tail, short_budget) =
            LlmConversation::history_query(&context, &window, Some(current), None, None);
        let without_tail = without_tail.unwrap();
        assert_eq!((short_budget.used, short_budget.limit), (512, 512));
        assert_eq!(short_budget.history, 0);
        assert!(short_budget.exclusions.is_none());
        let baseline = history_retrieval::search_archived_history(
            context.character_id,
            &context.view,
            &window,
            &without_tail,
            retrieval.bounds.lexical_candidates(),
        )
        .unwrap();
        assert!(baseline.hits.is_empty());
        let history = history_retrieval::search_archived_history(
            context.character_id,
            &context.view,
            &window,
            &query,
            retrieval.bounds.lexical_candidates(),
        )
        .unwrap();
        let mut trace = HistorySelection::new(policy, window.archived_count());
        trace.query_budget = Some(Box::new(budget));
        let result = select_lexical_generation(
            retrieval,
            &history,
            RetrievalMethod::Keyword,
            None,
            &mut trace,
        )
        .unwrap();
        assert!(result.uses_archive);
        let rendered = result.text.unwrap();
        let wire = serde_json::to_string(&trace).unwrap();
        assert!(!wire.contains("Кварцит"));
        let trace: HistorySelection = serde_json::from_str(&wire).unwrap();
        assert_eq!(trace.outcome, Selection::Selected);
        assert_eq!(usize::from(trace.active_limit), active);
        assert_eq!(trace.limit, limit);
        assert_eq!(trace.archived, visible.len() - active);
        let budget = trace.query_budget.as_ref().unwrap();
        assert_eq!((budget.used, budget.limit), (2048, 2048));
        assert_eq!(budget.used, query.chars().count());
        let shares = [
            budget.input,
            budget.reaction,
            budget.focus,
            budget.event,
            budget.history,
        ];
        assert!(shares.iter().all(|n| (408..=409).contains(n)));
        assert_eq!(shares.iter().sum::<usize>() + 4, budget.used);
        assert_eq!(budget.description, 0);
        let tail = query.split_once('\n').unwrap().1;
        assert_eq!(tail.chars().count(), budget.history);
        assert!(tail.starts_with("Кварцит"));
        assert!(
            !query.contains("foreign") && !query.contains("assistant") && !query.contains("hidden")
        );
        let excluded = budget.exclusions.as_ref().unwrap();
        assert_eq!(excluded.outside_window, trace.archived);
        assert_eq!(excluded.current, 1);
        assert_eq!(excluded.non_dialogue, 1);
        assert_eq!(excluded.wrong_role, 1);
        assert_eq!(excluded.empty, 1);
        assert_eq!(excluded.over_slots, active - 5);

        assert_eq!(history.hits.len(), candidates);
        assert_eq!(trace.candidates.len(), candidates + 1);
        let mut included = Vec::new();
        for row in &trace.candidates {
            let present = rendered.contains(&row.id.to_string());
            assert_eq!(row.decision == Decision::Included, present);
            if row.history {
                assert!(window.is_archived(EventId(row.id)));
                if present {
                    included.push(row.id);
                }
            }
        }
        // The oldest message matches both tail terms. The remaining ties prefer recency.
        let expected = std::iter::once(&visible[0])
            .chain(visible[1..trace.archived].iter().rev())
            .take(history_count)
            .map(|message| message.event_id.0)
            .collect::<Vec<_>>();
        assert_eq!(included, expected, "{profile:?}");
        assert_eq!(rendered.matches("event=").count(), history_count);
        assert_eq!(
            trace
                .candidates
                .iter()
                .filter(|row| row.decision == Decision::Limit)
                .count(),
            history.hits.len() - history_count
        );
        assert!(rendered.contains("Кварцит факт"));
        assert!(!rendered.contains("hidden"));
    }
}

#[test]
fn private_lexical_distinguishes_text_budget_from_result_limit() {
    let (mut context, current) = corpus();
    let policy = HistoryGenerationSettings {
        max_results: 3,
        ..policy()
    };
    context.memories = (1..=40)
        .map(|id| {
            MemoryRecord::fact(
                MemoryId(uuid::Uuid::from_u128(id)),
                MemoryPriority::Normal,
                format!("amber {}", "я".repeat(crate::memory::MAX_FACT_CHARS - 6)),
            )
        })
        .collect();
    let window = HistoryWindow::for_retrieval(&context.view, Some(current), policy);
    let retrieval = GenerationRetrieval::new(&context, &window, "amber", policy);
    let mut trace = HistorySelection::new(policy, window.archived_count());
    let hits = private_lexical(&mut trace, retrieval, policy.mode).unwrap();
    let selected =
        render_generation_selection(retrieval, hits, None, None, Some(&mut trace)).unwrap();
    assert!(!selected.uses_archive);
    assert_eq!(trace.outcome, Selection::NoHistory);
    let rendered = selected.text.unwrap();
    assert_eq!(trace.candidates.len(), context.memories.len());
    assert_eq!(
        trace.candidates[..3]
            .iter()
            .map(|row| row.decision)
            .collect::<Vec<_>>(),
        [Decision::Included, Decision::Included, Decision::TextBudget]
    );
    assert!(
        trace.candidates[3..]
            .iter()
            .all(|row| row.decision == Decision::Limit)
    );
    for row in &trace.candidates {
        assert_eq!(
            rendered.contains(&row.id.to_string()),
            row.decision == Decision::Included
        );
    }
}

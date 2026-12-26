use super::*;
use crate::{
    character::{GenerationFocus, ReactionCause},
    identity::CharacterId,
    interaction::TurnIntent,
    knowledge::history_retrieval::{HistorySearchConfig, search_archived_history},
    timeline::{
        ContextAnchor,
        conversation::{ConversationMessage, ConversationSpeaker, append_conversation_message},
        domain::{AppendGuard, BranchId, SessionId, TimelineStore},
        selection::{TimelineSelection, TimelineTurn},
        view::TimelineMessageQueries,
    },
};

fn fixture() -> (CharacterContext, HistoryWindow, EventId, EventId) {
    let actor = CharacterId::Crazy;
    let other = CharacterId::Kind;
    let mut store = TimelineStore::new();
    let session = SessionId::new();
    let branch = BranchId::new();
    store.create_session(session, branch).unwrap();
    let mut add = |speaker, text: &str, listener| {
        let message = ConversationMessage::new(text, speaker, serde_json::json!(text), [listener]);
        let id = message.id;
        let head = store.branch(branch).unwrap().head_sequence;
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
    use ConversationSpeaker::{Character, Player};
    add(Player, "Кварцит у моста", actor);
    add(Player, "Saffron in the kitchen", actor);
    add(Player, "Секрет чужой комнаты", actor);
    let origin = add(Player, "Кварцит", actor);
    add(Character(actor), "Saffron", actor);
    add(Player, "ещё 🧭", actor);
    add(Character(other), "Секрет", actor);
    add(Player, "hidden", other);
    let current = add(Player, "Дальше?", actor);
    let view = TimelineMessageQueries::capture(&store, branch, actor, None).unwrap();
    let window = HistoryWindow::capture(&view, Some(current), 5);
    assert_eq!(window.archived_count(), 3);
    let context = CharacterContext {
        character_id: actor,
        variables: Default::default(),
        description: "описание".into(),
        prompt: "".into(),
        runtime_context: None,
        state: Default::default(),
        working_state: Default::default(),
        memories: Vec::new(),
        memory_relations: Vec::new(),
        memory_islands: Vec::new(),
        game: None,
        reminders: Vec::new(),
        current_input: "".into(),
        focus: GenerationFocus {
            intent: TurnIntent::Reply(current),
            reaction: Some(ReactionCause {
                event_id: current,
                kind: EventKind::PlayerMessage,
                description: Some("Дальше?".into()),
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
    (context, window, current, origin)
}

#[test]
fn long_input_preserves_reaction_focus_and_ranked_archive_evidence() {
    let (mut context, window, current, origin) = fixture();
    context.current_input = "длинный ввод 🧭 ".repeat(300).into();
    context.working_state.focus = "фокус".into();
    for (role, messages, question, expected) in [
        (
            HistoryQueryRole::Conversation,
            2,
            None,
            "Saffron in the kitchen",
        ),
        (HistoryQueryRole::Player, 1, Some(origin), "Кварцит у моста"),
        (
            HistoryQueryRole::Assistant,
            1,
            Some(origin),
            "Saffron in the kitchen",
        ),
        (
            HistoryQueryRole::Conversation,
            1,
            Some(origin),
            "Кварцит у моста",
        ),
    ] {
        let tail = HistoryQueryTail {
            role,
            messages,
            ..Default::default()
        };
        let (query, compact, budget) =
            LlmConversation::history_query(&context, &window, Some(current), Some(tail), question);
        assert!(compact.is_none());
        assert_eq!((budget.used, budget.limit), (query.chars().count(), 2048));
        assert_eq!(budget.reaction, "Дальше?".chars().count());
        assert_eq!(budget.event, 0);
        assert_eq!(budget.focus, 5);
        assert!(budget.history > 0);
        let excluded = budget.exclusions.unwrap();
        assert_eq!(excluded.current, 1);
        assert_eq!(excluded.outside_window, 3);
        assert_eq!(
            excluded.wrong_role + excluded.over_slots + usize::from(messages),
            3
        );
        assert_eq!(query.chars().count(), 2048);
        assert!(query.starts_with("длинный ввод 🧭"));
        assert_eq!(query.matches("Дальше?").count(), 1);
        assert!(query.contains("Дальше? фокус\n"));
        let result = search_archived_history(
            context.character_id,
            &context.view,
            &window,
            &query,
            HistorySearchConfig::default(),
        )
        .unwrap();
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].content, expected);
        #[cfg(feature = "sqlite-system")]
        {
            let fts = crate::knowledge::history_retrieval::search_archived_history_fts(
                context.character_id,
                &context.view,
                &window,
                &query,
                HistorySearchConfig::default(),
            )
            .unwrap();
            assert_eq!(fts.hits.len(), 1);
            assert_eq!(fts.hits[0].content, expected);
        }
    }
}

#[test]
fn active_tail_filters_before_prioritizing_and_charging_slots() {
    let (context, window, current, origin) = fixture();
    let tail = |role, question, max_chars_per_message| {
        recent_messages(
            &context.view,
            &window,
            Some(current),
            Some(HistoryQueryTail {
                role,
                messages: 3,
                max_chars_per_message,
            }),
            question,
        )
        .0
    };
    use HistoryQueryRole::{Assistant, Conversation, Player};
    assert_eq!(
        tail(Conversation, Some(origin), 1200),
        ["Кварцит", "ещё 🧭", "Saffron"]
    );
    assert_eq!(tail(Player, Some(current), 5), ["ещё 🧭", "Кварц"]);
    assert_eq!(tail(Assistant, Some(origin), 1200), ["Saffron"]);
    let archived = context.view.messages()[0].event_id;
    assert_eq!(
        tail(Conversation, Some(archived), 1200),
        ["ещё 🧭", "Saffron", "Кварцит"]
    );
}

#[test]
fn without_tail_each_limit_keeps_the_cause_and_focus() {
    let (mut context, window, current, origin) = fixture();
    context.current_input = "я".repeat(3000).into();
    context.working_state.focus = "鍵".into();
    let (full, compact, budget) =
        LlmConversation::history_query(&context, &window, Some(current), None, Some(origin));
    assert_eq!((budget.used, budget.limit), (512, 512));
    assert!(budget.exclusions.is_none());
    for (query, limit) in [(full, 2048), (compact.unwrap(), 512)] {
        assert_eq!(query.chars().count(), limit);
        assert!(query.ends_with(" Дальше? 鍵"));
        assert!(!query.contains('\n'));
    }
    let off = HistoryQueryTail {
        messages: 0,
        ..Default::default()
    };
    let (query, compact, budget) =
        LlmConversation::history_query(&context, &window, Some(current), Some(off), Some(origin));
    assert_eq!((budget.used, budget.limit), (2048, 2048));
    assert!(budget.exclusions.is_none());
    assert!(compact.is_none());
    assert_eq!(query.chars().count(), 2048);
    assert!(query.ends_with(" Дальше? 鍵"));
}

#[test]
fn long_sources_share_space_and_unused_capacity_returns_to_the_rest() {
    let input = "я".repeat(2500);
    let cause = "語".repeat(2500);
    let focus = "f".repeat(2500);
    let base = QueryBase {
        input: &input,
        reaction: &cause,
        focus: &focus,
        event: &cause,
        fallback: "",
    };
    let recent = ["🦊".repeat(1200), "д".repeat(1200), "ok".to_owned()];
    let (query, budget) = base.render(&recent, QUERY_LIMIT);
    assert_eq!((budget.history, budget.used), (510, 2048));
    assert_eq!(query.chars().count(), 2048);
    let counts: Vec<_> = query
        .split_whitespace()
        .map(|s| s.chars().count())
        .collect();
    assert_eq!(counts, [511, 511, 511, 254, 254, 2]);
}

#[test]
fn empty_history_uses_the_description_only_when_all_sources_are_blank() {
    let base = QueryBase {
        input: " ",
        reaction: "",
        focus: "\t",
        event: "",
        fallback: "Лиса 🦊",
    };
    let (description, budget) = base.render(&[], QUERY_LIMIT);
    assert_eq!(description, "Лиса 🦊");
    assert_eq!(budget.description, 6);
    assert_eq!(base.render(&["茶葉".into()], QUERY_LIMIT).0, "茶葉");
}

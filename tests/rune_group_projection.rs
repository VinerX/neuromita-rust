//! Execute the exact conversation projection against a real group Timeline snapshot.
#![cfg(feature = "rune-ui")]
#![allow(dead_code, unused_imports)]
#[path = "../src/bin/neuromita-rune/features/chat"]
mod desktop {
    #[path = "projection/mod.rs"]
    mod projection;
    use neuromita::{
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        character::CharacterId,
        generation::{
            GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
            gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
        },
        presentation::{ChatRoster, GroupAttemptId, GroupPhase, GroupTurn},
        timeline::conversation::{ConversationMessage, ConversationSpeaker},
    };
    use projection::ConversationUi;
    use std::{num::NonZeroUsize, sync::Arc, time::Duration};

    #[tokio::test]
    async fn attempt_only_change_republishes_actions_and_retires_group_error() {
        let count = NonZeroUsize::new(8).unwrap();
        let preset = GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::google(
                "fixture",
                "unused",
                GenerationSettings::new(0.5, 128, Duration::from_secs(5)).unwrap(),
            )
            .unwrap(),
        ));
        let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
        let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
            preset,
            ResponseGenerator::new([provider]).unwrap(),
            RuntimeLimits {
                request_queue: count,
                discovery_buffer: count,
                character_commands: count,
                presenter_updates: count,
                retained_finished: count,
            },
            "127.0.0.1:0".parse().unwrap(),
        ))
        .await
        .unwrap();
        let api = app.presenter();
        let roster = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();
        let scope = api
            .selection
            .select_roster(api.selection.snapshot(), roster)
            .await
            .unwrap();
        let mut message = ConversationMessage::new(
            "group-projection-attempt",
            ConversationSpeaker::Player,
            serde_json::json!("shared input"),
            roster.members(),
        );
        message.audience = roster.audience(ConversationSpeaker::Player);
        let input = app
            .publish_conversation_message(app.timeline_selection(), message)
            .unwrap()
            .draft
            .id;
        let first = GroupTurn {
            attempt: GroupAttemptId::fresh(),
            scope,
            timeline: app.timeline_selection(),
            input,
            speaker: CharacterId::Crazy,
            request: None,
            phase: GroupPhase::Failed("fixture".into()),
            retryable: true,
        };
        let mut owner = ConversationUi::default();
        let snapshot = api
            .conversation
            .snapshot_scope(scope, Some(first.clone()))
            .await
            .unwrap();
        assert_eq!(snapshot.group.as_ref().unwrap().turn.as_ref(), Some(&first));
        assert!(owner.observe(Box::new(snapshot)).changed);
        assert!(owner.observe_group_error(first.attempt, "first error".into()));
        assert!(!owner.observe_group_error(first.attempt, "first error".into()));
        assert_eq!(owner.group_error(), Some("first error"));
        let same = api
            .conversation
            .snapshot_scope(scope, Some(first.clone()))
            .await
            .unwrap();
        assert!(!owner.observe(Box::new(same)).changed);
        assert_eq!(owner.group_error(), Some("first error"));

        let second = GroupTurn {
            attempt: GroupAttemptId::fresh(),
            ..first.clone()
        };
        let next = api
            .conversation
            .snapshot_scope(scope, Some(second.clone()))
            .await
            .unwrap();
        let observation = owner.observe(Box::new(next));
        assert!(observation.changed);
        assert!(
            !observation.timeline_changed && !observation.reset && !observation.stream_text_only
        );
        assert!(owner.group_error().is_none());
        assert!(!owner.observe_group_error(first.attempt, "late error".into()));
        assert!(owner.observe_group_error(second.attempt, "second error".into()));
        assert_eq!(owner.group_error(), Some("second error"));
        let no_turn = api.conversation.snapshot_scope(scope, None).await.unwrap();
        assert!(owner.observe(Box::new(no_turn)).changed);
        assert!(owner.group_error().is_none());
        assert!(!owner.observe_group_error(second.attempt, "retired".into()));
        app.shutdown().await.unwrap();
    }
}

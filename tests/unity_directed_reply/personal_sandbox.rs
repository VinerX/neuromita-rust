use super::*;
use neuromita::presentation::ChatRoster;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn personal_chat_survives_game_reconnect_and_restart_without_touching_hardcore() {
    use neuromita::character::CharacterId;
    use tokio::time::{Duration, timeout};

    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    let sandbox = game.ready().await;
    let (a, _) = game.pair().await;
    let kind = CharacterId::Kind;
    let personal = game.app.presenter().personal_sandbox.clone();
    let initial = game
        .app
        .presenter()
        .conversation
        .snapshot(kind)
        .await
        .unwrap();
    assert!(initial.hardcore && initial.read_only);
    assert!(
        !personal
            .snapshot(ChatRoster::single(kind))
            .await
            .unwrap()
            .read_only
    );
    assert!(
        game.app
            .presenter()
            .conversation
            .reply(kind, "Forbidden".into())
            .is_err()
    );
    let request = player(&a, 0, "GameSecret");
    let (task, game_call) = game.begin(&request).await;
    let game_head = game.app.at();
    let pending = personal
        .start_reply(ChatRoster::single(kind), "SandboxSecret".into(), |_| {})
        .unwrap();
    let private_call = timeout(Duration::from_secs(8), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    knowledge(&game_call, &["GameSecret"], &["SandboxSecret"]);
    knowledge(&private_call, &["SandboxSecret"], &["GameSecret"]);
    assert_eq!(game_head, game.app.at());
    assert!(
        personal
            .snapshot(ChatRoster::single(CharacterId::Mila))
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    game.finish_turn(&request, &task, game_call, "GameOnlyAnswer")
        .await;
    game = game.redial().await;
    let game_fence = game.app.presenter().conversation.current_fence().unwrap();
    private_call
        .reply
        .send(Arc::from("SandboxOnlyAnswer"))
        .unwrap();
    timeout(Duration::from_secs(8), pending)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        game.app.presenter().conversation.current_fence().unwrap(),
        game_fence
    );
    let chat = personal.snapshot(ChatRoster::single(kind)).await.unwrap();
    let lines: Vec<_> = chat
        .messages
        .iter()
        .map(|message| message.content.to_string())
        .collect();
    assert_eq!(lines, ["SandboxSecret", "SandboxOnlyAnswer"]);
    let private_fence = personal.current_fence().unwrap();
    drop(chat);
    drop(initial);
    game.stop().await;
    assert!(
        personal
            .start_reply(ChatRoster::single(kind), "Expired".into(), |_| {})
            .is_err()
    );
    drop(personal);

    let mut game = db.start().await;
    let personal = &game.app.presenter().personal_sandbox;
    assert_eq!(personal.current_fence().unwrap().at, private_fence.at);
    let chat = personal.snapshot(ChatRoster::single(kind)).await.unwrap();
    assert_eq!(chat.messages.len(), 2);
    assert!(
        game.app
            .presenter()
            .conversation
            .snapshot(kind)
            .await
            .unwrap()
            .hardcore
    );
    let second = player(&a, 0, "GameAgain");
    let (task, call) = game.begin(&second).await;
    knowledge(
        &call,
        &["GameSecret", "GameOnlyAnswer"],
        &["SandboxSecret", "SandboxOnlyAnswer", "Expired"],
    );
    game.finish_turn(&second, &task, call, "GameStillSeparate")
        .await;
    assert_eq!(
        game.app
            .presenter()
            .personal_sandbox
            .current_fence()
            .unwrap()
            .at,
        private_fence.at
    );
    let iron = game.ready().await;
    game.transition(json!({
        "kind":"select_branch", "operation_id":uid(), "expected_branch_id":iron["active_branch_id"],
        "snapshot":snapshot("CappieHouse","c"), "target_branch_id":sandbox["active_branch_id"],
        "expected_target_session_id":sandbox["active_session_id"]
    }))
    .await;
    let active = &game.app.presenter().conversation;
    let common = active.snapshot(kind).await.unwrap();
    assert!(!common.hardcore && !common.read_only);
    assert_eq!(common.at, private_fence.at);
    assert!(
        common
            .messages
            .iter()
            .any(|m| m.content == "SandboxOnlyAnswer")
    );
    let saved = active.saved_hardcore(kind).unwrap();
    assert!(saved.hardcore && saved.read_only);
    assert!(
        saved
            .messages
            .iter()
            .all(|m| !m.content.contains("SandboxSecret"))
    );
    assert_eq!(active.current_fence().unwrap().at, common.at);
    assert!(!db.0.join("timeline.sqlite.personal.sqlite3").exists());
    game.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unconfigured_personal_chat_does_not_publish_an_unsendable_input() {
    use neuromita::{app::ApplicationConfig, character::CharacterId};
    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let (sent, mut calls) = mpsc::unbounded_channel();
    let base = config(sent);
    let cfg = ApplicationConfig::persistent_unconfigured(
        base.generator,
        base.limits,
        "127.0.0.1:0".parse().unwrap(),
        &db.0,
    )
    .unwrap();
    let app = ApplicationLifecycle::start(cfg).await.unwrap();
    let chat = &app.presenter().personal_sandbox;
    let before = chat.current_fence().unwrap();
    let game = app.at();
    assert!(
        chat.start_reply(
            ChatRoster::new([CharacterId::Kind, CharacterId::Crazy]).unwrap(),
            "No preset".into(),
            |_| {}
        )
        .is_err()
    );
    assert_eq!(before, chat.current_fence().unwrap());
    assert_eq!(game, app.at());
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn personal_group_reuses_one_input_and_leaves_hardcore_untouched() {
    use neuromita::character::CharacterId;
    use tokio::time::{Duration, timeout};

    let _lock = TEST_LOCK.lock().await;
    let db = Database::new();
    let mut game = db.start().await;
    game.ready().await;
    let _pair = game.pair().await;
    let presenter = game.app.presenter();
    let personal = presenter.personal_sandbox.clone();
    let game_before = presenter.conversation.current_fence().unwrap();
    let roster = ChatRoster::new([CharacterId::Crazy, CharacterId::Kind]).unwrap();
    let opened = personal.snapshot(roster).await.unwrap();
    assert!(!opened.read_only && !opened.hardcore);
    assert_eq!(opened.group.unwrap().roster, roster);
    assert!(opened.messages.is_empty());
    let (observed, mut requests) = mpsc::unbounded_channel();
    let turn = personal
        .start_reply(roster, "PrivateGroupInput".into(), move |request| {
            observed
                .send(request.snapshot().metadata.character_id)
                .unwrap();
        })
        .unwrap();
    let first = timeout(Duration::from_secs(8), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(8), requests.recv())
            .await
            .unwrap(),
        roster.members().next()
    );
    knowledge(&first, &["PrivateGroupInput"], &[]);
    assert!(game.calls.try_recv().is_err());
    assert!(
        personal
            .start_reply(
                ChatRoster::single(CharacterId::Mila),
                "Duplicate".into(),
                |_| {}
            )
            .is_err()
    );
    first.reply.send(Arc::from("FirstPrivateAnswer")).unwrap();

    let second = timeout(Duration::from_secs(8), game.calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(8), requests.recv())
            .await
            .unwrap(),
        roster.members().nth(1)
    );
    knowledge(
        &second,
        &["PrivateGroupInput", "FirstPrivateAnswer"],
        &["Duplicate"],
    );
    second.reply.send(Arc::from("SecondPrivateAnswer")).unwrap();
    timeout(Duration::from_secs(8), turn)
        .await
        .unwrap()
        .unwrap();

    let history = personal.snapshot(roster).await.unwrap();
    assert_eq!(history.group.unwrap().roster, roster);
    let messages: Vec<_> = history.messages.iter().collect();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0].content, "PrivateGroupInput");
    assert_eq!(messages[1].content, "FirstPrivateAnswer");
    assert_eq!(messages[2].content, "SecondPrivateAnswer");
    assert!(
        messages
            .into_iter()
            .all(|message| roster.matches_message(message))
    );
    assert_eq!(presenter.conversation.current_fence().unwrap(), game_before);
    game.stop().await;
}

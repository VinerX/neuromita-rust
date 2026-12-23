use super::*;
use neuromita::generation::{GenerationObserver, PromptMessage, VirtualPrompt};

struct VirtualCall(Arc<[PromptMessage]>, oneshot::Sender<StructuredResponse>);
struct VirtualProvider(mpsc::UnboundedSender<VirtualCall>);

impl GenerationProvider for VirtualProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(&self, _: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
        panic!("a cartridge must never acquire an ordinary character")
    }

    fn generate_virtual<'a>(
        &'a self,
        prompt: VirtualPrompt<'a>,
        _: ProviderTemplate,
        _: &'a mut dyn GenerationObserver,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            let (send, receive) = oneshot::channel();
            prompt.authorize()?;
            assert!(
                self.0
                    .send(VirtualCall(Arc::from(prompt.messages()), send))
                    .is_ok()
            );
            receive
                .await
                .map_err(|_| GenerationError::Transport("synthetic failure".into()))
        })
    }
}

async fn setup() -> (
    ApplicationLifecycle,
    Socket,
    mpsc::UnboundedReceiver<VirtualCall>,
) {
    setup_database(None).await
}

async fn setup_database(
    database: Option<&std::path::Path>,
) -> (
    ApplicationLifecycle,
    Socket,
    mpsc::UnboundedReceiver<VirtualCall>,
) {
    let (sent, calls) = mpsc::unbounded_channel();
    let (app, mut game, _) = start_with(|cfg| {
        if let Some(database) = database {
            cfg.timeline = TimelineConfig::Persistent {
                database: database.to_owned(),
            };
        }
        let provider: Arc<dyn GenerationProvider> = Arc::new(VirtualProvider(sent));
        cfg.generator = ResponseGenerator::new([provider]).unwrap();
    })
    .await;
    let hello = game
        .exchange(&json!({"action":"hello","client_role":"game"}))
        .await;
    assert_eq!(hello["owns_player_input"], true);
    assert_eq!(hello["cartridge_protocol_version"], 1);
    (app, game, calls)
}

pub(super) fn card(id: &str, token: &str, message: &str) -> Value {
    json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","sender":"Player",
        "character":format!("Cartridge_{id}"),"participants":[],"data":{"message":message},
        "context":{"runtime_events":["DoNotForward"],"cartridge":{
            "version":1,"id":id,"session":token,"ai_enabled":true,
            "catalog":{"version":1,"cartridges":[
                {"id":id,"title":"Synthetic","record":"Record","prompt":format!("Voice of {id}")}
            ]}
        }}
    })
}

async fn next_virtual(calls: &mut mpsc::UnboundedReceiver<VirtualCall>) -> VirtualCall {
    timeout(Duration::from_secs(8), calls.recv())
        .await
        .unwrap()
        .unwrap()
}

fn prompt_text(prompt: &[PromptMessage]) -> String {
    prompt
        .iter()
        .map(|message| message.text.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dynamic_turn_handoff_uses_one_uid_and_never_acts_as_a_mita() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut first, mut calls) = setup().await;
    let at = app.at();
    let request = card("probe", "first", "Private input");
    let pending = first.submit(&request, "PENDING").await;
    let uid = &pending["uid"];
    assert_eq!(pending["body"]["data"]["character"], "Cartridge_probe");
    let VirtualCall(messages, reply) = next_virtual(&mut calls).await;
    let text = prompt_text(&messages);
    assert!(text.contains("Voice of probe") && text.contains("Private input"));
    assert!(!text.contains("DoNotForward"));
    let mut observer = Socket::connect(&app).await;
    observer.role("observer", "observer", false).await;
    observer.submit(&request, "ABORTED").await;
    observer.poll(uid, "error").await;
    let mut second = Socket::connect(&app).await;
    let session = second.role("game", "game", true).await;
    first.submit(&request, "ABORTED").await;
    second.poll(uid, "error").await;
    let mut changed = request.clone();
    changed["context"]["cartridge"]["session"] = json!("changed");
    second.submit(&changed, "ABORTED").await;
    let mut ordinary = answer();
    ordinary["req_id"] = request["req_id"].clone();
    second.submit(&ordinary, "ABORTED").await;
    second.poll(uid, "error").await;
    let mut retry = request.clone();
    retry["session_id"] = session.clone();
    retry["client_role"] = json!("game");
    assert_eq!(second.submit(&retry, "PENDING").await["uid"], *uid);
    assert_eq!(
        second.poll(uid, "PENDING").await["data"]["client_id"],
        session
    );
    let mut response = StructuredResponse::spoken("Private reply");
    response.segments[0].commands.push("NeverExecute".into());
    response.memory_add = Some(vec!["NeverStore".into()]);
    reply.send(response).unwrap();
    let done = second.status("SUCCESS").await;
    assert_eq!(done["uid"], *uid);
    assert_eq!(done["body"]["data"]["character"], "Cartridge_probe");
    assert_eq!(
        done["body"]["result"],
        json!({"response_protocol_version":neuromita::generation::RESPONSE_PROTOCOL_VERSION,
            "response":"Private reply","segments":[{"text":"Private reply"}]})
    );
    assert_eq!(second.poll(uid, "SUCCESS").await, done["body"]);
    assert_eq!(second.submit(&request, "SUCCESS").await, done);
    first.poll(uid, "error").await;
    let receipt=second.exchange(&json!({"action":"action_receipt","character":"Kind","data":{"turn_uid":uid,"receipts":[]}})).await;
    assert_eq!(receipt["type"], "error");
    assert_eq!(app.at(), at);
    assert!(calls.try_recv().is_err());
    drop((second, observer, first));
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(feature = "sqlite-system")]
#[ignore = "Pair with CartridgeRetryPlayModeTests.Terminal"]
async fn cartridge_terminal_play_mode() {
    let _lock = TEST_LOCK.lock().await;
    let root = crate::hardcore::Database::new();
    let (app, game, mut calls) = setup_database(Some(&root.path())).await;
    drop(game);
    wait_for_disconnect(&app, 0).await;
    eprintln!(
        "UNITY_CARTRIDGE_PORT={}",
        app.game_link().unwrap().address().port()
    );
    let first = timeout(Duration::from_secs(180), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let original = prompt_text(&first.0);
    assert_eq!(original.matches("terminal-retry-probe").count(), 1);
    drop(first);
    let VirtualCall(messages, reply) = timeout(Duration::from_secs(35), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prompt_text(&messages), original);
    reply
        .send(StructuredResponse::spoken("terminal-retry-result"))
        .unwrap();
    let stale = timeout(Duration::from_secs(30), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(prompt_text(&stale.0).contains("terminal-before-disconnect"));
    drop(stale);
    let VirtualCall(messages, reply) = timeout(Duration::from_secs(45), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let text = prompt_text(&messages);
    assert!(
        text.contains("terminal-after-reconnect") && !text.contains("terminal-before-disconnect")
    );
    reply
        .send(StructuredResponse::spoken("terminal-fresh-result"))
        .unwrap();
    wait_for_disconnect(&app, 0).await;
    assert!(calls.try_recv().is_err());
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_retry_requires_current_failed_attempt_and_commits_once() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = setup().await;
    let request = card("probe", "active", "unique-terminal-input");
    game.submit(&request, "PENDING").await;
    drop(next_virtual(&mut calls).await);
    let failed = game.status("FAILED_ON_GENERATION").await;
    assert_eq!(failed["body"]["data"]["cartridge_retry_available"], true);
    let retry = json!({"action":"retry_cartridge","req_id":request["req_id"],
        "insertion":"active","failed":failed["uid"]});
    for field in ["req_id", "insertion", "failed"] {
        let mut stale = retry.clone();
        stale[field] = json!(Uuid::new_v4());
        assert_eq!(
            game.exchange(&stale).await["type"],
            "cartridge_retry_rejected"
        );
    }
    assert!(calls.try_recv().is_err());
    let pending = game.exchange(&retry).await;
    assert_eq!(pending["status"], "PENDING", "{pending}");
    assert_ne!(pending["uid"], failed["uid"]);
    assert_eq!(
        pending["body"]["data"]["unity_retry_message_id"],
        failed["body"]["data"]["unity_retry_message_id"]
    );
    assert_eq!(
        game.exchange(&retry).await["type"],
        "cartridge_retry_rejected"
    );
    let VirtualCall(messages, reply) = next_virtual(&mut calls).await;
    assert_eq!(
        prompt_text(&messages)
            .matches("unique-terminal-input")
            .count(),
        1
    );
    reply
        .send(StructuredResponse::spoken("unique-terminal-reply"))
        .unwrap();
    let done = game.status("SUCCESS").await;
    assert_eq!(done["uid"], pending["uid"]);
    assert_eq!(game.submit(&request, "SUCCESS").await["uid"], done["uid"]);
    assert_eq!(
        game.exchange(&retry).await["type"],
        "cartridge_retry_rejected"
    );
    game.submit(&card("probe", "active", "next"), "PENDING")
        .await;
    let VirtualCall(messages, reply) = next_virtual(&mut calls).await;
    let text = prompt_text(&messages);
    assert_eq!(text.matches("unique-terminal-input").count(), 1);
    assert_eq!(text.matches("unique-terminal-reply").count(), 1);
    drop(reply);
    game.status("FAILED_ON_GENERATION").await;
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_cartridge_replay_is_bound_to_the_insertion_and_does_not_retry_an_actor() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut first, mut calls) = setup().await;
    let link = app.game_link().unwrap();
    let request = card("probe", "first-insertion", "unaccepted-input");
    let pending = first.submit(&request, "PENDING").await;
    let key = format!("in:{}", request["req_id"].as_str().unwrap());
    assert_eq!(pending["body"]["data"]["unity_retry_message_id"], key);
    drop(next_virtual(&mut calls).await);
    let failed = first.status("FAILED_ON_GENERATION").await;
    assert_eq!(failed["uid"], pending["uid"]);
    drop(first);
    wait_for_disconnect(&app, 0).await;
    let mut second = Socket::connect(&app).await;
    second.hello().await;
    let replay = second.submit(&request, "FAILED_ON_GENERATION").await;
    assert_eq!(replay["uid"], failed["uid"]);
    assert_eq!(replay["body"]["data"]["unity_retry_message_id"], key);
    assert!(link.observe_unity_retry().borrow().is_none());
    assert!(calls.try_recv().is_err());

    let next = card("probe", "second-insertion", "second-input");
    second.submit(&next, "PENDING").await;
    let stale = json!({"action":"retry_cartridge","req_id":request["req_id"],
        "insertion":"first-insertion","failed":failed["uid"]});
    assert_eq!(
        second.exchange(&stale).await["type"],
        "cartridge_retry_rejected"
    );
    let VirtualCall(messages, reply) = next_virtual(&mut calls).await;
    let text = prompt_text(&messages);
    assert!(text.contains("second-input") && !text.contains("unaccepted-input"));
    second.submit(&request, "ABORTED").await;
    reply
        .send(StructuredResponse::spoken("new insertion"))
        .unwrap();
    second.status("SUCCESS").await;
    let mut npc = card("probe", "second-insertion", "NPC turn");
    npc["sender"] = json!("Kind");
    let pending = second.submit(&npc, "PENDING").await;
    assert!(pending["body"]["data"]["unity_retry_message_id"].is_null());
    drop(next_virtual(&mut calls).await);
    let npc_failed = second.status("FAILED_ON_GENERATION").await;
    assert!(npc_failed["body"]["data"]["cartridge_retry_available"].is_null());
    let retry = json!({"action":"retry_cartridge","req_id":npc["req_id"],
        "insertion":"second-insertion","failed":npc_failed["uid"]});
    assert_eq!(
        second.exchange(&retry).await["type"],
        "cartridge_retry_rejected"
    );
    assert!(calls.try_recv().is_err());
    drop(second);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_insertion_and_sandbox_selection_fence_history_and_delivery() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = setup().await;
    let original = card("probe", "old", "Expired input");
    let uid = game.submit(&original, "PENDING").await["uid"].clone();
    let VirtualCall(_, late) = next_virtual(&mut calls).await;
    let mut other = card("portal", "new", "Portal input");
    other["character"] = json!("Cart_portal");
    other["context"]["cartridge"]["catalog"]["cartridges"][0]["legacyCharacter"] =
        json!("Cart_portal");
    other["req_id"] = json!(37);
    let pending = game.submit(&other, "PENDING").await;
    assert_eq!(pending["body"]["data"]["character"], "Cart_portal");
    let VirtualCall(prompt, reply) = next_virtual(&mut calls).await;
    assert!(!prompt_text(&prompt).contains("Expired input"));
    late.send(StructuredResponse::spoken("Expired reply"))
        .unwrap();
    let cancelled = game.status("CANCELLED").await;
    assert_eq!(cancelled["uid"], uid);
    assert_eq!(cancelled["body"]["result"], json!({}));
    game.poll(&uid, "error").await;
    game.submit(&original, "ABORTED").await;
    reply
        .send(StructuredResponse::spoken("Portal reply"))
        .unwrap();
    game.status("SUCCESS").await;

    let mut next = card("probe", "again", "Allowed input");
    next["type"] = json!("continue");
    let id = game.submit(&next, "PENDING").await["uid"].clone();
    let VirtualCall(prompt, reply) = next_virtual(&mut calls).await;
    let text = prompt_text(&prompt);
    assert!(!text.contains("Expired") && !text.contains("Portal"));
    reply
        .send(StructuredResponse::spoken("Allowed reply"))
        .unwrap();
    game.status("SUCCESS").await;
    drop(game);
    wait_for_disconnect(&app, 0).await;
    let mut game = Socket::connect(&app).await;
    game.hello().await;
    game.poll(&id, "error").await;
    assert_eq!(game.submit(&next, "SUCCESS").await["uid"], id);
    let previous = app.timeline_selection();
    for reset in [false, true] {
        if reset {
            app.select_timeline_branch(previous.branch_id, previous)
                .unwrap();
            game.poll(&id, "error").await;
            game.submit(&next, "ABORTED").await;
        }
        let follow = card("probe", "again", "Follow-up");
        game.submit(&follow, "PENDING").await;
        let VirtualCall(prompt, reply) = next_virtual(&mut calls).await;
        let text = prompt_text(&prompt);
        assert_eq!(text.contains("Allowed input"), !reset);
        assert_eq!(text.contains("Allowed reply"), !reset);
        reply.send(StructuredResponse::spoken("End")).unwrap();
        game.status("SUCCESS").await;
    }
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_or_blocked_cards_never_rotate_a_valid_insertion() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = setup().await;
    let mut missing = task("answer", "Cart_portal");
    missing["data"] = json!({"message":"invalid-cart"});
    game.submit(&missing, "ABORTED").await;
    assert!(calls.try_recv().is_err());
    let valid = card("probe", "active", "Original");
    let uid = game.submit(&valid, "PENDING").await["uid"].clone();
    let VirtualCall(_, reply) = next_virtual(&mut calls).await;
    for field in ["disabled", "mismatch", "hardcore", "unsupported"] {
        let mut invalid = card("other", "different", "Rejected");
        match field {
            "disabled" => invalid["context"]["cartridge"]["ai_enabled"] = json!(false),
            "mismatch" => invalid["context"]["cartridge"]["id"] = json!("missing"),
            "hardcore" => invalid["context"]["hardcore_actor_memory"] = json!({}),
            _ => invalid["type"] = json!("system_info_flush"),
        }
        game.submit(&invalid, "ABORTED").await;
    }
    reply.send(StructuredResponse::spoken("Kept")).unwrap();
    game.status("SUCCESS").await;
    game.poll(&uid, "SUCCESS").await;
    SettingsApi::edit::<GameLinkSettings>(|s| s.ignore_requests = true).unwrap();
    game.submit(&valid, "ABORTED").await;
    game.poll(&uid, "error").await;
    game.submit(&card("other", "different", "Blocked"), "ABORTED")
        .await;
    SettingsApi::edit::<GameLinkSettings>(|s| s.ignore_requests = false).unwrap();
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
mod persistence {
    use super::*;

    async fn command(game: &mut Socket, name: &str, mut data: Value) -> Value {
        data["action"] = json!("timeline");
        data["req_id"] = json!(Uuid::new_v4().simple().to_string());
        data["command"] = json!(name);
        data["protocol_version"] = json!(1);
        let frame = game.exchange(&data).await;
        assert_eq!(frame["ok"], true, "{frame}");
        frame["body"].clone()
    }

    async fn transition(game: &mut Socket, branch: &Value, checkpoint: Option<&Value>) -> Value {
        let id = Uuid::new_v4().simple().to_string();
        let mut data = json!({
            "operation_id":id, "kind":"checkpoint","expected_branch_id":branch,
            "snapshot":{"snapshot_id":Uuid::new_v4().simple().to_string(),"version":1,"sha256":"a".repeat(64),"scene":"KindHouse"}
        });
        if let Some(checkpoint) = checkpoint {
            data["kind"] = json!("fork");
            data["checkpoint_id"] = checkpoint.clone();
        }
        let prepared = command(game, "prepare", data).await;
        for name in ["commit", "ack"] {
            command(game, name, json!({"operation_id":id})).await;
        }
        prepared["target"]["checkpoint_id"].clone()
    }

    async fn speak(
        game: &mut Socket,
        calls: &mut mpsc::UnboundedReceiver<VirtualCall>,
        text: &str,
        status: &str,
    ) -> String {
        let request = card("probe", "PrivateInsertionToken", text);
        game.submit(&request, "PENDING").await;
        let VirtualCall(messages, reply) = next_virtual(calls).await;
        reply
            .send(StructuredResponse::spoken(format!("reply-{text}")))
            .unwrap();
        game.status(status).await;
        prompt_text(&messages)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cartridge_restart_fork_and_failed_commit_preserve_only_accepted_lines() {
        let _lock = TEST_LOCK.lock().await;
        let path = std::env::temp_dir().join(format!("nm-cart-{}.sqlite", Uuid::new_v4()));
        let (app, mut game, mut calls) = setup_database(Some(&path)).await;
        let root = command(&mut game, "hardcore_readiness", json!({})).await;
        let branch = &root["active_branch_id"];
        speak(&mut game, &mut calls, "initial", "SUCCESS").await;
        let checkpoint = transition(&mut game, branch, None).await;
        let prompt = speak(&mut game, &mut calls, "future", "SUCCESS").await;
        assert!(prompt.contains("reply-initial"));
        drop(game);
        app.shutdown().await.unwrap();

        let (app, mut game, mut calls) = setup_database(Some(&path)).await;
        let prompt = speak(&mut game, &mut calls, "restart", "SUCCESS").await;
        assert!(prompt.contains("reply-initial") && prompt.contains("reply-future"));
        transition(&mut game, branch, Some(&checkpoint)).await;
        let prompt = speak(&mut game, &mut calls, "child", "SUCCESS").await;
        assert!(prompt.contains("reply-initial"));
        assert!(!prompt.contains("future") && !prompt.contains("restart"));

        let db = rusqlite::Connection::open(&path).unwrap();
        let records: String = db
            .query_row(
                "SELECT group_concat(lines_json) FROM timeline_unity_cartridges",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!records.contains("PrivateInsertionToken") && !records.contains("Voice of probe"));
        db.execute_batch("CREATE TRIGGER reject_cart BEFORE UPDATE ON timeline_unity_cartridges BEGIN SELECT RAISE(ABORT,'test only'); END;").unwrap();
        speak(&mut game, &mut calls, "unsaved", "CANCELLED").await;
        db.execute_batch("DROP TRIGGER reject_cart").unwrap();
        let prompt = speak(&mut game, &mut calls, "next", "SUCCESS").await;
        assert!(prompt.contains("reply-child") && !prompt.contains("unsaved"));
        drop((game, db));
        app.shutdown().await.unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

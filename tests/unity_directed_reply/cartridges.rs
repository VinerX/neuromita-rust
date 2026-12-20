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
    let (sent, calls) = mpsc::unbounded_channel();
    let (app, mut game, _) = start_with(|cfg| {
        let provider: Arc<dyn GenerationProvider> = Arc::new(VirtualProvider(sent));
        cfg.generator = ResponseGenerator::new([provider]).unwrap();
    })
    .await;
    let hello = game
        .exchange(&json!({"action":"hello","client_role":"game"}))
        .await;
    assert_eq!(hello["owns_player_input"], true);
    assert!(hello.get("cartridge_protocol_version").is_none());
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

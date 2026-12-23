use super::*;
use tokio::io::AsyncBufReadExt;

#[path = "cartridges.rs"]
mod cartridges;

impl Socket {
    async fn read_packet(&mut self) -> Value {
        timeout(Duration::from_secs(8), async {
            loop {
                let mut line = String::new();
                assert_ne!(self.0.read_line(&mut line).await.unwrap(), 0);
                let frame: Value = serde_json::from_str(&line).unwrap();
                if frame["type"] != "loaded_settings" {
                    return frame;
                }
            }
        })
        .await
        .expect("missing GameLink response")
    }

    async fn exchange(&mut self, frame: &Value) -> Value {
        self.send(frame).await;
        self.read_packet().await
    }

    async fn role(&mut self, name: &str, actual: &str, owns: bool) -> Value {
        let reply = self
            .exchange(&json!({"action":"hello","client_role":name}))
            .await;
        assert_eq!(reply["type"], "hello_ack", "{reply}");
        assert_eq!(reply["client_role"], actual);
        assert_eq!(reply["owns_player_input"], owns);
        reply["session_id"].clone()
    }

    async fn poll(&mut self, uid: &Value, expected: &str) -> Value {
        let frame = self
            .exchange(&json!({"action":"get_task_status","task_uid":uid,"req_id":Uuid::new_v4()}))
            .await;
        if expected == "error" {
            assert_eq!(frame["type"], "error", "{frame}");
            assert!(
                frame.get("result").is_none()
                    && frame.get("data").is_none()
                    && frame.get("body").is_none()
            );
        } else {
            assert_eq!(frame["uid"], *uid, "{frame}");
            assert_eq!(frame["status"], expected, "{frame}");
        }
        frame
    }
}

fn answer() -> Value {
    let mut frame = task("answer", "Kind");
    frame["data"] = json!({"message":"Synthetic input"});
    frame
}

async fn wait_for_disconnect(app: &ApplicationLifecycle, count: usize) {
    let link = app.game_link().unwrap();
    let mut changes = link.observe_connections();
    timeout(Duration::from_secs(8), async {
        while link.connected_sessions() != count {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observer_and_old_owner_cannot_dispatch_poll_or_steal_back_input() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut old, mut calls) = start().await;
    let first = old.role("game", "game", true).await;
    let original = answer();
    let pending = old.submit(&original, "PENDING").await;
    let uid = &pending["uid"];
    let Pending(_, reply) = next(&mut calls).await;
    let mut observer = Socket::connect(&app).await;
    let watch = observer.role("observer", "observer", false).await;
    assert_eq!(observer.role("game", "observer", false).await, watch);
    assert_eq!(
        old.poll(uid, "PENDING").await["data"]["req_id"],
        original["req_id"]
    );
    let mut game = Socket::connect(&app).await;
    let second = game.role("game", "game", true).await;
    assert_ne!(first, second);
    assert_eq!(old.role("game", "game", false).await, first);
    let at = app.at();
    for peer in [&mut old, &mut observer] {
        peer.submit(&answer(), "ABORTED").await;
        peer.submit(&original, "ABORTED").await;
        peer.poll(uid, "error").await;
        for packet in [
            json!({"action":"speech_state","active":true,"character":"Kind"}),
            json!({"action":"asr_ptt_state","active":true,"generation":1,"cancelled":false,"session_id":second}),
            json!({"action":"action_receipt","character":"Kind","data":{"turn_uid":uid,"receipts":[]}}),
        ] {
            assert_eq!(peer.exchange(&packet).await["type"], "error");
        }
        let result=peer.exchange(&json!({"action":"timeline","command":"prepare","req_id":"old-write","protocol_version":1})).await;
        assert_eq!(result["ok"], false);
        assert!(result["message"].as_str().unwrap().contains("owner"));
    }
    game.poll(uid, "error").await;
    game.poll(&json!(Uuid::new_v4()), "error").await;
    let mut forged = original.clone();
    forged["context"] = json!({"runtime_events":["changed"]});
    game.submit(&forged, "ABORTED").await;
    game.poll(uid, "error").await;
    assert_eq!(app.at(), at);
    let mut retry = original.clone();
    retry["client_role"] = json!("game");
    retry["session_id"] = second.clone();
    let repeated = game.submit(&retry, "PENDING").await;
    assert_eq!(repeated["uid"], *uid);
    assert_eq!(game.poll(uid, "PENDING").await["data"]["client_id"], second);
    reply
        .send(StructuredResponse::spoken("Private reply"))
        .unwrap();
    let done = game.status("SUCCESS").await;
    assert_eq!(done["uid"], *uid);
    assert_eq!(done["body"]["data"]["client_id"], second);
    assert_eq!(game.poll(uid, "SUCCESS").await, done["body"]);
    assert_eq!(game.submit(&retry, "SUCCESS").await, done);
    old.poll(uid, "error").await;
    observer.poll(uid, "error").await;
    assert_eq!(app.at().through, at.through + 1);
    drop(game);
    wait_for_disconnect(&app, 2).await;
    assert_eq!(old.role("game", "game", true).await, first);
    old.poll(uid, "error").await;
    let resumed = old.submit(&original, "SUCCESS").await;
    assert_eq!(resumed["uid"], *uid);
    assert_eq!(resumed["body"]["data"]["client_id"], first);
    assert_eq!(resumed["body"]["result"], done["body"]["result"]);
    assert!(calls.try_recv().is_err());
    drop((old, observer));
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_replays_services_and_opaque_requests_without_crossing_epochs_or_roles() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    neuromita::settings::SettingsApi::edit::<neuromita::settings::DialogueSettings>(|s| {
        s.game_master_enabled = true
    })
    .unwrap();
    game.hello().await;
    for (event, character) in [
        ("answer", "Kind"),
        ("system_info_flush", "Kind"),
        ("game_master_observe", "GameMaster"),
        ("idle_timeout", "Kind"),
    ] {
        let mut frame = task(event, character);
        frame["data"] = json!({"message":"Synthetic"});
        frame["req_id"] = json!(format!("transport-{event}"));
        let pending = game.submit(&frame, "PENDING").await;
        let uid = &pending["uid"];
        let Pending(_, reply) = next(&mut calls).await;
        drop(game);
        wait_for_disconnect(&app, 0).await;
        game = Socket::connect(&app).await;
        game.hello().await;
        game.poll(uid, "error").await;
        assert_eq!(game.submit(&frame, "PENDING").await["uid"], *uid);
        assert_eq!(
            game.poll(uid, "PENDING").await["data"]["req_id"],
            frame["req_id"]
        );
        reply.send(StructuredResponse::spoken("Temporary")).unwrap();
        let done = game.status("SUCCESS").await;
        assert_eq!(game.poll(uid, "SUCCESS").await, done["body"]);
        let selection = app.timeline_selection();
        app.reset_character_context(
            selection,
            CharacterId::parse(character).unwrap(),
            neuromita::timeline::EventId::new(),
        )
        .unwrap();
        game.poll(uid, "error").await;
        game.submit(&frame, "ABORTED").await;
        assert!(calls.try_recv().is_err());
    }
    drop(game);
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_poll_rechecks_branch_settings_and_desktop_lease() {
    let _lock = TEST_LOCK.lock().await;
    let (app, mut game, mut calls) = start().await;
    game.hello().await;
    for case in ["reselect", "settings", "desktop"] {
        let frame = answer();
        let uid = game.submit(&frame, "PENDING").await["uid"].clone();
        let Pending(_, reply) = next(&mut calls).await;
        reply.send(StructuredResponse::spoken("Temporary")).unwrap();
        game.status("SUCCESS").await;
        game.poll(&uid, "SUCCESS").await;
        let mut desktop = Socket::connect(&app).await;
        match case {
            "reselect" => {
                let selected = app.timeline_selection();
                app.select_timeline_branch(selected.branch_id, selected)
                    .unwrap();
            }
            "settings" => {
                SettingsApi::edit::<GameLinkSettings>(|s| s.ignore_requests = true).unwrap();
            }
            _ => {
                let ack = desktop
                    .exchange(&json!({"action":"hello","client_role":"desktop","character":"Kind"}))
                    .await;
                assert_eq!(ack["type"], "hello_ack");
                let denied=desktop.exchange(&json!({"action":"get_task_status","client_role":"desktop",
                    "session_id":ack["session_id"],"character":"Kind","req_id":"poll","task_uid":uid})).await;
                assert_eq!(denied["type"], "error");
            }
        }
        let at = app.at();
        game.poll(&uid, "error").await;
        game.submit(&frame, "ABORTED").await;
        let denied=game.exchange(&json!({"action":"action_receipt","character":"Kind","data":{"turn_uid":uid,"receipts":[]}})).await;
        assert_eq!(denied["type"], "error");
        assert_eq!(app.at(), at);
        if case == "settings" {
            SettingsApi::edit::<GameLinkSettings>(|s| s.ignore_requests = false).unwrap();
        }
        drop(desktop);
    }
    assert!(calls.try_recv().is_err());
    drop(game);
    app.shutdown().await.unwrap();
}

#[cfg(feature = "sqlite-system")]
mod exact {
    use super::*;

    struct TempRoot(std::path::PathBuf);

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn id() -> String {
        Uuid::new_v4().simple().to_string()
    }

    impl Socket {
        async fn timeline(&mut self, command: &str, mut fields: Value) -> Value {
            fields["action"] = json!("timeline");
            fields["command"] = json!(command);
            fields["req_id"] = json!(id());
            fields["protocol_version"] = json!(1);
            let result = self.exchange(&fields).await;
            assert_eq!(result["type"], "timeline_result", "{result}");
            assert_eq!(result["req_id"], fields["req_id"]);
            assert_eq!(result["ok"], true, "{result}");
            result["body"].clone()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn death_invalidates_cached_and_pending_task_even_after_exact_handoff() {
        let _lock = TEST_LOCK.lock().await;
        let path = std::env::temp_dir().join(format!("nm-uid-{}", id()));
        std::fs::create_dir(&path).unwrap();
        let db = TempRoot(path);
        let (app, mut first, mut calls) = start_with(|cfg| {
            cfg.timeline = TimelineConfig::Persistent {
                database: db.0.join("timeline.sqlite"),
            }
        })
        .await;
        first.hello().await;
        let ready = first.timeline("hardcore_readiness", json!({})).await;
        let snapshot = |scene: &str, hex: &str| json!({"snapshot_id":id(),"version":1,"sha256":hex.repeat(64),"scene":scene});
        let op=first.timeline("prepare",json!({"operation_id":id(),"expected_branch_id":ready["active_branch_id"],
            "kind":"hardcore_new","snapshot":snapshot("KindHouse","a"),"initial_world":snapshot("CappieHouse","b")})).await;
        for command in ["commit", "ack"] {
            first
                .timeline(command, json!({"operation_id":op["operation_id"]}))
                .await;
        }
        let at = app.at();
        first
            .submit(&cartridges::card("probe", "blocked", "Hardcore"), "ABORTED")
            .await;
        assert_eq!(app.at(), at);
        assert!(calls.try_recv().is_err());
        let actor = "kind-1";
        let binding = json!({"session_id":op["target_session_id"],"expected_branch_id":op["target_branch_id"],
            "actor_id":actor,"template_id":"Kind"});
        assert_eq!(
            first.timeline("hardcore_actor_bind", binding.clone()).await["epoch"],
            0
        );
        let turn = json!({"action":"create_task","req_id":id(),"type":"answer","sender":"Player","character":"Kind",
            "participants":[],"data":{"message":"synthetic turn"},
            "context":{"exact_gameplay_context":"synthetic room",
                "hardcore_actor_memory":{"session_id":binding["session_id"],"branch_id":binding["expected_branch_id"],
                    "actor_instance_id":actor,"character_id":"Kind","epoch":0},
                "dialogue":{"speaker_actor_id":"Player","responder_actor_id":actor,
                    "participants":[{"actor_id":actor,"character_id":"Kind"}]}}});
        let uid = first.submit(&turn, "PENDING").await["uid"].clone();
        let Pending(_, reply) = next(&mut calls).await;
        let mut game = Socket::connect(&app).await;
        game.hello().await;
        game.poll(&uid, "error").await;
        let mut wrong = turn.clone();
        wrong["context"]["hardcore_actor_memory"]["epoch"] = json!(1);
        game.submit(&wrong, "ABORTED").await;
        game.poll(&uid, "error").await;
        assert_eq!(game.submit(&turn, "PENDING").await["uid"], uid);
        assert_eq!(
            game.poll(&uid, "PENDING").await["data"]["hardcore_actor_memory"],
            turn["context"]["hardcore_actor_memory"]
        );
        reply.send(StructuredResponse::spoken("Temporary")).unwrap();
        let done = game.status("SUCCESS").await;
        assert_eq!(game.poll(&uid, "SUCCESS").await, done["body"]);
        assert!(done["body"]["data"].get("client_id").is_none());
        first.poll(&uid, "error").await;

        let mut delayed = turn.clone();
        delayed["req_id"] = json!(id());
        let next_uid = game.submit(&delayed, "PENDING").await["uid"].clone();
        let Pending(_, late) = next(&mut calls).await;
        crate::hardcore::death_while_pending(&mut game.0, &mut game.1, binding, &next_uid, || {
            let _ = late.send(StructuredResponse::spoken("Expired"));
        })
        .await;
        for (request, id) in [(&turn, &uid), (&delayed, &next_uid)] {
            game.poll(id, "error").await;
            game.submit(request, "ABORTED").await;
        }
        assert!(calls.try_recv().is_err());
        drop((first, game));
        app.shutdown().await.unwrap();
    }
}

use super::*;
use crate::identity::HardcoreTurnScope;
use serde_json::json;

struct Run {
    path: PathBuf,
    a: HardcoreTurnScope,
    b: HardcoreTurnScope,
    checkpoint: Value,
}
impl Drop for Run {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

fn transition(repo: &mut SqliteTimelineRepository, command: &str, mut request: Value) -> Value {
    let id = Uuid::new_v4();
    request["operation_id"] = json!(id);
    request["command"] = json!(command);
    repo.unity_session_command(command, request).unwrap();
    let committed = repo
        .unity_session_command("commit", json!({"operation_id":id}))
        .unwrap();
    repo.unity_session_command("ack", json!({"operation_id":id}))
        .unwrap();
    committed
}

fn start() -> (Run, SqliteTimelineRepository) {
    let path = std::env::temp_dir().join(format!("hardcore-instances-{}.db", Uuid::new_v4()));
    let mut repo = SqliteTimelineRepository::open(&path).unwrap();
    let (_, sandbox) = repo.open_or_create_session().unwrap();
    repo.select_branch(sandbox, None).unwrap();
    let snapshot = |sha: &str| json!({"version":1,"snapshot_id":Uuid::new_v4(),"sha256":sha.repeat(64),"scene":"KindHouse"});
    let committed = transition(
        &mut repo,
        "prepare",
        json!({"kind":"hardcore_new","expected_branch_id":sandbox.0,"snapshot":snapshot("a"),"initial_world":snapshot("b")}),
    );
    let a = HardcoreTurnScope {
        session_id: SessionId(
            Uuid::parse_str(committed["target_session_id"].as_str().unwrap()).unwrap(),
        ),
        branch_id: BranchId(
            Uuid::parse_str(committed["target_branch_id"].as_str().unwrap()).unwrap(),
        ),
        actor_instance_id: "ad553629-4e85-5e38-b88d-dcfa63c7520f".into(),
        character_id: CharacterId::Kind,
        epoch: 0,
    };
    let b = HardcoreTurnScope {
        actor_instance_id: "15a98485-c317-500d-924c-01c004eda4d0".into(),
        ..a.clone()
    };
    (
        Run {
            path,
            a,
            b,
            checkpoint: committed["target"]["snapshot"].clone(),
        },
        repo,
    )
}

fn wire(s: &HardcoreTurnScope) -> Value {
    json!({"session_id":s.session_id.0,"expected_branch_id":s.branch_id.0,"actor_id":s.actor_instance_id,"template_id":s.character_id})
}
fn bind(repo: &mut SqliteTimelineRepository, s: &HardcoreTurnScope) {
    let reply = repo
        .unity_session_command("hardcore_actor_bind", wire(s))
        .unwrap();
    assert_eq!(reply["actor_id"], s.actor_instance_id);
    assert_eq!(reply["epoch"], s.epoch);
}
fn death(s: &HardcoreTurnScope, id: Uuid) -> Value {
    let mut req = wire(s);
    req["operation_id"] = json!(id);
    req
}
fn observation(text: &str) -> EventDraft {
    let mut d = EventDraft::new(EventKind::CharacterObservation);
    d.actor = Some("Kind".into());
    d.observers.insert(CharacterId::Kind);
    d.payload.insert("text".into(), json!(text));
    d
}
fn memory(text: &str) -> EventDraft {
    use crate::memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord};
    let mut d = EventDraft::new(EventKind::CharacterMemoryChanged);
    d.actor = Some("Kind".into());
    d.observers.insert(CharacterId::Kind);
    let change = MemoryChange::Upsert(MemoryRecord::fact(
        MemoryId::new(),
        MemoryPriority::High,
        text,
    ));
    d.payload.insert("change".into(), json!(change));
    d
}
fn memories(repo: &SqliteTimelineRepository, s: &HardcoreTurnScope) -> Vec<String> {
    repo.hardcore_actor_view(s)
        .unwrap()
        .memories()
        .list()
        .into_iter()
        .map(|r| r.content.to_string())
        .collect()
}
fn texts(repo: &SqliteTimelineRepository, s: &HardcoreTurnScope) -> Vec<String> {
    repo.hardcore_actor_view(s)
        .unwrap()
        .known()
        .iter()
        .filter_map(|k| {
            k.fact
                .draft
                .payload
                .get("text")?
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

#[test]
fn private_graph_rejects_foreign_or_stale_source_without_partial_write() {
    use crate::memory::{ExtractedRelations, MemoryChange, MemoryRelation};
    let (run, mut repo) = start();
    bind(&mut repo, &run.a);
    bind(&mut repo, &run.b);
    let primary = repo.hardcore_actor_view(&run.a).unwrap();
    let foreign = memory("primary only");
    let own = memory("secondary only");
    let identity = |draft: &EventDraft| {
        let MemoryChange::Upsert(record) =
            serde_json::from_value(draft.payload["change"].clone()).unwrap()
        else {
            panic!()
        };
        record.id
    };
    let other_id = identity(&foreign);
    let local_id = identity(&own);
    repo.append_guarded(
        run.a.branch_id,
        primary.head,
        "primary",
        json!({}),
        vec![foreign],
        AppendGuard {
            selection_generation: primary.selection.generation,
            context: None,
            accepted_reply_revision: None,
        },
    )
    .unwrap();
    let secondary = repo.hardcore_actor_view(&run.b).unwrap();
    let link = |source, source_revision| {
        let mut event = memory("link");
        event.payload.insert(
            "change".into(),
            json!(MemoryChange::ReplaceExtractedRelations(
                ExtractedRelations {
                    source,
                    source_revision,
                    relations: vec![MemoryRelation::parse_triple("stone|inside|box").unwrap()]
                }
            )),
        );
        event
    };
    let mut deletion = memory("disallowed");
    deletion
        .payload
        .insert("change".into(), json!(MemoryChange::Delete(local_id)));
    for bad in [link(other_id, 1), link(local_id, 2), deletion] {
        assert!(
            repo.append_hardcore_instance(&secondary, "bad", vec![own.clone(), bad])
                .is_err()
        );
        assert_eq!(
            repo.hardcore_actor_view(&run.b).unwrap().head,
            secondary.head
        );
        assert!(memories(&repo, &run.b).is_empty());
    }
    repo.append_hardcore_instance(&secondary, "accepted", vec![own, link(local_id, 1)])
        .unwrap();
    drop(repo);
    let repo = SqliteTimelineRepository::open(&run.path).unwrap();
    assert_eq!(memories(&repo, &run.b), ["secondary only"]);
    let private = repo.hardcore_actor_view(&run.b).unwrap();
    let links = private.memories().extracted_relations_at(0);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].source, local_id);
    assert!(
        repo.hardcore_actor_view(&run.a)
            .unwrap()
            .memories()
            .extracted_relations_at(0)
            .is_empty()
    );
}

#[test]
fn same_template_independent_knowledge_deaths_restart_and_resume() {
    let (mut run, mut repo) = start();
    bind(&mut repo, &run.a);
    let primary = repo.hardcore_actor_view(&run.a).unwrap();
    repo.append_guarded(
        run.a.branch_id,
        primary.head,
        "primary-note",
        json!({}),
        vec![observation("only-a"), memory("only-a")],
        AppendGuard {
            selection_generation: primary.selection.generation,
            context: None,
            accepted_reply_revision: None,
        },
    )
    .unwrap();
    bind(&mut repo, &run.b);
    bind(&mut repo, &run.b);
    let secondary = repo.hardcore_actor_view(&run.b).unwrap();
    assert_ne!(primary.owner().key(), secondary.owner().key());
    assert!(secondary.known().is_empty());
    assert!(!secondary.owner().is_primary());
    repo.append_hardcore_instance(
        &secondary,
        "note",
        vec![observation("only-b"), memory("only-b")],
    )
    .unwrap();
    assert!(
        repo.append_hardcore_instance(&secondary, "stale", vec![observation("late")])
            .is_err()
    );
    assert_eq!(texts(&repo, &run.a), ["only-a"]);
    assert_eq!(texts(&repo, &run.b), ["only-b"]);
    assert_eq!(memories(&repo, &run.a), ["only-a"]);
    assert_eq!(memories(&repo, &run.b), ["only-b"]);
    let active = repo.selection().unwrap();
    let inspect = repo
        .inspect_events(CharacterId::Kind, run.a.branch_id, None)
        .unwrap();
    assert_eq!(inspect.catalog.selected.target.owner, primary.owner());
    let other = inspect
        .catalog
        .sources
        .iter()
        .find(|s| s.target.owner == secondary.owner())
        .unwrap()
        .target;
    let sibling = repo
        .inspect_events(CharacterId::Kind, run.a.branch_id, Some(other))
        .unwrap();
    let expected = repo.hardcore_actor_view(&run.b).unwrap();
    assert_eq!(sibling.events.as_slice(), expected.known());
    assert!(sibling.checkpoints.is_empty());
    assert!(sibling.events.iter().all(|e| {
        !inspect
            .events
            .iter()
            .any(|a| a.fact.draft.id == e.fact.draft.id)
    }));
    assert!(
        repo.inspect_events(CharacterId::Crazy, run.a.branch_id, Some(other))
            .is_err()
    );
    let sandbox = inspect
        .catalog
        .sources
        .iter()
        .find(|s| !s.hardcore)
        .unwrap()
        .target;
    let alternate = repo
        .inspect_events(CharacterId::Kind, run.a.branch_id, Some(sandbox))
        .unwrap();
    assert!(alternate.events.is_empty());
    let restricted = repo.sandbox_repository().unwrap();
    assert!(
        restricted
            .inspect_events(CharacterId::Kind, sandbox.branch, Some(other))
            .is_err()
    );
    let local = restricted
        .inspect_events(CharacterId::Kind, sandbox.branch, None)
        .unwrap();
    assert_eq!(local.catalog.sources.len(), 1);
    assert_eq!(local.catalog.selected.target, sandbox);
    assert_eq!(repo.selection().unwrap(), active);
    let b_before = repo.hardcore_actor_view(&run.b).unwrap();

    let death_b = death(&run.b, Uuid::new_v4());
    let receipt = repo
        .unity_session_command("hardcore_actor_death", death_b.clone())
        .unwrap();
    assert!(
        repo.inspect_events(CharacterId::Kind, run.a.branch_id, Some(other))
            .is_err()
    );
    assert!(repo.hardcore_actor_view(&run.b).is_err());
    assert!(
        repo.append_hardcore_instance(&b_before, "late", vec![observation("late")])
            .is_err()
    );
    run.b.epoch = 1;
    bind(&mut repo, &run.b);
    assert!(texts(&repo, &run.b).is_empty());
    assert_eq!(texts(&repo, &run.a), ["only-a"]);
    assert!(memories(&repo, &run.b).is_empty());
    assert_eq!(memories(&repo, &run.a), ["only-a"]);
    let b_after = repo.hardcore_actor_view(&run.b).unwrap();
    let mut stale_link = observation("old epoch");
    stale_link.links.push(crate::timeline::domain::CausalLink {
        relation: crate::timeline::domain::CausalRelation::CausedBy,
        event_id: b_before.known()[0].fact.draft.id,
    });
    assert!(
        repo.append_hardcore_instance(&b_after, "expired-cause", vec![stale_link])
            .is_err()
    );
    repo.append_hardcore_instance(
        &b_after,
        "after",
        vec![observation("new-b"), memory("new-b")],
    )
    .unwrap();
    let death_a = death(&run.a, Uuid::new_v4());
    repo.unity_session_command("hardcore_actor_death", death_a)
        .unwrap();
    run.a.epoch = 1;
    assert!(texts(&repo, &run.a).is_empty());
    drop(repo);
    let mut repo = SqliteTimelineRepository::open(&run.path).unwrap();
    assert_eq!(
        repo.unity_session_command("hardcore_actor_death", death_b)
            .unwrap(),
        receipt
    );
    let old = repo.hardcore_actor_view(&run.b).unwrap();
    transition(
        &mut repo,
        "reconnect",
        json!({"kind":"resume","expected_branch_id":run.a.branch_id.0,"snapshot":run.checkpoint}),
    );
    assert!(
        repo.append_hardcore_instance(&old, "old-selection", vec![observation("stale")])
            .is_err()
    );
    bind(&mut repo, &run.a);
    bind(&mut repo, &run.b);
    assert_eq!(
        repo.hardcore_actor_view(&run.b).unwrap().owner(),
        secondary.owner()
    );
    assert_eq!(texts(&repo, &run.b), ["new-b"]);
    assert_eq!(memories(&repo, &run.b), ["new-b"]);
    assert!(memories(&repo, &run.a).is_empty());
    assert!(texts(&repo, &run.a).is_empty());
}

#[test]
fn exact_scopes_never_fall_back_to_a_sibling() {
    let (mut run, mut repo) = start();
    bind(&mut repo, &run.a);
    assert!(repo.hardcore_actor_view(&run.b).is_err());
    let id = Uuid::new_v4();
    repo.unity_session_command("hardcore_actor_death", death(&run.b, id))
        .unwrap();
    run.b.epoch = 1;
    bind(&mut repo, &run.b);
    assert!(
        repo.unity_session_command("hardcore_actor_death", death(&run.a, id))
            .is_err()
    );
    assert!(
        repo.unity_admit_game_scope(CharacterId::Kind, None)
            .is_err()
    );
    assert!(
        repo.unity_admit_game_scope(CharacterId::Crazy, Some(&run.b))
            .is_err()
    );
    let mut wrong = run.b.clone();
    wrong.character_id = CharacterId::Crazy;
    assert!(
        repo.unity_session_command("hardcore_actor_bind", wire(&wrong))
            .is_err()
    );
    assert!(repo.hardcore_actor_view(&wrong).is_err());
    wrong = run.b.clone();
    wrong.branch_id = BranchId::new();
    assert!(repo.hardcore_actor_view(&wrong).is_err());
    wrong = run.b.clone();
    wrong.session_id = SessionId::new();
    assert!(repo.hardcore_actor_view(&wrong).is_err());
    let snap = repo.hardcore_actor_view(&run.b).unwrap();
    let mut cross = observation("cross");
    cross.observers.insert(CharacterId::Crazy);
    assert!(
        repo.append_hardcore_instance(&snap, "cross", vec![cross])
            .is_err()
    );
    let mut reset = observation("forged");
    reset.kind = EventKind::CharacterContextReset;
    assert!(
        repo.append_hardcore_instance(&snap, "reset", vec![reset])
            .is_err()
    );
    repo.connection()
        .unwrap()
        .exec("DELETE FROM timeline_unity_actor_receipts")
        .unwrap();
    assert!(repo.hardcore_actor_view(&run.b).is_err());
    assert!(
        repo.unity_session_command("hardcore_actor_bind", wire(&run.a))
            .is_err()
    );
}

#[test]
fn legacy_single_owner_migrates_with_epoch_and_receipt_before_second_bind() {
    let (mut run, mut repo) = start();
    bind(&mut repo, &run.a);
    let req = death(&run.a, Uuid::new_v4());
    let receipt = repo
        .unity_session_command("hardcore_actor_death", req.clone())
        .unwrap();
    run.a.epoch = 1;
    let original = repo.hardcore_actor_view(&run.a).unwrap().owner();
    repo.connection().unwrap().exec("
        DROP TABLE timeline_unity_actor_receipts;
        ALTER TABLE timeline_unity_hardcore_actors RENAME TO new_bindings;
        CREATE TABLE timeline_unity_hardcore_actors(
            session_id TEXT NOT NULL REFERENCES timeline_unity_hardcore_runs(session_id),
            actor_id TEXT NOT NULL,template_id TEXT NOT NULL,epoch INTEGER NOT NULL CHECK(epoch>=0),
            PRIMARY KEY(session_id,actor_id), UNIQUE(session_id,template_id));
        INSERT INTO timeline_unity_hardcore_actors SELECT session_id,actor_id,template_id,epoch FROM new_bindings;
        DROP TABLE new_bindings;").unwrap();
    drop(repo);
    let mut repo = SqliteTimelineRepository::open(&run.path).unwrap();
    bind(&mut repo, &run.b);
    bind(&mut repo, &run.a);
    assert_eq!(repo.hardcore_actor_view(&run.a).unwrap().owner(), original);
    assert_eq!(
        repo.unity_session_command("hardcore_actor_death", req)
            .unwrap(),
        receipt
    );
    assert!(repo.hardcore_actor_view(&run.b).unwrap().known().is_empty());
}

use crate::identity::RequestId;
use crate::interaction::TurnIntent;
use crate::timeline::{
    ContextPosition, GeneratedReply, SessionTimeline, TimelineConfig,
    conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
    ingress::{SemanticBatch, SemanticEvent},
};

fn open_session(run: &Run) -> SessionTimeline {
    SessionTimeline::from_config(TimelineConfig::Sqlite {
        database: run.path.clone(),
        session: run.a.session_id,
        root: run.a.branch_id,
    })
    .unwrap()
}

#[test]
fn scoped_ingress_capture_commit_and_reopen() {
    let (run, mut repo) = start();
    bind(&mut repo, &run.a);
    bind(&mut repo, &run.b);
    let id = CharacterId::Kind;
    let mut main = open_session(&run);
    assert!(main.for_game_scope(id, Some(&run.a)).unwrap().is_none());
    assert!(main.for_game_scope(id, None).is_err());
    assert!(main.assert_game_scope(id, Some(&run.b)).is_err());
    let other = EventId::new();
    main.publish_player_message(id, other, "primary only".into())
        .unwrap();
    let primary_head = main.anchor().through;
    let (owner, mut private) = main.for_game_scope(id, Some(&run.b)).unwrap().unwrap();
    assert!(!owner.is_primary());
    assert_eq!(private.session(), main.session());
    assert_eq!(private.selection(), main.selection());
    private.assert_game_scope(id, Some(&run.b)).unwrap();
    assert!(private.assert_game_scope(id, Some(&run.a)).is_err());
    assert!(private.assert_sandbox_write().is_err());
    assert_eq!(private.anchor().through, 0);
    assert!(
        private
            .capture_turn(id, Some(other), private.anchor())
            .is_err()
    );
    let selection = private.selection();
    let mut event = SemanticEvent::new(EventKind::UnityEvent, [id]);
    event.payload.insert("text".into(), json!("private reason"));
    let batch = SemanticBatch::new("source", vec![event]);
    let facts = private
        .ingest_semantic_events(selection, batch.clone())
        .unwrap();
    assert_eq!(
        facts,
        private.ingest_semantic_events(selection, batch).unwrap()
    );
    let message = ConversationMessage::new(
        "player-1",
        ConversationSpeaker::Player,
        json!("private question"),
        [id],
    );
    let trigger = private
        .publish_conversation_message(selection, message)
        .unwrap()
        .draft
        .id;
    let admission = private.admission(id, selection).unwrap();
    private.assert_admission(id, admission).unwrap();
    assert!(private.capture_context(id, ContextPosition::Latest).is_ok());
    let turn = private
        .capture_turn(id, Some(trigger), private.anchor())
        .unwrap();
    assert_eq!(turn.owner, owner.key());
    assert_eq!(turn.context_head, 2);
    private.assert_turn(turn).unwrap();
    assert!(main.assert_turn(turn).is_err());
    let request = RequestId::new();
    let rejected = private.append_reply(GeneratedReply {
        request,
        intent: TurnIntent::Reply(trigger),
        turn,
        expected_revision: 1,
        content: json!("wrong revision"),
        audience: ConversationAudience::private_to(id),
        effects: vec![],
    });
    assert!(matches!(rejected, Err(TimelineError::ConcurrentWrite)));
    assert_eq!(private.anchor().through, 2);
    let answer = private
        .append_reply(GeneratedReply {
            request,
            intent: TurnIntent::Reply(trigger),
            turn,
            expected_revision: 0,
            content: json!("private answer"),
            audience: ConversationAudience::private_to(id),
            effects: vec![],
        })
        .unwrap();
    assert!(private.assert_turn(turn).is_err());
    drop(private);
    let (again, fresh) = open_session(&run)
        .for_game_scope(id, Some(&run.b))
        .unwrap()
        .unwrap();
    assert_eq!(again, owner);
    assert_eq!(fresh.anchor().through, 3);
    fresh
        .capture_turn(id, Some(answer), fresh.anchor())
        .unwrap();
    assert!(main.capture_turn(id, Some(answer), main.anchor()).is_err());
    assert_eq!(main.anchor().through, primary_head);

    repo.unity_session_command("hardcore_actor_death", death(&run.b, Uuid::new_v4()))
        .unwrap();
    let reborn = HardcoreTurnScope {
        epoch: 1,
        ..run.b.clone()
    };
    let (_, mut next) = main.for_game_scope(id, Some(&reborn)).unwrap().unwrap();
    let trigger = EventId::new();
    next.publish_player_message(id, trigger, "new life".into())
        .unwrap();
    let captured = next
        .capture_context(id, ContextPosition::Latest)
        .ok()
        .unwrap();
    let turn = next.capture_turn(id, Some(trigger), next.anchor()).unwrap();
    assert_eq!(turn.context_epoch, 4);
    assert_eq!(
        next.admission(id, selection).unwrap().context_epoch,
        turn.context_epoch
    );
    assert!(next.capture_turn(id, Some(answer), next.anchor()).is_err());
    let reply = next
        .append_reply(GeneratedReply {
            request: RequestId::new(),
            intent: TurnIntent::Reply(trigger),
            turn,
            expected_revision: captured.state.revision,
            content: json!("new answer"),
            audience: ConversationAudience::private_to(id),
            effects: vec![],
        })
        .unwrap();
    let (_, restored) = open_session(&run)
        .for_game_scope(id, Some(&reborn))
        .unwrap()
        .unwrap();
    restored
        .capture_turn(id, Some(reply), restored.anchor())
        .unwrap();
    assert_eq!(restored.anchor().through, 6);
}

#[test]
fn scoped_head_death_and_selection_fences() {
    let (mut run, mut repo) = start();
    bind(&mut repo, &run.a);
    bind(&mut repo, &run.b);
    let main = open_session(&run);
    let id = CharacterId::Kind;
    let open = |s: &HardcoreTurnScope| main.for_game_scope(id, Some(s)).unwrap().unwrap().1;
    let mut old = open(&run.b);
    let sel = old.selection();
    let admission = old.admission(id, sel).unwrap();
    let turn = old.capture_turn(id, None, old.anchor()).unwrap();
    let mut sibling = run.b.clone();
    sibling.actor_instance_id = Uuid::new_v4().to_string();
    bind(&mut repo, &sibling);
    let sibling_session = open(&sibling);
    assert_eq!(sibling_session.anchor().through, turn.context_head);
    assert!(sibling_session.assert_turn(turn).is_err());
    assert!(old.assert_game_scope(id, Some(&sibling)).is_err());
    assert!(old.admission(CharacterId::Crazy, sel).is_err());
    let mut writer = open(&run.b);
    writer
        .publish_player_message(id, EventId::new(), "new".into())
        .unwrap();
    assert!(old.assert_turn(turn).is_err());
    assert!(old.assert_admission(id, admission).is_err());
    assert!(
        old.publish_player_message(id, EventId::new(), "stale".into())
            .is_err()
    );
    let turn = writer.capture_turn(id, None, writer.anchor()).unwrap();
    repo.unity_session_command("hardcore_actor_death", death(&run.b, Uuid::new_v4()))
        .unwrap();
    assert!(writer.assert_turn(turn).is_err());
    assert!(writer.assert_admission(id, admission).is_err());
    assert!(
        writer
            .publish_player_message(id, EventId::new(), "late".into())
            .is_err()
    );
    assert!(main.for_game_scope(id, Some(&run.b)).is_err());
    run.b.epoch += 1;
    let mut fresh = open(&run.b);
    assert_eq!(fresh.admission(id, sel).unwrap().context_epoch, 2);
    assert!(fresh.assert_admission(id, admission).is_err());
    assert_eq!(fresh.anchor().through, 2);
    fresh
        .publish_player_message(id, EventId::new(), "reborn".into())
        .unwrap();
    assert_eq!(open(&run.b).anchor().through, 3);
    let admitted = fresh.admission(id, sel).unwrap();
    transition(
        &mut repo,
        "reconnect",
        json!({"kind":"resume","expected_branch_id":run.a.branch_id.0,"snapshot":run.checkpoint}),
    );
    assert!(fresh.assert_admission(id, admitted).is_err());
    assert!(
        fresh
            .publish_player_message(id, EventId::new(), "old selection".into())
            .is_err()
    );
    let (_, resumed) = open_session(&run)
        .for_game_scope(id, Some(&run.b))
        .unwrap()
        .unwrap();
    assert_ne!(resumed.selection(), sel);
    assert_eq!(resumed.anchor().through, 3);
}

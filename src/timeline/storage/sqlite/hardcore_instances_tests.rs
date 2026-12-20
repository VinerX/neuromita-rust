use super::*;
use crate::game_context::HardcoreTurnScope;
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
    let b_before = repo.hardcore_actor_view(&run.b).unwrap();
    let death_b = death(&run.b, Uuid::new_v4());
    let receipt = repo
        .unity_session_command("hardcore_actor_death", death_b.clone())
        .unwrap();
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

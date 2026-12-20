use neuromita::{
    character::CharacterId,
    game_context::HardcoreTurnScope,
    timeline::domain::{
        BranchId, EventDraft, EventKind, MemoryChange, SessionId, TimelineFact, TimelineStore,
    },
};
use ring::digest::{self, SHA256};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

pub(super) fn hardcore_owner(scope: &HardcoreTurnScope) -> String {
    let scope = json!(scope);
    owner_key(
        serde_json::from_value(scope["session_id"].clone()).unwrap(),
        scope["actor_instance_id"].as_str().unwrap(),
        scope["epoch"].as_u64().unwrap(),
    )
}

// UnitySessions canonicalizes the compact GameLink session and the literal instance ID.
fn owner_key(session: Uuid, instance: &str, epoch: u64) -> String {
    let key = json!({"instance_id":instance,"session_id":session.simple().to_string()});
    let hash: String = digest::digest(&SHA256, key.to_string().as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("hc_actor_{hash}_{epoch}")
}

fn read_counter(row: &rusqlite::Row<'_>, column: usize) -> u64 {
    let value: i64 = row.get(column).unwrap();
    u64::try_from(value).expect("negative SQLite sequence or epoch")
}

pub struct History {
    db: Connection,
    branches: BTreeMap<Uuid, BranchCursor>,
    audiences: BTreeSet<String>,
}

struct BranchCursor {
    session: Uuid,
    head: u64,
    actors: BTreeMap<Uuid, ActorCursor>,
}

struct ActorCursor {
    instance: String,
    template: CharacterId,
    epoch: u64,
    // The primary uses the branch cursor. Each sibling has its own sequence space.
    private: Option<TimelineStore>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    command: Value,
    drafts: Vec<EventDraft>,
    result: Vec<TimelineFact>,
}

#[derive(Default)]
struct Delta {
    history: Vec<Value>,
    views: BTreeMap<String, Vec<Uuid>>,
}

impl Delta {
    fn record(&mut self, fact: &TimelineFact, owner: Option<&mut ActorCursor>, db: &Connection) {
        let d = &fact.draft;
        let mut actor = d.actor.clone();
        let mut witnesses: Vec<_> = d.observers.iter().map(ToString::to_string).collect();
        if let Some(owner) = owner {
            assert_eq!(d.observers, BTreeSet::from([owner.template]));
            let key = owner_key(fact.session_id.0, &owner.instance, owner.epoch);
            witnesses = vec![key.clone()];
            if actor.as_deref() == Some(owner.template.as_str()) {
                actor = Some(key);
            } else {
                assert!(actor.is_none() || actor.as_deref() == Some("player"));
            }
            // The reset closes the old audience. Only later facts see the new epoch.
            if d.kind == EventKind::CharacterContextReset {
                owner.reset(db, fact);
            }
        }
        witnesses.sort();
        for name in &witnesses {
            self.views.entry(name.clone()).or_default().push(d.id.0);
        }
        let links: Vec<_> = d
            .links
            .iter()
            .map(|link| json!([link.relation, link.event_id]))
            .collect();
        self.history.push(json!({
            "id":d.id,"sequence":fact.sequence,"session":fact.session_id.0.simple().to_string(),
            "branch":fact.branch_id.0.simple().to_string(),"actor":actor,"kind":d.kind,
            "observers":witnesses,"links":links,"payload":d.payload,"time":d.occurred_at_unix_ms
        }));
    }
}

// Private journals have no timeline_observers index. Only the single bound
// actor can witness a draft, and only its template can speak for it.
fn check_private(draft: &EventDraft, template: CharacterId) {
    assert_eq!(draft.observers, BTreeSet::from([template]));
    let author = match draft.kind {
        EventKind::PlayerMessage => Some("player"),
        EventKind::CharacterContextReset => None,
        EventKind::UnityEvent => {
            assert!(
                draft.links.is_empty()
                    && draft.payload.len() == 1
                    && draft.payload["text"].is_string()
            );
            None
        }
        EventKind::CharacterMemoryChanged => {
            assert!(matches!(
                serde_json::from_value::<MemoryChange>(draft.payload["change"].clone()).unwrap(),
                MemoryChange::Upsert(_) | MemoryChange::UpsertRelation(_)
            ));
            Some(template.as_str())
        }
        EventKind::CharacterMessage
        | EventKind::CharacterObservation
        | EventKind::CharacterStateChanged
        | EventKind::CharacterVariablesChanged
        | EventKind::CharacterWorkingStateReplaced => Some(template.as_str()),
        kind => panic!("unexpected private fact {kind:?}"),
    };
    assert_eq!(draft.actor.as_deref(), author);
}

impl ActorCursor {
    fn reset(&mut self, db: &Connection, fact: &TimelineFact) {
        let d = &fact.draft;
        assert!(d.actor.is_none());
        let death = d.payload["hardcore_death_id"].as_str().unwrap();
        let receipt: String = db
            .query_row(
                "SELECT receipt_json FROM timeline_unity_hardcore_actor_deaths
             WHERE session_id=?1 AND death_id=?2",
                (fact.session_id.0.to_string(), death),
                |r| r.get(0),
            )
            .unwrap();
        let next = self.epoch.checked_add(1).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&receipt).unwrap(),
            json!({
                "session_id":fact.session_id.0.simple().to_string(),
                "branch_id":fact.branch_id.0.simple().to_string(),
                "actor_id":self.instance,"template_id":self.template,
                "previous_epoch":self.epoch,"epoch":next,
                "death_id":Uuid::parse_str(death).unwrap().simple().to_string(),
                "reset_event_id":d.id.0.simple().to_string()
            })
        );
        self.epoch = next;
    }

    fn receipts(&mut self, db: &Connection, branch: BranchId, owner: Uuid, delta: &mut Delta) {
        let mut query = db.prepare(
            "SELECT first_sequence,operation_key,receipt_json FROM timeline_unity_actor_receipts
             WHERE owner_id=?1 AND first_sequence>?2 ORDER BY first_sequence"
        ).unwrap();
        let mut rows = query
            .query((owner.to_string(), i64::try_from(self.head(branch)).unwrap()))
            .unwrap();
        while let Some(row) = rows.next().unwrap() {
            let head = self.head(branch);
            assert_eq!(read_counter(row, 0), head + 1);
            let key: String = row.get(1).unwrap();
            let receipt: Receipt = serde_json::from_str(&row.get::<_, String>(2).unwrap()).unwrap();
            let mut identity = receipt.command.clone();
            if let Some(operation) = identity.as_object_mut().unwrap().remove("operation") {
                assert!(operation.is_object());
            }
            assert_eq!(
                identity,
                json!({"actor_id":self.instance,"owner_id":owner,"epoch":self.epoch})
            );
            let store = self
                .private
                .as_mut()
                .expect("private receipt on primary actor");
            assert!(!receipt.drafts.is_empty());
            for (index, draft) in receipt.drafts.iter().enumerate() {
                check_private(draft, self.template);
                if draft.kind == EventKind::CharacterContextReset {
                    assert_eq!(receipt.drafts.len(), 1);
                }
                for link in &draft.links {
                    assert!(
                        receipt.drafts[..index]
                            .iter()
                            .any(|d| d.id == link.event_id)
                            || store
                                .knows(branch, self.template, link.event_id, None)
                                .unwrap()
                    );
                }
            }
            let replay = store
                .append(branch, head, &key, receipt.command, receipt.drafts)
                .unwrap();
            assert_eq!(
                receipt.result, replay,
                "private receipt does not match its owner journal"
            );
            for fact in &receipt.result {
                delta.record(fact, Some(self), db);
            }
        }
    }

    fn head(&self, branch: BranchId) -> u64 {
        self.private
            .as_ref()
            .map_or(0, |store| store.branch(branch).unwrap().head_sequence)
    }
}

impl BranchCursor {
    fn bindings(&mut self, db: &Connection, branch: BranchId) -> BTreeMap<Uuid, (u64, u64)> {
        let session = self.session.to_string();
        let mut query = db
            .prepare(
                "SELECT a.owner_id,a.actor_id,a.template_id,a.epoch,a.private_head,o.role
             FROM timeline_unity_hardcore_actors a LEFT JOIN timeline_actors o
             ON o.actor_id=a.owner_id AND o.session_id=a.session_id AND o.template=a.template_id
             WHERE a.session_id=?1 ORDER BY a.owner_id",
            )
            .unwrap();
        let mut rows = query.query([&session]).unwrap();
        let mut expected = BTreeMap::new();
        let mut primary = BTreeSet::new();
        while let Some(row) = rows.next().unwrap() {
            let id = Uuid::parse_str(&row.get::<_, String>(0).unwrap()).unwrap();
            let instance: String = row.get(1).unwrap();
            assert!(
                !instance.is_empty()
                    && instance != "Player"
                    && instance.trim() == instance
                    && instance.len() <= 192
                    && !instance.chars().any(char::is_control)
            );
            let template = CharacterId::parse(&row.get::<_, String>(2).unwrap()).unwrap();
            let role: String = row.get(5).expect("missing or inconsistent Hardcore owner");
            let private = match role.as_str() {
                "primary" => {
                    assert!(primary.insert(template));
                    false
                }
                "instance" => true,
                _ => panic!("unknown actor role {role}"),
            };
            let actor = self.actors.entry(id).or_insert_with(|| ActorCursor {
                instance: instance.clone(),
                template,
                epoch: 0,
                private: private.then(|| {
                    let mut store = TimelineStore::new();
                    store
                        .create_session(SessionId(self.session), branch)
                        .unwrap();
                    store
                }),
            });
            assert_eq!(actor.instance, instance);
            assert_eq!(actor.template, template);
            assert_eq!(actor.private.is_some(), private);
            assert!(
                expected
                    .insert(id, (read_counter(row, 3), read_counter(row, 4)))
                    .is_none()
            );
        }
        assert_eq!(expected.len(), self.actors.len(), "lost Hardcore binding");
        assert!(
            self.actors
                .values()
                .all(|actor| primary.contains(&actor.template))
        );
        expected
    }

    fn events(&mut self, db: &Connection, branch: BranchId, hardcore: bool, delta: &mut Delta) {
        let key = branch.0.to_string();
        let mut query = db
            .prepare(
                "SELECT sequence,fact_json FROM timeline_events
             WHERE branch_id=?1 AND sequence>?2 ORDER BY sequence",
            )
            .unwrap();
        let mut observers = db
            .prepare(
                "SELECT character_id FROM timeline_observers
             WHERE branch_id=?1 AND sequence=?2 ORDER BY character_id",
            )
            .unwrap();
        let mut events = query
            .query((&key, i64::try_from(self.head).unwrap()))
            .unwrap();
        while let Some(event) = events.next().unwrap() {
            let sql_seq: i64 = event.get(0).unwrap();
            let seq = u64::try_from(sql_seq).unwrap();
            let fact: TimelineFact =
                serde_json::from_str(&event.get::<_, String>(1).unwrap()).unwrap();
            assert_eq!(fact.session_id.0, self.session);
            assert_eq!(fact.branch_id, branch);
            assert_eq!(fact.sequence, seq);
            let indexed: BTreeSet<_> = observers
                .query_map((&key, sql_seq), |r| r.get::<_, String>(0))
                .unwrap()
                .map(|name| name.unwrap())
                .collect();
            assert_eq!(
                indexed,
                fact.draft
                    .observers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<BTreeSet<_>>()
            );
            let owner = if hardcore
                && (!indexed.is_empty() || fact.draft.kind == EventKind::CharacterContextReset)
            {
                Some(
                    self.actors
                        .values_mut()
                        .find(|actor| {
                            actor.private.is_none()
                                && fact.draft.observers.contains(&actor.template)
                        })
                        .expect("unbound Hardcore observer"),
                )
            } else {
                None
            };
            delta.record(&fact, owner, db);
            self.head = seq;
        }
    }
}

impl History {
    pub fn open(path: &Path) -> Self {
        Self {
            db: Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap(),
            branches: BTreeMap::new(),
            audiences: ["Kind", "Crazy", "Cappie"].map(String::from).into(),
        }
    }

    pub fn capture(&mut self, branch_id: Uuid, row: &mut Value) {
        let tx = self.db.transaction().unwrap();
        let (session, run_session, run_branch): (String, Option<String>, Option<String>) = tx
            .query_row(
                "SELECT b.session_id,h.session_id,h.branch_id FROM timeline_branches b
             LEFT JOIN timeline_unity_hardcore_runs h
             ON h.session_id=b.session_id OR h.branch_id=b.branch_id WHERE b.branch_id=?1",
                [branch_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let hardcore = run_session.is_some();
        if hardcore {
            assert_eq!(run_session.unwrap(), session);
            assert_eq!(run_branch.unwrap(), branch_id.to_string());
        }
        let session = Uuid::parse_str(&session).unwrap();
        let branch = BranchId(branch_id);
        let cursor = self
            .branches
            .entry(branch_id)
            .or_insert_with(|| BranchCursor {
                session,
                head: 0,
                actors: BTreeMap::new(),
            });
        assert_eq!(session, cursor.session);
        let mut delta = Delta::default();
        let expected = if hardcore {
            cursor.bindings(&tx, branch)
        } else {
            BTreeMap::new()
        };
        cursor.events(&tx, branch, hardcore, &mut delta);
        for (id, actor) in &mut cursor.actors {
            actor.receipts(&tx, branch, *id, &mut delta);
            assert_eq!(
                (actor.epoch, actor.head(branch)),
                expected[id],
                "inconsistent actor head or epoch"
            );
        }
        tx.commit().unwrap();

        for call in row["calls"].as_array().unwrap() {
            self.audiences
                .insert(call["owner"].as_str().unwrap().into());
        }
        self.audiences.extend(delta.views.keys().cloned());
        for actor in &self.audiences {
            delta.views.entry(actor.clone()).or_default();
        }
        row["branch"] = json!(branch_id.simple().to_string());
        row["history"] = Value::Array(delta.history);
        row["views"] = json!(delta.views);
    }
}

#[test]
fn scoped_journals_keep_independent_sequences_and_reset_only_the_retiring_owner() {
    use neuromita::timeline::storage::SqliteTimelineRepository;

    let root = std::env::temp_dir().join(format!("nm-parity-history-{}", Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let temp = super::Temp(root);
    let path = temp.0.join("timeline.sqlite");
    let (session, branch) = SqliteTimelineRepository::open(&path)
        .unwrap()
        .open_or_create_session()
        .unwrap();
    let db = Connection::open(&path).unwrap();
    let sid = session.0.to_string();
    let bid = branch.0.to_string();
    let second = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO timeline_unity_hardcore_runs(session_id,branch_id) VALUES(?1,?2)",
        (&sid, &bid),
    )
    .unwrap();
    db.execute("INSERT INTO timeline_actors(actor_id,session_id,template,role) VALUES(?1,?2,'Kind','instance')",(&second,&sid)).unwrap();
    assert_eq!(db.execute("INSERT INTO timeline_unity_hardcore_actors(session_id,actor_id,template_id,epoch,owner_id)
        SELECT session_id,role,template,0,actor_id FROM timeline_actors WHERE session_id=?1 AND template='Kind'",[&sid]).unwrap(),2);

    let write = |instance: &str, sequence: u64, epoch: u64, reset: bool| {
        let death = Uuid::new_v4().simple().to_string();
        let mut d = EventDraft::new(if reset {
            EventKind::CharacterContextReset
        } else {
            EventKind::CharacterObservation
        });
        d.observers.insert(CharacterId::Kind);
        if reset {
            d.payload.insert("hardcore_death_id".into(), json!(death));
            let receipt = json!({
                "actor_id":instance,"template_id":"Kind","previous_epoch":epoch,"epoch":epoch+1,
                "session_id":session.0.simple().to_string(),"branch_id":branch.0.simple().to_string(),
                "death_id":death,"reset_event_id":d.id.0.simple().to_string()
            });
            db.execute("INSERT INTO timeline_unity_hardcore_actor_deaths(session_id,death_id,receipt_json) VALUES(?1,?2,?3)",
                (&sid,death,receipt.to_string())).unwrap();
            db.execute(
                "UPDATE timeline_unity_hardcore_actors SET epoch=epoch+1 WHERE actor_id=?1",
                [instance],
            )
            .unwrap();
        } else {
            d.actor = Some("Kind".into());
            d.payload.insert("text".into(), json!(instance));
        }
        let fact = TimelineFact {
            session_id: session,
            branch_id: branch,
            sequence,
            draft: d,
        };
        let sequence = i64::try_from(sequence).unwrap();
        if instance == "primary" {
            db.execute(
                "INSERT INTO timeline_events(branch_id,sequence,fact_json) VALUES(?1,?2,?3)",
                (&bid, sequence, json!(fact).to_string()),
            )
            .unwrap();
            db.execute("INSERT INTO timeline_observers(branch_id,sequence,character_id) VALUES(?1,?2,'Kind')",(&bid,sequence)).unwrap();
            db.execute(
                "UPDATE timeline_branches SET head_sequence=?1 WHERE branch_id=?2",
                (sequence, &bid),
            )
            .unwrap();
        } else {
            let receipt = json!({
                "command":{"owner_id":second,"actor_id":instance,"epoch":epoch,"operation":{}},
                "drafts":[fact.draft],"result":[fact]
            });
            db.execute("INSERT INTO timeline_unity_actor_receipts(owner_id,first_sequence,operation_key,receipt_json) VALUES(?1,?2,?3,?4)",
                (&second,sequence,fact.draft.id.0.to_string(),receipt.to_string())).unwrap();
            db.execute(
                "UPDATE timeline_unity_hardcore_actors SET private_head=?1 WHERE owner_id=?2",
                (sequence, &second),
            )
            .unwrap();
        }
        fact.draft.id.0
    };
    let key = |instance: &str, epoch: u64| {
        let scope = serde_json::from_value(json!({
            "session_id":session,"branch_id":branch,"actor_instance_id":instance,
            "character_id":"Kind","epoch":epoch
        }))
        .unwrap();
        hardcore_owner(&scope)
    };
    let (a, b) = (key("primary", 0), key("instance", 0));
    let (fresh_a, fresh_b) = (key("primary", 1), key("instance", 1));
    let mut history = History::open(&path);
    let mut row = json!({"calls":[]});
    let first = write("primary", 1, 0, false);
    let other = write("instance", 1, 0, false);
    history.capture(branch.0, &mut row);
    assert_eq!(row["history"].as_array().unwrap().len(), 2);
    assert_eq!(row["history"][0]["actor"], a);
    assert_eq!(row["history"][1]["actor"], b);
    assert_eq!(row["history"][1]["sequence"], 1);
    assert_eq!(row["views"]["Kind"], json!([]));
    assert_eq!(row["views"][&a], json!([first]));
    assert_eq!(row["views"][&b], json!([other]));

    let reset_a = write("primary", 2, 0, true);
    let sibling = write("instance", 2, 0, false);
    history.capture(branch.0, &mut row);
    assert_eq!(row["views"][&a], json!([reset_a]));
    assert_eq!(row["views"][&b], json!([sibling]));
    let new_a = write("primary", 3, 1, false);
    let reset_b = write("instance", 3, 0, true);
    let new_b = write("instance", 4, 1, false);
    history.capture(branch.0, &mut row);
    assert_eq!(row["views"][&a], json!([]));
    assert_eq!(row["views"][&fresh_a], json!([new_a]));
    assert_eq!(row["views"][&b], json!([reset_b]));
    assert_eq!(row["views"][&fresh_b], json!([new_b]));
    history.capture(branch.0, &mut row);
    assert_eq!(row["history"], json!([]));
    assert!(
        row["views"]
            .as_object()
            .unwrap()
            .values()
            .all(|ids| ids == &json!([]))
    );

    let original: String = db
        .query_row(
            "SELECT receipt_json FROM timeline_unity_actor_receipts WHERE first_sequence=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    for field in [
        "$.command.owner_id",
        "$.command.actor_id",
        "$.result[0].session_id",
        "$.result[0].branch_id",
    ] {
        assert_eq!(db.execute("UPDATE timeline_unity_actor_receipts SET receipt_json=json_set(receipt_json,?1,?2) WHERE first_sequence=1",
            (field,Uuid::new_v4().to_string())).unwrap(),1);
        let rejected = std::panic::catch_unwind(|| {
            History::open(&path).capture(branch.0, &mut json!({"calls":[]}));
        });
        db.execute(
            "UPDATE timeline_unity_actor_receipts SET receipt_json=?1 WHERE first_sequence=1",
            [&original],
        )
        .unwrap();
        assert!(rejected.is_err(), "{field}");
    }
}

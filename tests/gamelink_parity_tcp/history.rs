use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use uuid::Uuid;

pub struct History {
    db: Connection,
    cursors: BTreeMap<String, i64>,
    audiences: BTreeSet<String>,
}

impl History {
    pub fn open(path: &Path) -> Self {
        Self {
            db: Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap(),
            cursors: BTreeMap::new(),
            audiences: ["Kind", "Crazy", "Cappie"].map(String::from).into(),
        }
    }

    pub fn capture(&mut self, branch_id: Uuid, row: &mut Value) {
        for call in row["calls"].as_array().unwrap() {
            self.audiences
                .insert(call["owner"].as_str().unwrap().into());
        }
        // SQLite keys are hyphenated. Use GameLink UUID spelling throughout the trace.
        let key = branch_id.to_string();
        let branch = key.as_str();
        row["branch"] = json!(branch_id.simple().to_string());
        let cursor = self.cursors.entry(branch.to_owned()).or_default();
        let tx = self.db.transaction().unwrap();
        let mut views: BTreeMap<_, Vec<Value>> =
            self.audiences.iter().map(|a| (a.clone(), vec![])).collect();
        let mut history = vec![];
        {
            let mut query = tx
                .prepare(
                    "SELECT sequence,fact_json FROM timeline_events
                WHERE branch_id=?1 AND sequence>?2 ORDER BY sequence",
                )
                .unwrap();
            let mut observers = tx
                .prepare(
                    "SELECT character_id FROM timeline_observers
                WHERE branch_id=?1 AND sequence=?2 ORDER BY character_id",
                )
                .unwrap();
            let mut events = query.query((branch, *cursor)).unwrap();
            while let Some(event) = events.next().unwrap() {
                let seq: i64 = event.get(0).unwrap();
                let fact: Value =
                    serde_json::from_str(&event.get::<_, String>(1).unwrap()).unwrap();
                assert_eq!(fact["branch_id"], branch);
                assert_eq!(fact["sequence"], seq);
                let d = &fact["draft"];
                let mut witnesses: Vec<String> =
                    serde_json::from_value(d["observers"].clone()).unwrap();
                witnesses.sort();
                let links: Vec<_> = d["links"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|link| json!([link["relation"], link["event_id"]]))
                    .collect();
                for actor in observers
                    .query_map((branch, seq), |r| r.get::<_, String>(0))
                    .unwrap()
                {
                    if let Some(view) = views.get_mut(&actor.unwrap()) {
                        view.push(d["id"].clone());
                    }
                }
                let session: Uuid = serde_json::from_value(fact["session_id"].clone()).unwrap();
                history.push(
                    json!({"id":d["id"],"sequence":seq,"session":session.simple().to_string(),
                    "branch":row["branch"],"actor":d["actor"],"kind":d["kind"],"observers":witnesses,
                    "links":links,"payload":d["payload"],"time":d["occurred_at_unix_ms"]}),
                );
                *cursor = seq;
            }
        }
        tx.commit().unwrap();
        row["history"] = Value::Array(history);
        row["views"] = json!(views);
    }
}

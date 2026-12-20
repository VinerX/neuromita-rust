use super::provider::Call;
use neuromita::game_link::GameLinkHandle;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpStream, tcp::OwnedWriteHalf},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

struct Client {
    write: OwnedWriteHalf,
    reader: JoinHandle<()>,
}
impl Drop for Client {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

struct Pending {
    release: oneshot::Sender<()>,
    uid: Value,
    request: Value,
}

type Incoming = (String, Option<Value>);
pub struct Wire {
    clients: BTreeMap<String, Client>,
    tx: mpsc::UnboundedSender<Incoming>,
    rx: mpsc::UnboundedReceiver<Incoming>,
    calls: mpsc::UnboundedReceiver<Call>,
    pending: BTreeMap<String, Pending>,
    failures: Vec<String>,
    owner: String,
}

impl Wire {
    pub fn new(calls: mpsc::UnboundedReceiver<Call>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            clients: BTreeMap::new(),
            tx,
            rx,
            calls,
            pending: BTreeMap::new(),
            failures: Vec::new(),
            owner: String::new(),
        }
    }

    async fn connect(&mut self, link: &GameLinkHandle, label: String) {
        let socket = TcpStream::connect(link.address()).await.unwrap();
        socket.set_nodelay(true).unwrap();
        let (read, write) = socket.into_split();
        let tx = self.tx.clone();
        let peer = label.clone();
        let reader = tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(frame) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send((peer.clone(), Some(frame))).is_err() {
                    return;
                }
            }
            let _ = tx.send((peer, None));
        });
        self.clients.insert(label, Client { write, reader });
    }

    pub fn check(&self) -> Result<(), String> {
        if !self.failures.is_empty() {
            return Err(self.failures.join("; "));
        }
        if !self.pending.is_empty() {
            return Err(format!("unreleased generations: {:?}", self.pending.keys()));
        }
        Ok(())
    }

    fn observe(&mut self, peer: &str, frame: &Value) {
        match frame["owns_player_input"].as_bool() {
            Some(true) => self.owner = peer.to_owned(),
            Some(false) if self.owner == peer => self.owner.clear(),
            _ => {}
        }
        if terminal(frame) {
            self.pending
                .retain(|_, task| !same_id(&task.uid, &frame["uid"]));
        }
    }

    pub async fn step(&mut self, link: &GameLinkHandle, row: Value, delayed: bool) -> Value {
        let label = row["client"].as_str().unwrap().to_owned();
        let packet = &row["packet"];
        match packet["control"].as_str() {
            Some("disconnect") => {
                let mut changed = link.observe_connections();
                let count = link.connected_sessions();
                drop(self.clients.remove(&label).expect("unknown peer"));
                if self.owner == label {
                    while count > 0 && link.connected_sessions() >= count {
                        changed.changed().await.unwrap();
                    }
                    self.owner.clear();
                }
            }
            Some("complete") => {}
            None => {
                if !self.clients.contains_key(&label) {
                    self.connect(link, label.clone()).await;
                }
                let mut bytes = serde_json::to_vec(packet).unwrap();
                bytes.push(b'\n');
                self.clients
                    .get_mut(&label)
                    .unwrap()
                    .write
                    .write_all(&bytes)
                    .await
                    .unwrap();
            }
            Some(other) => panic!("unknown control {other}"),
        }
        self.collect(row, delayed).await
    }

    async fn collect(&mut self, mut row: Value, delayed: bool) -> Value {
        let name = row["name"].as_str().unwrap().to_owned();
        let label = row["client"].as_str().unwrap().to_owned();
        let packet = &row["packet"];
        let mut done = packet["control"] == "disconnect";
        let mut released = None;
        if packet["control"] == "complete" {
            let source = packet["source"].as_str().unwrap();
            match self.pending.remove(source) {
                Some(task) => {
                    let Pending {
                        release,
                        uid,
                        request,
                    } = task;
                    if release.send(()).is_err() {
                        self.failures
                            .push(format!("{name}: {source} provider channel already closed"));
                        done = true;
                    }
                    released = Some((uid, request));
                }
                None => {
                    self.failures
                        .push(format!("{name}: no pending generation for {source}"));
                    done = true;
                }
            }
        }
        let mut frames = Vec::<Value>::new();
        let mut others = BTreeMap::<String, Vec<Value>>::new();
        let mut calls = Vec::new();
        let mut waiting = None;
        // Wait for a protocol boundary first, then drain broadcasts and trailing revisions.
        loop {
            let next = async {
                tokio::select! {
                    frame=self.rx.recv()=>Ok(frame.unwrap()),
                    call=self.calls.recv()=>Err(call.expect("provider closed")),
                }
            };
            let event = if done {
                match timeout(Duration::from_millis(100), next).await {
                    Ok(event) => event,
                    Err(_) => break,
                }
            } else {
                next.await
            };
            match event {
                Err(call) => {
                    assert_eq!(packet["action"], "create_task", "unattributed generation");
                    calls.push(call.evidence);
                    if delayed && waiting.is_none() {
                        waiting = Some(call.release);
                    } else if delayed {
                        self.failures
                            .push(format!("{name}: duplicate delayed provider call"));
                    } else if call.release.send(()).is_err() {
                        self.failures
                            .push(format!("{name}: provider channel closed"));
                    }
                }
                Ok((peer, frame)) => {
                    let frame =
                        frame.unwrap_or_else(|| panic!("{peer}: unexpected EOF or invalid JSON"));
                    self.observe(&peer, &frame);
                    if peer != label {
                        others.entry(peer).or_default().push(frame);
                        continue;
                    }
                    match frame["type"].as_str() {
                        Some("error" | "timeline_result") => done = true,
                        Some("hello_ack") if packet["action"] == "hello" => done = true,
                        Some("task_update")
                            if frame["status"] == "ABORTED"
                                && frame["body"]["data"]["req_id"].is_null()
                                && (delayed || released.is_some()) =>
                        {
                            self.failures
                                .push(format!("{name}: ABORTED without request identity"));
                            done = true;
                        }
                        _ => done |= finishes_step(packet, released.as_ref(), &frame),
                    }
                    frames.push(frame);
                }
            }
            if waiting.is_some() && frames.iter().any(|f| correlated(packet, f)) {
                done = true;
            }
        }
        let update = frames.iter().find(|f| correlated(packet, f));
        if delayed {
            let rejection = frames
                .iter()
                .find(|f| f["type"] == "error" || (terminal(f) && correlated(packet, f)));
            if let Some(frame) = rejection {
                let reason = frame["body"]["error"]
                    .as_str()
                    .or(frame["error"].as_str())
                    .unwrap_or("");
                self.failures.push(format!(
                    "{name}: delayed request ended before complete: {} {reason}",
                    frame["status"]
                ));
            } else if let (Some(release), Some(frame)) = (waiting, update)
                && frame["status"] == "PENDING"
                && frame["uid"].is_string()
            {
                self.pending.insert(
                    name.clone(),
                    Pending {
                        release,
                        uid: frame["uid"].clone(),
                        request: packet["req_id"].clone(),
                    },
                );
            } else {
                self.failures
                    .push(format!("{name}: missing provider call or PENDING update"));
            }
        }
        if let Some((uid, _)) = &released {
            if !frames
                .iter()
                .any(|f| terminal(f) && same_id(uid, &f["uid"]))
            {
                self.failures
                    .push(format!("{name}: no terminal update for {uid}"));
            } else if frames
                .iter()
                .any(|f| same_id(uid, &f["uid"]) && f["status"] == "ABORTED")
            {
                self.failures
                    .push(format!("{name}: released task {uid} was ABORTED"));
            }
        }
        if let Some(frame) = update {
            for call in &mut calls {
                call["request"] = frame["body"]["data"]["req_id"].clone();
            }
        } else if !calls.is_empty() {
            self.failures.push(format!(
                "{name}: no correlated task frame for provider call"
            ));
        }
        row["owner"] = json!(self.owner);
        row["frames"] = Value::Array(frames);
        row["other_frames"] = json!(others);
        row["calls"] = Value::Array(calls);
        row
    }
}

fn same_id(left: &Value, right: &Value) -> bool {
    let (Some(a), Some(b)) = (left.as_str(), right.as_str()) else {
        return false;
    };
    if a == b {
        return !a.is_empty();
    }
    match (uuid::Uuid::parse_str(a), uuid::Uuid::parse_str(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn correlated(packet: &Value, frame: &Value) -> bool {
    frame["type"] == "task_update" && same_id(&frame["body"]["data"]["req_id"], &packet["req_id"])
}

fn terminal(frame: &Value) -> bool {
    frame["type"] == "task_update" && frame["status"].as_str().is_some_and(|s| s != "PENDING")
}

fn finishes_step(packet: &Value, released: Option<&(Value, Value)>, frame: &Value) -> bool {
    if packet["action"] == "get_task_status" {
        // A poll returns a task dictionary. A push wraps the same task in task_update.
        return frame["status"].is_string() && same_id(&packet["task_uid"], &frame["uid"]);
    }
    terminal(frame)
        && match released {
            Some((uid, request)) => {
                same_id(uid, &frame["uid"]) || same_id(request, &frame["body"]["data"]["req_id"])
            }
            None => correlated(packet, frame),
        }
}

#[test]
fn poll_matches_original_task_even_when_still_pending() {
    let packet = json!({"action":"get_task_status","task_uid":"original","req_id":"poll"});
    let mut frame = json!({"type":"task_update","uid":"original","status":"PENDING","body":{"data":{"req_id":"create"}}});
    assert!(finishes_step(&packet, None, &frame));
    assert!(!finishes_step(
        &json!({"action":"create_task","req_id":"create"}),
        None,
        &frame
    ));
    frame["status"] = json!("SUCCESS");
    assert!(finishes_step(&packet, None, &frame));
    frame["uid"] = json!("other");
    assert!(!finishes_step(&packet, None, &frame));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Value {
        json!({"name":"personal-b","client":"game","packet":{"action":"create_task","req_id":"req-b"}})
    }

    fn complete() -> Value {
        json!({"name":"sibling","client":"game","packet":{"control":"complete","source":"personal-b"}})
    }

    fn update(status: &str) -> Value {
        json!({"type":"task_update","status":status,"uid":"uid-b",
               "body":{"data":{"req_id":"req-b"},"status":status}})
    }

    async fn collect(wire: &mut Wire, row: Value, delayed: bool) -> Value {
        timeout(Duration::from_secs(2), wire.collect(row, delayed))
            .await
            .expect("unbounded wait for a frame")
    }

    #[tokio::test]
    async fn aborted_source_keeps_rejection_and_complete_emits_no_frame() {
        let (_tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let aborted = update("ABORTED");
        wire.tx
            .send(("game".into(), Some(aborted.clone())))
            .unwrap();
        let row = collect(&mut wire, source(), true).await;
        assert_eq!(row["frames"], json!([aborted]));
        assert_eq!(row["calls"], json!([]));
        assert_eq!(row["packet"], source()["packet"]);
        assert!(wire.check().unwrap_err().contains("ABORTED"));
        let row = collect(&mut wire, complete(), false).await;
        assert_eq!(row["packet"], complete()["packet"]);
        assert_eq!(row["frames"], json!([]));
        assert!(
            wire.check()
                .unwrap_err()
                .contains("sibling: no pending generation")
        );
    }

    #[tokio::test]
    async fn pending_then_aborted_does_not_leave_a_release_handle() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let (release, receive) = oneshot::channel();
        tx.send(Call {
            release,
            evidence: json!({"owner":"Kind"}),
        })
        .unwrap();
        for status in ["PENDING", "ABORTED"] {
            wire.tx.send(("game".into(), Some(update(status)))).unwrap();
        }
        let row = collect(&mut wire, source(), true).await;
        assert_eq!(row["frames"], json!([update("PENDING"), update("ABORTED")]));
        assert_eq!(row["calls"][0]["request"], "req-b");
        assert!(wire.pending.is_empty());
        assert!(receive.await.is_err());
        assert!(wire.check().unwrap_err().contains("ABORTED"));
    }

    #[tokio::test]
    async fn complete_releases_only_live_provider_and_keeps_real_terminal_frame() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let (release, receive) = oneshot::channel();
        tx.send(Call {
            release,
            evidence: json!({"owner":"Kind"}),
        })
        .unwrap();
        wire.tx
            .send(("game".into(), Some(update("PENDING"))))
            .unwrap();
        collect(&mut wire, source(), true).await;
        let frames = wire.tx.clone();
        let provider = tokio::spawn(async move {
            receive.await.unwrap();
            frames
                .send(("game".into(), Some(update("SUCCESS"))))
                .unwrap();
        });
        let row = collect(&mut wire, complete(), false).await;
        provider.await.unwrap();
        assert_eq!(row["frames"], json!([update("SUCCESS")]));
        wire.check().unwrap();
    }

    #[tokio::test]
    async fn closed_provider_does_not_wait_for_an_ack() {
        let (_tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let (release, receive) = oneshot::channel();
        drop(receive);
        wire.pending.insert(
            "personal-b".into(),
            Pending {
                release,
                uid: json!("uid-b"),
                request: json!("req-b"),
            },
        );
        let row = collect(&mut wire, complete(), false).await;
        assert_eq!(row["frames"], json!([]));
        assert!(wire.check().unwrap_err().contains("already closed"));
    }

    #[tokio::test]
    async fn handoff_observes_other_peers_and_preserves_wire_frames() {
        let (_tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let grant = json!({"type":"hello_ack","owns_player_input":true});
        let observer = json!({"type":"hello_ack","owns_player_input":false});
        wire.observe("old", &grant);
        wire.observe("watch", &observer);
        assert_eq!(wire.owner, "old");
        wire.tx.send(("game".into(), Some(grant.clone()))).unwrap();
        wire.tx
            .send(("old".into(), Some(observer.clone())))
            .unwrap();
        let row = collect(
            &mut wire,
            json!({"name":"second","client":"game","packet":{"action":"hello"}}),
            false,
        )
        .await;
        assert_eq!(row["owner"], "game");
        assert_eq!(row["frames"], json!([grant]));
        assert_eq!(row["other_frames"]["old"], json!([observer]));
        wire.observe("game", &observer);
        assert!(wire.owner.is_empty());
    }

    #[tokio::test]
    async fn raw_poll_snapshot_keeps_original_uid_and_request() {
        let (_tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let uid = uuid::Uuid::new_v4();
        let row = json!({"name":"poll","client":"game","packet":{"action":"get_task_status","task_uid":uid.simple().to_string(),"req_id":"poll-id"}});
        let snapshot =
            json!({"type":"react","uid":uid,"status":"PENDING","data":{"req_id":"req-b"}});
        wire.tx
            .send(("game".into(), Some(snapshot.clone())))
            .unwrap();
        let actual = collect(&mut wire, row.clone(), false).await;
        assert_eq!(actual["packet"], row["packet"]);
        assert_eq!(actual["frames"], json!([snapshot]));
        wire.check().unwrap();
    }

    #[tokio::test]
    async fn early_terminal_stays_on_original_step_without_replay() {
        let (_tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let (release, _receive) = oneshot::channel();
        wire.pending.insert(
            "personal-b".into(),
            Pending {
                release,
                uid: json!("uid-b"),
                request: json!("req-b"),
            },
        );
        let death = json!({"name":"death","client":"game","packet":{"action":"timeline"}});
        let result = json!({"type":"timeline_result","ok":true});
        wire.tx
            .send(("game".into(), Some(update("CANCELLED"))))
            .unwrap();
        wire.tx.send(("game".into(), Some(result.clone()))).unwrap();
        let actual = collect(&mut wire, death, false).await;
        assert_eq!(actual["frames"], json!([update("CANCELLED"), result]));
        let later = collect(&mut wire, complete(), false).await;
        assert_eq!(later["frames"], json!([]));
        assert!(wire.check().unwrap_err().contains("no pending generation"));
    }
}

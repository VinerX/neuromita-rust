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

enum Progress {
    Waiting(oneshot::Sender<()>),
    Released,
    Cancelled,
    Finished,
    Failed,
}

struct Pending {
    peer: String,
    uid: Value,
    request: Value,
    progress: Progress,
}

impl Pending {
    fn complete(&mut self, peer: &str) -> Result<(), String> {
        if self.peer != peer {
            return Err(format!("wrong completion peer for {}", self.uid));
        }
        // A cancellation can precede the control step. Its only evidence is
        // the original TCP frame, which stays in the row where it arrived.
        match std::mem::replace(&mut self.progress, Progress::Released) {
            Progress::Waiting(release) => release
                .send(())
                .map_err(|_| "provider channel already closed".to_owned())?,
            observed => self.progress = observed,
        }
        Ok(())
    }

    fn observe(&mut self, peer: &str, frame: &Value) -> Result<(), String> {
        let request = &frame["body"]["data"]["req_id"];
        let uid_matches = same_id(&self.uid, &frame["uid"]);
        let request_matches = same_id(&self.request, request);
        if !uid_matches && !request_matches && !same_id(&self.uid, &frame["body"]["uid"]) {
            return Ok(());
        }
        if peer != self.peer || !uid_matches || !request_matches || !consistent_update(frame) {
            return Err(format!(
                "inconsistent terminal update for uid={} req_id={} from {peer}: uid={} req_id={} status={}",
                self.uid, self.request, frame["uid"], request, frame["status"]
            ));
        }
        self.progress = match (&self.progress, frame["status"].as_str()) {
            (_, Some("ABORTED")) => return Err(format!("task {} was ABORTED", self.uid)),
            (Progress::Waiting(_) | Progress::Released, Some("CANCELLED"))
                if frame["body"]["result"]
                    .as_object()
                    .is_some_and(|result| result.is_empty()) =>
            {
                Progress::Cancelled
            }
            (Progress::Released, Some("SUCCESS")) => Progress::Finished,
            _ => {
                return Err(format!(
                    "unexpected terminal {} for {}",
                    frame["status"], self.uid
                ));
            }
        };
        Ok(())
    }

    fn done(&self) -> bool {
        matches!(
            self.progress,
            Progress::Cancelled | Progress::Finished | Progress::Failed
        )
    }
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
            for (source, task) in &mut self.pending {
                if let Err(reason) = task.observe(peer, frame) {
                    self.failures.push(format!("{source}: {reason}"));
                    task.progress = Progress::Failed;
                }
            }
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
        let completing =
            (packet["control"] == "complete").then(|| packet["source"].as_str().unwrap());
        if let Some(source) = completing {
            match self.pending.get_mut(source) {
                Some(task) => {
                    if let Err(reason) = task.complete(&label) {
                        self.failures.push(format!("{name}: {source} {reason}"));
                        task.progress = Progress::Failed;
                    }
                    done = task.done();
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
                    if let Some(source) = completing {
                        done |= self.pending.get(source).is_some_and(Pending::done);
                    }
                    if peer != label {
                        others.entry(peer).or_default().push(frame);
                        continue;
                    }
                    match frame["type"].as_str() {
                        Some("error" | "timeline_result") => {
                            if completing.is_some() {
                                self.failures.push(format!(
                                    "{name}: unexpected response during complete: {frame}"
                                ));
                            }
                            done = true;
                        }
                        Some("hello_ack") if packet["action"] == "hello" => done = true,
                        Some("task_update")
                            if frame["status"] == "ABORTED"
                                && frame["body"]["data"]["req_id"].is_null()
                                && (delayed || completing.is_some()) =>
                        {
                            self.failures
                                .push(format!("{name}: ABORTED without request identity"));
                            done = true;
                        }
                        _ if completing.is_none() => done |= finishes_step(packet, &frame),
                        _ => {}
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
                && consistent_update(frame)
            {
                self.pending.insert(
                    name.clone(),
                    Pending {
                        peer: label.clone(),
                        progress: Progress::Waiting(release),
                        uid: frame["uid"].clone(),
                        request: packet["req_id"].clone(),
                    },
                );
            } else {
                self.failures
                    .push(format!("{name}: missing provider call or PENDING update"));
            }
        }
        if let Some(source) = completing
            && let Some(task) = self.pending.remove(source)
            && !task.done()
        {
            self.failures
                .push(format!("{name}: no terminal update for {}", task.uid));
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

fn consistent_update(frame: &Value) -> bool {
    same_id(&frame["uid"], &frame["body"]["uid"]) && frame["status"] == frame["body"]["status"]
}

fn finishes_step(packet: &Value, frame: &Value) -> bool {
    if packet["action"] == "get_task_status" {
        // A poll returns a task dictionary. A push wraps the same task in task_update.
        return frame["status"].is_string() && same_id(&packet["task_uid"], &frame["uid"]);
    }
    terminal(frame) && correlated(packet, frame)
}

#[test]
fn poll_matches_original_task_even_when_still_pending() {
    let packet = json!({"action":"get_task_status","task_uid":"original","req_id":"poll"});
    let mut frame = json!({"type":"task_update","uid":"original","status":"PENDING","body":{"data":{"req_id":"create"}}});
    assert!(finishes_step(&packet, &frame));
    assert!(!finishes_step(
        &json!({"action":"create_task","req_id":"create"}),
        &frame
    ));
    frame["status"] = json!("SUCCESS");
    assert!(finishes_step(&packet, &frame));
    frame["uid"] = json!("other");
    assert!(!finishes_step(&packet, &frame));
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
               "body":{"uid":"uid-b","data":{"req_id":"req-b"},"status":status,"result":{}}})
    }

    fn hold_b(wire: &mut Wire) -> oneshot::Receiver<()> {
        let (release, receive) = oneshot::channel();
        wire.pending.insert(
            "personal-b".into(),
            Pending {
                peer: "game".into(),
                progress: Progress::Waiting(release),
                uid: json!("uid-b"),
                request: json!("req-b"),
            },
        );
        receive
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
        drop(hold_b(&mut wire));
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
    async fn early_cancellation_stays_on_death_and_only_satisfies_its_own_complete_once() {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut wire = Wire::new(rx);
        let (release_a, mut receive_a) = oneshot::channel();
        let (release_b, receive_b) = oneshot::channel();
        let mut a = source();
        a["name"] = json!("personal-a");
        a["packet"]["req_id"] = json!("req-a");
        let mut pending_a = update("PENDING");
        pending_a["uid"] = json!("uid-a");
        pending_a["body"]["uid"] = json!("uid-a");
        pending_a["body"]["data"]["req_id"] = json!("req-a");
        for (row, frame, release) in [
            (a, pending_a.clone(), release_a),
            (source(), update("PENDING"), release_b),
        ] {
            tx.send(Call {
                release,
                evidence: json!({"owner":"Kind"}),
            })
            .unwrap();
            wire.tx.send(("game".into(), Some(frame.clone()))).unwrap();
            assert_eq!(
                collect(&mut wire, row, true).await["frames"],
                json!([frame])
            );
        }
        let mut cancelled = pending_a;
        cancelled["status"] = json!("CANCELLED");
        cancelled["body"]["status"] = json!("CANCELLED");
        let death = json!({"name":"death","client":"game","packet":{"action":"timeline","command":"hardcore_actor_death"}});
        let result = json!({"type":"timeline_result","ok":true});
        for frame in [&result, &cancelled] {
            wire.tx.send(("game".into(), Some(frame.clone()))).unwrap();
        }
        let actual = collect(&mut wire, death, false).await;
        assert_eq!(actual["frames"], json!([result, cancelled]));
        assert_eq!(
            receive_a.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        let late = json!({"name":"late","client":"game","packet":{"control":"complete","source":"personal-a"}});
        let later = collect(&mut wire, late.clone(), false).await;
        assert_eq!(later["frames"], json!([]));
        assert_eq!(later["other_frames"], json!({}));
        assert_eq!(later["calls"], json!([]));
        assert!(wire.check().unwrap_err().contains("personal-b"));

        let frames = wire.tx.clone();
        let provider = tokio::spawn(async move {
            receive_b.await.unwrap();
            frames
                .send(("game".into(), Some(update("SUCCESS"))))
                .unwrap();
        });
        let sibling = collect(&mut wire, complete(), false).await;
        provider.await.unwrap();
        assert_eq!(sibling["frames"], json!([update("SUCCESS")]));
        wire.check().unwrap();
        let repeated = collect(&mut wire, late, false).await;
        assert_eq!(repeated["frames"], json!([]));
        assert!(wire.check().unwrap_err().contains("no pending generation"));
    }

    #[tokio::test]
    async fn early_terminal_requires_the_whole_cancellation_identity_and_no_result() {
        for case in [
            "peer",
            "uid",
            "body_uid",
            "request",
            "missing",
            "status",
            "result",
            "ABORTED",
            "SUCCESS",
            "FAILED_ON_GENERATION",
            "ABORTED-after-cancel",
        ] {
            let (_tx, rx) = mpsc::unbounded_channel();
            let mut wire = Wire::new(rx);
            let _receive = hold_b(&mut wire);
            let mut frame = update("CANCELLED");
            match case {
                "uid" => {
                    frame["uid"] = json!("uid-a");
                    frame["body"]["uid"] = json!("uid-a");
                }
                "body_uid" => frame["body"]["uid"] = json!("uid-a"),
                "request" => frame["body"]["data"]["req_id"] = json!("req-a"),
                "missing" => frame["body"]["data"]["req_id"] = Value::Null,
                "status" => frame["body"]["status"] = json!("ABORTED"),
                "result" => frame["body"]["result"] = json!({"response":"not cancelled"}),
                "peer" => {}
                "ABORTED-after-cancel" => {
                    wire.observe("game", &frame);
                    frame = update("ABORTED");
                }
                status => frame = update(status),
            }
            wire.observe(if case == "peer" { "other" } else { "game" }, &frame);
            let actual = collect(&mut wire, complete(), false).await;
            assert_eq!(actual["frames"], json!([]));
            let failure = wire.check().unwrap_err();
            assert!(
                failure.contains("personal-b") && !failure.contains("no pending generation"),
                "{case}: {failure}"
            );
            if case.starts_with("ABORTED") {
                assert!(failure.contains("ABORTED"));
            }
        }
    }

    #[tokio::test]
    async fn released_task_also_requires_both_ids_and_cannot_be_aborted() {
        for case in ["CANCELLED", "ABORTED", "wrong-request", "wrong-uid"] {
            let (_tx, rx) = mpsc::unbounded_channel();
            let mut wire = Wire::new(rx);
            let receive = hold_b(&mut wire);
            let mut frame = update("CANCELLED");
            match case {
                "wrong-request" => frame["body"]["data"]["req_id"] = json!("req-a"),
                "wrong-uid" => {
                    frame["uid"] = json!("uid-a");
                    frame["body"]["uid"] = json!("uid-a");
                }
                status => frame = update(status),
            }
            wire.tx.send(("game".into(), Some(frame.clone()))).unwrap();
            let actual = collect(&mut wire, complete(), false).await;
            receive.await.unwrap();
            assert_eq!(actual["frames"], json!([frame]));
            match case {
                "CANCELLED" => wire.check().unwrap(),
                "ABORTED" => assert!(wire.check().unwrap_err().contains("ABORTED")),
                _ => assert!(wire.check().unwrap_err().contains("inconsistent")),
            }
        }
    }
}

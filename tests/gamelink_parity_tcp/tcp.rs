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

type Incoming = (String, Option<Value>);
pub struct Wire {
    clients: BTreeMap<String, Client>,
    tx: mpsc::UnboundedSender<Incoming>,
    rx: mpsc::UnboundedReceiver<Incoming>,
    calls: mpsc::UnboundedReceiver<Call>,
    pending: BTreeMap<String, (oneshot::Sender<()>, Value)>,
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

    pub async fn step(&mut self, link: &GameLinkHandle, mut row: Value, delayed: bool) -> Value {
        let name = row["name"].as_str().unwrap().to_owned();
        let label = row["client"].as_str().unwrap().to_owned();
        let packet = &row["packet"];
        let disconnect = packet["control"] == "disconnect";
        let mut expected_uid = None;
        match packet["control"].as_str() {
            Some("disconnect") => {
                let mut changed = link.observe_connections();
                let count = link.connected_sessions();
                drop(self.clients.remove(&label).expect("unknown peer"));
                if self.owner == label {
                    while link.connected_sessions() >= count {
                        changed.changed().await.unwrap();
                    }
                    self.owner.clear();
                }
            }
            Some("complete") => {
                let source = packet["source"].as_str().unwrap();
                let (release, uid) = self.pending.remove(source).expect("no delayed generation");
                expected_uid = Some(uid);
                if release.send(()).is_err() {
                    eprintln!("{source} already cancelled");
                }
            }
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
        let mut frames = Vec::<Value>::new();
        let mut others = BTreeMap::<String, Vec<Value>>::new();
        let mut calls = Vec::new();
        let mut done = disconnect;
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
                    if delayed {
                        assert!(waiting.replace(call.release).is_none());
                    } else {
                        call.release.send(()).unwrap();
                    }
                }
                Ok((peer, frame)) => {
                    let frame =
                        frame.unwrap_or_else(|| panic!("{peer}: unexpected EOF or invalid JSON"));
                    if frame["owns_player_input"] == true {
                        self.owner = peer.clone();
                    }
                    if peer != label {
                        others.entry(peer).or_default().push(frame);
                        continue;
                    }
                    match frame["type"].as_str() {
                        Some("error" | "timeline_result") => done = true,
                        Some("hello_ack") => done = frame["owns_player_input"] != true,
                        Some("loaded_settings") => done = packet["action"] == "hello",
                        Some("task_update") => {
                            if finishes_step(packet, expected_uid.as_ref(), &frame) {
                                done = true;
                            }
                        }
                        _ => {}
                    }
                    frames.push(frame);
                }
            }
            if waiting.is_some()
                && let Some(update) = frames.iter().find(|f| {
                    f["type"] == "task_update" && f["body"]["data"]["req_id"] == packet["req_id"]
                })
            {
                self.pending.insert(
                    name.clone(),
                    (waiting.take().unwrap(), update["uid"].clone()),
                );
                done = true;
            }
        }
        for call in &mut calls {
            let update = frames
                .iter()
                .find(|f| {
                    f["type"] == "task_update" && f["body"]["data"]["req_id"] == packet["req_id"]
                })
                .expect("no correlated task frame");
            call["request"] = update["body"]["data"]["req_id"].clone();
        }
        row["owner"] = json!(self.owner);
        row["frames"] = Value::Array(frames);
        row["other_frames"] = json!(others);
        row["calls"] = Value::Array(calls);
        row
    }
}

fn finishes_step(packet: &Value, released_uid: Option<&Value>, frame: &Value) -> bool {
    // Polls return a snapshot of the original request, including its original req_id.
    if packet["action"] == "get_task_status" {
        return !packet["task_uid"].is_null() && frame["uid"] == packet["task_uid"];
    }
    let relevant = match released_uid {
        Some(uid) => frame["uid"] == *uid,
        None => frame["body"]["data"]["req_id"] == packet["req_id"],
    };
    relevant && frame["status"] != "PENDING"
}

#[test]
fn poll_matches_original_task_even_when_still_pending() {
    let packet = json!({"action":"get_task_status","task_uid":"original","req_id":"poll"});
    let mut frame =
        json!({"uid":"original","status":"PENDING","body":{"data":{"req_id":"create"}}});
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

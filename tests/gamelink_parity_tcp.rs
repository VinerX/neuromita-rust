//! Independent file import for tools/gamelink_parity.py compare.
//! Set NM_PARITY_PLAN to the capture's plan.json. Never reads python.json.
#![cfg(feature = "sqlite-system")]

#[path = "gamelink_parity_tcp/history.rs"]
mod history;
#[path = "gamelink_parity_tcp/provider.rs"]
mod provider;
#[path = "gamelink_parity_tcp/tcp.rs"]
mod tcp;

use neuromita::app::ApplicationLifecycle;
use ring::digest::{self, SHA256};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::Command,
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("temporary database cleanup: {e}");
        }
    }
}

fn git(args: &[&str]) -> Vec<u8> {
    let out = Command::new("git").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

// Match gamelink_parity.revision, allowing a test-only descendant of the capture.
fn revision(base: &Value) -> Value {
    let head = String::from_utf8(git(&["rev-parse", "HEAD"])).unwrap();
    let mut sha = digest::Context::new(&SHA256);
    sha.update(&git(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--binary",
        "HEAD",
        "--",
        "src",
    ]));
    let files = git(&["ls-files", "-oz", "--exclude-standard", "--", "src"]);
    let mut names: Vec<_> = files.split_inclusive(|&b| b == 0).collect();
    names.sort();
    for name in names {
        sha.update(name);
        let path = std::str::from_utf8(name.strip_suffix(&[0]).unwrap()).unwrap();
        sha.update(digest::digest(&SHA256, &fs::read(path).unwrap()).as_ref());
    }
    let hash: String = sha
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let pinned = base["head"].as_str().unwrap();
    assert!(pinned.len() == 40 && pinned.bytes().all(|b| b.is_ascii_hexdigit()));
    let equivalent = hash == base["worktree_src"]
        && Command::new("git")
            .args(["merge-base", "--is-ancestor", pinned, "HEAD"])
            .status()
            .unwrap()
            .success()
        && git(&[
            "diff",
            "--name-only",
            pinned,
            "HEAD",
            "--",
            "src",
            "Cargo.toml",
            "Cargo.lock",
            "build.rs",
        ])
        .is_empty();
    json!({"head":if equivalent {pinned}else{head.trim()},"worktree_src":hash})
}

fn resolve(value: &mut Value, vars: &BTreeMap<String, Value>) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            for item in map.values_mut() {
                resolve(item, vars)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                resolve(item, vars)?;
            }
        }
        Value::String(s) if s.starts_with('$') => {
            *value = vars
                .get(&s[1..])
                .ok_or_else(|| format!("missing binding {s}"))?
                .clone();
        }
        _ => {}
    }
    Ok(())
}

// Wire correlates each dispatch with the task on this peer. VirtualPrompt has
// no identity, so require a consistent, acknowledged task before naming it.
fn virtual_owner(row: &Value, request: &Value) -> Result<Value, &'static str> {
    let packet = &row["packet"];
    if request.as_str().is_none_or(str::is_empty) || request != &packet["req_id"] {
        return Err("unbound virtual request");
    }
    let updates = row["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|frame| frame["type"] == "task_update");
    let pending = updates
        .clone()
        .find(|frame| &frame["body"]["data"]["req_id"] == request)
        .ok_or("missing virtual task update")?;
    let owner = &pending["body"]["data"]["character"];
    let uid = &pending["uid"];
    if pending["status"] != "PENDING"
        || uid.as_str().is_none_or(str::is_empty)
        || owner.as_str().is_none_or(str::is_empty)
        || owner != &packet["character"]
    {
        return Err("invalid virtual task identity");
    }
    for frame in updates {
        let body = &frame["body"];
        let same_request = &body["data"]["req_id"] == request;
        if !same_request && &frame["uid"] != uid && &body["uid"] != uid {
            continue;
        }
        if !same_request
            || &frame["uid"] != uid
            || &body["uid"] != uid
            || frame["status"] != body["status"]
            || &body["data"]["character"] != owner
            || body["data"]["event_type"] != packet["type"]
        {
            return Err("inconsistent virtual task update");
        }
    }
    Ok(owner.clone())
}

async fn capture(
    plan: &Value,
    app: &ApplicationLifecycle,
    mut wire: tcp::Wire,
    mut history: history::History,
    mut journal: File,
    checkout: &Value,
) -> Result<Value, String> {
    let branch = || app.timeline_selection().branch_id.0;
    let sandbox = branch().simple().to_string();
    let mut vars = BTreeMap::from([("sandbox".into(), json!(sandbox))]);
    let mut rows = vec![];
    writeln!(
        journal,
        "{}",
        json!({"sandbox":sandbox,"manifest":plan,"engine":"rust","checkout":checkout})
    )
    .unwrap();
    for step in plan["steps"].as_array().unwrap() {
        let name = step["name"].as_str().unwrap();
        let mut input = step.clone();
        if let Err(error) = resolve(&mut input["packet"], &vars) {
            let previous = wire
                .check()
                .err()
                .map(|e| format!("; {e}"))
                .unwrap_or_default();
            return Err(format!("{name}: {error}{previous}"));
        }
        let delayed = plan["delayed"].as_array().unwrap().contains(&step["name"]);
        let mut row = timeout(
            Duration::from_secs(15),
            wire.step(app.game_link().unwrap(), input, delayed),
        )
        .await
        .map_err(|_| format!("{name}: no protocol boundary before deadline"))?;

        for i in 0..row["calls"].as_array().unwrap().len() {
            let call = &row["calls"][i];
            if call["owner_source"] == provider::VIRTUAL_OWNER_SOURCE {
                let owner = virtual_owner(&row, &call["request"]).map_err(|error| {
                    writeln!(journal, "{row}").unwrap();
                    format!("{name}: {error}")
                })?;
                row["calls"][i]["owner"] = owner;
            }
        }
        history.capture(branch(), &mut row);
        writeln!(journal, "{row}").unwrap();
        eprintln!(
            "{name}: owner={} frames={} calls={} history={}",
            row["owner"],
            row["frames"].as_array().unwrap().len(),
            row["calls"].as_array().unwrap().len(),
            row["history"].as_array().unwrap().len()
        );
        if let Some(bindings) = plan["bindings"][name].as_object() {
            for (key, path) in bindings {
                let found = path
                    .as_str()
                    .unwrap()
                    .split('.')
                    .fold(&row["frames"][0], |v, k| &v[k]);
                if found.is_null() {
                    eprintln!(
                        "{name}: missing ${key} from {} in {}",
                        path, row["frames"][0]
                    );
                } else {
                    vars.insert(key.clone(), found.clone());
                }
            }
        }
        rows.push(row);
    }
    wire.check()?;
    Ok(json!({"engine":"rust","manifest":plan,"sandbox":sandbox,"rows":rows}))
}

async fn run_plan(plan: &Value, journal: File, checkout: &Value) -> Result<Value, String> {
    let id = Uuid::new_v4();
    let root = env::temp_dir().join(format!("nm-gamelink-{id}"));
    fs::create_dir(&root).unwrap();
    let temp = Temp(root);
    let db = temp.0.join("timeline.sqlite");
    let (send, calls) = mpsc::unbounded_channel();
    let app = timeout(
        Duration::from_secs(30),
        ApplicationLifecycle::start(provider::config(plan, &db, send)),
    )
    .await
    .unwrap()
    .unwrap();
    let result = capture(
        plan,
        &app,
        tcp::Wire::new(calls),
        history::History::open(&db),
        journal,
        checkout,
    )
    .await;
    timeout(Duration::from_secs(15), app.shutdown())
        .await
        .unwrap()
        .unwrap();
    result
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "explicit offline GameLink parity capture"]
async fn gamelink_parity_tcp() {
    let path = PathBuf::from(env::var_os("NM_PARITY_PLAN").expect("set NM_PARITY_PLAN"));
    let dir = path.parent().unwrap();
    let plan: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(plan["schema"], 1);
    let pinned = plan["revisions"]["rust"].clone();
    let actual = revision(&pinned);
    if actual != pinned {
        eprintln!("source mismatch, diagnostic run only: {actual}");
    }

    let id = Uuid::new_v4();
    let log = dir.join(format!("rust-{id}.jsonl"));
    let journal = File::create_new(&log).unwrap();
    eprintln!("Raw evidence: {}", log.display());
    let result = run_plan(&plan, journal, &actual).await;
    let trace = result.unwrap_or_else(|e| panic!("{e}. Partial evidence: {}", log.display()));
    assert_eq!(revision(&pinned), actual, "sources changed during capture");
    assert_eq!(actual, pinned, "source mismatch: use matching capture");
    let output = dir.join("rust.json");
    let bytes = serde_json::to_vec_pretty(&trace).unwrap();
    File::create_new(&output)
        .unwrap()
        .write_all(&bytes)
        .unwrap();
    eprintln!("Compare {}", output.display());
}

#[tokio::test(flavor = "current_thread")]
async fn virtual_capture_records_prompt_transforms_and_spoken_reply_over_tcp() {
    use neuromita::generation::{MessageTransformKind, RESPONSE_PROTOCOL_VERSION};

    let card = json!({
        "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","sender":"Player",
        "character":"Cartridge_echo","participants":["Kind","Player"],"data":{"message":"Ask me"},
        "context":{"runtime_events":["not for a cartridge"],"cartridge":{
            "version":1,"id":"echo","session":"inserted","ai_enabled":true,"group_dialogue":true,
            "catalog":{"version":1,"cartridges":[
                {"id":"echo","title":"Echo","record":"Record","prompt":"Speak softly."}
            ]}
        }}
    });
    let mut follow_up = card.clone();
    follow_up["req_id"] = json!(Uuid::new_v4());
    follow_up["data"]["message"] = json!("Again");
    let plan = json!({
        "steps":[
            {"name":"hello","client":"game","packet":{"action":"hello","client_role":"game"}},
            {"name":"card","client":"game","packet":card},
            {"name":"replay","client":"game","packet":card},
            {"name":"next","client":"game","packet":follow_up}
        ],
        "transforms":[{"id":MessageTransformKind::NormalizeSystemMessages.id()}],
        "stub":{"response":"Quiet reply"},"delayed":[],"bindings":{}
    });
    let root = env::temp_dir().join(format!("nm-parity-{}", Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let temp = Temp(root);
    let log = File::create_new(temp.0.join("journal.jsonl")).unwrap();
    let trace = run_plan(&plan, log, &Value::Null).await.unwrap();
    let row = &trace["rows"][1];
    let replay = &trace["rows"][2];
    assert_eq!(row["calls"].as_array().unwrap().len(), 1);
    let call = &row["calls"][0];
    assert_eq!(call["owner_source"], "task_update.data.character");
    assert_eq!(call["owner"], card["character"]);
    assert_eq!(call["request"], card["req_id"]);
    let before = &call["before"];
    assert_eq!(before.as_array().unwrap().len(), 3);
    assert_eq!(before[0]["role"], "system");
    let instruction = before[0]["content"].as_str().unwrap();
    assert!(
        instruction.starts_with("Speak softly.\n") && instruction.contains("text segments only")
    );
    assert_eq!(
        before[1],
        json!({"role":"system","content":"Present speakers: Kind, Player"})
    );
    assert_eq!(before[2], json!({"role":"user","content":"Ask me"}));
    assert_eq!(
        call["messages"],
        json!([
            {"role":"system","content":format!("{instruction}\n\nPresent speakers: Kind, Player")},
            before[2]
        ])
    );
    let frames = row["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["status"], "PENDING");
    assert_eq!(frames[1]["status"], "SUCCESS");
    assert_eq!(
        frames[1]["body"]["result"],
        json!({
            "response":"Quiet reply","segments":[{"text":"Quiet reply"}],
            "response_protocol_version":RESPONSE_PROTOCOL_VERSION
        })
    );
    assert_eq!(replay["calls"], json!([]));
    assert_eq!(replay["frames"], json!([frames[1]]));
    assert_eq!(row["history"], json!([]));
    assert_eq!(replay["history"], json!([]));
    let next = &trace["rows"][3];
    assert_eq!(next["calls"].as_array().unwrap().len(), 1);
    assert_eq!(
        next["calls"][0]["before"],
        json!([
            before[0], before[1], before[2],
            {"role":"assistant","content":"Quiet reply"},
            {"role":"user","content":"Again"}
        ])
    );
    assert_eq!(next["frames"][1]["status"], "SUCCESS");
    assert_eq!(next["history"], json!([]));

    for path in [
        "/frames/0/body/data/character",
        "/frames/0/body/data/req_id",
        "/frames/1/uid",
        "/frames/1/body/data/req_id",
    ] {
        let mut bad = row.clone();
        *bad.pointer_mut(path).unwrap() = json!("foreign");
        assert!(virtual_owner(&bad, &call["request"]).is_err(), "{path}");
    }
}

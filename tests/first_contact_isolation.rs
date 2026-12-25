#![cfg(feature = "sqlite-system")]

use std::{fs, num::NonZeroUsize, path::PathBuf, sync::Arc, time::Duration};

use neuromita::{
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    game_link::GameLinkConfig,
    generation::{
        GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
        gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
    },
    prompts::PromptCatalog,
    settings::{HistoryGenerationMode, HistoryGenerationSettings, HistoryQueryTail, SettingsApi},
    timeline::TimelineConfig,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(15);
const WORLD: &str = "BeaconKestrel";
const QUERY: &str = "quartz";
const CONTINUE: &str = "А дальше?";

#[derive(Clone, Copy)]
struct Contact {
    name: &'static str,
    greeting: &'static str,
    fact: &'static str,
}

const ROOT: Contact = Contact {
    name: "Nera41",
    greeting: "Orchid81",
    fact: "Cobalt51",
};
const FORK: Contact = Contact {
    name: "Tavi42",
    greeting: "Poppy82",
    fact: "Indigo52",
};
const FIRST: Contact = Contact {
    name: "Mero43",
    greeting: "Iris83",
    fact: "Copper53",
};
const SECOND: Contact = Contact {
    name: "Yuli44",
    greeting: "Lily84",
    fact: "Topaz54",
};

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("nm-first-contact-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        let profile = Self(path);
        let set = profile.0.join("Prompts/Kind/Default");
        fs::create_dir_all(set.join("Main")).unwrap();
        fs::write(set.join("main_template.txt"), "[<Main/init.script>]\n").unwrap();
        fs::write(
            set.join("Main/init.script"),
            format!("SEED_MEMORY High | The public lighthouse is called {WORLD}\nRETURN \"You are Kind.\"\n"),
        )
        .unwrap();
        profile
    }

    async fn open(&self) -> Game {
        let provider = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let template = GeminiTemplate::new(
            &format!("http://{}/v1beta/", provider.local_addr().unwrap()),
            "test-model",
            "fixture",
            GenerationSettings::new(0.0, 512, WAIT).unwrap(),
        )
        .unwrap();
        let size = NonZeroUsize::new(16).unwrap();
        let bind = "127.0.0.1:0".parse().unwrap();
        let mut config = ApplicationConfig::minimal(
            GenerationPreset::new(ProviderTemplate::Gemini(template)),
            ResponseGenerator::new([
                Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
            ])
            .unwrap(),
            RuntimeLimits {
                request_queue: size,
                discovery_buffer: size,
                character_commands: size,
                presenter_updates: size,
                retained_finished: size,
            },
            bind,
        )
        .with_prompt_catalog(PromptCatalog::new(self.0.join("Prompts")));
        config.game_link = Some(GameLinkConfig::new(bind));
        config.timeline = TimelineConfig::Persistent {
            database: self.0.join("timeline.sqlite"),
        };
        let app = ApplicationLifecycle::start(config).await.unwrap();
        search(true);
        let socket = TcpStream::connect(app.game_link().unwrap().address())
            .await
            .unwrap();
        let mut game = Game {
            app,
            provider,
            link: BufReader::new(socket),
        };
        let hello = game
            .exchange(json!({"action":"hello","client_role":"game"}), "hello_ack")
            .await;
        assert_eq!(hello["owns_player_input"], true);
        game
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn search(enabled: bool) {
    SettingsApi::edit::<HistoryGenerationSettings>(|s| {
        s.mode = HistoryGenerationMode::Keyword;
        s.active_messages = 1;
        s.search_history = enabled;
        s.search_memory = enabled;
        s.query_tail = Some(HistoryQueryTail {
            messages: 0,
            ..Default::default()
        });
        s.max_results = 8;
        s.continuity.enabled = true;
        s.continuity.max_records = 8;
    })
    .unwrap();
}

fn section<'a>(model: &'a str, name: &str) -> &'a str {
    model
        .split_once(&format!("[{name}]"))
        .and_then(|(_, tail)| tail.split_once(&format!("[/{name}]")))
        .unwrap_or_else(|| panic!("missing {name} in {model}"))
        .0
}

struct Game {
    app: ApplicationLifecycle,
    provider: TcpListener,
    link: BufReader<TcpStream>,
}

fn snapshot(digit: &str) -> Value {
    json!({"snapshot_id":Uuid::new_v4(),"version":1,"sha256":digit.repeat(64),"scene":"KindHouse"})
}

impl Game {
    async fn close(self) {
        drop(self.link);
        self.app.shutdown().await.unwrap();
    }

    async fn receive(&mut self, kind: &str) -> Value {
        timeout(WAIT, async {
            loop {
                let mut line = String::new();
                assert_ne!(self.link.read_line(&mut line).await.unwrap(), 0);
                let frame: Value = serde_json::from_str(&line).unwrap();
                if frame["type"] != "loaded_settings" {
                    assert_eq!(frame["type"], kind, "{frame}");
                    return frame;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("missing GameLink {kind}"))
    }

    async fn exchange(&mut self, frame: Value, kind: &str) -> Value {
        self.link
            .get_mut()
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
        self.receive(kind).await
    }

    async fn timeline(&mut self, command: &str, mut data: Value) -> Value {
        let id = Uuid::new_v4();
        data["action"] = json!("timeline");
        data["command"] = json!(command);
        data["protocol_version"] = json!(1);
        data["req_id"] = json!(id);
        let frame = self.exchange(data, "timeline_result").await;
        assert_eq!(frame["req_id"], json!(id));
        assert_eq!(frame["ok"], true, "{command}: {frame}");
        frame["body"].clone()
    }

    async fn transition(&mut self, mut data: Value) -> Value {
        let id = Uuid::new_v4();
        data["operation_id"] = json!(id);
        let prepared = self.timeline("prepare", data).await;
        for (command, state) in [("commit", "committed"), ("ack", "complete")] {
            let frame = self.timeline(command, json!({"operation_id":id})).await;
            assert_eq!(frame["state"], state);
            assert_eq!(frame["target_branch_id"], prepared["target_branch_id"]);
        }
        prepared
    }

    async fn bind(&mut self, run: &Value, id: Uuid) -> Value {
        let actor = json!({
            "session_id":run["target_session_id"], "expected_branch_id":run["target_branch_id"],
            "actor_id":id, "template_id":"Kind"
        });
        let bound = self.timeline("hardcore_actor_bind", actor.clone()).await;
        assert_eq!(bound["actor_id"], actor["actor_id"]);
        assert_eq!(bound["epoch"], 0);
        actor
    }

    // Read the actual POST from the Rust codec before returning any private markers.
    async fn respond(&self, answer: Value) -> Value {
        let (socket, _) = self.provider.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("POST ") && line.contains(":generateContent"));
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (header, value) = line.split_once(':').unwrap();
            if header.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let mut payload = vec![0; length.expect("Gemini request length")];
        reader.read_exact(&mut payload).await.unwrap();
        let body = serde_json::from_slice(&payload).unwrap();
        let response = json!({"candidates":[{
            "content":{"role":"model","parts":[{"text":answer.to_string()}]}, "finishReason":"STOP"
        }]})
        .to_string();
        let http = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        );
        reader.get_mut().write_all(http.as_bytes()).await.unwrap();
        body
    }

    async fn turn(
        &mut self,
        actor: Option<&Value>,
        question: &str,
        answer: Value,
        expected: &[&str],
    ) -> String {
        let mut task = json!({
            "action":"create_task","req_id":Uuid::new_v4(),"type":"answer","sender":"Player",
            "character":"Kind","participants":["Kind"],"data":{"message":question},"context":{}
        });
        if let Some(binding) = actor {
            let id = &binding["actor_id"];
            task["participants"] = json!([]);
            task["context"] = json!({
                "exact_gameplay_context":"synthetic room",
                "hardcore_actor_memory":{
                    "session_id":binding["session_id"],"branch_id":binding["expected_branch_id"],
                    "actor_instance_id":id,"character_id":"Kind","epoch":0
                },
                "dialogue":{"speaker_actor_id":"Player","responder_actor_id":id,
                    "participants":[{"actor_id":id,"character_id":"Kind"}]}
            });
        }
        let pending = self.exchange(task.clone(), "task_update").await;
        assert_eq!(pending["status"], "PENDING", "{pending}");
        assert_eq!(pending["body"]["data"]["req_id"], task["req_id"]);
        assert_eq!(
            pending["body"]["data"]["hardcore_actor_memory"],
            task["context"]["hardcore_actor_memory"]
        );
        let body = timeout(WAIT, self.respond(answer))
            .await
            .expect("missing Gemini POST");
        loop {
            let done = self.receive("task_update").await;
            assert_eq!(done["uid"], pending["uid"]);
            if done["status"] != "PENDING" {
                assert_eq!(done["status"], "SUCCESS", "{done}");
                break;
            }
        }

        let contents = body["contents"].as_array().expect("Gemini contents");
        let last = contents.last().unwrap();
        assert_eq!(last["role"], "user");
        assert!(last["parts"].to_string().contains(question), "{last}");
        let model = contents
            .iter()
            .filter(|m| m["role"] == "model")
            .flat_map(|m| m["parts"].as_array().unwrap())
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            model.contains(WORLD),
            "missing common seed for {question}: {model}"
        );
        let wire = body.to_string();
        for contact in [ROOT, FORK, FIRST, SECOND] {
            for marker in [contact.name, contact.greeting, contact.fact] {
                assert_eq!(
                    wire.contains(marker),
                    expected.contains(&marker),
                    "marker {marker}, turn {question}, actor {actor:?}, expected {expected:?}"
                );
            }
        }
        model
    }

    async fn stranger(&mut self, actor: Option<&Value>, question: &str) {
        self.turn(actor, question, json!({"segments":[{"text":"Hello"}]}), &[])
            .await;
    }

    async fn introduce(&mut self, actor: Option<&Value>, who: Contact) {
        let message = format!("I am {} and I collect quartz.", who.name);
        let answer = json!({
            "segments":[{"text":format!("Welcome to the quartz club, badge {}", who.greeting)}],
            "memory_add":[format!("normal|The player's quartz locker code is {}", who.fact)]
        });
        self.turn(actor, &message, answer, &[who.name]).await;
    }

    async fn recall(&mut self, actor: Option<&Value>, who: Contact, question: &str) {
        let model = self
            .turn(
                actor,
                question,
                json!({"segments":[{"text":"OK"}]}),
                &[who.name, who.greeting, who.fact],
            )
            .await;
        let archive = section(&model, "RETRIEVED TIMELINE EVIDENCE");
        assert!(
            archive.contains(who.name) && archive.contains(who.greeting),
            "{archive}"
        );
        let facts = section(&model, "LONG-TERM MEMORY");
        assert!(
            facts.contains(who.fact) && !archive.contains(who.fact),
            "{model}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_contact_isolated_across_forks_and_same_template_actors_after_reopen() {
    let profile = Profile::new();
    let mut game = profile.open().await;
    let sandbox = game.timeline("hardcore_readiness", json!({})).await;
    let root = &sandbox["active_branch_id"];
    let before = game
        .transition(json!({
            "kind":"checkpoint","expected_branch_id":root,"snapshot":snapshot("a")
        }))
        .await;

    game.stranger(None, "Have we met?").await;
    game.introduce(None, ROOT).await;
    game.recall(None, ROOT, QUERY).await;

    let child = game.transition(json!({
        "kind":"fork","expected_branch_id":root,"checkpoint_id":before["target"]["checkpoint_id"],
        "snapshot":snapshot("b")
    })).await;
    assert_ne!(child["target_branch_id"], *root);
    assert_eq!(
        child["target"]["checkpoint_id"],
        before["target"]["checkpoint_id"]
    );
    game.stranger(None, QUERY).await;
    game.introduce(None, FORK).await;
    game.recall(None, FORK, QUERY).await;
    game.close().await;

    let mut game = profile.open().await;
    let back = game
        .transition(json!({
            "kind":"select_branch","expected_branch_id":child["target_branch_id"],
            "target_branch_id":root,"expected_target_session_id":sandbox["active_session_id"],
            "snapshot":snapshot("c")
        }))
        .await;
    assert_eq!(back["target_branch_id"], *root);
    game.recall(None, ROOT, QUERY).await;

    // Hardcore cannot fork. Keep the populated sandbox in the same profile.
    let run = game
        .transition(json!({
            "kind":"hardcore_new","expected_branch_id":root,
            "snapshot":snapshot("d"),"initial_world":snapshot("e")
        }))
        .await;
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    let first = game.bind(&run, a).await;
    let second = game.bind(&run, b).await;
    game.stranger(Some(&first), QUERY).await;
    game.introduce(Some(&first), FIRST).await;
    game.recall(Some(&first), FIRST, QUERY).await;
    game.stranger(Some(&second), CONTINUE).await;
    game.recall(Some(&first), FIRST, CONTINUE).await;
    game.stranger(Some(&second), QUERY).await;
    game.introduce(Some(&second), SECOND).await;
    game.recall(Some(&second), SECOND, QUERY).await;

    // Search switches exclude the archive but the owner's active facts still ship.
    search(false);
    for (actor, who) in [(&first, FIRST), (&second, SECOND)] {
        let model = game
            .turn(
                Some(actor),
                QUERY,
                json!({"segments":[{"text":"OK"}]}),
                &[who.fact],
            )
            .await;
        assert!(section(&model, "ACTIVE MEMORY").contains(who.fact));
        assert!(!model.contains("[LONG-TERM MEMORY]"));
        assert!(!model.contains("[RETRIEVED TIMELINE EVIDENCE]"));
    }
    game.close().await;

    let mut game = profile.open().await;
    for (id, who) in [(b, SECOND), (a, FIRST)] {
        let actor = game.bind(&run, id).await;
        game.recall(Some(&actor), who, QUERY).await;
    }
    game.close().await;
}

//! Text-only Unity cartridge jobs. The delivery hub owns req_id, UID, replay
//! routing and revocation. Never start a second job on a replay hit.
//! Keep one Runtime per active timeline scope across socket reconnects.
//! Drop/reset it on state replacement. Unity checks the physical insertion
//! token at presentation because eject is not a GameLink message.

use super::cartridge::CartridgeSession;
use crate::generation::{
    PresetDefinition, SecretKey,
    gemini::{GeminiTemplate, GenerationSettings},
    openai::{JsonOutput, OpenAiProtocol, OpenAiTemplate},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, OwnedMutexGuard};

const CONTRACT: &str = "You are a virtual cartridge personality. Reply briefly in the player's language. You have no body, no game-control permissions, and cannot learn or activate abilities. Return a structured response with text segments only; omit intents, commands and game effects.";
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
// TaskManager prunes day-old tasks hourly. Stop serving the body at the
// age boundary, retaining its request identity until GameRequests expires.
const TASK_AGE: Duration = Duration::from_secs(86400);
const REPLAY_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// A single replay namespace is shared with ordinary Unity requests.
/// The hub retains one such receipt alongside the UID and latest frame.
pub struct Receipt {
    fingerprint: ring::digest::Digest,
    stamp: Option<Stamp>,
}

impl Receipt {
    pub fn capture(wire: &mut Value) -> Result<Self, String> {
        let fields = wire.as_object_mut().ok_or("invalid Unity request")?;
        fields.remove("session_id");
        fields.remove("client_role");
        wire.sort_all_objects();
        let fingerprint = ring::digest::digest(
            &ring::digest::SHA256,
            &serde_json::to_vec(wire).map_err(|e| e.to_string())?,
        );
        Ok(Self {
            fingerprint,
            stamp: None,
        })
    }

    pub fn bind(&mut self, stamp: Stamp) {
        self.stamp = Some(stamp);
    }

    pub fn check_retry(&self, incoming: &Self) -> Result<(), String> {
        if self.fingerprint.as_ref() != incoming.fingerprint.as_ref() {
            return Err("Game request ID reused with different content".into());
        }
        if !self.current() {
            return Err("Game request is no longer available".into());
        }
        Ok(())
    }

    pub fn current(&self) -> bool {
        self.stamp.as_ref().is_none_or(Stamp::current)
    }

    pub fn expired(
        &self,
        now: Instant,
        completed: Option<Instant>,
        disconnected: bool,
        ttl: Duration,
    ) -> bool {
        match &self.stamp {
            Some(stamp) => stamp.expired(now, completed.is_some()),
            None => {
                disconnected && completed.is_some_and(|at| now.saturating_duration_since(at) >= ttl)
            }
        }
    }
}

pub struct Turn {
    pub character: String,
    pub request: String,
    pub event: String,
    token: String,
    instruction: String,
    sender: String,
    user: String,
    speakers: Vec<String>,
    history_limit: usize,
    budget: usize,
}

fn prefix(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

impl Turn {
    /// Called after checking the socket role and before Command::deserialize.
    pub fn decode(wire: &Value) -> Result<Option<Self>, String> {
        let name = wire["character"].as_str().unwrap_or_default();
        if wire["action"] != "create_task" || !CartridgeSession::recognizes(name) {
            return Ok(None);
        }
        let context = &wire["context"];
        let session =
            CartridgeSession::validate(name, &context["cartridge"]).map_err(|e| e.to_string())?;
        if !context["hardcore_actor_memory"].is_null() {
            return Err("Cartridge cannot assume an actor scope".into());
        }
        let request = match &wire["req_id"] {
            Value::String(s) if !s.trim().is_empty() => s.clone(),
            Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
            _ => return Err("Invalid game request ID".into()),
        };
        let data = &wire["data"];
        let event = wire["type"].as_str().unwrap_or_default();
        let message = data["message"].as_str().filter(|s| !s.trim().is_empty());
        let user = match event {
            "answer" => message.ok_or("Missing cartridge message")?,
            "continue" => message
                .or_else(|| data["instruction"].as_str())
                .unwrap_or("Continue your current thought naturally.")
                .trim(),
            _ => return Err("Unsupported cartridge task".into()),
        };
        let sender = [&wire["sender"], &data["sender"]]
            .into_iter()
            .filter_map(Value::as_str)
            .find(|s| !s.trim().is_empty())
            .unwrap_or("Player");
        let participants = wire
            .get("participants")
            .filter(|p| !p.is_null())
            .unwrap_or(&data["participants"]);
        let speakers = if session.group_dialogue {
            let names: Vec<_> = match participants {
                Value::String(s) => s.split(',').map(str::trim).collect(),
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            names
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .take(16)
                .map(|s| prefix(s, session.context_characters / 2))
                .collect()
        } else {
            Vec::new()
        };
        Ok(Some(Self {
            character: name.into(),
            request,
            event: event.into(),
            token: session.session.into(),
            instruction: format!("{}\n{CONTRACT}", session.prompt),
            sender: sender.into(),
            user: prefix(user, 2000),
            speakers,
            history_limit: session.history_messages,
            budget: session.context_characters,
        }))
    }

    fn prompt(&self, history: &[Line], system_input: &str) -> (Vec<Value>, Vec<Line>) {
        let mut messages = vec![json!({"role":"system","content":self.instruction})];
        let mut left = self.budget.saturating_sub(self.instruction.chars().count());
        let user = prefix(&self.user, left.saturating_sub(128));
        left -= user.chars().count();
        if !self.speakers.is_empty() {
            let content = prefix(
                &format!("Present speakers: {}", self.speakers.join(", ")),
                left / 2,
            );
            left -= content.chars().count();
            messages.push(json!({"role":"system","content":content}));
        }
        if !system_input.is_empty() {
            let content = prefix(system_input, 1500.min(left / 2));
            left -= content.chars().count();
            messages.push(json!({"role":"system","content":content}));
        }
        let mut recent = Vec::new();
        for line in history.iter().rev().take(self.history_limit) {
            let Some(rest) = left.checked_sub(line.text.chars().count()) else {
                break;
            };
            left = rest;
            recent.push(line.clone());
        }
        recent.reverse();
        messages.extend(
            recent
                .iter()
                .map(|line| json!({"role":line.role,"content":line.text})),
        );
        if !user.is_empty() {
            messages.push(json!({"role":"user","content":user,"sender":self.sender}));
            recent.push(Line {
                role: "user",
                text: user,
            });
        }
        (messages, recent)
    }
}

#[derive(Clone)]
struct Line {
    role: &'static str,
    text: String,
}

type History = Mutex<Vec<Line>>;

#[derive(Default)]
pub struct Runtime {
    histories: HashMap<String, Arc<History>>,
    insertion: Option<Arc<Insertion>>,
}

struct Insertion {
    character: String,
    token: String,
}

#[derive(Clone)]
pub struct Stamp {
    insertion: Weak<Insertion>,
    created: Instant,
}

impl Stamp {
    pub fn current(&self) -> bool {
        self.current_at(Instant::now())
    }
    pub fn current_at(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.created) <= TASK_AGE
            && self.insertion.upgrade().is_some()
    }

    /// Python GameRequests measures from creation and never evicts in-flight work.
    pub fn expired(&self, now: Instant, completed: bool) -> bool {
        completed && now.saturating_duration_since(self.created) > REPLAY_AGE
    }
}

impl Runtime {
    /// The timeline owner snapshots only committed lines, never insertion
    /// tokens, catalog prompts, credentials, replay frames or pending output.
    pub fn snapshot(&self) -> Result<Value, &'static str> {
        let mut rows = json!({});
        for (character, history) in &self.histories {
            let history = history
                .try_lock()
                .map_err(|_| "Cartridge generation in progress")?;
            rows[character] = Value::Array(
                history
                    .iter()
                    .map(|line| json!({"role":line.role,"content":line.text}))
                    .collect(),
            );
        }
        Ok(rows)
    }

    pub fn restore(&mut self, snapshot: &Value) -> Result<(), &'static str> {
        const INVALID: &str = "Invalid cartridge history";
        let mut next = Self::default();
        for (character, rows) in snapshot.as_object().ok_or(INVALID)? {
            if !CartridgeSession::valid_character(character) {
                return Err(INVALID);
            }
            let mut lines = Vec::new();
            for row in rows
                .as_array()
                .filter(|a| a.len() <= CartridgeSession::MAX_HISTORY)
                .ok_or(INVALID)?
            {
                let role = match row["role"].as_str() {
                    Some("user") => "user",
                    Some("assistant") => "assistant",
                    _ => return Err(INVALID),
                };
                let text = row["content"]
                    .as_str()
                    .filter(|s| s.len() <= MAX_RESPONSE_BYTES)
                    .ok_or(INVALID)?;
                lines.push(Line {
                    role,
                    text: text.into(),
                });
            }
            next.histories
                .insert(character.clone(), Arc::new(Mutex::new(lines)));
        }
        *self = next;
        Ok(())
    }

    /// Call under the delivery registry lock only after unique request admission,
    /// preset capture and access checks. Replays must never rotate the insertion.
    pub fn start(&mut self, mut turn: Turn, model: Model) -> (Stamp, Job) {
        let schema = match &model.definition {
            PresetDefinition::OpenAi(d) => {
                d.options.output == JsonOutput::Schema
                    && d.options.parameters.as_ref().is_none_or(|p| p.structured())
            }
            PresetDefinition::Gemini(d) => {
                d.options.structured_output
                    && d.options.parameters.as_ref().is_none_or(|p| p.structured())
            }
            _ => false,
        };
        if !schema {
            turn.instruction
                .push_str("\nReply in JSON: {\"segments\":[{\"text\":\"...\",\"target\":null}]}");
        }
        if !self
            .insertion
            .as_ref()
            .is_some_and(|s| s.character == turn.character && s.token == turn.token)
        {
            self.insertion = Some(Arc::new(Insertion {
                character: turn.character.clone(),
                token: turn.token.clone(),
            }));
        }
        let stamp = Stamp {
            insertion: Arc::downgrade(self.insertion.as_ref().unwrap()),
            created: Instant::now(),
        };
        let history = self
            .histories
            .entry(turn.character.clone())
            .or_default()
            .clone();
        (
            stamp.clone(),
            Job {
                turn,
                history,
                stamp,
                model,
            },
        )
    }
}

pub struct Job {
    turn: Turn,
    history: Arc<History>,
    stamp: Stamp,
    model: Model,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Expired,
    Generation,
}

impl Job {
    /// Only trusted service input may supply the optional system instruction.
    pub async fn run(
        self,
        system_input: &str,
        current: impl Fn() -> bool,
    ) -> Result<Reply, Failure> {
        let history = self.history.lock_owned().await;
        if !self.stamp.current() || !current() {
            return Err(Failure::Expired);
        }
        let (messages, mut recent) = self.turn.prompt(&history, system_input);
        let structured = self
            .model
            .generate(messages)
            .await
            .map_err(|_| Failure::Generation)?;
        let result = spoken(&structured).ok_or(Failure::Generation)?;
        recent.push(Line {
            role: "assistant",
            text: result["response"].as_str().unwrap().into(),
        });
        recent.drain(..recent.len().saturating_sub(self.turn.history_limit));
        Ok(Reply {
            history,
            recent,
            result,
            stamp: self.stamp,
        })
    }
}

pub struct Reply {
    history: OwnedMutexGuard<Vec<Line>>,
    recent: Vec<Line>,
    result: Value,
    stamp: Stamp,
}

impl Reply {
    /// Commit under the same registry lock as final access validation and frame
    /// publication. Dropping a cancelled reply leaves the prior history intact.
    pub fn commit(mut self) -> Option<Value> {
        if !self.stamp.current() {
            return None;
        }
        *self.history = self.recent;
        Some(self.result)
    }
}

fn spoken(value: &Value) -> Option<Value> {
    let mut segments = Vec::new();
    let mut words = Vec::new();
    for row in value.get("segments")?.as_array()? {
        let obj = row.as_object()?;
        let Some(text) = obj.get("text").filter(|t| !t.is_null()) else {
            continue;
        };
        let text = text.as_str()?;
        if text.is_empty() {
            continue;
        }
        let mut segment = json!({"text":text});
        if let Some(target) = obj.get("target").filter(|t| !t.is_null()) {
            segment["target"] = json!(target.as_str()?);
        }
        words.push(text);
        segments.push(segment);
    }
    let response = words.join(" ");
    let response = response.trim();
    (!response.is_empty()).then(|| json!({"response":response,"segments":segments}))
}

/// Construct from the active catalog record and its primary key captured in
/// one snapshot. Neither the endpoint nor credentials come from Unity.
pub struct Model {
    request: reqwest::RequestBuilder,
    definition: PresetDefinition,
}

impl Model {
    /// Resolve only the global active preset. A character assignment would
    /// borrow another actor's identity. Reject concurrent key/endpoint changes.
    pub fn active(catalog: &crate::generation::PresetCatalog) -> Result<Self, &'static str> {
        let changes = catalog.observe();
        let snapshot = changes.borrow().clone();
        let id = snapshot
            .assignments
            .active
            .ok_or("No active cartridge preset")?;
        let record = snapshot
            .entries
            .get(&id)
            .ok_or("Active preset has no stored definition")?;
        let key = catalog
            .editor_key(id)
            .map_err(|_| "Cartridge credentials unavailable")?;
        if !Arc::ptr_eq(&snapshot, &changes.borrow()) {
            return Err("Cartridge preset changed");
        }
        Self::new(record.definition.clone(), key)
    }

    pub fn new(definition: PresetDefinition, key: Option<SecretKey>) -> Result<Self, &'static str> {
        const INVALID: &str = "Cartridge provider unavailable";
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| INVALID)?;
        let key = key.as_ref().map(SecretKey::expose);
        let request = match &definition {
            PresetDefinition::Unconfigured => return Err(INVALID),
            PresetDefinition::OpenAi(d) => {
                let template = OpenAiTemplate::new(d.clone(), key).map_err(|_| INVALID)?;
                let mut req = client.post(&d.endpoint).timeout(template.timeout());
                if let Some(key) = key {
                    req = req.bearer_auth(key);
                }
                req
            }
            PresetDefinition::Gemini(d) => {
                let timeout = Duration::from_millis(d.timeout_ms);
                let key = key.ok_or(INVALID)?;
                let settings = GenerationSettings::new(d.temperature, d.max_output_tokens, timeout)
                    .map_err(|_| INVALID)?;
                GeminiTemplate::new(&d.endpoint, &d.model, key, settings).map_err(|_| INVALID)?;
                client
                    .post(format!("{}models/{}:generateContent", d.endpoint, d.model))
                    .header("x-goog-api-key", key)
                    .timeout(timeout)
            }
        };
        Ok(Self {
            request,
            definition,
        })
    }

    fn encode(&self, messages: Vec<Value>) -> Result<Value, ()> {
        use crate::generation::{
            MessageTransform, PresetProtocol, gemini::SystemInstructionMode,
            parameter_schema::Dialect,
        };
        use crate::generation::{PromptMessage, PromptRole, apply_message_transforms};
        let (mut transforms, parameters, dialect) = match &self.definition {
            PresetDefinition::OpenAi(d) => (
                d.transforms.clone(),
                d.options.parameters.as_ref(),
                Dialect::from_protocol(PresetProtocol::OpenAi(d.protocol)),
            ),
            PresetDefinition::Gemini(d) => (
                d.transforms.clone(),
                d.options.parameters.as_ref(),
                Dialect::GeminiGenerateContent,
            ),
            _ => return Err(()),
        };
        if let PresetDefinition::Gemini(d) = &self.definition
            && let SystemInstructionMode::UserPrefix { tag } = &d.options.system_instruction
        {
            transforms.push(MessageTransform::SystemToUserPrefix { tag: tag.clone() });
        }
        let structured = parameters.is_none_or(|p| p.structured());
        let prompt = messages
            .iter()
            .map(|m| {
                let role = match m["role"].as_str() {
                    Some("system") => PromptRole::System,
                    Some("assistant") => PromptRole::Assistant,
                    _ => PromptRole::User,
                };
                let content = m["content"].as_str().unwrap_or_default();
                let text = match m["sender"].as_str() {
                    Some(name) if name != "Player" => format!("{name}: {content}").into(),
                    _ => content.into(),
                };
                PromptMessage { role, text }
            })
            .collect();
        let messages: Vec<_> = apply_message_transforms(prompt, &transforms)
            .into_iter()
            .map(|m| {
                let role = match m.role {
                    PromptRole::System => "system",
                    PromptRole::Assistant => "assistant",
                    PromptRole::User => "user",
                };
                json!({"role":role,"content":m.text.as_ref()})
            })
            .collect();
        let schema = json!({"type":"object","additionalProperties":false,"required":["segments"],
            "properties":{"segments":{"type":"array","items":{"type":"object","additionalProperties":false,
            "required":["text","target"],"properties":{"text":{"type":"string"},"target":{"type":["string","null"]}}}}}});
        let mut body = match &self.definition {
            PresetDefinition::OpenAi(d) => {
                let responses = d.protocol == OpenAiProtocol::Responses;
                let opt = &d.options;
                let mut body = json!({"model":d.model,"stream":false});
                body[if responses { "input" } else { "messages" }] = Value::Array(messages);
                if opt.send_temperature {
                    body["temperature"] = json!(d.temperature);
                }
                if opt.send_max_output_tokens {
                    body[if responses {
                        "max_output_tokens"
                    } else {
                        "max_tokens"
                    }] = json!(d.max_output_tokens);
                }
                if let Some(p) = opt.top_p {
                    body["top_p"] = json!(p);
                }
                if !responses {
                    if let Some(v) = opt.presence_penalty {
                        body["presence_penalty"] = json!(v);
                    }
                    if let Some(v) = opt.frequency_penalty {
                        body["frequency_penalty"] = json!(v);
                    }
                }
                if let Some(enabled) = opt.reasoning_enabled {
                    body["reasoning"] = json!({"enabled":enabled});
                }
                if let Some(route) = opt.routing.as_ref().filter(|r| r.enabled) {
                    let mut provider = serde_json::to_value(route).map_err(|_| ())?;
                    provider.as_object_mut().ok_or(())?.retain(|k, v| {
                        !matches!(k.as_str(), "enabled" | "tail_system_to_user")
                            && !v.is_null()
                            && !v.as_array().is_some_and(Vec::is_empty)
                            && !v
                                .as_object()
                                .is_some_and(|o| o.values().all(Value::is_null))
                    });
                    body["provider"] = provider;
                }
                let format = match if structured {
                    opt.output
                } else {
                    JsonOutput::Prompt
                } {
                    JsonOutput::Schema => {
                        let spec = json!({"name":"cartridge","strict":true,"schema":schema});
                        if responses {
                            let mut f = spec;
                            f["type"] = json!("json_schema");
                            Some(f)
                        } else {
                            Some(json!({"type":"json_schema","json_schema":spec}))
                        }
                    }
                    JsonOutput::Object => Some(json!({"type":"json_object"})),
                    JsonOutput::Prompt => None,
                };
                if let Some(format) = format {
                    if responses {
                        body["text"] = json!({"format":format});
                    } else {
                        body["response_format"] = format;
                    }
                }
                body
            }
            PresetDefinition::Gemini(d) => {
                let mut system = Vec::new();
                let mut contents = Vec::new();
                for m in messages {
                    let part = json!({"text":m["content"]});
                    if m["role"] == "system" {
                        system.push(part);
                    } else {
                        let role = if m["role"] == "assistant" {
                            "model"
                        } else {
                            "user"
                        };
                        contents.push(json!({"role":role,"parts":[part]}));
                    }
                }
                let mut config = json!({});
                let opt = &d.options;
                if opt.send_temperature {
                    config["temperature"] = json!(d.temperature);
                }
                if opt.send_max_output_tokens {
                    config["maxOutputTokens"] = json!(d.max_output_tokens);
                }
                if let Some(v) = opt.top_k {
                    config["topK"] = json!(v);
                }
                if let Some(v) = opt.top_p {
                    config["topP"] = json!(v);
                }
                if let Some(thinking) = &opt.thinking {
                    use crate::generation::gemini::GeminiThinking;
                    let (mut value, include) = match thinking {
                        GeminiThinking::Level {
                            level,
                            include_thoughts,
                        } => (json!({"thinkingLevel":level}), include_thoughts),
                        GeminiThinking::Budget {
                            tokens,
                            include_thoughts,
                        } => (json!({"thinkingBudget":tokens}), include_thoughts),
                    };
                    if let Some(include) = include {
                        value["includeThoughts"] = json!(include);
                    }
                    config["thinkingConfig"] = value;
                }
                if opt.structured_output && structured {
                    config["responseMimeType"] = json!("application/json");
                    config["responseJsonSchema"] = schema;
                }
                let mut body = json!({"contents":contents,"generationConfig":config});
                if !system.is_empty() {
                    body["systemInstruction"] = json!({"parts":system});
                }
                body
            }
            _ => return Err(()),
        };
        if let Some(doc) = parameters {
            merge_parameters(&mut body, doc.compile(dialect).map_err(|_| ())?);
        }
        Ok(body)
    }

    async fn generate(self, messages: Vec<Value>) -> Result<Value, ()> {
        let body = self.encode(messages)?;
        let mut response = self.request.json(&body).send().await.map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(());
            }
            bytes.extend_from_slice(&chunk);
        }
        let raw: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
        if raw["status"] == "incomplete"
            || raw["choices"][0]["finish_reason"] == "length"
            || raw["candidates"][0]["finishReason"] == "MAX_TOKENS"
        {
            return Err(());
        }
        let text = match self.definition {
            PresetDefinition::OpenAi(d) if d.protocol == OpenAiProtocol::Responses => raw["output"]
                .as_array()
                .ok_or(())?
                .iter()
                .filter(|r| r["type"] == "message")
                .filter_map(|r| r["content"].as_array())
                .flatten()
                .filter(|p| p["type"] == "output_text")
                .filter_map(|p| p["text"].as_str())
                .collect::<String>(),
            PresetDefinition::OpenAi(_) => raw["choices"][0]["message"]["content"]
                .as_str()
                .ok_or(())?
                .to_owned(),
            PresetDefinition::Gemini(_) => raw["candidates"][0]["content"]["parts"]
                .as_array()
                .ok_or(())?
                .iter()
                .filter(|p| p["thought"] != true)
                .filter_map(|p| p["text"].as_str())
                .collect::<String>(),
            _ => return Err(()),
        };
        serde_json::from_str(text.trim()).map_err(|_| ())
    }
}

fn merge_parameters(target: &mut Value, source: Value) {
    match (target, source) {
        (Value::Object(to), Value::Object(from)) => {
            for (k, v) in from {
                merge_parameters(to.entry(k).or_insert(Value::Null), v);
            }
        }
        (slot, value) => *slot = value,
    }
}

//! Text-only Unity cartridge jobs. The delivery hub owns req_id, UID, replay
//! routing and revocation. Never start a second job on a replay hit.
//! Keep one Runtime per active timeline scope across socket reconnects.
//! Drop/reset it on state replacement. Unity checks the physical insertion
//! token at presentation because eject is not a GameLink message.

use super::cartridge::CartridgeSession;
use crate::generation::{
    GenerationError, GenerationPreset, PresetCatalog, PromptMessage, PromptRole, StructuredResponse,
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

#[derive(Clone)]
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

/// Resolve the global preset through Core, including its retry and fallback policy.
pub fn active_preset(catalog: &PresetCatalog) -> Result<GenerationPreset, &'static str> {
    let changes = catalog.observe();
    let snapshot = changes.borrow().clone();
    let id = snapshot
        .assignments
        .active
        .ok_or("No active cartridge preset")?;
    let preset = catalog
        .get(id)
        .map_err(|_| "Cartridge preset unavailable")?
        .ok_or("Missing cartridge preset")?;
    if !Arc::ptr_eq(&snapshot, &changes.borrow()) {
        return Err("Cartridge preset changed");
    }
    Ok(preset)
}

fn message(role: PromptRole, text: &str) -> PromptMessage {
    PromptMessage {
        role,
        text: text.into(),
    }
}

fn prefix(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

impl Turn {
    /// Called after checking the socket role and before Command::deserialize.
    pub(super) fn player_insertion(&self) -> Option<&str> {
        (self.event == "answer" && self.sender.eq_ignore_ascii_case("Player"))
            .then_some(&self.token)
    }

    pub fn decode(wire: &Value) -> Result<Option<Self>, String> {
        let name = wire["character"].as_str().unwrap_or_default();
        if wire["action"] != "create_task" || !CartridgeSession::recognizes(name) {
            return Ok(None);
        }
        let context = &wire["context"];
        let session = CartridgeSession::from_context(
            name,
            context.as_object().ok_or("Missing cartridge context")?,
        )
        .map_err(|e| e.to_string())?
        .ok_or("Missing cartridge context")?;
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
            character: session.character_id.into(),
            request,
            event: event.into(),
            token: session.session.into(),
            instruction: format!("{}\n{CONTRACT}", session.prompt),
            sender: prefix(sender, session.context_characters),
            user: prefix(user, 2000),
            speakers,
            history_limit: session.history_messages,
            budget: session.context_characters,
        }))
    }

    fn prompt(&self, history: &[Line], system_input: &str) -> (Vec<PromptMessage>, Vec<Line>) {
        let mut messages = vec![message(PromptRole::System, &self.instruction)];
        let mut left = self.budget.saturating_sub(self.instruction.chars().count());
        let user = if self.sender == "Player" {
            self.user.clone()
        } else {
            format!("{}: {}", self.sender, self.user)
        };
        let user = prefix(&user, left.saturating_sub(128));
        left -= user.chars().count();
        if !self.speakers.is_empty() {
            let content = prefix(
                &format!("Present speakers: {}", self.speakers.join(", ")),
                left / 2,
            );
            left -= content.chars().count();
            messages.push(message(PromptRole::System, &content));
        }
        if !system_input.is_empty() {
            let content = prefix(system_input, 1500.min(left / 2));
            left -= content.chars().count();
            messages.push(message(PromptRole::System, &content));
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
        messages.extend(recent.iter().map(|line| message(line.role, &line.text)));
        if !user.is_empty() {
            messages.push(message(PromptRole::User, &user));
            recent.push(Line {
                role: PromptRole::User,
                text: user,
            });
        }
        (messages, recent)
    }
}

#[derive(Clone)]
struct Line {
    role: PromptRole,
    text: String,
}

fn saved_lines(history: &[Line]) -> Value {
    Value::Array(
        history
            .iter()
            .map(|line| {
                json!({
                    "role": if line.role == PromptRole::User { "user" } else { "assistant" },
                    "content": line.text
                })
            })
            .collect(),
    )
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
    #[cfg(test)]
    pub fn snapshot(&self) -> Result<Value, &'static str> {
        let mut rows = json!({});
        for (character, history) in &self.histories {
            let history = history
                .try_lock()
                .map_err(|_| "Cartridge generation in progress")?;
            rows[character] = saved_lines(&history);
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
                if row.as_object().is_none_or(|fields| fields.len() != 2) {
                    return Err(INVALID);
                }
                let role = match row["role"].as_str() {
                    Some("user") => PromptRole::User,
                    Some("assistant") => PromptRole::Assistant,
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
    pub fn start(&mut self, turn: Turn) -> (Stamp, Job) {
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
            },
        )
    }
}

pub struct Job {
    turn: Turn,
    history: Arc<History>,
    stamp: Stamp,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Expired,
    Generation,
}

impl Job {
    /// Only trusted service input may supply the optional system instruction.
    pub async fn run<F>(
        self,
        system_input: &str,
        current: impl Fn() -> bool,
        generate: impl FnOnce(Vec<PromptMessage>) -> F,
    ) -> Result<Reply, Failure>
    where
        F: std::future::Future<Output = Result<StructuredResponse, GenerationError>>,
    {
        let history = self.history.lock_owned().await;
        if !self.stamp.current() || !current() {
            return Err(Failure::Expired);
        }
        let (messages, mut recent) = self.turn.prompt(&history, system_input);
        let output = generate(messages).await;
        if !self.stamp.current() || !current() {
            return Err(Failure::Expired);
        }
        let structured = output.map_err(|_| Failure::Generation)?;
        let (text, segments) = spoken(structured).ok_or(Failure::Generation)?;
        let result = json!({"response":text,"segments":segments});
        recent.push(Line {
            role: PromptRole::Assistant,
            text,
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
    #[cfg(test)]
    pub fn commit(self) -> Option<Value> {
        self.commit_with(|_, _, _| true)
    }

    pub fn commit_with(
        mut self,
        persist: impl FnOnce(&str, &Value, &Value) -> bool,
    ) -> Option<Value> {
        if !self.stamp.current()
            || self
                .recent
                .iter()
                .any(|line| line.text.len() > MAX_RESPONSE_BYTES)
        {
            return None;
        }
        let insertion = self.stamp.insertion.upgrade()?;
        if !persist(
            &insertion.character,
            &saved_lines(&self.history),
            &saved_lines(&self.recent),
        ) {
            return None;
        }
        *self.history = self.recent;
        Some(self.result)
    }
}

fn spoken(output: StructuredResponse) -> Option<(String, Vec<Value>)> {
    if output.tool_call.is_some() {
        return None;
    }
    let mut segments = Vec::new();
    let mut words = Vec::new();
    for row in output.segments {
        if row.text.is_empty() {
            continue;
        }
        let mut segment = json!({"text":row.text});
        if let Some(target) = row.target {
            segment["target"] = json!(target);
        }
        words.push(row.text);
        segments.push(segment);
    }
    let text = words.join(" ").trim().to_owned();
    (!text.is_empty()).then_some((text, segments))
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    async fn pending_reply(runtime: &mut Runtime) -> Reply {
        let turn = Turn {
            character: "Cartridge_probe".into(),
            request: "pending".into(),
            event: "answer".into(),
            token: "insertion".into(),
            instruction: CONTRACT.into(),
            sender: "Player".into(),
            user: "question".into(),
            speakers: Vec::new(),
            history_limit: 8,
            budget: 2048,
        };
        let (_, job) = runtime.start(turn);
        job.run(
            "",
            || true,
            |_| async { Ok(StructuredResponse::spoken("reply")) },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn failed_persistence_and_late_reply_cannot_overwrite_restored_lines() {
        let mut runtime = Runtime::default();
        let original = json!({"Cartridge_probe":[{"role":"user","content":"before"}]});
        runtime.restore(&original).unwrap();
        let reply = pending_reply(&mut runtime).await;
        assert!(runtime.snapshot().is_err());
        let mut attempted = false;
        assert!(
            reply
                .commit_with(|owner, before, after| {
                    attempted = true;
                    assert_eq!(owner, "Cartridge_probe");
                    assert_eq!(before, &original[owner]);
                    assert_eq!(after[2]["content"], "reply");
                    false
                })
                .is_none()
        );
        assert!(attempted);
        assert_eq!(runtime.snapshot().unwrap(), original);

        let late = pending_reply(&mut runtime).await;
        let restored = json!({"Cartridge_probe":[{"role":"assistant","content":"restored"}]});
        runtime.restore(&restored).unwrap();
        assert!(late.commit().is_none());
        assert_eq!(runtime.snapshot().unwrap(), restored);
    }
}

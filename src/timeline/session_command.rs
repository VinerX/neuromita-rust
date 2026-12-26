//! Timeline owns the session protocol. Only the original transition intent is
//! retained verbatim for idempotent retries across restarts.
use super::domain::TimelineError;
use crate::identity::{BranchId, CharacterId, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(crate) struct SessionCommand(pub(super) Action);

pub(super) enum Action {
    Catalog,
    SandboxObservations(ObservationBatch),
    Readiness,
    Status(Uuid),
    Rename {
        identity: Uuid,
        name: String,
    },
    Actor {
        session: SessionId,
        branch: BranchId,
        actor: String,
        template: CharacterId,
        death: Option<Uuid>,
    },
    End {
        session: SessionId,
        branch: BranchId,
        operation: String,
    },
    Prepare {
        operation: Uuid,
        request: Box<Prepare>,
        intent: Value,
        reconnect: bool,
    },
    Advance(Uuid, Step),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ObservationBatch {
    pub(super) operation_id: Uuid,
    pub(super) expected_branch_id: Uuid,
    pub(super) session_id: Uuid,
    pub(super) observer_character_id: CharacterId,
    pub(super) events: Vec<Observation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    pub(super) event_id: Uuid,
    pub(super) occurred_at_unix_ms: u64,
    pub(super) text: String,
}

impl ObservationBatch {
    const MAX_EVENTS: usize = 24;
    const MAX_TEXT_UTF16: usize = 400;

    fn decode(mut intent: Value) -> Result<Self, TimelineError> {
        let invalid = || TimelineError::Invalid("invalid Sandbox observation batch");
        let fields = intent.as_object_mut().ok_or_else(invalid)?;
        for field in ["req_id", "action", "command", "protocol_version"] {
            fields.remove(field);
        }
        let batch = Self::deserialize(&intent).map_err(|_| invalid())?;
        let mut ids = std::collections::BTreeSet::new();
        if batch.operation_id.is_nil()
            || batch.expected_branch_id.is_nil()
            || batch.session_id.is_nil()
            || intent["observer_character_id"] != batch.observer_character_id.as_str()
            || !(1..=Self::MAX_EVENTS).contains(&batch.events.len())
            || batch.events.iter().any(|e| {
                e.event_id.is_nil()
                    || !ids.insert(e.event_id)
                    || e.occurred_at_unix_ms > i64::MAX as u64
                    || e.text.trim().is_empty()
                    || e.text.encode_utf16().nth(Self::MAX_TEXT_UTF16).is_some()
            })
        {
            return Err(invalid());
        }
        Ok(batch)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Step {
    Commit,
    Acknowledge,
    Abort,
}

fn input_id(intent: &Value, field: &str) -> Result<Uuid, TimelineError> {
    intent
        .get(field)
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(TimelineError::Invalid("invalid Unity operation identity"))
}

impl SessionCommand {
    pub(crate) fn decode(command: &str, mut intent: Value) -> Result<Self, TimelineError> {
        use TimelineError::Invalid;
        let operation = || input_id(&intent, "operation_id");
        let run = || -> Result<_, TimelineError> {
            Ok((
                SessionId(input_id(&intent, "session_id")?),
                BranchId(input_id(&intent, "expected_branch_id")?),
            ))
        };
        Ok(Self(match command {
            "catalog" => Action::Catalog,
            "sandbox_observations" => {
                Action::SandboxObservations(ObservationBatch::decode(intent)?)
            }
            "hardcore_readiness" => Action::Readiness,
            "status" => Action::Status(operation()?),
            "rename" => Action::Rename {
                identity: input_id(&intent, "identity")?,
                name: intent["name"]
                    .as_str()
                    .ok_or(Invalid("invalid Unity session name"))?
                    .to_owned(),
            },
            "hardcore_actor_bind" | "hardcore_actor_death" => {
                let (session, branch) = run()?;
                let actor = intent["actor_id"]
                    .as_str()
                    .filter(|actor| valid_actor(actor))
                    .ok_or(Invalid("invalid Unity actor identity"))?
                    .to_owned();
                let template = intent["template_id"]
                    .as_str()
                    .and_then(CharacterId::parse)
                    .ok_or(Invalid("invalid Unity actor template"))?;
                Action::Actor {
                    session,
                    branch,
                    actor,
                    template,
                    death: (command == "hardcore_actor_death")
                        .then(operation)
                        .transpose()?,
                }
            }
            "hardcore_end" | "hardcore_reset" => {
                let (session, branch) = run()?;
                let operation = intent["operation_id"]
                    .as_str()
                    .ok_or(Invalid("invalid Ironman end identity"))?;
                let suffix = if command == "hardcore_reset" {
                    operation.strip_prefix("hardcore-reset-")
                } else {
                    Some(operation)
                };
                if suffix.is_none_or(|value| Uuid::parse_str(value).is_err()) {
                    return Err(Invalid("invalid Ironman end identity"));
                }
                Action::End {
                    session,
                    branch,
                    operation: operation.to_owned(),
                }
            }
            "prepare" | "reconnect" => {
                let operation = operation()?;
                if let Some(fields) = intent.as_object_mut() {
                    fields.remove("req_id");
                    fields.remove("action");
                }
                let request = Prepare::deserialize(&intent)
                    .map_err(|_| Invalid("invalid Unity transition"))?;
                request.snapshot.validate()?;
                Action::Prepare {
                    operation,
                    request: Box::new(request),
                    intent,
                    reconnect: command == "reconnect",
                }
            }
            "commit" => Action::Advance(operation()?, Step::Commit),
            "ack" => Action::Advance(operation()?, Step::Acknowledge),
            "abort" => Action::Advance(operation()?, Step::Abort),
            _ => return Err(Invalid("Unity session command is unavailable")),
        }))
    }

    pub(crate) fn read_only(&self) -> bool {
        matches!(
            self.0,
            Action::Catalog | Action::Readiness | Action::Status(_)
        )
    }

    pub(crate) fn readiness(&self) -> bool {
        matches!(self.0, Action::Readiness)
    }

    #[cfg(feature = "sqlite-system")]
    pub(super) fn refreshes_timeline(&self) -> bool {
        matches!(
            self.0,
            Action::Prepare { .. }
                | Action::SandboxObservations(_)
                | Action::Advance(_, Step::Commit)
                | Action::End { .. }
                | Action::Actor { death: Some(_), .. }
        )
    }

    #[cfg(feature = "sqlite-system")]
    pub(super) fn reset_character(&self) -> Option<CharacterId> {
        match self.0 {
            Action::Actor {
                death: Some(_),
                template,
                ..
            } => Some(template),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub(super) snapshot_id: Uuid,
    pub(super) sha256: String,
    pub(super) version: u8,
    pub(super) scene: String,
}
impl Snapshot {
    pub(super) fn validate(&self) -> Result<(), TimelineError> {
        if self.version != 1
            || self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || self.scene.trim().is_empty()
            || self.scene.chars().count() > 240
        {
            return Err(TimelineError::Invalid("invalid Unity snapshot descriptor"));
        }
        Ok(())
    }

    pub(super) fn wire(&self) -> Value {
        json!({
            "version": self.version, "snapshot_id": self.snapshot_id.simple().to_string(), "sha256": self.sha256, "scene": self.scene,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Checkpoint,
    Fork,
    Resume,
    SelectBranch,
    NewSession,
    HardcoreNew,
}
#[derive(Deserialize)]
pub(super) struct Prepare {
    pub(super) kind: Kind,
    pub(super) expected_branch_id: Uuid,
    pub(super) snapshot: Snapshot,
    #[serde(default)]
    pub(super) target_branch_id: Option<Uuid>,
    #[serde(default)]
    pub(super) expected_target_session_id: Option<Uuid>,
    #[serde(default)]
    pub(super) checkpoint_id: Option<Uuid>,
    #[serde(default)]
    pub(super) source_kind: Option<String>,
    #[serde(default)]
    pub(super) expected_source_session_id: Option<Uuid>,
    #[serde(default)]
    pub(super) source_operation_id: Option<Uuid>,
    #[serde(default)]
    pub(super) initial_world: Option<Snapshot>,
    #[serde(default)]
    pub(super) legacy_save_id: Option<String>,
    #[serde(default)]
    pub(super) runtime_events: BTreeMap<CharacterId, Vec<String>>,
    #[serde(default)]
    pub(super) label: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
}

pub(super) fn valid_actor(actor: &str) -> bool {
    !actor.is_empty()
        && actor != "Player"
        && actor == actor.trim()
        && actor.len() <= 192
        && !actor.chars().any(char::is_control)
}

#[cfg(all(test, feature = "sqlite-system"))]
mod tests {
    use super::*;
    #[test]
    fn sandbox_observations_enforce_ownership_cardinality_and_utf16() {
        let event =
            || json!({"event_id":Uuid::new_v4(),"occurred_at_unix_ms":0,"text":"😀".repeat(200)});
        let mut body = json!({
            "session_id":Uuid::new_v4(),"operation_id":Uuid::new_v4(),"expected_branch_id":Uuid::new_v4(),
            "observer_character_id":"Kind","events":(0..24).map(|_|event()).collect::<Vec<_>>()
        });
        let decode = |body: &Value| SessionCommand::decode("sandbox_observations", body.clone());
        let cmd = decode(&body).unwrap();
        assert!(!cmd.read_only());
        assert!(cmd.refreshes_timeline());
        body["events"].as_array_mut().unwrap().push(event());
        assert!(decode(&body).is_err());
        let duplicate = event();
        for invalid in [json!([]), json!([duplicate, duplicate])] {
            body["events"] = invalid;
            assert!(decode(&body).is_err());
        }
        for (field, value) in [
            ("text", json!("😀".repeat(200) + "x")),
            ("event_id", json!(Uuid::nil())),
            ("occurred_at_unix_ms", json!(i64::MAX as u64 + 1)),
            ("text", json!("   ")),
            ("occurred_at_unix_ms", json!(-1)),
            ("intent", json!("execute")),
        ] {
            body["events"] = json!([event()]);
            body["events"][0][field] = value;
            assert!(decode(&body).is_err());
        }
    }

    #[test]
    fn only_observations_can_skip_input_ownership() {
        let id = Uuid::new_v4();
        let base = json!({
            "operation_id":id, "identity":id, "name":"Name",
            "template_id":"Kind","actor_id":"Kind/2","session_id":id,"expected_branch_id":id,
            "kind":"checkpoint","snapshot":{"snapshot_id":id,"sha256":"0".repeat(64),"version":1,"scene":"Room"}
        });
        for command in ["catalog", "hardcore_readiness", "status"] {
            let read = SessionCommand::decode(command, base.clone()).unwrap();
            assert!(read.read_only());
            assert!(!read.refreshes_timeline());
            assert_eq!(read.readiness(), command == "hardcore_readiness");
        }
        for command in [
            "rename",
            "prepare",
            "reconnect",
            "commit",
            "abort",
            "ack",
            "hardcore_end",
            "hardcore_reset",
            "hardcore_actor_bind",
            "hardcore_actor_death",
        ] {
            let mut request = base.clone();
            if command == "hardcore_reset" {
                assert!(SessionCommand::decode(command, request.clone()).is_err());
                request["operation_id"] = json!(format!("hardcore-reset-{id}"));
            }
            let write = SessionCommand::decode(command, request).unwrap();
            assert!(!write.read_only());
            assert_eq!(
                write.reset_character(),
                (command == "hardcore_actor_death").then_some(CharacterId::Kind)
            );
            assert_eq!(
                write.refreshes_timeline(),
                !matches!(command, "rename" | "ack" | "abort" | "hardcore_actor_bind")
            );
        }
        assert!(SessionCommand::decode("unknown", base).is_err());
    }
}

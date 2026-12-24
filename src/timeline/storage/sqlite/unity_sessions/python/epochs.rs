//! Python rotates owner keys on death. Rejoin only generations proven by a
//! matching, committed reset on this exact branch. Keep each reset in history.
use super::super::{BranchId, Connection, EventId, SessionId, TimelineError, encode, id, memory};
use super::{Result, Selection};
use crate::{identity::CharacterId, timeline::storage::python_archive::PythonIdentityPlan};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Deserialize)]
pub(super) struct Death {
    actor_id: String,
    death_id: String,
    previous_epoch: u64,
    reset_event_id: String,
}

struct Generation {
    actor: String,
    template: CharacterId,
    primary: String,
    epoch: u64,
}

pub(super) struct Reset {
    actor: String,
    template: CharacterId,
    previous: u64,
    death: Uuid,
    event: EventId,
}

pub(super) fn project(
    selection: &Selection,
    archive: &mut Value,
    plan: &PythonIdentityPlan,
    bindings: &mut BTreeMap<String, CharacterId>,
) -> Result<Vec<Reset>> {
    if selection.deaths.is_empty() && selection.actors.iter().all(|a| a.epoch == 0) {
        return Ok(Vec::new());
    }
    if selection.mode != "hardcore"
        || plan.branches.len() != 1
        || !bindings.keys().eq(plan.observer_ids.iter())
    {
        return Err("Expected one Hardcore branch and exact source bindings".into());
    }
    let owners = generations(selection)?;
    let mut current = selection
        .actors
        .iter()
        .map(|actor| (actor.actor_id.clone(), 0u64))
        .collect::<BTreeMap<_, _>>();
    let mut projected = BTreeMap::new();
    for (owner, template) in bindings.iter() {
        let g = owners.get(owner).ok_or("Unknown private owner")?;
        if g.template != *template {
            return Err("Actor template mismatch".into());
        }
        projected.insert(g.primary.clone(), *template);
    }
    let mut deaths = selection
        .deaths
        .iter()
        .map(|d| (d.reset_event_id.as_str(), d))
        .collect::<BTreeMap<_, _>>();
    let mut resets = Vec::new();
    let mut changes = BTreeMap::new();
    let mut events = archive["events"]
        .as_array_mut()
        .ok_or("Missing events")?
        .iter_mut()
        .collect::<Vec<_>>();
    events.sort_by_key(|e| e["sequence"].as_u64());
    for event in events {
        let key = event["event_id"].as_str().ok_or("Missing id")?.to_owned();
        let reset = event["kind"] == "CharacterContextReset";
        let mut retiring = None;
        let mut changed = false;
        for field in ["actor_id", "observers"] {
            let values = if field == "actor_id" {
                std::slice::from_mut(&mut event[field])
            } else {
                event[field]
                    .as_array_mut()
                    .ok_or("Missing observers")?
                    .as_mut_slice()
            };
            if reset && field == "observers" && values.len() != 1 {
                return Err("Ambiguous reset".into());
            }
            for value in values {
                let Some(owner) = value.as_str().filter(|s| s.starts_with("hc_actor_")) else {
                    continue;
                };
                let g = owners.get(owner).ok_or("Unknown event owner")?;
                if current.get(&g.actor) != Some(&g.epoch)
                    || bindings.get(owner) != Some(&g.template)
                {
                    return Err("Event outside actor generation".into());
                }
                if reset && field == "observers" {
                    retiring = Some(g);
                }
                if g.epoch != 0 {
                    *value = json!(g.primary);
                    changed = true;
                }
            }
        }
        if reset {
            let g = retiring.ok_or("Missing reset owner")?;
            let d = deaths.remove(key.as_str()).ok_or("Missing death")?;
            if d.actor_id != g.actor || d.previous_epoch != g.epoch || event["payload"] != json!({})
            {
                return Err("Unmatched death".into());
            }
            let death = Uuid::parse_str(&d.death_id)?;
            if id(death) != d.death_id {
                return Err("Malformed Unity death id".into());
            }
            let index = plan
                .events
                .binary_search_by(|e| e.source.cmp(&key))
                .map_err(|_| "Unknown reset")?;
            resets.push(Reset {
                actor: g.actor.clone(),
                template: g.template,
                previous: g.epoch,
                death,
                event: EventId(plan.events[index].candidate_uuid),
            });
            current.insert(g.actor.clone(), g.epoch + 1);
            event["payload"]["hardcore_death_id"] = json!(d.death_id);
            changed = true;
        }
        if changed {
            changes.insert(
                key,
                Change {
                    actor: event["actor_id"].clone(),
                    observers: event["observers"].clone(),
                    payload: event["payload"].clone(),
                    reset,
                },
            );
        }
    }
    if !deaths.is_empty()
        || selection
            .actors
            .iter()
            .any(|a| current[&a.actor_id] != a.epoch)
    {
        return Err("Incomplete death history".into());
    }
    project_receipts(archive, changes)?;
    *bindings = projected;
    Ok(resets)
}

fn generations(selection: &Selection) -> Result<BTreeMap<String, Generation>> {
    let mut owners = BTreeMap::new();
    let mut total = 0usize;
    for actor in &selection.actors {
        total = total
            .checked_add(usize::try_from(actor.epoch)?)
            .ok_or("Epoch overflow")?;
        if total > selection.deaths.len() || actor.epoch > i32::MAX as u64 {
            return Err("Missing death receipts".into());
        }
        let template = CharacterId::parse(&actor.template_id).ok_or("Unknown template")?;
        let prefix = actor.owner_prefix(&selection.session_id)?;
        for epoch in 0..=actor.epoch {
            owners.insert(
                format!("{prefix}{epoch}"),
                Generation {
                    actor: actor.actor_id.clone(),
                    template,
                    primary: format!("{prefix}0"),
                    epoch,
                },
            );
        }
    }
    if total != selection.deaths.len() {
        return Err("Unexpected death receipts".into());
    }
    Ok(owners)
}

struct Change {
    actor: Value,
    observers: Value,
    payload: Value,
    reset: bool,
}

fn project_receipts(archive: &mut Value, mut changes: BTreeMap<String, Change>) -> Result<()> {
    for op in archive["operations"]
        .as_array_mut()
        .ok_or("Missing receipts")?
    {
        let key = op["key"]
            .as_str()
            .ok_or("Missing operation key")?
            .to_owned();
        for event in op["intent"]["events"]
            .as_array_mut()
            .ok_or("Missing intent")?
        {
            if let Some(change) = changes.remove(event["event_id"].as_str().ok_or("Missing event")?)
            {
                if change.reset
                    && key
                        != format!(
                            "ironman-death:{}",
                            change.payload["hardcore_death_id"]
                                .as_str()
                                .ok_or("Missing death id")?
                        )
                {
                    return Err("Death operation mismatch".into());
                }
                event["actor_id"] = change.actor;
                event["observers"] = change.observers;
                event["payload"] = change.payload;
            }
        }
    }
    if !changes.is_empty() {
        return Err("Missing actor receipt".into());
    }
    Ok(())
}

impl Reset {
    pub(super) fn install(
        &self,
        db: &Connection,
        session: SessionId,
        branch: BranchId,
    ) -> std::result::Result<(), TimelineError> {
        let (epoch, receipt) = memory::death_receipt(
            session,
            branch,
            &self.actor,
            self.template,
            self.previous,
            self.death,
            self.event,
        )?;
        let key = session.0.to_string();
        db.write(
            "UPDATE timeline_unity_hardcore_actors SET epoch=?
             WHERE session_id=? AND actor_id=? AND epoch=?",
            &[
                &epoch.to_string(),
                &key,
                &self.actor,
                &self.previous.to_string(),
            ],
        )?;
        db.write(
            "INSERT INTO timeline_unity_hardcore_actor_deaths(session_id,death_id,receipt_json)
             VALUES(?,?,?)",
            &[&key, &id(self.death), &encode(&receipt)?],
        )?;
        Ok(())
    }
}

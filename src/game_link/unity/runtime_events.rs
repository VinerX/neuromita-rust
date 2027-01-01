use super::*;
use crate::timeline::ingress::UnityObservation;
use crate::{
    game_context::unity_prompt::visible_to,
    timeline::{SessionTimeline, selection::TimelineTurn},
};
use std::collections::BTreeSet;

impl Task {
    fn runtime_witnesses(&self) -> BTreeSet<CharacterId> {
        let Some(dialogue) = self.context.get("dialogue").and_then(Value::as_object) else {
            return self.audience().seen_by;
        };
        let mut witnesses = BTreeSet::from([self.character]);
        for item in dialogue
            .get("participants")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if ["is_active", "can_hear_speaker"]
                .iter()
                .any(|key| item.get(*key).is_some_and(|flag| flag != true))
            {
                continue;
            }
            if let Some(id) = item
                .get("character_id")
                .and_then(Value::as_str)
                .and_then(CharacterId::parse)
                && id != CharacterId::GameMaster
            {
                witnesses.insert(id);
            }
        }
        witnesses
    }

    fn runtime_events(&self) -> Vec<SemanticEvent> {
        let Some(raw) = self.context.get("runtime_events") else {
            return Vec::new();
        };
        let items = raw
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(raw));
        let witnesses = self.runtime_witnesses();
        items
            .iter()
            .filter_map(|item| self.journal_event(item, &witnesses))
            .collect()
    }

    fn journal_event(
        &self,
        item: &Value,
        witnesses: &BTreeSet<CharacterId>,
    ) -> Option<SemanticEvent> {
        let field = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| item.get(*key)?.as_str().filter(|s| !s.trim().is_empty()))
        };
        let name = field(&["name", "type", "reason_type"]).unwrap_or("UnityEvent");
        let description = item
            .as_str()
            .or_else(|| field(&["text", "description", "reason_content", "reason"]))
            .unwrap_or("");
        let data = item.get("data").filter(|v| v.is_object());
        if description.trim().is_empty() && data.is_none() && name == "UnityEvent" {
            return None;
        }
        let observers = witnesses.iter().copied().filter(|&id| {
            visible_to(&self.data, id) && item.as_object().is_none_or(|obj| visible_to(obj, id))
        });
        let mut event = SemanticEvent::new(EventKind::UnityEvent, observers);
        event.payload.insert("name".into(), name.into());
        event
            .payload
            .insert("description".into(), description.into());
        if let Some(data) = data {
            event.payload.insert("data".into(), data.clone());
        }
        Some(event)
    }

    pub(super) fn record_runtime_events(
        &self,
        timeline: &mut SessionTimeline,
        turn: TimelineTurn,
    ) -> Result<TimelineFence, String> {
        if turn.character != self.character
            || self.context.contains_key("hardcore_actor_memory")
            || !matches!(self.kind.as_str(), "answer" | "system_info_flush")
        {
            return Err("invalid Unity runtime event scope".into());
        }
        timeline
            .ingest_unity_runtime(
                turn,
                RequestId(self.req_id),
                &self.kind,
                self.runtime_events()
                    .into_iter()
                    .map(UnityObservation::Journal)
                    .collect(),
            )
            .map_err(|error| error.to_string())?;
        Ok(TimelineFence {
            at: timeline.anchor(),
            selection: turn.selection,
        })
    }
}

pub(super) struct ReactionBatch(Vec<UnityObservation>);

impl ReactionBatch {
    pub(super) fn has_trigger(&self) -> bool {
        self.0
            .iter()
            .any(|e| matches!(e, UnityObservation::Reaction(_)))
    }
}

impl Task {
    fn reaction_event(
        item: &Map<String, Value>,
        observers: BTreeSet<CharacterId>,
    ) -> Option<SemanticEvent> {
        use crate::prompt_text::neutralize;
        let field = |key| {
            item.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let reason = field("reason_content").or_else(|| field("reason"))?;
        let mut event = SemanticEvent::new(EventKind::UnityEvent, observers);
        let mut text = neutralize(reason);
        if let Some(kind) = field("reason_type") {
            text = neutralize(&format!("[{kind}] {text}"));
        }
        let count = item
            .get("count")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .min(1000);
        if count > 1 {
            text.push_str(&format!(" (×{count})"));
        }
        event.payload.insert("text".into(), Value::String(text));

        Some(event)
    }

    pub(super) fn sandbox_reaction_batch(&self) -> Result<ReactionBatch, String> {
        let ambient = self
            .runtime_events()
            .into_iter()
            .map(UnityObservation::Journal)
            .collect();
        self.reaction_batch(&self.runtime_witnesses(), ambient)
    }

    fn reaction_batch(
        &self,
        witnesses: &BTreeSet<CharacterId>,
        mut events: Vec<UnityObservation>,
    ) -> Result<ReactionBatch, String> {
        let interaction_ask = self.player_interaction_ask()?;
        let outer;
        let items = match self.data.get("reaction_events") {
            Some(Value::Array(items)) => items.as_slice(),
            None => {
                outer = Value::Object(self.data.clone());
                std::slice::from_ref(&outer)
            }
            _ => return Err("invalid reaction events".into()),
        };
        let mut visible = 0;
        let mut trigger = None;
        for (index, item) in items.iter().enumerate() {
            let Some(raw) = self.journal_event(item, witnesses) else {
                continue;
            };
            if visible < 24
                && raw.observers.contains(&self.character)
                && let Some(obj) = item.as_object()
                && let Some(mut event) = Self::reaction_event(obj, raw.observers.clone())
            {
                let key = format!("unity:react:{}:{index}", self.req_id);
                let digest = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
                let mut id = [0; 16];
                id.copy_from_slice(&digest.as_ref()[..16]);
                event.id = EventId(Uuid::from_bytes(id));
                trigger = Some(events.len());
                visible += 1;
                events.push(UnityObservation::Reaction(event));
            } else {
                events.push(UnityObservation::Journal(raw));
            }
        }
        if let Some(index) = trigger
            && let UnityObservation::Reaction(event) = &mut events[index]
        {
            event.id = EventId(self.req_id);
            if let Some(ask) = interaction_ask {
                event
                    .payload
                    .insert("relationship_ask".into(), Value::from(ask.action));
                if let Some(role) = ask.lap_role {
                    let Some(Value::String(text)) = event.payload.get_mut("text") else {
                        return Err("missing interaction text".into());
                    };
                    text.push(' ');
                    text.push_str(role.description());
                    event
                        .payload
                        .insert("lap_rest_role".into(), serde_json::json!(role));
                }
            }
        }
        Ok(ReactionBatch(events))
    }

    pub(super) fn reaction_events(
        &self,
        audience: &ConversationAudience,
    ) -> Result<Vec<SemanticEvent>, String> {
        let batch = self.reaction_batch(&audience.seen_by, Vec::new())?;
        if !batch.has_trigger() {
            return Err("reaction has no visible reason".into());
        }
        Ok(batch
            .0
            .into_iter()
            .filter_map(|e| match e {
                UnityObservation::Reaction(event) => Some(event),
                UnityObservation::Journal(_) => None,
            })
            .collect())
    }

    pub(super) fn record_reaction(
        &self,
        timeline: &mut SessionTimeline,
        turn: TimelineTurn,
        batch: ReactionBatch,
    ) -> Result<(), String> {
        if self.kind != "react"
            || turn.character != self.character
            || self.context.contains_key("hardcore_actor_memory")
        {
            return Err("invalid Unity reaction scope".into());
        }
        let trigger = batch.has_trigger();
        timeline
            .ingest_unity_runtime(turn, RequestId(self.req_id), &self.kind, batch.0)
            .map_err(|e| e.to_string())?;
        if !trigger {
            return Err("reaction has no visible reason".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::ContextPosition;

    fn task(events: Value) -> Task {
        serde_json::from_value(json!({
            "req_id":Uuid::new_v4(),"type":"answer","sender":"Player","character":"Kind",
            "participants":["Kind","Crazy"],
            "context":{"runtime_events":events}
        }))
        .unwrap()
    }

    fn capture(timeline: &SessionTimeline) -> TimelineTurn {
        timeline
            .capture_turn(CharacterId::Kind, None, timeline.anchor())
            .unwrap()
    }

    fn react(request: &Task, timeline: &mut SessionTimeline) -> Result<(), String> {
        let batch = request.sandbox_reaction_batch()?;
        request.record_reaction(timeline, capture(timeline), batch)
    }

    #[test]
    fn mixed_reactions_preserve_order_visibility_and_replay() {
        let mut timeline = SessionTimeline::new();
        let mut request = task(json!(["ambient"]));
        request.kind = "react".into();
        request.data = json!({"reason":"outer","reaction_events":[
            {"reason":"private","observers":["Crazy"]},
            {"reason":"hit","reason_type":"Combat","count":2,"observers":["Kind"]},
            {"reason":"hidden","observers":[]}
        ]})
        .as_object()
        .unwrap()
        .clone();
        react(&request, &mut timeline).unwrap();
        let at = timeline.anchor();
        let facts = timeline.read_prefix(at).unwrap();
        assert_eq!(facts.len(), 4);
        assert!(facts.windows(2).all(|pair| {
            pair[0].draft.occurred_at_unix_ms <= pair[1].draft.occurred_at_unix_ms
        }));
        assert_eq!(facts[0].draft.payload["description"], "ambient");
        assert_eq!(facts[1].draft.payload["description"], "private");
        assert_eq!(facts[1].draft.observers, [CharacterId::Crazy].into());
        assert_eq!(facts[2].draft.id, EventId(request.req_id));
        assert_eq!(facts[2].draft.payload["text"], "[Combat] hit (×2)");
        assert!(facts[3].draft.observers.is_empty());
        for (actor, count) in [(CharacterId::Kind, 1), (CharacterId::Crazy, 0)] {
            let prompt = timeline
                .capture_context(actor, ContextPosition::Latest)
                .ok()
                .unwrap();
            assert_eq!(prompt.view.world_events().len(), count);
        }
        react(&request, &mut timeline).unwrap();
        assert_eq!(timeline.read_prefix(timeline.anchor()).unwrap(), facts);
        request.data["reaction_events"][0]["reason"] = json!("changed");
        assert!(react(&request, &mut timeline).is_err());
        assert_eq!(timeline.anchor(), at);
    }

    #[test]
    fn no_trigger_still_records_hidden_facts_and_never_uses_outer_summary() {
        let mut timeline = SessionTimeline::new();
        let mut request = task(json!([]));
        request.kind = "react".into();
        request.data.insert("reason".into(), json!("outer"));
        for items in [json!([]), json!([{"reason":"other","observers":["Crazy"]}])] {
            request.req_id = Uuid::new_v4();
            request.data.insert("reaction_events".into(), items);
            assert!(react(&request, &mut timeline).is_err());
        }
        let facts = timeline.read_prefix(timeline.anchor()).unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].draft.observers, [CharacterId::Crazy].into());
        assert_eq!(facts[0].draft.payload["description"], "other");
    }

    #[test]
    fn reaction_budget_limits_only_the_prompt() {
        let mut timeline = SessionTimeline::new();
        let mut request = task(json!([]));
        request.kind = "react".into();
        let items = (0..26)
            .map(|i| json!({"reason":format!("hit-{i}")}))
            .collect();
        request
            .data
            .insert("reaction_events".into(), Value::Array(items));
        react(&request, &mut timeline).unwrap();
        let facts = timeline.read_prefix(timeline.anchor()).unwrap();
        assert_eq!(facts.len(), 26);
        assert_eq!(facts[23].draft.id, EventId(request.req_id));
        assert_eq!(facts[25].draft.payload["description"], "hit-25");
        let prompt = timeline
            .capture_context(CharacterId::Kind, ContextPosition::Latest)
            .ok()
            .unwrap();
        assert_eq!(prompt.view.world_events().len(), 24);
    }

    #[test]
    fn raw_occurrences_are_not_prompt_limited_or_replayed() {
        let mut timeline = SessionTimeline::new();
        let mut items = (0..25)
            .map(|i| json!(format!("event-{i}")))
            .collect::<Vec<_>>();
        let long = "\u{44f}".repeat(401);
        items.extend([json!(long), json!("A"), json!("A"), json!("B"), json!("A")]);
        let request = task(json!(items));
        let turn = capture(&timeline);
        let fence = request.record_runtime_events(&mut timeline, turn).unwrap();
        assert_eq!(fence.at.through, 30);
        let facts = timeline.read_prefix(fence.at).unwrap();
        assert_eq!(facts[0].draft.payload["description"], "event-0");
        assert_eq!(facts[25].draft.payload["description"], long);
        for (fact, text) in facts.iter().zip(&items) {
            assert_eq!(fact.draft.payload["description"], *text);
        }
        let audit = timeline
            .inspect_context_at(CharacterId::Kind, fence.at)
            .unwrap();
        assert_eq!(audit.view.world_events().len(), 30);
        let prompt = timeline
            .capture_context(CharacterId::Kind, ContextPosition::Latest)
            .ok()
            .unwrap();
        assert!(prompt.view.context_entries().is_empty());
        assert_eq!(prompt.known.len(), 30);
        request.record_runtime_events(&mut timeline, turn).unwrap();
        assert_eq!(timeline.read_prefix(timeline.anchor()).unwrap(), facts);
    }

    #[test]
    fn addresses_never_expand_beyond_the_delivered_dialogue() {
        let mut request = task(json!([
            "legacy", {"text":"hidden","observers":[]},
            {"text":"only crazy","observers":["Crazy"]},
            {"description":"only kind","observer_character_id":"Kind"},
            {"text":"invalid","observers":"Kind"},
            {"type":"Movement","data":{"object":"door"},"observers":["Cappie"]},
            {"text":"contradiction","observers":["Kind"],"observer_character_id":"Crazy"}
        ]));
        let all = request.runtime_events();
        assert_eq!(all[0].observers, request.audience().seen_by);
        assert!(all[1].observers.is_empty());
        assert_eq!(all[2].observers, [CharacterId::Crazy].into());
        assert_eq!(all[3].observers, [CharacterId::Kind].into());
        assert!(all[4..].iter().all(|e| e.observers.is_empty()));
        assert_eq!(all[5].payload["data"]["object"], "door");
        request.context.insert(
            "dialogue".into(),
            json!({"participants":[
                {"character_id":"Crazy","can_hear_speaker":false},
                {"character_id":"Cappie","is_active":false}
            ]}),
        );
        let mut timeline = SessionTimeline::new();
        let turn = capture(&timeline);
        request.record_runtime_events(&mut timeline, turn).unwrap();
        let at = timeline.anchor();
        assert_eq!(at.through, 7);
        let visible = |id| {
            timeline
                .inspect_context_at(id, at)
                .unwrap()
                .view
                .world_events()
        };
        assert_eq!(visible(CharacterId::Kind).len(), 2);
        assert!(visible(CharacterId::Crazy).is_empty());
        assert!(visible(CharacterId::Cappie).is_empty());
    }

    #[test]
    fn no_rebinding_across_reset_selection_or_exact_scope() {
        let mut timeline = SessionTimeline::new();
        let mut request = task(json!("before"));
        let turn = capture(&timeline);
        request.record_runtime_events(&mut timeline, turn).unwrap();
        request
            .context
            .insert("runtime_events".into(), json!("conflicting"));
        assert!(request.record_runtime_events(&mut timeline, turn).is_err());
        request
            .context
            .insert("runtime_events".into(), json!("before"));
        timeline
            .reset_character_context(turn.selection, turn.character, EventId::new())
            .unwrap();
        assert!(request.record_runtime_events(&mut timeline, turn).is_err());
        let next = capture(&timeline);
        assert!(request.record_runtime_events(&mut timeline, next).is_err());
        request.req_id = Uuid::new_v4();
        request
            .context
            .insert("hardcore_actor_memory".into(), json!({"epoch":1}));
        assert!(request.record_runtime_events(&mut timeline, next).is_err());
        request.context.remove("hardcore_actor_memory");
        timeline
            .select_branch(turn.selection.branch_id, turn.selection)
            .unwrap();
        assert!(request.record_runtime_events(&mut timeline, next).is_err());
        assert_eq!(timeline.anchor().through, 2);
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn flush_replay_after_reopen_keeps_ids_and_source_times() {
        let db = std::env::temp_dir().join(format!("unity-runtime-{}.db", Uuid::new_v4()));
        let open = || {
            SessionTimeline::from_config(crate::timeline::TimelineConfig::Persistent {
                database: db.clone(),
            })
            .unwrap()
        };
        let mut request = task(json!(["same","same",{"text":"private","observers":[]}]));
        request.kind = "system_info_flush".into();
        let mut timeline = open();
        let turn = capture(&timeline);
        request.record_runtime_events(&mut timeline, turn).unwrap();
        let at = timeline.anchor();
        let facts = timeline.read_prefix(at).unwrap();
        drop(timeline);
        let mut reopened = open();
        let turn = capture(&reopened);
        request.record_runtime_events(&mut reopened, turn).unwrap();
        assert_eq!(reopened.anchor(), at);
        assert_eq!(reopened.read_prefix(at).unwrap(), facts);
        drop(reopened);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", db.display()));
        }
    }
}

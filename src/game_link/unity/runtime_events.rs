use super::*;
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
            .filter_map(|item| {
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
                    visible_to(&self.data, id)
                        && item.as_object().is_none_or(|obj| visible_to(obj, id))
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
            })
            .collect()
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
                self.runtime_events(),
            )
            .map_err(|error| error.to_string())?;
        Ok(TimelineFence {
            at: timeline.anchor(),
            selection: turn.selection,
        })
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

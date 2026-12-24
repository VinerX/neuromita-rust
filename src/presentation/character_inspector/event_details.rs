//! Only typed, non-textual metadata may leave the event inspector.
use crate::{
    character::CharacterId,
    memory::MemoryChange,
    timeline::{
        character_projection::committed_behavior,
        domain::{EventKind, TimelineFact},
    },
};
use serde_json::{Value, json};

pub(super) fn change(fact: &TimelineFact, character: CharacterId) -> Option<Value> {
    let draft = &fact.draft;
    if draft.actor.as_deref().and_then(CharacterId::parse) != Some(character) {
        return None;
    }
    match draft.kind {
        EventKind::CharacterStateChanged => {
            let state = committed_behavior(fact).ok()?;
            Some(json!({"state_after":state}))
        }
        EventKind::CharacterMemoryChanged => {
            let change: MemoryChange =
                serde_json::from_value(draft.payload.get("change")?.clone()).ok()?;
            Some(match change {
                MemoryChange::Upsert(record) => json!({
                    "operation":"upsert","id":record.id,"kind":record.kind,"priority":record.priority,
                    "state":record.state,"protected":record.protected,"entity_count":record.entities.len(),
                    "expires_at_unix_ms":record.expires_at_unix_ms
                }),
                MemoryChange::Delete(id) => json!({"operation":"delete","id":id}),
                MemoryChange::SetProtection { id, protected } => {
                    json!({"operation":"set_protection","id":id,"protected":protected})
                }
                MemoryChange::UpsertRelation(_) => json!({"operation":"upsert_relation"}),
                MemoryChange::ReplaceExtractedRelations(set) => json!({
                    "operation":"replace_extracted_relations","source":set.source,
                    "source_revision":set.source_revision,"relation_count":set.relations.len()
                }),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        memory::{MemoryId, MemoryPriority, MemoryRecord},
        timeline::domain::{BranchId, EventDraft, SessionId},
    };

    #[test]
    fn only_committed_owner_fields_are_visible() {
        let mut draft = EventDraft::new(EventKind::CharacterMemoryChanged);
        draft.actor = Some(CharacterId::Kind.to_string());
        let id = MemoryId::new();
        let mut record = MemoryRecord::fact(id, MemoryPriority::High, "secret text");
        record.entities.push("secret entity".into());
        draft
            .payload
            .insert("change".into(), json!(MemoryChange::Upsert(record)));
        let mut fact = TimelineFact {
            branch_id: BranchId::new(),
            session_id: SessionId::new(),
            sequence: 1,
            draft,
        };
        let inspect = |f: &TimelineFact| change(f, CharacterId::Kind);
        assert!(change(&fact, CharacterId::Crazy).is_none());
        let value = inspect(&fact).unwrap();
        assert_eq!(value["id"], json!(id));
        assert_eq!(value["entity_count"], 1);
        assert!(!value.to_string().contains("secret"));
        fact.draft.payload.insert(
            "change".into(),
            json!(MemoryChange::SetProtection {
                id,
                protected: true
            }),
        );
        assert_eq!(inspect(&fact).unwrap()["protected"], true);
        fact.draft
            .payload
            .insert("change".into(), json!(MemoryChange::Delete(id)));
        assert_eq!(inspect(&fact).unwrap()["operation"], "delete");
        fact.draft.kind = EventKind::CharacterStateChanged;
        let state = json!({"attitude":12.0,"boredom":5.0,"stress":8.0});
        fact.draft.payload.insert("state".into(), state.clone());
        assert_eq!(inspect(&fact).unwrap(), json!({"state_after":state}));
        fact.draft
            .payload
            .insert("state".into(), json!({"secret":"malformed"}));
        assert!(inspect(&fact).is_none());
    }
}

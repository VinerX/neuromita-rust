//! Trusted local inspection of canonical character data and derived cache metadata.
use crate::{
    character::{CharacterId, CharacterVariablesSnapshot},
    identity::EventId,
    knowledge::semantic_memory::EmbeddingCachePreview,
    request::TimelineFence,
    timeline::domain::{ProjectedMessage, TimelineMessagePart, parse_message_content},
};
use serde_json::{Value, json};

mod event_details;

pub const IMAGE_LIMIT: usize = 2000;
pub const EXPORT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorKind {
    Events,
    Variables,
    Images,
    Embeddings,
}
impl InspectorKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Events => "events",
            Self::Variables => "variables",
            Self::Images => "images",
            Self::Embeddings => "embeddings",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageId {
    pub event: EventId,
    pub part: usize,
}

#[derive(Debug)]
pub struct InspectorRow {
    pub columns: [String; 4],
    pub record: Value,
    pub image: Option<ImageId>,
}
#[derive(Debug)]
pub struct InspectorSnapshot {
    pub character: CharacterId,
    pub fence: TimelineFence,
    pub event_catalog: Option<crate::timeline::domain::inspection::EventCatalog>,
    events: Vec<InspectorRow>,
    variables: Vec<InspectorRow>,
    images: Vec<InspectorRow>,
    pub image_total: usize,
    pub can_edit_captions: bool,
    embeddings: Vec<InspectorRow>,
    pub embedding_error: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct InspectorFilter {
    pub column: usize,
    pub text: String,
    pub exact: bool,
}
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct InspectorQuery {
    pub filter: Option<InspectorFilter>,
    pub text: String,
    pub column: Option<usize>,
    pub exact: bool,
    pub case_sensitive: bool,
    pub sort_column: Option<usize>,
    pub descending: bool,
}
impl InspectorQuery {
    pub fn indices(&self, rows: &[InspectorRow]) -> Vec<usize> {
        let normalize = |s: &str| {
            if self.case_sensitive {
                s.to_owned()
            } else {
                s.to_lowercase()
            }
        };
        let needle = normalize(self.text.trim());
        let matches = |s: &str| {
            let value = normalize(s);
            if self.exact {
                value == needle
            } else {
                value.contains(&needle)
            }
        };
        let mut result = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                let filtered = self.filter.as_ref().is_none_or(|filter| {
                    row.columns.get(filter.column).is_some_and(|v| {
                        let a = normalize(v);
                        let b = normalize(filter.text.trim());
                        if filter.exact { a == b } else { a.contains(&b) }
                    })
                });
                filtered
                    && (needle.is_empty()
                        || match self.column {
                            Some(col) => row.columns.get(col).is_some_and(|value| matches(value)),
                            None => row.columns.iter().any(|value| matches(value)),
                        })
            })
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        if let Some(col) = self.sort_column.filter(|&col| col < 4) {
            let numeric_field = match col {
                0 => Some("sequence"),
                2 => Some("learned_at"),
                _ => None,
            };
            let key = |i: usize| {
                let row = &rows[i];
                let position = numeric_field.and_then(|field| row.record.get(field)?.as_u64());
                position.ok_or_else(|| normalize(&row.columns[col]))
            };
            if self.descending {
                result.sort_by_cached_key(|&i| std::cmp::Reverse(key(i)));
            } else {
                result.sort_by_cached_key(|&i| key(i));
            }
        }
        result
    }
}
fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
pub(crate) fn caption_revision(
    message: &ProjectedMessage,
    image: ImageId,
    manual: Option<&str>,
) -> Result<crate::timeline::message_actions::MessageAction, String> {
    use crate::timeline::domain::ImageDescriptionTarget;
    let target = ImageDescriptionTarget::for_edit(message).ok_or("Unsupported image attachment")?;
    let content = &message.fields["content"];
    let parts = parse_message_content(content).map_err(|e| e.to_string())?;
    if message.event_id != image.event
        || !matches!(
            parts.get(image.part),
            Some(TimelineMessagePart::Image { .. })
        )
    {
        return Err("Image no longer visible".into());
    }
    let mut variants = message
        .fields
        .get("image_descriptions")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(text) = manual {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > crate::generation::MAX_CAPTION_CHARS {
            return Err("Invalid image description length".into());
        }
        variants.insert("manual".into(), Value::String(text.to_owned()));
    } else if variants.remove("manual").is_none() {
        return Err("No manual description to remove".into());
    }
    let mut changes = serde_json::Map::new();
    changes.insert("content".into(), content.clone());
    if let Some(auto) = message.fields.get("image_description") {
        changes.insert("image_description".into(), auto.clone());
    }
    if !variants.is_empty() {
        changes.insert("image_descriptions".into(), Value::Object(variants));
    }
    Ok(crate::timeline::message_actions::MessageAction::Revise {
        target: target.event,
        changes,
    })
}

fn image_rows(messages: &[ProjectedMessage]) -> (Vec<InspectorRow>, usize) {
    let mut total = 0;
    let mut rows = Vec::new();
    for message in messages.iter().rev() {
        let Some(parts) = message
            .fields
            .get("content")
            .and_then(|v| parse_message_content(v).ok())
        else {
            continue;
        };
        let single = parts
            .iter()
            .filter(|part| matches!(part, TimelineMessagePart::Image { .. }))
            .count()
            == 1;
        let editable = crate::timeline::domain::ImageDescriptionTarget::for_edit(message).is_some();
        for (part, value) in parts.into_iter().enumerate() {
            let TimelineMessagePart::Image { asset } = value else {
                continue;
            };
            total += 1;
            if rows.len() == IMAGE_LIMIT {
                continue;
            }
            let time = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
                message.occurred_at_unix_ms.try_into().unwrap_or(i64::MAX),
            )
            .map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string())
            .unwrap_or_else(|| message.occurred_at_unix_ms.to_string());
            let speaker = message
                .speaker
                .clone()
                .unwrap_or_else(|| format!("{:?}", message.role));
            let mut record = json!({"event":message.event_id,"sequence":message.sequence,"occurred_at_unix_ms":message.occurred_at_unix_ms,"speaker":speaker,"part":part,"asset":asset});
            if editable {
                record["caption_scope"] = json!(if single { "image" } else { "sequence" });
                if let Some(manual) = message
                    .fields
                    .get("image_descriptions")
                    .and_then(|v| v.get("manual"))
                    .and_then(Value::as_str)
                {
                    record["manual"] = json!(manual);
                }
            }
            if (single || editable)
                && let Some(description) = message.image_description()
            {
                record["image_description"] = Value::String(description);
            }
            rows.push(InspectorRow {
                columns: [
                    time,
                    speaker.clone(),
                    format!("{} · {} B", asset.media_type, asset.size),
                    format!("{} · #{}", asset.digest, part + 1),
                ],
                record,
                image: Some(ImageId {
                    event: message.event_id,
                    part,
                }),
            });
        }
    }
    (rows, total)
}
impl InspectorSnapshot {
    pub(crate) fn new(
        variables: CharacterVariablesSnapshot,
        fence: TimelineFence,
        messages: &[ProjectedMessage],
        cache: Result<EmbeddingCachePreview, String>,
    ) -> Self {
        let character = variables.character();
        let variables = variables
            .values()
            .iter()
            .map(|(name, value)| InspectorRow {
                columns: [
                    name.clone(),
                    value_kind(value).into(),
                    value.to_string(),
                    format!("{} B", value.to_string().len()),
                ],
                record: json!({"name":name,"value":value}),
                image: None,
            })
            .collect();
        let (images, image_total) = image_rows(messages);
        let (embeddings, embedding_error) = match cache {
            Ok(cache) => {
                let space = cache.space;
                let entries = cache
                    .entries_by_character
                    .get(&character)
                    .copied()
                    .unwrap_or(0);
                (
                    vec![InspectorRow {
                        columns: [
                            space.backend.clone(),
                            space.model.clone(),
                            entries.to_string(),
                            format!("{} · {} D", space.protocol, space.dimensions),
                        ],
                        record: json!({"backend":space.backend,"model":space.model,"protocol":space.protocol,"dimensions":space.dimensions,"character_entries":entries}),
                        image: None,
                    }],
                    None,
                )
            }
            Err(error) => (Vec::new(), Some(error)),
        };
        Self {
            character,
            fence,
            event_catalog: None,
            events: Vec::new(),
            variables,
            images,
            image_total,
            can_edit_captions: false,
            embeddings,
            embedding_error,
        }
    }
    /// Metadata only. Payloads, free-form actor names and external IDs may contain private data.
    pub(crate) fn event_log(
        inspection: crate::timeline::domain::inspection::EventInspection,
        fence: TimelineFence,
    ) -> Self {
        let catalog = inspection.catalog;
        let target = catalog.selected.target;
        let owner = target.owner;
        let mut known = inspection.events;
        known.sort_by_key(|item| (item.fact.sequence, item.learned_at));
        let positions = known
            .iter()
            .map(|item| (item.fact.draft.id, item.fact.sequence))
            .collect::<std::collections::HashMap<_, _>>();
        let mut events = known.into_iter().map(|item| {
            let fact = item.fact;
            let details=event_details::change(&fact,owner.template());
            let draft = fact.draft;
            let request = draft.request_id();
            let diagnostic = draft.diagnostic_request_id().or(request);
            let causes = draft.links.iter().filter_map(|link| {
                let sequence = positions.get(&link.event_id)?;
                Some(json!({"relation":link.relation,"sequence":sequence,"event_id":link.event_id}))
            }).collect::<Vec<_>>();
            let mut row=InspectorRow {
                columns: [
                    fact.sequence.to_string(), format!("{:?}",draft.kind),
                    item.learned_at.to_string(), diagnostic.map(|id| id.to_string()).unwrap_or_default()
                ],
                record: json!({
                    "session":owner.session(), "actor":owner.actor(), "character":owner.template(),
                    "selected_branch":target.branch.0, "actor_epoch":target.epoch, "source_branch":fact.branch_id,
                    "event":draft.id, "kind":draft.kind, "sequence":fact.sequence,
                    "learned_at":item.learned_at, "occurred_at_unix_ms":draft.occurred_at_unix_ms,
                    "request_id":request.map(|id| id.0), "diagnostic_request_id":diagnostic.map(|id| id.0), "links":causes
                }),
                image: None,
            };
            if let Some(details)=details {row.record["change"]=details;}
            row
        }).collect::<Vec<_>>();
        for marker in inspection.checkpoints {
            if positions.contains_key(&marker.event) {
                continue;
            }
            events.push(InspectorRow {
                columns: [
                    marker.sequence.to_string(),
                    "Checkpoint".into(),
                    String::new(),
                    String::new(),
                ],
                record: json!({
                    "kind":"Checkpoint","scope":"branch","selected_branch":target.branch.0,
                    "session":owner.session(),"source_branch":marker.branch,
                    "event":marker.event,"sequence":marker.sequence,"learned_at":null
                }),
                image: None,
            });
        }
        events.sort_by_key(|row| row.record["sequence"].as_u64());
        Self {
            character: owner.template(),
            fence,
            event_catalog: Some(catalog),
            events,
            variables: Vec::new(),
            images: Vec::new(),
            image_total: 0,
            can_edit_captions: false,
            embeddings: Vec::new(),
            embedding_error: None,
        }
    }

    pub fn rows(&self, kind: InspectorKind) -> &[InspectorRow] {
        match kind {
            InspectorKind::Events => &self.events,
            InspectorKind::Variables => &self.variables,
            InspectorKind::Images => &self.images,
            InspectorKind::Embeddings => &self.embeddings,
        }
    }
    /// A snapshot report, not a restorable archive; the exact filtered rows are exported.
    pub fn export(&self, kind: InspectorKind, query: &InspectorQuery) -> Result<Vec<u8>, String> {
        let rows = self.rows(kind);
        let matches = query.indices(rows);
        let records = matches.iter().map(|&i| &rows[i].record).collect::<Vec<_>>();
        let anchor = self
            .event_catalog
            .as_ref()
            .map(|catalog| crate::timeline::ContextAnchor {
                branch_id: catalog.selected.target.branch.0,
                through: catalog.selected.through,
            })
            .unwrap_or(self.fence.at);
        let mut value = json!({"format":"neuromita-character-inspection","version":1,"character":self.character,"anchor":anchor,"selection_generation":self.fence.selection.generation,"section":kind.key(),"snapshot_rows":rows.len(),"total_rows":if kind == InspectorKind::Images { self.image_total } else { rows.len() },"filter":{"column_filter":query.filter,"text":query.text,"column":query.column,"exact":query.exact,"case_sensitive":query.case_sensitive,"sort_column":query.sort_column,"descending":query.descending},"rows":records});
        if let Some(catalog) = &self.event_catalog {
            value["inspection_target"] = json!(catalog.selected.target);
        }
        let mut bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        if bytes.len() > EXPORT_LIMIT {
            return Err("Inspector export exceeds 8 MiB".into());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_events_retain_diagnostic_origin_without_exposing_hidden_links() {
        use crate::identity::{ActorId, RequestId};
        use crate::timeline::{
            ContextAnchor,
            domain::{
                ActorKey, BranchId, CausalLink, CausalRelation, CharacterOwner, EventDraft,
                EventKind, KnownEvent, SessionId, TimelineFact,
            },
            selection::TimelineSelection,
        };
        let session_id = SessionId::new();
        let branch_id = BranchId::new();
        let owner =
            CharacterOwner::primary(ActorKey::new(session_id, ActorId::new()), CharacterId::Kind);
        let fence = TimelineFence {
            selection: TimelineSelection {
                branch_id,
                generation: 1,
            },
            at: ContextAnchor {
                branch_id: branch_id.0,
                through: 3,
            },
        };
        let local = RequestId::new();
        let origin = RequestId::new();
        let hidden = EventId::new();
        let mut input = EventDraft::new(EventKind::PlayerMessage);
        input.payload.insert("request_id".into(), json!(local.0));
        let mut reply = EventDraft::new(EventKind::CharacterMessage);
        reply.payload.insert("request_id".into(), json!(local.0));
        reply
            .payload
            .insert("diagnostic_request_id".into(), json!(origin.0));
        for event_id in [hidden, input.id] {
            reply.links.push(CausalLink {
                relation: CausalRelation::ReplyTo,
                event_id,
            });
        }
        let known = |sequence, draft| KnownEvent {
            fact: TimelineFact {
                session_id,
                branch_id,
                sequence,
                draft,
            },
            learned_at: sequence,
        };
        let snapshot = {
            use crate::timeline::domain::inspection::*;
            let selected = EventSource {
                target: EventTarget {
                    owner,
                    branch: branch_id,
                    epoch: None,
                },
                through: 3,
                hardcore: false,
            };
            InspectorSnapshot::event_log(
                EventInspection {
                    catalog: EventCatalog {
                        sources: vec![selected],
                        selected,
                        active_branch: branch_id,
                    },
                    checkpoints: vec![CheckpointMarker {
                        event: EventId::new(),
                        branch: branch_id,
                        sequence: 2,
                    }],
                    events: vec![known(3, reply), known(1, input)],
                },
                fence,
            )
        };
        let rows = snapshot.rows(InspectorKind::Events);
        assert_eq!(rows[0].columns[3], local.to_string());
        assert_eq!(rows[2].columns[3], origin.to_string());
        assert_eq!(rows[2].record["request_id"], json!(local.0));
        assert_eq!(rows[2].record["diagnostic_request_id"], json!(origin.0));
        assert_eq!(rows[2].record["links"].as_array().unwrap().len(), 1);
        assert_eq!(rows[2].record["links"][0]["sequence"], 1);
        assert_eq!(rows[1].record["scope"], "branch");
        assert!(rows[1].record["learned_at"].is_null());
        assert_eq!(rows[1].columns[2], "");
        let export = snapshot
            .export(InspectorKind::Events, &Default::default())
            .unwrap();
        assert!(
            !String::from_utf8(export)
                .unwrap()
                .contains(&hidden.0.to_string())
        );
    }

    #[test]
    fn event_numbers_and_observation_steps_sort_numerically() {
        let row = |sequence: u64, learned: u64| InspectorRow {
            columns: [
                sequence.to_string(),
                String::new(),
                learned.to_string(),
                String::new(),
            ],
            record: json!({"sequence":sequence,"learned_at":learned}),
            image: None,
        };
        let rows = [row(10, 11), row(2, 12), row(3, 9)];
        let mut query = InspectorQuery {
            sort_column: Some(0),
            ..Default::default()
        };
        assert_eq!(query.indices(&rows), [1, 2, 0]);
        query.sort_column = Some(2);
        query.descending = true;
        assert_eq!(query.indices(&rows), [1, 0, 2]);
    }

    #[test]
    fn literal_column_search_and_stable_sort() {
        let row = |a: &str, b: &str| InspectorRow {
            columns: [a.into(), b.into(), String::new(), String::new()],
            record: Value::Null,
            image: None,
        };
        let rows = vec![
            row("Привет", "string"),
            row("ПРИВЕТ", "object"),
            row("привет!", "string"),
        ];
        let mut q = InspectorQuery {
            text: "привет".into(),
            column: Some(0),
            exact: true,
            sort_column: Some(1),
            ..Default::default()
        };
        assert_eq!(q.indices(&rows), [1, 0]);
        q.case_sensitive = true;
        assert!(q.indices(&rows).is_empty());
        q.case_sensitive = false;
        q.exact = false;
        q.descending = true;
        assert_eq!(q.indices(&rows), [0, 2, 1]);
        q.text = "object".into();
        q.column = None;
        assert_eq!(q.indices(&rows), [1]);
    }
}

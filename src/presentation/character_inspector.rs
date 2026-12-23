//! Trusted local inspection of canonical character data and derived cache metadata.
use crate::{
    character::{CharacterId, CharacterVariablesSnapshot},
    identity::EventId,
    knowledge::semantic_memory::EmbeddingCachePreview,
    request::TimelineFence,
    timeline::domain::{ProjectedMessage, TimelineMessagePart, parse_message_content},
};
use serde_json::{Value, json};

pub const IMAGE_LIMIT: usize = 2000;
pub const EXPORT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorKind {
    Variables,
    Images,
    Embeddings,
}
impl InspectorKind {
    pub fn key(self) -> &'static str {
        match self {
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
            result.sort_by(|&a, &b| {
                let a = normalize(&rows[a].columns[col]);
                let b = normalize(&rows[b].columns[col]);
                if self.descending {
                    b.cmp(&a)
                } else {
                    a.cmp(&b)
                }
            });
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
            variables,
            images,
            image_total,
            can_edit_captions: false,
            embeddings,
            embedding_error,
        }
    }
    pub fn rows(&self, kind: InspectorKind) -> &[InspectorRow] {
        match kind {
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
        let value = json!({"format":"neuromita-character-inspection","version":1,"character":self.character,"anchor":self.fence.at,"selection_generation":self.fence.selection.generation,"section":kind.key(),"snapshot_rows":rows.len(),"total_rows":if kind == InspectorKind::Images { self.image_total } else { rows.len() },"filter":{"column_filter":query.filter,"text":query.text,"column":query.column,"exact":query.exact,"case_sensitive":query.case_sensitive,"sort_column":query.sort_column,"descending":query.descending},"rows":records});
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

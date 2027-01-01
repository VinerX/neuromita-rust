//! Model-facing references are scoped to one character snapshot. Persistent IDs stay intact.
use super::{GenerationError, StructuredResponse, structured::ResponseMode};
use crate::memory::{MemoryId, MemoryKind, MemoryRecord, MemoryState};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) struct ResponseScope<'a> {
    pub mode: ResponseMode,
    pub records: &'a [MemoryRecord],
}

impl From<ResponseMode> for ResponseScope<'_> {
    fn from(mode: ResponseMode) -> Self {
        Self { mode, records: &[] }
    }
}

fn key(id: MemoryId) -> u32 {
    id.0.as_u128() as u32
}

pub(super) struct MemoryRefs<'a> {
    unique: HashMap<u32, Option<&'a MemoryRecord>>,
}

impl<'a> MemoryRefs<'a> {
    pub fn new(records: &'a [MemoryRecord]) -> Self {
        let mut unique = HashMap::new();
        for record in records {
            if record.kind == MemoryKind::Fact && record.state == MemoryState::Active {
                unique
                    .entry(key(record.id))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(record));
            }
        }
        Self { unique }
    }

    pub fn label(&self, id: MemoryId) -> String {
        let k = key(id);
        if matches!(self.unique.get(&k), Some(Some(record)) if record.id==id) {
            format!("m{k:08x}")
        } else {
            id.0.to_string()
        }
    }

    fn expand(&self, token: &str) -> Result<String, GenerationError> {
        let token = token.trim();
        if Uuid::parse_str(token).is_ok() {
            return Ok(token.to_owned());
        }
        let record = token
            .strip_prefix('m')
            .filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .and_then(|k| self.unique.get(&k).copied().flatten())
            .ok_or_else(|| {
                GenerationError::Response("unknown or ambiguous memory reference".into())
            })?;
        Ok(record.id.0.to_string())
    }

    // Only the ID fields are commands. Text after the first separator is literal.
    pub fn resolve(&self, response: &mut StructuredResponse) -> Result<(), GenerationError> {
        for row in response.memory_update.iter_mut().flatten() {
            if let Some((id, body)) = row.split_once('|') {
                *row = format!("{}|{body}", self.expand(id)?);
            }
        }
        for row in response.memory_delete.iter_mut().flatten() {
            *row = self.expand(row)?;
        }
        for row in response.memory_merge.iter_mut().flatten() {
            let (ids, body) = row.split_at(row.find(':').unwrap_or(row.len()));
            let ids = ids
                .split(',')
                .map(|id| self.expand(id))
                .collect::<Result<Vec<_>, _>>()?;
            *row = format!("{}{body}", ids.join(","));
        }
        Ok(())
    }
}

// Transform only metadata of the two owned knowledge formats, never chat messages.
pub(super) fn model_knowledge(text: &str, records: &[MemoryRecord]) -> String {
    enum Section {
        Other,
        Facts,
        History,
    }
    let mut section = Section::Other;
    let mut refs = None;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let (line, tail) = rest.split_at(rest.find('\n').map_or(rest.len(), |i| i + 1));
        match line.trim_end() {
            "[LONG-TERM MEMORY]" | "[ACTIVE MEMORY]" => section = Section::Facts,
            "[RETRIEVED TIMELINE EVIDENCE]" => section = Section::History,
            "[/LONG-TERM MEMORY]" | "[/ACTIVE MEMORY]" | "[/RETRIEVED TIMELINE EVIDENCE]" => {
                section = Section::Other
            }
            _ => match section {
                Section::History => {
                    if let Some((id, quoted)) = line
                        .strip_prefix("event=")
                        .and_then(|s| s.split_once(" text="))
                        && Uuid::parse_str(id).is_ok()
                        && quoted.starts_with('"')
                    {
                        out.push_str(quoted);
                        rest = tail;
                        continue;
                    }
                }
                Section::Facts => {
                    if let Some((raw, _)) = line.split_once(" (")
                        && let Ok(uuid) = Uuid::parse_str(raw)
                    {
                        let refs = refs.get_or_insert_with(|| MemoryRefs::new(records));
                        let id = MemoryId(uuid);
                        if let Some(Some(record)) = refs.unique.get(&key(id))
                            && record.id == id
                            && let Some((meta, _)) = line.split_once(": ")
                            && meta.starts_with(&format!("{raw} ({:?})", record.priority))
                            && let Some(after) =
                                rest[meta.len() + 2..].strip_prefix(&record.content)
                            && (after.starts_with('\n') || after.is_empty())
                        {
                            out.push_str(&refs.label(id));
                            out.push_str(&rest[raw.len()..rest.len() - after.len()]);
                            rest = after;
                            continue;
                        }
                    }
                }
                Section::Other => {}
            },
        }
        out.push_str(line);
        rest = tail;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fact(id: u128) -> MemoryRecord {
        serde_json::from_value(
            json!({"id":Uuid::from_u128(id),"priority":"normal","content":"original"}),
        )
        .unwrap()
    }
    #[test]
    fn references_reject_collisions_deleted_and_unknown_facts() {
        let mut records = [fact(1), fact((1 << 32) + 1), fact(2), fact(3)];
        records[2].state = MemoryState::Deleted;
        records[3].state = MemoryState::Forgotten;
        let refs = MemoryRefs::new(&records);
        for id in [
            "m00000001",
            "m00000002",
            "m00000003",
            "m00000004",
            "m1",
            "m0000000g",
        ] {
            assert!(refs.expand(id).is_err());
        }
        for r in &records[..2] {
            assert_eq!(refs.label(r.id), r.id.0.to_string());
        }
    }
    #[test]
    fn unresolved_fact_labels_keep_speech_without_partial_memory_writes() {
        let records = [fact(1), fact((1 << 32) + 1), fact(2)];
        for (field, command) in [
            ("memory_update", "m000000ff|replace"),
            ("memory_delete", "m00000001"),
            ("memory_merge", "m00000002,m000000ff:merged"),
        ] {
            let raw = json!({
                "segments": [{"text": "still here"}],
                "memory_add": ["normal|replacement"],
                "memory_delete": ["m00000002"],
                (field): [command]
            });
            for scope in [&records[..], &records[..2]] {
                let reply = StructuredResponse::parse_for(
                    &raw.to_string(),
                    ResponseScope {
                        mode: ResponseMode::Speech,
                        records: scope,
                    },
                )
                .unwrap();
                assert_eq!(&*reply.full_text(), "still here");
                assert!(reply.memory_add.is_none());
                assert!(reply.memory_update.is_none());
                assert!(reply.memory_delete.is_none());
                assert!(reply.memory_merge.is_none());
            }
        }
    }

    #[test]
    fn observation_with_an_unknown_target_still_fails() {
        let raw = json!({"segments":[{"text":"ok"}],"memory_delete":["m000000ff"]});
        assert!(
            StructuredResponse::parse_for(
                &raw.to_string(),
                ResponseScope {
                    mode: ResponseMode::GameMasterObservation,
                    records: &[fact(2)]
                },
            )
            .is_err()
        );
    }

    #[test]
    fn stale_label_cannot_bypass_other_response_checks() {
        let records = [fact(2)];
        for raw in [
            json!({"segments":[],"memory_delete":["m000000ff"]}),
            json!({"segments":[{"text":"ok","target":"unknown"}],"memory_delete":["m000000ff"]}),
        ] {
            assert!(
                StructuredResponse::parse_for(
                    &raw.to_string(),
                    ResponseScope {
                        mode: ResponseMode::Speech,
                        records: &records
                    },
                )
                .is_err()
            );
        }
    }

    #[test]
    fn only_operation_targets_expand_in_the_captured_scope() {
        let mut records = [fact(1), fact(2), fact(3), fact(4)];
        let raw=json!({"segments":[{"text":"m00000001"}],"memory_update":["m00000001|normal|keep m00000002"],"memory_delete":["m00000002"],"memory_merge":["m00000003,m00000004:tea:m00000001"]}).to_string();
        records.reverse();
        let response = StructuredResponse::parse_for(
            &raw,
            ResponseScope {
                mode: ResponseMode::Speech,
                records: &records,
            },
        )
        .unwrap();
        assert_eq!(&*response.full_text(), "m00000001");
        assert_eq!(
            response.memory_update.unwrap(),
            [format!("{}|normal|keep m00000002", Uuid::from_u128(1))]
        );
        assert_eq!(
            response.memory_delete.unwrap(),
            [Uuid::from_u128(2).to_string()]
        );
        assert_eq!(
            response.memory_merge.unwrap(),
            [format!(
                "{},{}:tea:m00000001",
                Uuid::from_u128(3),
                Uuid::from_u128(4)
            )]
        );
    }
}

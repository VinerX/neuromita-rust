//! Upgrade a complete stock RAG catalog only during prompt initialization.
use super::*;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Entry {
    priority: MemoryPriority,
    content: String,
    entities: Vec<String>,
    replacement: Option<String>,
}

fn rooms() -> &'static [Entry] {
    static TABLE: OnceLock<Vec<Entry>> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("room_lore_35bc6ab2c.json"))
            .expect("bundled room migration manifest")
    })
}

impl CharacterMemories {
    pub(crate) fn resolve_prompt(
        &self,
        commands: &[MemoryCommand],
        start: Option<u64>,
    ) -> Result<Vec<MemoryChange>, &'static str> {
        let catalog = rooms();
        if self.records.len() < catalog.len() || commands.len() < catalog.len() - 1 {
            return self.resolve_at_world_start(commands, start);
        }
        let targets: BTreeMap<_, _> = commands
            .iter()
            .filter_map(|command| match command {
                MemoryCommand::SeedFromPrompt {
                    priority: MemoryPriority::Normal,
                    content,
                    entities,
                    rag_only: true,
                    days_before_start: None,
                } => Some((content.as_str(), entities)),
                _ => None,
            })
            .collect();
        if !catalog.iter().all(|row| {
            row.replacement
                .as_deref()
                .is_none_or(|text| targets.get(text).copied() == Some(&row.entities))
        }) {
            return self.resolve_at_world_start(commands, start);
        }

        // Old archives lack a seed-origin field. Never infer one from a single matching phrase.
        let mut records = BTreeMap::new();
        for record in self
            .records
            .values()
            .filter(|r| r.kind == MemoryKind::RagOnly)
        {
            records
                .entry(record.content.as_str())
                .or_insert_with(Vec::new)
                .push(record);
        }
        let legacy = catalog.iter().all(|row| {
            records.contains_key(row.content.as_str())
                || row
                    .replacement
                    .as_deref()
                    .is_some_and(|text| records.contains_key(text))
        });
        if !legacy {
            return self.resolve_at_world_start(commands, start);
        }
        let mut upgraded = self.clone();
        let mut changes = Vec::new();
        let mut skip = BTreeSet::new();
        for row in catalog {
            let target = row.replacement.as_deref();
            if let Some(text) = target.filter(|text| records.contains_key(*text)) {
                skip.insert(text);
            }
            let Some([old]) = records.get(row.content.as_str()).map(Vec::as_slice) else {
                continue;
            };
            if old.protected
                || old.state != MemoryState::Active
                || old.priority != row.priority
                || old.entities != row.entities
                || old.expires_at_unix_ms.is_some()
                || old.lore_date.is_some()
            {
                skip.extend(target);
                continue;
            }
            let mut record = (*old).clone();
            match target {
                Some(text) if text == row.content || !records.contains_key(text) => {
                    record.content = text.to_owned();
                    record.priority = MemoryPriority::Normal;
                    skip.insert(text);
                }
                // The old entry is superseded or absent from the current catalog.
                _ => record.state = MemoryState::Forgotten,
            }
            let change = MemoryChange::Upsert(record);
            upgraded.apply_committed(&change)?;
            changes.push(change);
        }
        upgraded.ensure_unique()?;
        let remaining: Vec<_> = commands.iter().filter(|cmd| !matches!(cmd,
            MemoryCommand::SeedFromPrompt { content, rag_only: true, .. } if skip.contains(content.as_str())
        )).cloned().collect();
        changes.extend(upgraded.resolve_at_world_start(&remaining, start)?);
        if changes.len() > MAX_MEMORY_EDIT_CHANGES {
            return Err("upgraded prompt exceeds memory change limit");
        }
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock() -> (CharacterMemories, Vec<MemoryCommand>) {
        let mut book = CharacterMemories::default();
        for row in rooms() {
            let mut record = MemoryRecord::fact(MemoryId::new(), row.priority, &row.content);
            record.kind = MemoryKind::RagOnly;
            record.entities = row.entities.clone();
            book.apply_committed(&MemoryChange::Upsert(record)).unwrap();
        }
        let commands = include_str!("../../Prompts/Common/InitialMemories/rooms_knowledge.script")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .map(|line| {
                let (content, entities) = line
                    .strip_prefix("SEED_RAG_MEMORY Normal | ")
                    .unwrap()
                    .split_once(" ENTITIES ")
                    .unwrap();
                MemoryCommand::SeedFromPrompt {
                    priority: MemoryPriority::Normal,
                    content: content.into(),
                    rag_only: true,
                    entities: entities.split(',').map(|e| e.trim().to_owned()).collect(),
                    days_before_start: None,
                }
            })
            .collect();
        (book, commands)
    }

    #[test]
    fn stock_rooms_upgrade_once_and_retain_identity_and_personal_facts() {
        let (mut book, commands) = stock();
        assert_eq!(commands.len(), 44);
        let personal =
            MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, &rooms()[0].content);
        book.apply_committed(&MemoryChange::Upsert(personal.clone()))
            .unwrap();
        let before = book.clone();
        let changes = book.resolve_prompt(&commands, None).unwrap();
        assert_eq!(changes.len(), 45);
        for change in changes {
            book.apply_committed(&change).unwrap();
        }
        assert_eq!(book.records.len(), 46);
        assert_eq!(book.list(), [personal]);
        for row in rooms() {
            let old = before
                .records
                .values()
                .find(|r| r.kind == MemoryKind::RagOnly && r.content == row.content)
                .unwrap();
            let updated = &book.records[&old.id];
            assert_eq!(updated.entities, old.entities);
            if let Some(text) = &row.replacement {
                assert_eq!(&updated.content, text);
                assert_eq!(updated.priority, MemoryPriority::Normal);
                assert_eq!(updated.state, MemoryState::Active);
            } else {
                assert_eq!(updated.state, MemoryState::Forgotten);
            }
            assert_ne!(before.source_revision(old.id), book.source_revision(old.id));
        }
        assert!(book.resolve_prompt(&commands, None).unwrap().is_empty());
    }

    #[test]
    fn custom_catalog_and_protected_entries_are_not_rewritten() {
        let (mut book, commands) = stock();
        let protected = book
            .records
            .values_mut()
            .find(|r| r.content == rooms()[0].content)
            .unwrap();
        protected.protected = true;
        let saved = protected.clone();
        let custom = book
            .resolve_prompt(&commands[..commands.len() - 1], None)
            .unwrap();
        assert!(custom.iter().all(|change| !matches!(change,
            MemoryChange::Upsert(r) if book.records.contains_key(&r.id) && r.content != book.records[&r.id].content
        )));
        for change in book.resolve_prompt(&commands, None).unwrap() {
            book.apply_committed(&change).unwrap();
        }
        assert_eq!(book.records[&saved.id], saved);
        assert_eq!(book.records.len(), 45);
        assert!(book.resolve_prompt(&commands, None).unwrap().is_empty());
    }
}

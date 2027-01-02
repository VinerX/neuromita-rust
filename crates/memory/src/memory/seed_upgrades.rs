//! Reconcile complete stock catalogs only at prompt initialization.
use super::*;
use std::sync::OnceLock;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    priority: MemoryPriority,
    content: String,
    entities: Vec<String>,
    replacement: Option<String>,
    #[serde(default)]
    target_priority: MemoryPriority,
    target_entities: Option<Vec<String>>,
}

impl Entry {
    fn target_entities(&self) -> &[String] {
        self.target_entities.as_deref().unwrap_or(&self.entities)
    }

    fn matches_source(&self, record: &MemoryRecord) -> bool {
        !record.protected
            && record.state == MemoryState::Active
            && record.priority == self.priority
            && record.entities == self.entities
            && record.expires_at_unix_ms.is_none()
            && record.lore_date.is_none()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lore {
    world: Vec<Entry>,
    mitas: Vec<Entry>,
    home: Vec<Entry>,
    canonical: Vec<Entry>,
    crazy: Vec<Entry>,
}

fn rooms() -> &'static [Entry] {
    static TABLE: OnceLock<Vec<Entry>> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("room_lore_35bc6ab2c.json"))
            .expect("bundled room migration manifest")
    })
}

fn catalogs() -> [(bool, &'static [Entry]); 6] {
    static TABLE: OnceLock<Lore> = OnceLock::new();
    let lore = TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("world_lore_525c0b8cc.json"))
            .expect("bundled world migration manifest")
    });
    [
        (true, rooms()),
        (true, &lore.world),
        (true, &lore.mitas),
        (true, &lore.crazy),
        (false, &lore.home),
        (false, &lore.canonical),
    ]
}

impl CharacterMemories {
    pub fn resolve_prompt(
        &self,
        commands: &[MemoryCommand],
        start: Option<u64>,
    ) -> Result<Vec<MemoryChange>, &'static str> {
        if self.records.is_empty() {
            return self.resolve_at_world_start(commands, start);
        }
        let targets: BTreeMap<_, _> = commands
            .iter()
            .filter_map(|command| match command {
                MemoryCommand::SeedFromPrompt {
                    priority,
                    content,
                    entities,
                    rag_only,
                    days_before_start: None,
                } => Some((
                    (*rag_only, content.as_str()),
                    (*priority, entities.as_slice()),
                )),
                _ => None,
            })
            .collect();

        let mut records = BTreeMap::new();
        for record in self.records.values() {
            let rag = match record.kind {
                MemoryKind::Fact => false,
                MemoryKind::RagOnly => true,
                MemoryKind::Island(_) => continue,
            };
            records
                .entry((rag, record.content.as_str()))
                .or_insert_with(Vec::new)
                .push(record);
        }
        let mut changes = Vec::new();
        let mut skip = BTreeSet::new();
        for (rag, catalog) in catalogs() {
            // Archives lack provenance. Require both the old group and its complete
            // replacement, including the destination metadata, before changing a row.
            if !catalog.iter().all(|row| {
                let target = row.replacement.as_deref();
                target.is_none_or(|text| {
                    targets.get(&(rag, text)).copied()
                        == Some((row.target_priority, row.target_entities()))
                }) && (records.contains_key(&(rag, row.content.as_str()))
                    || target.is_some_and(|text| records.contains_key(&(rag, text))))
            }) {
                continue;
            }
            for row in catalog {
                let target = row.replacement.as_deref();
                if let Some(text) = target {
                    // Current SEED_MEMORY facts still follow normal initialization after
                    // capacity eviction. Never revive retired lore or edited records.
                    let reseed = !rag
                        && !records.contains_key(&(true, text))
                        && matches!(records.get(&(false, text)).map(Vec::as_slice),
                            Some([record]) if record.state == MemoryState::Forgotten
                                && !record.protected
                                && record.priority == row.target_priority
                                && record.entities == row.target_entities()
                                && record.expires_at_unix_ms.is_none()
                                && record.lore_date.is_none());
                    if !reseed {
                        skip.insert((rag, text));
                    }
                }
                let Some([old]) = records.get(&(rag, row.content.as_str())).map(Vec::as_slice)
                else {
                    continue;
                };
                if !row.matches_source(old) {
                    continue;
                }
                let mut record = (*old).clone();
                match target {
                    Some(text) if text == row.content || !records.contains_key(&(rag, text)) => {
                        record.content = text.to_owned();
                        record.priority = row.target_priority;
                        record.entities = row.target_entities().to_vec();
                    }
                    _ => record.state = MemoryState::Forgotten,
                }
                if record != **old {
                    changes.push(MemoryChange::Upsert(record));
                }
            }
        }
        if skip.is_empty() && changes.is_empty() {
            return self.resolve_at_world_start(commands, start);
        }
        let mut upgraded = self.clone();
        for change in &changes {
            upgraded.apply_committed(change)?;
        }
        upgraded.ensure_unique()?;
        let remaining: Vec<_> = commands
            .iter()
            .filter(|cmd| {
                !matches!(cmd,
                    MemoryCommand::SeedFromPrompt { content, rag_only, days_before_start: None, .. }
                        if skip.contains(&(*rag_only, content.as_str()))
                )
            })
            .cloned()
            .collect();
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

    #[test]
    fn protected_rag_priority_change_does_not_abort_prompt_initialization() {
        let seed = |text: &str| MemoryCommand::SeedFromPrompt {
            priority: MemoryPriority::High,
            content: text.into(),
            entities: Vec::new(),
            rag_only: true,
            days_before_start: None,
        };
        for protected in [true, false] {
            let mut book = CharacterMemories::default();
            let mut saved = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "saved");
            saved.kind = MemoryKind::RagOnly;
            saved.protected = protected;
            book.apply_committed(&MemoryChange::Upsert(saved.clone()))
                .unwrap();
            let commands = [seed("saved"), seed("independent")];
            let changes = book.resolve_prompt(&commands, None).unwrap();
            for change in changes {
                book.apply_committed(&change).unwrap();
            }
            if !protected {
                saved.priority = MemoryPriority::High;
            }
            assert_eq!(book.records[&saved.id], saved);
            assert_eq!(book.records.len(), 2);
            assert!(book.resolve_prompt(&commands, None).unwrap().is_empty());
        }
    }

    #[test]
    fn retained_visibility_wins_without_blocking_unrelated_seeds() {
        let seed = |text: &str, rag_only| MemoryCommand::SeedFromPrompt {
            priority: MemoryPriority::High,
            content: text.into(),
            entities: Vec::new(),
            rag_only,
            days_before_start: None,
        };
        for rag in [true, false] {
            let mut book = CharacterMemories::default();
            let mut saved = MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, "saved");
            if rag {
                saved.kind = MemoryKind::RagOnly;
            }
            saved.protected = true;
            book.apply_committed(&MemoryChange::Upsert(saved.clone()))
                .unwrap();
            let commands = [seed("saved", !rag), seed("independent", false)];
            let changes = book.resolve_prompt(&commands, None).unwrap();
            assert_eq!(changes.len(), 1);
            book.apply_committed(&changes[0]).unwrap();
            assert_eq!(book.records[&saved.id], saved);
            assert_eq!(book.records.len(), 2);
            assert!(book.resolve_prompt(&commands, None).unwrap().is_empty());
        }
        assert!(
            CharacterMemories::default()
                .resolve_prompt(&[seed("new", false), seed("new", true)], None)
                .is_err()
        );
    }

    fn stock() -> (CharacterMemories, Vec<MemoryCommand>) {
        let mut book = CharacterMemories::default();
        for row in rooms() {
            let mut record = MemoryRecord::fact(MemoryId::new(), row.priority, &row.content);
            record.kind = MemoryKind::RagOnly;
            record.entities = row.entities.clone();
            book.apply_committed(&MemoryChange::Upsert(record)).unwrap();
        }
        let commands =
            include_str!("../../../../Prompts/Common/InitialMemories/rooms_knowledge.script")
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
    fn stock_lore_catalogs_reconcile_together_without_losing_metadata_or_user_history() {
        let mut book = CharacterMemories::default();
        let mut commands = Vec::new();
        let mut targets = BTreeMap::new();
        for (rag, rows) in catalogs() {
            for row in rows {
                let mut record = MemoryRecord::fact(MemoryId::new(), row.priority, &row.content);
                if rag {
                    record.kind = MemoryKind::RagOnly;
                }
                record.entities = row.entities.clone();
                targets.insert(record.id, row);
                book.apply_committed(&MemoryChange::Upsert(record)).unwrap();
                if let Some(text) = &row.replacement {
                    commands.push(MemoryCommand::SeedFromPrompt {
                        priority: row.target_priority,
                        content: text.clone(),
                        entities: row.target_entities().to_vec(),
                        rag_only: rag,
                        days_before_start: None,
                    });
                }
            }
        }
        let personal = MemoryRecord::fact(
            MemoryId::new(),
            MemoryPriority::High,
            "Personal kitchen note",
        );
        book.apply_committed(&MemoryChange::Upsert(personal.clone()))
            .unwrap();
        let changes = book.resolve_prompt(&commands, None).unwrap();
        assert_eq!(changes.len(), 45 + 4 + 3 + 18 + 2 + 15 + 3 + 2);
        for change in changes {
            book.apply_committed(&change).unwrap();
        }
        assert_eq!(book.records.len(), targets.len() + 1);
        assert_eq!(book.records[&personal.id], personal);
        for (id, row) in targets {
            let current = &book.records[&id];
            if let Some(text) = &row.replacement {
                assert_eq!(&current.content, text);
                assert_eq!(current.priority, row.target_priority);
                assert_eq!(current.entities, row.target_entities());
                assert_eq!(current.state, MemoryState::Active);
            } else {
                assert_eq!(current.state, MemoryState::Forgotten);
            }
        }
        assert!(book.resolve_prompt(&commands, None).unwrap().is_empty());
    }

    #[test]
    fn current_stock_facts_reseed_after_forgetting_without_reviving_user_edits() {
        let (_, catalog) = catalogs().into_iter().find(|(rag, _)| !rag).unwrap();
        let commands: Vec<_> = catalog
            .iter()
            .filter_map(|row| {
                Some(MemoryCommand::SeedFromPrompt {
                    priority: row.target_priority,
                    content: row.replacement.clone()?,
                    entities: row.target_entities().to_vec(),
                    rag_only: false,
                    days_before_start: None,
                })
            })
            .collect();
        let mut book = CharacterMemories::default();
        for change in book.resolve_prompt(&commands, None).unwrap() {
            book.apply_committed(&change).unwrap();
        }
        let originals = book.list();
        for (i, mut record) in originals.iter().take(4).cloned().enumerate() {
            record.state = MemoryState::Forgotten;
            match i {
                1 => record.state = MemoryState::Deleted,
                3 => record.entities.push("custom".into()),
                _ => {}
            }
            book.apply_committed(&MemoryChange::Upsert(record)).unwrap();
        }
        book.apply_committed(&MemoryChange::SetProtection {
            id: originals[2].id,
            protected: true,
        })
        .unwrap();
        let mut full = book.clone();
        for n in full.list().len()..MAX_ACTIVE_FACTS {
            let item =
                MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, format!("item {n}"));
            full.apply_committed(&MemoryChange::Upsert(item)).unwrap();
        }
        assert!(full.resolve_prompt(&commands, None).unwrap().is_empty());
        let changes = book.resolve_prompt(&commands, None).unwrap();
        assert_eq!(changes, [MemoryChange::Upsert(originals[0].clone())]);
        book.apply_committed(&changes[0]).unwrap();
        assert!(book.resolve_prompt(&commands, None).unwrap().is_empty());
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

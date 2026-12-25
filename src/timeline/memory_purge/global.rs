use super::*;
use crate::{
    memory::MemoryCommand,
    timeline::{TimelineFence, domain},
};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalAction {
    ResetHistories,
    PurgeDeleted,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GlobalReview {
    fence: TimelineFence,
    action: GlobalAction,
    messages: usize,
    memories: usize,
    protected: usize,
    characters: usize,
}

impl GlobalReview {
    pub fn action(&self) -> GlobalAction {
        self.action
    }
    pub fn messages(&self) -> usize {
        self.messages
    }
    pub fn memories(&self) -> usize {
        self.memories
    }
    pub fn protected(&self) -> usize {
        self.protected
    }
    pub fn characters(&self) -> usize {
        self.characters
    }
    pub fn can_apply(&self) -> bool {
        self.action == GlobalAction::ResetHistories || self.memories != 0
    }
}

pub(crate) struct GlobalBatch {
    review: GlobalReview,
    groups: Vec<MemoryPurgePreview>,
    drafts: Vec<EventDraft>,
}

impl SessionTimeline {
    fn assert_global_maintenance(&self) -> Result<(), TimelineError> {
        self.assert_sandbox_write()?;
        // The independent Sandbox stays writable while Unity owns Hardcore.
        #[cfg(feature = "sqlite-system")]
        if let Some(repository) = &self.selection_repository
            && repository.is_sandbox_view()
        {
            return Err(TimelineError::Invalid(
                "global maintenance requires the main Sandbox timeline",
            ));
        }
        Ok(())
    }

    pub(crate) fn review_global(
        &self,
        action: GlobalAction,
    ) -> Result<GlobalReview, TimelineError> {
        self.global_batch(action, false).map(|batch| batch.review)
    }

    pub(crate) fn prepare_global(
        &self,
        approved: GlobalReview,
    ) -> Result<GlobalBatch, TimelineError> {
        if !approved.can_apply()
            || self.anchor() != approved.fence.at
            || self.selection() != approved.fence.selection
        {
            return Err(TimelineError::ConcurrentWrite);
        }
        let batch = self.global_batch(approved.action, true)?;
        if batch.review != approved {
            return Err(TimelineError::ConcurrentWrite);
        }
        Ok(batch)
    }

    fn global_batch(
        &self,
        action: GlobalAction,
        prepare: bool,
    ) -> Result<GlobalBatch, TimelineError> {
        self.assert_global_maintenance()?;
        let fence = TimelineFence {
            at: self.anchor(),
            selection: self.selection(),
        };
        let facts = self.store.world(self.branch)?;
        let reset = action == GlobalAction::ResetHistories;
        let mut review = GlobalReview {
            fence,
            action,
            messages: if reset {
                domain::launcher_messages(&facts).len()
            } else {
                0
            },
            memories: 0,
            protected: 0,
            characters: 0,
        };
        let mut drafts = Vec::new();
        let mut groups = Vec::new();
        for character in CharacterId::ALL {
            let book =
                crate::timeline::character_projection::character_memories_at(&facts, character)?;
            let records: Vec<_> = book
                .all()
                .into_iter()
                .filter(|r| {
                    if r.protected {
                        review.protected += 1;
                        return false;
                    }
                    (r.state != MemoryState::Deleted) == reset
                })
                .collect();
            review.memories += records.len();
            if reset || !records.is_empty() {
                review.characters += 1;
            }
            if !prepare || records.is_empty() {
                continue;
            }
            if !reset {
                for chunk in records.chunks(MAX_PURGE_RECORDS) {
                    groups.push(MemoryPurgePreview {
                        character,
                        selection: fence.selection,
                        anchor: fence.at,
                        records: chunk.to_vec(),
                    });
                }
            }
            let commands = records
                .iter()
                .map(|record| {
                    if reset {
                        MemoryCommand::SoftDelete { id: record.id }
                    } else {
                        MemoryCommand::Delete { id: record.id }
                    }
                })
                .collect::<Vec<_>>();
            for change in book.resolve(&commands).map_err(TimelineError::Invalid)? {
                let mut event = EventDraft::new(EventKind::CharacterMemoryChanged);
                event.actor = Some(character.to_string());
                event.observers.insert(character);
                event.payload.insert("change".into(), json!(change));
                drafts.push(event);
            }
        }
        if reset && prepare {
            let mut event = EventDraft::new(EventKind::CharacterContextReset);
            event.observers.extend(CharacterId::ALL);
            event.payload.insert("all_characters".into(), json!(true));
            drafts.push(event);
        }
        Ok(GlobalBatch {
            review,
            groups,
            drafts,
        })
    }
}

impl GlobalBatch {
    pub(crate) fn apply(
        self,
        timeline: &std::sync::Mutex<SessionTimeline>,
        root: &Path,
    ) -> Result<Option<PathBuf>, String> {
        {
            let owner = timeline.lock().map_err(|_| "Timeline unavailable")?;
            self.validate(&owner).map_err(|e| e.to_string())?;
        }
        let backup = if self.groups.is_empty() {
            None
        } else {
            let parent = root.join("Backups").join("Memory");
            std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
            let dir = parent.join(uuid::Uuid::new_v4().to_string());
            std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
            for (index, group) in self.groups.iter().enumerate() {
                let file = dir.join(format!("{}-{index}.json", group.character));
                let payload =
                    serde_json::to_vec_pretty(&group.backup()).map_err(|e| e.to_string())?;
                crate::timeline::storage::memory_backup::persist_exclusive_backup(&file, &payload)
                    .map_err(|e| e.to_string())?;
            }
            Some(dir)
        };
        let timeline = &mut *timeline.lock().map_err(|_| "Timeline unavailable")?;
        self.commit(timeline).map_err(|e| e.to_string())?;
        Ok(backup)
    }

    fn validate(&self, timeline: &SessionTimeline) -> Result<(), TimelineError> {
        timeline.assert_global_maintenance()?;
        let fence = self.review.fence;
        timeline.assert_selection(fence.selection)?;
        if timeline.anchor() != fence.at {
            return Err(TimelineError::ConcurrentWrite);
        }
        Ok(())
    }

    fn commit(self, timeline: &mut SessionTimeline) -> Result<(), TimelineError> {
        self.validate(timeline)?;
        let fence = self.review.fence;
        let reset = self.review.action == GlobalAction::ResetHistories;
        timeline.store.append_sandbox(
            timeline.branch,
            fence.at.through,
            &format!("global-maintenance:{}", uuid::Uuid::new_v4()),
            json!({"reset":reset,"memories":self.review.memories}),
            self.drafts,
            AppendGuard {
                selection_generation: fence.selection.generation,
                context: None,
                accepted_reply_revision: None,
            },
        )?;
        for character in CharacterId::ALL {
            if reset {
                let epoch = timeline.anchor().through;
                timeline.context_updates[&character].send_replace(epoch);
            }
            if reset || self.groups.iter().any(|g| g.character == character) {
                timeline.notify_memory_changed(character);
            }
        }
        Ok(())
    }
}

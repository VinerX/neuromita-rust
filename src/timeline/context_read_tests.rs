use super::*;
use domain::{BranchInfo, CharacterOwner, KnownEvent, TimelineError, TimelineFact};
use serde_json::Value;
use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Counted {
    inner: RefCell<TimelineStore>,
    reads: Arc<AtomicUsize>,
    append_after_head: RefCell<Option<(BranchId, EventDraft)>>,
}

impl TimelineRepository for Counted {
    fn create_session(
        &mut self,
        session: SessionId,
        root: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::create_session(self.inner.get_mut(), session, root)
    }
    fn owners(&self, session: SessionId) -> Result<Vec<CharacterOwner>, TimelineError> {
        Ok(TimelineStore::owners(&self.inner.borrow(), session).to_vec())
    }
    fn bind_owner(&mut self, owner: CharacterOwner) -> Result<(), TimelineError> {
        TimelineStore::bind_owner(self.inner.get_mut(), owner)
    }
    fn ensure_primary_owner(
        &mut self,
        session: SessionId,
        template: CharacterId,
    ) -> Result<CharacterOwner, TimelineError> {
        TimelineStore::ensure_primary_owner(self.inner.get_mut(), session, template)
    }
    fn branch(&self, id: BranchId) -> Result<BranchInfo, TimelineError> {
        let observed = TimelineStore::branch(&self.inner.borrow(), id)?;
        if let Some((branch, draft)) = self.append_after_head.borrow_mut().take() {
            assert_eq!(branch, id);
            self.inner.borrow_mut().append(
                branch,
                observed.head_sequence,
                "concurrent-reset",
                json!({}),
                vec![draft],
            )?;
        }
        Ok(observed)
    }
    fn world(&self, id: BranchId) -> Result<Vec<TimelineFact>, TimelineError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        TimelineStore::world(&self.inner.borrow(), id)
    }
    fn regenerate_admission_branches(
        &self,
        session: SessionId,
        character: CharacterId,
    ) -> Result<Vec<BranchId>, TimelineError> {
        self.inner
            .borrow()
            .regenerate_admission_branches(session, character)
    }
    fn event(&self, branch: BranchId, id: EventId) -> Result<TimelineFact, TimelineError> {
        TimelineStore::event(&self.inner.borrow(), branch, id)
    }
    fn append(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        TimelineStore::append(
            self.inner.get_mut(),
            branch,
            expected_head,
            key,
            command,
            drafts,
        )
    }
    fn append_guarded(
        &mut self,
        branch: BranchId,
        expected_head: u64,
        key: &str,
        command: Value,
        drafts: Vec<EventDraft>,
        guard: AppendGuard,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.inner
            .get_mut()
            .append_guarded(branch, expected_head, key, command, drafts, guard)
    }
    fn context_epoch_at(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<u64, TimelineError> {
        TimelineStore::context_epoch_at(&self.inner.borrow(), branch, character, through)
    }
    fn fork(
        &mut self,
        parent: BranchId,
        checkpoint: EventId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::fork(self.inner.get_mut(), parent, checkpoint, child)
    }
    fn fork_at_player_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::fork_at_player_input(self.inner.get_mut(), parent, input, character, child)
    }
    fn fork_at_regenerate_input(
        &mut self,
        parent: BranchId,
        input: EventId,
        character: CharacterId,
        child: BranchId,
        receipt: &RegenerateAdmissionReceipt,
    ) -> Result<BranchInfo, TimelineError> {
        TimelineStore::fork_at_regenerate_input(
            self.inner.get_mut(),
            parent,
            input,
            character,
            child,
            receipt,
        )
    }
    fn view(
        &self,
        branch: BranchId,
        character: CharacterId,
        through: Option<u64>,
    ) -> Result<Vec<KnownEvent>, TimelineError> {
        TimelineStore::view(&self.inner.borrow(), branch, character, through)
    }
    fn knows(
        &self,
        branch: BranchId,
        character: CharacterId,
        event: EventId,
        through: Option<u64>,
    ) -> Result<bool, TimelineError> {
        TimelineStore::knows(&self.inner.borrow(), branch, character, event, through)
    }
}

#[test]
fn context_uses_one_prefix_read_for_history_state_and_memory() {
    let mut timeline = SessionTimeline::new();
    let branch = timeline.branch;
    let mut inner = TimelineStore::new();
    inner.create_session(timeline.session(), branch).unwrap();
    let mut observed = EventDraft::new(EventKind::CharacterObservation);
    observed.actor = Some("Crazy".into());
    observed.observers.insert(CharacterId::Crazy);
    observed
        .payload
        .insert("content".into(), json!("known event"));
    let mut memory = EventDraft::new(EventKind::CharacterMemoryChanged);
    memory.actor = Some("Crazy".into());
    memory.observers.insert(CharacterId::Crazy);
    memory.payload.insert(
        "change".into(),
        json!(crate::memory::MemoryChange::Upsert(
            crate::memory::MemoryRecord {
                entities: Vec::new(),
                id: crate::memory::MemoryId::new(),
                priority: crate::memory::MemoryPriority::High,
                content: "known memory".into(),
                kind: crate::memory::MemoryKind::Fact,
                state: crate::memory::MemoryState::Active,
                protected: false,
                expires_at_unix_ms: None,
            }
        )),
    );
    let mut private = EventDraft::new(EventKind::CharacterObservation);
    private.actor = Some("Kind".into());
    private.observers.insert(CharacterId::Kind);
    private
        .payload
        .insert("content".into(), json!("private event"));
    inner
        .append(
            branch,
            0,
            "setup",
            json!({}),
            vec![observed, memory, private],
        )
        .unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    timeline.store = Box::new(Counted {
        inner: RefCell::new(inner),
        append_after_head: RefCell::new(None),
        reads: Arc::clone(&reads),
    });
    let capture = timeline
        .capture_context(CharacterId::Crazy, ContextPosition::Latest)
        .unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert_eq!(capture.history.at.through, 3);
    assert_eq!(capture.state.accepted_replies, 0);
    assert_eq!(capture.memories.list()[0].content, "known memory");
    let rendered = format!("{:?}", capture.view.context_entries());
    assert!(rendered.contains("known event"));
    assert!(!rendered.contains("private event"));
}

#[cfg(not(feature = "sqlite-system"))]
#[test]
fn persistent_timeline_never_falls_back_to_transient_storage() {
    let result = SessionTimeline::from_config(TimelineConfig::Persistent {
        database: "unused.sqlite3".into(),
    });
    assert!(matches!(result, Err(TimelineError::Storage(_))));
}

#[test]
fn actor_context_cannot_read_past_its_first_observed_branch_head() {
    fn capture_during_reset(
        through: Option<u64>,
    ) -> (
        Result<selection::ActorContextSnapshot, TimelineError>,
        usize,
    ) {
        let session = SessionId::new();
        let branch = BranchId::new();
        let mut inner = TimelineStore::new();
        inner.create_session(session, branch).unwrap();
        let owner = inner
            .ensure_primary_owner(session, CharacterId::Crazy)
            .unwrap()
            .key();
        let mut workspace = selection::SessionWorkspace::default();
        workspace.select(&inner, branch, None).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let store = Counted {
            inner: RefCell::new(inner),
            reads: Arc::clone(&reads),
            append_after_head: RefCell::new(Some((
                branch,
                EventDraft::actor_context_reset(owner.actor),
            ))),
        };

        let result = workspace.capture_actor_context(&store, owner, through, None);
        let prefix_reads = reads.load(Ordering::Relaxed);
        assert_eq!(store.branch(branch).unwrap().head_sequence, 1);
        assert_eq!(
            store.actor_context_epoch_at(branch, owner, None).unwrap(),
            1
        );
        (result, prefix_reads)
    }

    let (beyond_initial_head, reads) = capture_during_reset(Some(1));
    assert_eq!(
        beyond_initial_head,
        Err(TimelineError::Invalid("read position exceeds branch head"))
    );
    assert_eq!(reads, 0);

    for through in [None, Some(0)] {
        let (snapshot, reads) = capture_during_reset(through);
        let version = snapshot.unwrap().read_version();
        assert_eq!(version.anchor.through, 0);
        assert_eq!(version.branch_head, 0);
        assert_eq!(version.knowledge_epoch, 0);
        assert_eq!(reads, 1);
    }
}

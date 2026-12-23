use neuromita::presentation::SpeechDraftSnapshot;

pub(in crate::desktop) struct ComposerUi {
    editor: rune::TextEdit,
    generation: u64,
    sync: DraftSync,
}

impl Default for ComposerUi {
    fn default() -> Self {
        Self {
            editor: rune::TextEdit::new(""),
            sync: DraftSync::default(),
            generation: 0,
        }
    }
}

impl ComposerUi {
    pub fn editor(&self) -> &rune::TextEdit {
        &self.editor
    }
    pub fn editor_mut(&mut self) -> &mut rune::TextEdit {
        &mut self.editor
    }
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }
    fn advance_generation(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("draft generation exhausted");
    }

    pub fn reset_selection(&mut self) {
        self.sync.reset_selection();
        self.advance_generation();
    }
    pub fn clear_selection_editor(&mut self) {
        self.editor.replace_text("");
        self.advance_generation();
    }
    pub fn begin(&mut self) -> (u64, String) {
        self.advance_generation();
        (self.sync.begin(), self.editor.text.clone())
    }
    pub fn awaiting(&self, ticket: u64) -> bool {
        self.sync.awaiting(ticket)
    }
    pub fn rejected(&self) -> bool {
        self.sync.rejected()
    }
    pub fn rejected_generation(&self) -> Option<u64> {
        self.rejected().then_some(self.generation)
    }
    pub fn reject(&mut self, ticket: u64) {
        self.sync.reject(ticket);
    }
    pub fn observe(&mut self, snapshot: SpeechDraftSnapshot) -> bool {
        let text = self.sync.observe(snapshot);
        self.replace_observed(text)
    }
    pub fn acknowledge(&mut self, ticket: u64, receipt: SpeechDraftSnapshot) -> bool {
        let text = self.sync.acknowledge(ticket, receipt);
        self.replace_observed(text)
    }
    fn replace_observed(&mut self, text: Option<String>) -> bool {
        if let Some(text) = text.filter(|text| *text != self.editor.text) {
            self.editor.replace_text(text);
            self.advance_generation();
            true
        } else {
            false
        }
    }
    pub(super) fn clear_sent(&mut self, text: &str, generation: u64) -> bool {
        if self.generation != generation || self.editor.text != text {
            return false;
        }
        self.editor.replace_text("");
        self.advance_generation();
        true
    }
}

#[derive(Default)]
struct DraftSync {
    ticket: u64,
    pending: Option<u64>,
    revision: Option<u64>,
    deferred: Option<SpeechDraftSnapshot>,
    rejected: bool,
}

impl DraftSync {
    pub fn reset_selection(&mut self) {
        let ticket = self.ticket;
        *self = Self {
            ticket,
            ..Self::default()
        };
    }

    pub fn begin(&mut self) -> u64 {
        self.ticket = self.ticket.checked_add(1).expect("draft ticket exhausted");
        self.pending = Some(self.ticket);
        self.rejected = false;
        self.ticket
    }

    pub fn awaiting(&self, ticket: u64) -> bool {
        self.pending == Some(ticket)
    }

    pub fn rejected(&self) -> bool {
        self.rejected
    }

    pub fn reject(&mut self, ticket: u64) {
        if self.awaiting(ticket) {
            self.pending = None;
            self.rejected = true;
        }
    }

    pub fn observe(&mut self, snapshot: SpeechDraftSnapshot) -> Option<String> {
        if self.revision.is_some_and(|r| snapshot.revision <= r) {
            return None;
        }
        if self.pending.is_some() || self.rejected {
            if self
                .deferred
                .as_ref()
                .is_none_or(|old| snapshot.revision > old.revision)
            {
                self.deferred = Some(snapshot);
            }
            return None;
        }
        self.revision = Some(snapshot.revision);
        Some(snapshot.draft)
    }

    pub fn acknowledge(&mut self, ticket: u64, receipt: SpeechDraftSnapshot) -> Option<String> {
        if !self.awaiting(ticket) {
            return None;
        }
        self.pending = None;
        self.rejected = false;
        let latest = self
            .deferred
            .take()
            .filter(|v| v.revision > receipt.revision)
            .unwrap_or(receipt);
        if self.revision.is_some_and(|r| latest.revision < r) {
            return None;
        }
        self.revision = Some(latest.revision);
        Some(latest.draft)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::{character::CharacterId, presentation::ChatSelection};

    fn draft(revision: u64, text: &str) -> SpeechDraftSnapshot {
        SpeechDraftSnapshot {
            selection: ChatSelection {
                character: CharacterId::Crazy,
                revision: 1,
            },
            revision,
            draft: text.into(),
        }
    }

    #[test]
    fn draft_receipts_reconcile_latest_observation_without_replaying_superseded_edits() {
        let mut sync = DraftSync::default();
        assert_eq!(sync.observe(draft(1, "before")).as_deref(), Some("before"));
        let first = sync.begin();
        let second = sync.begin();
        assert_eq!(sync.acknowledge(first, draft(2, "first")), None);
        assert_eq!(sync.observe(draft(4, "new voice")), None);
        assert_eq!(sync.observe(draft(3, "second")), None);
        assert_eq!(
            sync.acknowledge(second, draft(3, "second")).as_deref(),
            Some("new voice")
        );
        assert_eq!(sync.observe(draft(3, "second")), None);
        let noop = sync.begin();
        assert_eq!(
            sync.acknowledge(noop, draft(4, "new voice")).as_deref(),
            Some("new voice")
        );
    }

    #[test]
    fn rejected_generation_distinguishes_equal_text_after_retry_aba() {
        let mut composer = ComposerUi::default();
        composer.editor_mut().replace_text("same");
        let (first, _) = composer.begin();
        composer.reject(first);
        let old = composer.rejected_generation().unwrap();
        composer.editor_mut().replace_text("other");
        let (other, _) = composer.begin();
        composer.reject(other);
        composer.editor_mut().replace_text("same");
        let (last, _) = composer.begin();
        composer.reject(last);
        assert_ne!(composer.rejected_generation(), Some(old));
        composer.begin();
        assert_eq!(composer.rejected_generation(), None);
        composer.reject(last);
        assert_eq!(composer.rejected_generation(), None);
        composer.reset_selection();
        assert_eq!(composer.rejected_generation(), None);
    }

    #[test]
    fn rejected_draft_keeps_local_input_and_retry_does_not_accept_old_receipts() {
        let mut sync = DraftSync::default();
        let first = sync.begin();
        let failed = sync.begin();
        sync.reject(failed);
        assert!(sync.rejected());
        assert_eq!(sync.observe(draft(2, "older server input")), None);
        assert_eq!(
            sync.acknowledge(first, draft(2, "older server input")),
            None
        );
        let retry = sync.begin();
        assert!(!sync.rejected());
        assert_eq!(
            sync.acknowledge(retry, draft(3, "corrected input"))
                .as_deref(),
            Some("corrected input")
        );
        let old_selection = sync.begin();
        sync.reset_selection();
        let new_selection = sync.begin();
        assert!(new_selection > old_selection);
        assert_eq!(sync.acknowledge(old_selection, draft(4, "stale")), None);
    }
}

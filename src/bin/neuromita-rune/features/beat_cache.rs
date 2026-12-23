//! UI projection of the Core-owned DSP cache operation. A ticket belongs to exactly one phase.
use neuromita::{game_link::BeatCacheView, music::batch::BatchSummary, settings::BeatSettings};
use uuid::Uuid;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Operation {
    #[default]
    Idle,
    Refresh(Uuid),
    Index(Uuid),
    Cancelling(Uuid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressChange {
    Unchanged,
    Live,
    Structural,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Refresh,
    Index,
    Cancel(Uuid),
    Toggle,
    Clear,
}

struct FolderIntent {
    ticket: Uuid,
    expected: BeatSettings,
}

pub struct BeatCacheUi {
    epoch: u64,
    folder_epoch: u64,
    folder: Option<FolderIntent>,
    operation: Operation,
    view: Option<Result<BeatCacheView, String>>,
    summary: Option<BatchSummary>,
    result: Option<Result<BatchSummary, String>>,
}

impl Default for BeatCacheUi {
    fn default() -> Self {
        Self {
            epoch: 0,
            folder_epoch: 0,
            operation: Operation::Idle,
            folder: Default::default(),
            view: None,
            summary: None,
            result: None,
        }
    }
}

impl BeatCacheUi {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn folder_epoch(&self) -> u64 {
        self.folder_epoch
    }
    pub fn retire_actions(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn retire_surface(&mut self) {
        self.retire_actions();
        self.folder_epoch = self.folder_epoch.wrapping_add(1);
        self.folder = None;
    }
    pub fn folder_pending(&self) -> bool {
        self.folder.is_some()
    }
    pub fn begin_folder(&mut self, ticket: Uuid, expected: BeatSettings) -> bool {
        if self.folder_pending() {
            return false;
        }
        self.folder = Some(FolderIntent { ticket, expected });
        true
    }
    pub fn finish_folder(&mut self, ticket: Uuid) -> Option<BeatSettings> {
        if self.folder.as_ref()?.ticket != ticket {
            return None;
        }
        self.folder.take().map(|intent| intent.expected)
    }
    pub fn view(&self) -> Option<&Result<BeatCacheView, String>> {
        self.view.as_ref()
    }
    pub fn result(&self) -> Option<&Result<BatchSummary, String>> {
        self.result.as_ref()
    }
    pub fn ticket(&self) -> Option<Uuid> {
        match self.operation {
            Operation::Idle => None,
            Operation::Refresh(id) | Operation::Index(id) | Operation::Cancelling(id) => Some(id),
        }
    }
    pub fn indexing(&self) -> bool {
        matches!(
            self.operation,
            Operation::Index(_) | Operation::Cancelling(_)
        )
    }
    pub fn cancelling(&self) -> bool {
        matches!(self.operation, Operation::Cancelling(_))
    }
    pub fn summary(&self) -> Option<BatchSummary> {
        self.summary
    }

    pub fn begin(&mut self, ticket: Uuid, index: bool) -> bool {
        if self.ticket().is_some() {
            return false;
        }
        self.retire_actions();
        self.operation = if index {
            Operation::Index(ticket)
        } else {
            Operation::Refresh(ticket)
        };
        if index {
            self.summary = None;
            self.result = None;
        }
        true
    }
    pub fn can_cancel(&self, ticket: Uuid) -> bool {
        self.operation == Operation::Index(ticket)
    }
    pub fn cancellation_requested(&mut self, ticket: Uuid) -> bool {
        if !self.can_cancel(ticket) {
            return false;
        }
        self.operation = Operation::Cancelling(ticket);
        self.retire_actions();
        true
    }
    fn publish(&mut self, summary: BatchSummary) -> ProgressChange {
        if self.summary == Some(summary) {
            return ProgressChange::Unchanged;
        }
        let first = self.summary.is_none();
        self.summary = Some(summary);
        if first {
            ProgressChange::Structural
        } else {
            ProgressChange::Live
        }
    }
    pub fn observe_progress(&mut self, ticket: Uuid, summary: BatchSummary) -> ProgressChange {
        if self.ticket() != Some(ticket) || !self.indexing() {
            return ProgressChange::Unchanged;
        }
        self.publish(summary)
    }
    pub fn finish(
        &mut self,
        ticket: Uuid,
        result: Option<Result<BatchSummary, String>>,
        view: Result<BeatCacheView, String>,
    ) -> bool {
        if self.ticket() != Some(ticket) || self.indexing() != result.is_some() {
            return false;
        }
        self.operation = Operation::Idle;
        self.retire_actions();
        if let Some(result) = result {
            if let Ok(summary) = &result {
                self.publish(*summary);
            }
            self.result = Some(result);
        }
        self.view = Some(view);
        true
    }
    pub fn interrupt(&mut self) {
        self.operation = Operation::Idle;
        self.retire_surface();
        self.view = None;
        self.summary = None;
        self.result = None;
    }
}

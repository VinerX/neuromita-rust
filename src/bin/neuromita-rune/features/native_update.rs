//! GUI-owned update admission ledger. Core and DesktopRuntime own actual update operations.
use neuromita::updater::check::{NativeDownloadResult as Download, NativeUpdateResult as Check};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Check(Uuid),
    Download(Uuid),
    Prepare(Uuid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Check,
    Download,
    Review,
    Confirm,
    Cancel,
}

#[derive(Default)]
pub struct NativeUpdateUi {
    epoch: u64,
    check_admitted: bool,
    pending: Option<Operation>,
    checked: Option<Result<Check, String>>,
    download: Option<Result<Download, String>>,
    review: Option<Download>,
    error: Option<String>,
}
impl NativeUpdateUi {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn admits(&self, epoch: u64) -> bool {
        self.epoch == epoch
    }
    fn retire(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn startup_due(&self) -> bool {
        !self.check_admitted && !self.busy()
    }
    pub fn available_version(&self) -> Option<&str> {
        self.checked.as_ref().and_then(|result| match result {
            Ok(Check::Available { tag, .. }) => Some(tag.as_str()),
            _ => None,
        })
    }
    pub fn home_notice_changed(&self, ticket: Uuid, result: &Result<Check, String>) -> bool {
        if self.pending != Some(Operation::Check(ticket)) {
            return false;
        }
        let next = match result {
            Ok(Check::Available { tag, .. }) => Some(tag.as_str()),
            _ => None,
        };
        self.available_version() != next
    }
    pub fn checked(&self) -> Option<&Result<Check, String>> {
        self.checked.as_ref()
    }
    pub fn download(&self) -> Option<&Result<Download, String>> {
        self.download.as_ref()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn report_error(&mut self, error: String) {
        self.error = Some(error);
    }
    pub fn pending(&self) -> Option<Operation> {
        self.pending
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn review(&self) -> Option<&Download> {
        self.review.as_ref()
    }
    pub fn can_install(&self) -> bool {
        !self.busy() && matches!(self.download, Some(Ok(Download::Verified { .. })))
    }
    pub fn can_download(&self) -> bool {
        !self.busy() && matches!(self.checked, Some(Ok(Check::Available { .. })))
    }
    pub fn close_review(&mut self) {
        self.review = None;
        self.retire();
    }
    fn begin_transfer(&mut self, operation: Operation) {
        self.retire();
        self.pending = Some(operation);
        self.download = None;
        self.review = None;
        self.error = None;
    }
    pub fn begin_check(&mut self, ticket: Uuid) -> bool {
        if self.busy() {
            return false;
        }
        self.begin_transfer(Operation::Check(ticket));
        self.check_admitted = true;
        true
    }
    pub fn begin_download(&mut self, ticket: Uuid) -> bool {
        if !self.can_download() {
            return false;
        }
        self.begin_transfer(Operation::Download(ticket));
        true
    }
    pub fn observe_checked(&mut self, ticket: Uuid, result: Result<Check, String>) -> bool {
        if self.pending != Some(Operation::Check(ticket)) {
            return false;
        }
        self.pending = None;
        self.retire();
        self.checked = Some(result);
        true
    }
    pub fn observe_downloaded(&mut self, ticket: Uuid, result: Result<Download, String>) -> bool {
        if self.pending != Some(Operation::Download(ticket)) {
            return false;
        }
        self.pending = None;
        self.retire();
        self.review = None;
        self.download = Some(result);
        true
    }
    pub fn open_review(&mut self) {
        if self.can_install() && self.review.is_none() {
            self.retire();
            self.review = self
                .download
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .cloned();
            self.error = None;
        }
    }
    pub fn reviewed(&self) -> Option<&Download> {
        self.review.as_ref().filter(|review| {
            self.can_install()
                && self.download.as_ref().and_then(|r| r.as_ref().ok()) == Some(*review)
        })
    }
    pub fn begin_prepare(&mut self, ticket: Uuid) -> bool {
        if self.reviewed().is_none() {
            return false;
        }
        self.retire();
        self.pending = Some(Operation::Prepare(ticket));
        self.review = None;
        self.error = None;
        true
    }
    pub fn finish_prepare(&mut self, ticket: Uuid) -> bool {
        if self.pending != Some(Operation::Prepare(ticket)) {
            return false;
        }
        self.pending = None;
        self.retire();
        true
    }
    pub fn interrupted(&mut self, error: &str) {
        match self.pending.take() {
            None => {}
            Some(Operation::Check(_)) => self.checked = Some(Err(error.into())),
            Some(Operation::Download(_)) => self.download = Some(Err(error.into())),
            Some(Operation::Prepare(_)) => self.error = Some(error.into()),
        }
        self.close_review();
    }
}

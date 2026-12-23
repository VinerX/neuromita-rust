//! Guide session, publication and durable receipt admission. Native windows are adapters.
use neuromita::onboarding::{self, GuideChange};
use neuromita::settings::GuideLevel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    Manual(u64),
    Onboarding(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuideBinding {
    surface: Surface,
    revision: u64,
}
impl GuideBinding {
    pub fn revision(self) -> u64 {
        self.revision
    }
    pub fn manual_generation(self) -> Option<u64> {
        match self.surface {
            Surface::Manual(generation) => Some(generation),
            _ => None,
        }
    }
}

struct ManualSession {
    generation: u64,
    page: u8,
}
enum PendingKind {
    Change(GuideChange),
    Retry,
}
struct Pending {
    request: u64,
    kind: PendingKind,
}

#[derive(Default)]
pub struct GuideModel {
    manual: Option<ManualSession>,
    generation: u64,
    revision: u64,
    language: Option<bool>,
    request: u64,
    pending: Option<Pending>,
    retry_required: bool,
}
impl GuideModel {
    pub fn invalidate(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("guide publication exhausted");
    }
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn retry_required(&self) -> bool {
        self.retry_required
    }
    pub fn manual_page(&self) -> Option<u8> {
        self.manual.as_ref().map(|session| session.page)
    }
    pub fn manual_generation(&self) -> Option<u64> {
        self.manual.as_ref().map(|session| session.generation)
    }
    pub fn manual_binding(&self) -> Option<GuideBinding> {
        Some(GuideBinding {
            surface: Surface::Manual(self.manual_generation()?),
            revision: self.revision,
        })
    }
    pub fn onboarding_binding(&self, epoch: u64) -> Option<GuideBinding> {
        self.manual.is_none().then_some(GuideBinding {
            surface: Surface::Onboarding(epoch),
            revision: self.revision,
        })
    }
    pub fn begin(&mut self, change: GuideChange) -> Option<u64> {
        if self.retry_required {
            return None;
        }
        self.begin_kind(PendingKind::Change(change))
    }
    pub fn begin_retry(&mut self) -> Option<u64> {
        if !self.retry_required {
            return None;
        }
        self.begin_kind(PendingKind::Retry)
    }
    fn begin_kind(&mut self, kind: PendingKind) -> Option<u64> {
        if self.pending() {
            return None;
        }
        self.request = self
            .request
            .checked_add(1)
            .expect("guide request exhausted");
        self.pending = Some(Pending {
            request: self.request,
            kind,
        });
        self.invalidate();
        Some(self.request)
    }
    pub fn finish_saved(&mut self, request: u64, change: &GuideChange) -> bool {
        if !self.pending.as_ref().is_some_and(|p| {
            p.request == request
                && match &p.kind {
                    PendingKind::Change(expected) => expected == change,
                    PendingKind::Retry => true,
                }
        }) {
            return false;
        }
        self.finish(request, false)
    }
    pub fn finish_failure(&mut self, request: u64, retry_required: bool) -> bool {
        self.finish(request, retry_required)
    }
    pub fn cancel_send(&mut self, request: u64) -> bool {
        self.finish(request, self.retry_required)
    }
    fn finish(&mut self, request: u64, retry_required: bool) -> bool {
        if !self.pending.as_ref().is_some_and(|p| p.request == request) {
            return false;
        }
        self.pending = None;
        self.retry_required = retry_required;
        self.invalidate();
        true
    }
    pub fn open(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("guide session exhausted");
        self.manual = Some(ManualSession {
            generation: self.generation,
            page: 0,
        });
        self.language = None;
        self.invalidate();
    }
    pub fn close(&mut self) -> bool {
        if self.manual.take().is_none() {
            return false;
        }
        self.language = None;
        self.invalidate();
        true
    }
    pub fn language(&self) -> Option<bool> {
        self.language
    }
    pub fn set_language(&mut self, language: Option<bool>) {
        if self.language != language {
            self.language = language;
            self.invalidate();
        }
    }
    pub fn select_manual_page(&mut self, page: u8) {
        if self.pending() {
            return;
        }
        if let Some(session) = &mut self.manual
            && session.page != page
        {
            session.page = page;
            self.invalidate();
        }
    }
    pub fn remap_level(&mut self, previous: GuideLevel, next: GuideLevel) {
        if let Some(session) = &mut self.manual {
            session.page =
                onboarding::guide::remap_index(previous, usize::from(session.page), next) as u8;
        }
    }
}

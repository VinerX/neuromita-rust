//! One UI owner for the observed transfer snapshot and its Rune paint/text bindings.
use rune::{Live, LiveRev, LiveText};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DownloadChange {
    Unchanged,
    Visual,
    Structural,
}

pub(crate) struct DownloadUi {
    current: Option<(String, i32, bool)>,
    cancel_target: Option<uuid::Uuid>,
    summary: LiveText,
    percent_text: LiveText,
    fraction: Live<f32>,
    paint: LiveRev,
}

impl Default for DownloadUi {
    fn default() -> Self {
        Self {
            current: None,
            cancel_target: None,
            summary: LiveText::new(""),
            percent_text: LiveText::new(""),
            fraction: Live::new(0.0),
            paint: LiveRev::default(),
        }
    }
}

impl DownloadUi {
    pub(crate) fn as_ref(&self) -> Option<&(String, i32, bool)> {
        self.current.as_ref()
    }
    pub(crate) fn active(&self) -> bool {
        self.current.as_ref().is_some_and(|v| v.2)
    }
    fn determinate(&self) -> bool {
        self.current.as_ref().is_some_and(|v| v.2 && v.1 >= 0)
    }
    pub(crate) fn summary(&self) -> &LiveText {
        &self.summary
    }
    pub(crate) fn percent_text(&self) -> &LiveText {
        &self.percent_text
    }
    pub(crate) fn fraction(&self) -> &Live<f32> {
        &self.fraction
    }
    pub(crate) fn paint(&self) -> &LiveRev {
        &self.paint
    }

    pub(crate) fn set(&mut self, next: Option<(String, i32, bool)>) -> DownloadChange {
        self.observe(next, None)
    }

    pub(crate) fn cancel_target(&self) -> Option<uuid::Uuid> {
        self.cancel_target
    }

    pub(crate) fn observe(
        &mut self,
        next: Option<(String, i32, bool)>,
        cancel_target: Option<uuid::Uuid>,
    ) -> DownloadChange {
        let cancel_target = cancel_target.filter(|_| next.as_ref().is_some_and(|v| v.2));
        let target_changed = self.cancel_target != cancel_target;
        if self.current == next && !target_changed {
            return DownloadChange::Unchanged;
        }
        let old_active = self.active();
        let old_determinate = self.determinate();
        self.current = next;
        self.cancel_target = cancel_target;
        let (summary, percent) = self
            .current
            .as_ref()
            .map_or(("", 0), |v| (v.0.as_str(), v.1));
        self.summary.set_instant(summary);
        self.percent_text.set_instant(format!("{percent}%"));
        if self.fraction.snap((percent as f32 / 100.0).clamp(0.0, 1.0)) {
            self.paint.bump();
        }
        if target_changed || old_active != self.active() || old_determinate != self.determinate() {
            DownloadChange::Structural
        } else {
            DownloadChange::Visual
        }
    }
}

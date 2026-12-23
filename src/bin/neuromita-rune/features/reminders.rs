use neuromita::{reminders::TimeZoneId, settings::RemindersSettings};

#[derive(Default)]
pub struct ReminderFeature {
    base: Option<TimeZoneId>,
    conflict: bool,
    epoch: u64,
}

impl ReminderFeature {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn conflict(&self) -> bool {
        self.conflict
    }
    pub fn dirty(&self, text: &str) -> bool {
        self.base
            .as_ref()
            .is_some_and(|base| base.as_str() != text.trim())
    }
    pub fn load(&mut self, zone: &TimeZoneId) {
        self.base = Some(zone.clone());
        self.conflict = false;
        self.retire();
    }
    pub fn observe(&mut self, zone: &TimeZoneId, text: &str) -> bool {
        if self.base.as_ref() == Some(zone) {
            return false;
        }
        if !self.dirty(text) || TimeZoneId::parse(text).is_ok_and(|value| &value == zone) {
            self.load(zone);
            true
        } else {
            if !self.conflict {
                self.conflict = true;
                self.retire();
            }
            false
        }
    }
    pub fn retire(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn candidate(
        &self,
        epoch: u64,
        current: &RemindersSettings,
        text: &str,
    ) -> Result<Option<RemindersSettings>, String> {
        if self.epoch != epoch || self.conflict || self.base.as_ref() != Some(&current.timezone) {
            return Ok(None);
        }
        let zone = TimeZoneId::parse(text).map_err(|e| e.to_string())?;
        if zone == current.timezone {
            return Ok(None);
        }
        let mut next = current.clone();
        next.timezone = zone;
        Ok(Some(next))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyEdit {
    Enabled {
        observed: bool,
    },
    Ambiguous {
        observed: neuromita::reminders::AmbiguousPolicy,
        desired: neuromita::reminders::AmbiguousPolicy,
    },
    Nonexistent {
        observed: neuromita::reminders::NonexistentPolicy,
        desired: neuromita::reminders::NonexistentPolicy,
    },
}
impl PolicyEdit {
    pub fn candidate(self, current: &RemindersSettings) -> Option<RemindersSettings> {
        let mut next = current.clone();
        match self {
            Self::Enabled { observed } if current.enabled == observed => next.enabled = !observed,
            Self::Ambiguous { observed, desired }
                if current.policy.ambiguous == observed && desired != observed =>
            {
                next.policy.ambiguous = desired
            }
            Self::Nonexistent { observed, desired }
                if current.policy.nonexistent == observed && desired != observed =>
            {
                next.policy.nonexistent = desired
            }
            _ => return None,
        }
        Some(next)
    }
}

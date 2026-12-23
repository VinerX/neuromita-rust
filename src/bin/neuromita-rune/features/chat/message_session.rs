//! Identity of one opened message surface, independent of Timeline and Rune.
use super::disclosure::{Disclosure, Publication};
use neuromita::timeline::EventId;
use std::collections::HashMap;

#[derive(Default)]
pub struct RowDisclosures {
    default: Disclosure<bool>,
    values: HashMap<EventId, Disclosure<bool>>,
}

impl RowDisclosures {
    pub fn publication(&self, id: EventId) -> Publication<bool> {
        self.values.get(&id).unwrap_or(&self.default).publication()
    }
    pub fn toggle(&mut self, id: EventId, expected: Publication<bool>) -> bool {
        if self.publication(id) != expected {
            return false;
        }
        self.values
            .entry(id)
            .or_insert_with(|| self.default.clone())
            .set(!expected.value());
        true
    }
    pub fn set_default(&mut self, expanded: bool) {
        self.default.set(expanded);
    }

    pub fn clear_overrides(&mut self) {
        self.values.clear();
    }

    pub fn retain(&mut self, mut visible: impl FnMut(EventId) -> bool) {
        self.values.retain(|id, _| visible(*id));
    }
}

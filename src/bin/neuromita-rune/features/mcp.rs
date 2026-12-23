use neuromita::{mcp::McpStatus, settings::McpSettings};

#[derive(Default)]
pub struct McpFeature {
    base: Option<McpSettings>,
    enabled: bool,
    write: bool,
    content: bool,
    conflict: bool,
    epoch: u64,
    status: Option<McpStatus>,
}

#[derive(Clone, Copy)]
pub enum Field {
    Enabled,
    Write,
    Content,
}

impl McpFeature {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn conflict(&self) -> bool {
        self.conflict
    }
    pub fn checked(&self, field: Field) -> bool {
        match field {
            Field::Enabled => self.enabled,
            Field::Write => self.write,
            Field::Content => self.content,
        }
    }
    pub fn retire(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn status(&self) -> Option<&McpStatus> {
        self.status.as_ref()
    }
    pub fn value(&self, endpoint: &str) -> McpSettings {
        McpSettings {
            enabled: self.enabled,
            endpoint: endpoint.trim().into(),
            allow_write: self.write,
            allow_content: self.content,
        }
    }
    pub fn dirty(&self, endpoint: &str) -> bool {
        self.base
            .as_ref()
            .is_some_and(|v| v != &self.value(endpoint))
    }
    pub fn load(&mut self, value: &McpSettings) {
        self.base = Some(value.clone());
        self.enabled = value.enabled;
        self.write = value.allow_write;
        self.content = value.allow_content;
        self.conflict = false;
        self.epoch = self.epoch.wrapping_add(1);
    }
    /// Returns true only when the native editor should be reloaded.
    pub fn observe(&mut self, value: &McpSettings, endpoint: &str) -> bool {
        if self.base.as_ref() == Some(value) {
            return false;
        }
        if !self.dirty(endpoint) || self.value(endpoint) == *value {
            self.load(value);
            true
        } else {
            if !self.conflict {
                self.conflict = true;
                self.retire();
            }
            false
        }
    }
    pub fn toggle(&mut self, epoch: u64, field: Field, observed: bool) -> bool {
        if self.epoch != epoch || self.conflict || self.base.is_none() {
            return false;
        }
        let target = match field {
            Field::Enabled => &mut self.enabled,
            Field::Write => &mut self.write,
            Field::Content => &mut self.content,
        };
        if *target != observed {
            return false;
        }
        *target = !observed;
        true
    }
    pub fn candidate(
        &self,
        epoch: u64,
        endpoint: &str,
        current: &McpSettings,
    ) -> Option<McpSettings> {
        if self.epoch != epoch
            || self.conflict
            || self.base.as_ref() != Some(current)
            || !self.dirty(endpoint)
        {
            return None;
        }
        let candidate = self.value(endpoint);
        candidate.validate().ok()?;
        Some(candidate)
    }
    pub fn observe_status(&mut self, status: McpStatus) -> bool {
        if self.status.as_ref().is_some_and(|s| {
            s.active == status.active && s.endpoint == status.endpoint && s.error == status.error
        }) {
            return false;
        }
        self.status = Some(status);
        true
    }
    pub fn interrupt(&mut self) {
        self.status = None;
        self.retire();
    }
}

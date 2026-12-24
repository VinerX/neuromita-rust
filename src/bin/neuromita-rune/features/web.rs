use neuromita::generation::{ToolSettings, WebToolSettings};

type Configuration = (Option<String>, Vec<String>);

#[derive(Default)]
pub struct WebFeature {
    base: Option<Configuration>,
    conflict: bool,
    epoch: u64,
}

impl WebFeature {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn conflict(&self) -> bool {
        self.conflict
    }
    fn configuration(value: &WebToolSettings) -> Configuration {
        (
            value.search_endpoint.clone(),
            value.reader_allowed_hosts.clone(),
        )
    }
    fn parse(endpoint: &str, hosts: &str) -> Configuration {
        let endpoint = endpoint.trim();
        let hosts = hosts
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        ((!endpoint.is_empty()).then(|| endpoint.to_owned()), hosts)
    }
    pub fn dirty(&self, endpoint: &str, hosts: &str) -> bool {
        self.base
            .as_ref()
            .is_some_and(|base| base != &Self::parse(endpoint, hosts))
    }
    pub fn load(&mut self, value: &WebToolSettings) {
        self.base = Some(Self::configuration(value));
        self.conflict = false;
        self.retire();
    }
    pub fn observe(&mut self, value: &WebToolSettings, endpoint: &str, hosts: &str) -> bool {
        let configuration = Self::configuration(value);
        if self.base.as_ref() == Some(&configuration) {
            return false;
        }
        if !self.dirty(endpoint, hosts) || Self::parse(endpoint, hosts) == configuration {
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
    pub fn retire(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn value(
        &self,
        current: &ToolSettings,
        endpoint: &str,
        hosts: &str,
    ) -> Result<ToolSettings, String> {
        let (endpoint, hosts) = Self::parse(endpoint, hosts);
        let mut next = current.clone();
        next.web.search_endpoint = endpoint;
        next.web.reader_allowed_hosts = hosts;
        let mut check = next.web.clone();
        check.enabled = true;
        check.search_enabled = check.search_endpoint.is_some();
        check.reader_enabled = !check.reader_allowed_hosts.is_empty();
        check.validate().map_err(|e| e.to_string())?;
        if next.web.search_endpoint.is_none() {
            next.web.search_enabled = false;
        }
        if next.web.reader_allowed_hosts.is_empty() {
            next.web.reader_enabled = false;
        }
        next.web.enabled = next.web.search_enabled || next.web.reader_enabled;
        next.validate().map_err(|e| e.to_string())?;
        Ok(next)
    }
    pub fn candidate(
        &self,
        epoch: u64,
        current: &ToolSettings,
        endpoint: &str,
        hosts: &str,
    ) -> Result<Option<ToolSettings>, String> {
        if self.epoch != epoch
            || self.conflict
            || self.base.as_ref() != Some(&Self::configuration(&current.web))
            || !self.dirty(endpoint, hosts)
        {
            return Ok(None);
        }
        self.value(current, endpoint, hosts).map(Some)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolToggle {
    Enabled,
    Reminders,
    Calculator,
    MemorySearch,
    WebSearch,
    WebReader,
    LoadSkill,
}
impl ToolToggle {
    pub fn checked(self, value: &ToolSettings) -> bool {
        match self {
            Self::Enabled => value.enabled,
            Self::Reminders => value.reminders,
            Self::Calculator => value.calculator,
            Self::MemorySearch => value.memory_search,
            Self::WebSearch => value.web.search_enabled,
            Self::WebReader => value.web.reader_enabled,
            Self::LoadSkill => value.load_skill,
        }
    }
    pub fn available(self, value: &ToolSettings) -> bool {
        match self {
            Self::Enabled | Self::Reminders => true,
            Self::Calculator | Self::MemorySearch => value.enabled,
            Self::WebSearch => value.enabled && value.web.search_endpoint.is_some(),
            Self::WebReader => value.enabled && !value.web.reader_allowed_hosts.is_empty(),
            Self::LoadSkill => {
                value.max_depth > 0
                    && value.skill_loading_mode
                        == neuromita::generation_contract::SkillLoadingMode::OnDemand
            }
        }
    }
    pub fn candidate(self, current: &ToolSettings, observed: bool) -> Option<ToolSettings> {
        if !self.available(current) || self.checked(current) != observed {
            return None;
        }
        let mut next = current.clone();
        match self {
            Self::Enabled => next.enabled = !observed,
            Self::Reminders => next.reminders = !observed,
            Self::Calculator => next.calculator = !observed,
            Self::MemorySearch => next.memory_search = !observed,
            Self::WebSearch => next.web.search_enabled = !observed,
            Self::WebReader => next.web.reader_enabled = !observed,
            Self::LoadSkill => next.load_skill = !observed,
        }
        next.web.enabled = next.web.search_enabled || next.web.reader_enabled;
        next.validate().ok()?;
        Some(next)
    }
}

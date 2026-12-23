//! Semantic shell surfaces and transition plan. No runtime, renderer or Feature dependencies.
use neuromita::settings::SettingsArea;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Settings,
    Sandbox,
    AiHub,
    Releases,
    Gallery,
    Wiki,
    Logs,
    About,
    #[cfg(test)]
    ExtensionProbe,
}
impl Page {
    pub const ALL: [Self; 9] = [
        Self::Home,
        Self::Settings,
        Self::Sandbox,
        Self::AiHub,
        Self::Releases,
        Self::Gallery,
        Self::Wiki,
        Self::Logs,
        Self::About,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Settings => "settings",
            Self::Sandbox => "sandbox",
            Self::AiHub => "hub",
            Self::Releases => "releases",
            Self::Gallery => "gallery",
            Self::Wiki => "wiki",
            Self::Logs => "logs",
            Self::About => "about",
            #[cfg(test)]
            Self::ExtensionProbe => "extension-probe",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum NavigationGroup {
    Application,
    Resources,
}

pub(super) fn validate_page_registration(
    registered: &[Page],
    required: &[Page],
) -> Result<(), String> {
    for (index, current) in registered.iter().enumerate() {
        if registered[..index]
            .iter()
            .any(|other| other == current || other.key() == current.key())
        {
            return Err(format!("duplicate page registration: {}", current.key()));
        }
    }
    for page in required {
        if !registered.contains(page) {
            return Err(format!(
                "missing required page registration: {}",
                page.key()
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    General,
    Section(SettingsArea),
    Mcp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mount {
    Consent,
    Guide,
    Page(Page),
    Settings(Tab),
}
impl Mount {
    pub(super) fn project(page: Page, tab: Tab, consent: bool, guide: bool) -> Self {
        if consent {
            Self::Consent
        } else if guide {
            Self::Guide
        } else if page == Page::Settings {
            Self::Settings(tab)
        } else {
            Self::Page(page)
        }
    }

    pub(super) fn page(self) -> Option<Page> {
        match self {
            Self::Page(page) => Some(page),
            Self::Settings(_) => Some(Page::Settings),
            Self::Consent | Self::Guide => None,
        }
    }

    pub(super) fn settings(self) -> Option<Tab> {
        match self {
            Self::Settings(tab) => Some(tab),
            _ => None,
        }
    }

    pub(super) fn transition(self, next: Self) -> Option<Transition> {
        (self != next).then_some(Transition {
            leaving: self,
            entering: next,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Transition {
    pub(super) leaving: Mount,
    pub(super) entering: Mount,
}

/// Identity of one mounted surface, including retirement on navigation or connection rebinding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MountLease {
    mount: Mount,
    epoch: u64,
}

impl MountLease {
    pub(super) fn capture(actual: Mount, expected: Mount, epoch: u64) -> Option<Self> {
        (actual == expected).then_some(Self {
            mount: actual,
            epoch,
        })
    }

    pub(super) fn epoch(self) -> u64 {
        self.epoch
    }

    pub(super) fn admits(self, actual: Mount, epoch: u64) -> bool {
        self.mount == actual && self.epoch == epoch
    }
}

/// One disclosure header/body publication, including closed/open ABA retirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SectionLease {
    mount: MountLease,
    pub key: &'static str,
    pub default_open: bool,
    generation: u64,
    pub open: bool,
}
impl SectionLease {
    pub(super) fn new(
        mount: MountLease,
        key: &'static str,
        default_open: bool,
        generation: u64,
        open: bool,
    ) -> Self {
        Self {
            mount,
            key,
            default_open,
            generation,
            open,
        }
    }
    pub(super) fn admits(
        self,
        actual: Mount,
        navigation: u64,
        generation: u64,
        open: bool,
    ) -> bool {
        self.mount.admits(actual, navigation) && self.generation == generation && self.open == open
    }
}

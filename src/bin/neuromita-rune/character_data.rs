//! Composition of the mutually exclusive Character Data dialogs.
use super::{
    character_inspector::InspectorUi,
    character_memory::MemoryDialog,
    features::{
        history::{HistoryEditor, HistoryEpoch},
        inspector::InspectorEpoch,
        memory::MemoryEpoch,
    },
    settings_kit as sk,
    settings_state::Tab as SettingsTab,
    shell_route::{Mount, MountLease},
    state::State,
};
use neuromita::localization::i18n;
use neuromita::{
    character::CharacterId, presentation::character_inspector::InspectorKind,
    settings::SettingsArea,
};
use rune::{El, row};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    History,
    Events,
    Memory,
    Variables,
    Images,
    Embeddings,
}
impl Tab {
    fn kind(self) -> Option<InspectorKind> {
        match self {
            Self::History | Self::Memory => None,
            Self::Events => Some(InspectorKind::Events),
            Self::Variables => Some(InspectorKind::Variables),
            Self::Images => Some(InspectorKind::Images),
            Self::Embeddings => Some(InspectorKind::Embeddings),
        }
    }
    pub(super) fn from_kind(kind: InspectorKind) -> Self {
        match kind {
            InspectorKind::Events => Self::Events,
            InspectorKind::Variables => Self::Variables,
            InspectorKind::Images => Self::Images,
            InspectorKind::Embeddings => Self::Embeddings,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Events => "events",
            Self::History => "history",
            Self::Memory => "memory",
            Self::Variables => "variables",
            Self::Images => "images",
            Self::Embeddings => "embeddings",
        }
    }
    fn title(self, s: &State) -> String {
        match self {
            Self::History => s.t(i18n("rune.inspector.tab-history", "История")),
            Self::Events => s.t(i18n("rune.inspector.tab-events", "События")),
            Self::Memory => s.t(i18n("rune.inspector.tab-memory", "Память")),
            Self::Variables => s.t(i18n("rune.inspector.tab-variables", "Переменные")),
            Self::Images => s.t(i18n("rune.inspector.tab-images", "Изображения")),
            Self::Embeddings => "Embedding".into(),
        }
    }
}

#[derive(Default)]
pub(super) enum DataDialog {
    #[default]
    Closed,
    History(Box<HistoryEditor>),
    Memory(Box<MemoryDialog>),
    Inspector(Box<InspectorUi>),
}
impl DataDialog {
    pub(super) fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }
    pub(super) fn history(&self) -> Option<&HistoryEditor> {
        if let Self::History(h) = self {
            Some(h)
        } else {
            None
        }
    }
    pub(super) fn history_mut(&mut self) -> Option<&mut HistoryEditor> {
        if let Self::History(h) = self {
            Some(h)
        } else {
            None
        }
    }
    pub(super) fn memory(&self) -> Option<&MemoryDialog> {
        if let Self::Memory(m) = self {
            Some(m)
        } else {
            None
        }
    }
    pub(super) fn memory_mut(&mut self) -> Option<&mut MemoryDialog> {
        if let Self::Memory(m) = self {
            Some(m)
        } else {
            None
        }
    }
    pub(super) fn inspector(&self) -> Option<&InspectorUi> {
        if let Self::Inspector(i) = self {
            Some(i)
        } else {
            None
        }
    }
    pub(super) fn inspector_mut(&mut self) -> Option<&mut InspectorUi> {
        if let Self::Inspector(i) = self {
            Some(i)
        } else {
            None
        }
    }
    fn tab(&self) -> Option<Tab> {
        match self {
            Self::Closed => None,
            Self::History(_) => Some(Tab::History),
            Self::Memory(_) => Some(Tab::Memory),
            Self::Inspector(i) => Some(Tab::from_kind(i.kind())),
        }
    }
    fn can_switch(&self) -> bool {
        match self {
            Self::Closed => true,
            Self::History(h) => h.browse(),
            Self::Memory(m) => m.browse(),
            Self::Inspector(i) => i.ready(),
        }
    }
    fn source(&self) -> Option<Source> {
        match self {
            Self::Closed => None,
            Self::History(h) => Some(Source::History(h.epoch())),
            Self::Memory(m) => Some(Source::Memory(m.editor().epoch())),
            Self::Inspector(i) => Some(Source::Inspector(i.epoch())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    History(HistoryEpoch),
    Memory(MemoryEpoch),
    Inspector(InspectorEpoch),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabBinding {
    mount: MountLease,
    character: CharacterId,
    source: Source,
    tab: Tab,
}

const MOUNT: Mount = Mount::Settings(SettingsTab::Section(SettingsArea::Characters));
impl State {
    pub(super) fn memory_open(&mut self) {
        if !self.character_data_switch_allowed() {
            return;
        }
        self.retire_character_data_entry();
        self.characters_ui.data = DataDialog::Memory(Box::new(MemoryDialog::new(
            self.characters_ui.profile().selected(),
        )));
        self.memory_initial_read();
    }
    pub(super) fn open_inspector(&mut self, kind: InspectorKind) {
        if !self.character_data_switch_allowed() {
            return;
        }
        if let Some(i) = self.characters_ui.data.inspector_mut()
            && (i.kind() == InspectorKind::Events) == (kind == InspectorKind::Events)
        {
            i.select_kind(kind);
            return;
        }
        self.retire_character_data_entry();
        self.characters_ui.data = DataDialog::Inspector(Box::new(InspectorUi::new(
            self.characters_ui.profile().selected(),
            kind,
            self.resource_handle(),
        )));
        self.inspector_initial_read();
    }
    pub(super) fn character_data_tab(&self) -> Option<Tab> {
        self.characters_ui.data.tab()
    }
    pub(super) fn character_data_switch_allowed(&self) -> bool {
        self.characters_live() && self.mount() == MOUNT && self.characters_ui.data.can_switch()
    }
    fn data_tab_binding(&self, current: Tab) -> Option<TabBinding> {
        if self.character_data_tab() != Some(current) || !self.character_data_switch_allowed() {
            return None;
        }
        Some(TabBinding {
            mount: self.mount_lease(MOUNT)?,
            character: self.character_profile_read().selected(),
            source: self.characters_ui.data.source()?,
            tab: current,
        })
    }
    fn data_tab_intent(&mut self, binding: Option<TabBinding>, target: Tab) {
        let Some(binding) = binding else {
            return;
        };
        if target == binding.tab || self.data_tab_binding(binding.tab) != Some(binding) {
            return;
        }
        match target {
            Tab::History => self.character_history(0, true),
            Tab::Memory => self.memory_open(),
            _ => self.open_inspector(target.kind().expect("inspector tab")),
        }
    }
}

pub(super) fn tabs(s: &State, current: Tab, enabled: bool) -> El {
    let binding = s.data_tab_binding(current);
    row().w_full().gap(3.0).items_center().children(
        [
            Tab::History,
            Tab::Events,
            Tab::Memory,
            Tab::Variables,
            Tab::Images,
            Tab::Embeddings,
        ]
        .into_iter()
        .map(|tab| {
            sk::button_enabled(
                &format!("inspector-tab-{}", tab.key()),
                tab.title(s),
                None,
                tab == current,
                enabled && binding.is_some() && tab != current,
                |visual| visual.grow(1.0).min_w(0.0).h(34.0),
            )
            .on_press(move |s: &mut State| s.data_tab_intent(binding, tab))
            .build()
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::state::{Connection, Page};
    use super::*;
    use crate::desktop_common::contracts::{CharacterMemoryAction, Command, InspectorAction};

    #[test]
    fn switching_data_dialogs_requires_current_ready_source() {
        let (mut s, mut commands) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(super::super::settings_state::fixture());
        s.navigate(Page::Settings);
        s.select_settings_tab(SettingsTab::Section(SettingsArea::Characters));
        s.character_history(0, true);
        let (ticket, character) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|c| match c {
                Command::ReadCharacterHistory(ticket, character, _, _) => Some((ticket, character)),
                _ => None,
            })
            .unwrap();
        assert_eq!(s.character_data_tab(), Some(Tab::History));
        assert!(s.data_tab_binding(Tab::History).is_none());
        s.memory_open();
        s.open_inspector(InspectorKind::Variables);
        assert_eq!(s.character_data_tab(), Some(Tab::History));
        assert!(
            s.characters_ui
                .history_result(ticket, character, Err("read failed".into()))
        );
        let old = s.data_tab_binding(Tab::History).unwrap();
        s.data_tab_intent(Some(old), Tab::Memory);
        assert_eq!(s.character_data_tab(), Some(Tab::Memory));
        assert!(s.characters_ui.data.history().is_none());
        let ticket = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|c| match c {
                Command::CharacterMemory(ticket, _, CharacterMemoryAction::Read) => Some(ticket),
                _ => None,
            })
            .unwrap();
        s.data_tab_intent(Some(old), Tab::Variables);
        assert_eq!(s.character_data_tab(), Some(Tab::Memory));
        assert!(s.character_memory_result(ticket, character, Err("read failed".into())));
        let memory = s.data_tab_binding(Tab::Memory).unwrap();
        s.data_tab_intent(Some(memory), Tab::Variables);
        assert_eq!(s.character_data_tab(), Some(Tab::Variables));
        assert!(!s.character_memory_result(ticket, character, Err("late".into())));
        let ticket = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|c| match c {
                Command::CharacterInspector(ticket, _, InspectorAction::Read) => Some(ticket),
                _ => None,
            })
            .unwrap();
        assert!(s.inspector_result(ticket, character, Err("read failed".into())));
        let inspector = s.data_tab_binding(Tab::Variables).unwrap();
        s.data_tab_intent(Some(inspector), Tab::Events);
        assert_eq!(s.character_data_tab(), Some(Tab::Events));
        let ticket = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|c| match c {
                Command::CharacterInspector(ticket, _, InspectorAction::Events(None)) => {
                    Some(ticket)
                }
                _ => None,
            })
            .unwrap();
        assert!(s.inspector_result(ticket, character, Err("read failed".into())));
        let events = s.data_tab_binding(Tab::Events).unwrap();
        s.data_tab_intent(Some(events), Tab::Variables);
        assert_eq!(s.character_data_tab(), Some(Tab::Variables));
        let ticket = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|c| match c {
                Command::CharacterInspector(ticket, _, InspectorAction::Read) => Some(ticket),
                _ => None,
            })
            .unwrap();
        assert!(s.inspector_result(ticket, character, Err("read failed".into())));
        let inspector = s.data_tab_binding(Tab::Variables).unwrap();
        s.navigate(Page::Home);
        s.data_tab_intent(Some(inspector), Tab::History);
        assert!(s.character_data_tab().is_none());
    }
}

use std::{path::PathBuf, sync::Arc};

use super::{
    features::session::SessionSlot, settings_state::Tab, shell_route::SectionLease, state::State,
};
use neuromita::{
    launcher::{LocationOpener, SystemLocationOpener},
    settings::SettingsArea,
};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct TranslationsFolder {
    pub directory: Option<PathBuf>,
    error: Option<String>,
    pub startup_error: Option<String>,
    pending: SessionSlot<PathBuf>,
    opener: Option<Arc<dyn LocationOpener>>,
}

pub(super) struct FolderBinding {
    section: SectionLease,
    directory: PathBuf,
}
pub(super) struct TranslationsRead<'a> {
    pub binding: Option<FolderBinding>,
    pub error: Option<&'a str>,
    pub startup_error: Option<&'a str>,
}

impl TranslationsFolder {
    fn begin(&mut self, directory: PathBuf) -> Option<Uuid> {
        if self.directory.as_ref() != Some(&directory) {
            return None;
        }
        let ticket = self.pending.try_open(directory)?;
        self.error = None;
        Some(ticket)
    }
    fn result(&mut self, ticket: Uuid, result: Result<(), String>) -> bool {
        let Some(directory) = self.pending.take(ticket) else {
            return false;
        };
        if self.directory.as_ref() == Some(&directory) {
            self.error = result.err();
        }
        true
    }
    #[cfg(test)]
    pub(crate) fn set_test_opener(&mut self, opener: Arc<dyn LocationOpener>) {
        self.opener = Some(opener);
    }
}

impl State {
    pub(super) fn translations_read(&self) -> TranslationsRead<'_> {
        let owner = &self.translations;
        let binding = self
            .settings_section_read("translations", false)
            .binding
            .filter(|section| {
                section.open
                    && owner.pending.is_none()
                    && self.mount().settings() == Some(Tab::Section(SettingsArea::Language))
            })
            .zip(owner.directory.clone())
            .map(|(section, directory)| FolderBinding { section, directory });
        TranslationsRead {
            binding,
            error: owner.error.as_deref(),
            startup_error: owner.startup_error.as_deref(),
        }
    }
    pub(super) fn open_translations_folder_at(&mut self, binding: &FolderBinding) {
        if self.mount().settings() != Some(Tab::Section(SettingsArea::Language))
            || binding.section.key != "translations"
            || !binding.section.open
            || !self.admits_section(binding.section)
        {
            return;
        }
        let directory = binding.directory.clone();
        let opener = self.translations.opener.clone();
        let handle = self.resource_handle();
        // In-memory Rune fixtures have no host. Only explicit test openers are invoked there.
        if handle.is_none() && opener.is_none() {
            return;
        }
        let Some(ticket) = self.translations.begin(directory.clone()) else {
            return;
        };
        let process = move || {
            std::fs::create_dir_all(&directory)
                .map_err(|error| format!("{}: {error}", directory.display()))?;
            opener
                .as_deref()
                .unwrap_or(&SystemLocationOpener)
                .open(&directory)
                .map_err(|error| error.to_string())
        };
        if let Some(handle) = handle {
            // Once admitted, the explicit folder-open intent is independent of page navigation.
            if let Err(error) = rune::task::spawn("translations-folder", move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(process))
                    .unwrap_or_else(|_| Err("Translations folder task panicked".into()));
                handle.update_if(move |state, _| {
                    state.translations.result(ticket, result)
                        && state.mount().settings() == Some(Tab::Section(SettingsArea::Language))
                        && state.settings_section_open("translations", false)
                });
            }) {
                self.translations.result(ticket, Err(error.to_string()));
            }
        } else {
            self.translations.result(ticket, process());
        }
    }
}

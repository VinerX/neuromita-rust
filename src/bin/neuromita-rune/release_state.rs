//! Navigation and command adapter for the Presenter-owned release feed.
pub(super) use super::features::releases::ReleaseUi;
use super::{
    features::releases::Surface,
    settings_state::Tab,
    shell_route::{Mount, MountLease},
    state::{Page, State},
};
use crate::desktop_common::contracts::Command;
use neuromita::{presentation::ReleaseLoadState, releases::ReleaseRecord, settings::SettingsArea};

fn surface_mount(surface: Surface) -> Mount {
    match surface {
        Surface::Home => Mount::Page(Page::Home),
        Surface::Updates => Mount::Settings(Tab::Section(SettingsArea::Updates)),
        Surface::Full => Mount::Page(Page::Releases),
    }
}

#[derive(Clone, Copy)]
pub(super) struct ReleaseBinding {
    mount: MountLease,
    surface: Surface,
    details_revision: u64,
}

pub(super) enum ReleaseIntent<'a> {
    Toggle(&'a str),
    Open(&'a str),
    Refresh,
    BrowseAll,
}

pub(super) struct ReleaseRead<'a> {
    pub binding: ReleaseBinding,
    pub state: &'a ReleaseLoadState,
    pub records: &'a [ReleaseRecord],
    pub expanded: Option<&'a str>,
    pub can_refresh: bool,
    pub can_browse: bool,
}

impl State {
    pub(super) fn release_surface(&self) -> Option<Surface> {
        match self.mount() {
            Mount::Page(Page::Home) => Some(Surface::Home),
            Mount::Settings(Tab::Section(SettingsArea::Updates)) => Some(Surface::Updates),
            Mount::Page(Page::Releases) => Some(Surface::Full),
            _ => None,
        }
    }

    pub(super) fn release_read(&self, surface: Surface) -> Option<ReleaseRead<'_>> {
        let mount = self.mount_lease(surface_mount(surface))?;
        let ui = &self.release_ui;
        let snapshot = ui.snapshot();
        let records = &snapshot.records;
        let count = records.len().min(surface.limit());
        Some(ReleaseRead {
            binding: ReleaseBinding {
                mount,
                surface,
                details_revision: ui.details_epoch(),
            },
            state: &snapshot.state,
            records: &records[..count],
            expanded: if surface == Surface::Full {
                ui.expanded()
            } else {
                None
            },
            can_refresh: surface != Surface::Home && self.engine_live() && ui.can_refresh(),
            can_browse: self.can_browse_releases(surface),
        })
    }

    fn can_browse_releases(&self, surface: Surface) -> bool {
        match surface {
            Surface::Home => true,
            Surface::Updates => self.preview || self.engine_live(),
            Surface::Full => false,
        }
    }

    pub(super) fn release_intent(
        &mut self,
        binding: ReleaseBinding,
        intent: ReleaseIntent<'_>,
        tx: &mut rune::Tx,
    ) {
        if !self.admits_mount(binding.mount) || self.release_surface() != Some(binding.surface) {
            tx.live_only();
            return;
        }
        match intent {
            ReleaseIntent::Toggle(id) if binding.surface == Surface::Full => {
                if !self.release_ui.toggle(binding.details_revision, id) {
                    tx.live_only();
                }
            }
            ReleaseIntent::Open(id) => {
                if let Some(url) = self.release_ui.url(binding.surface, id) {
                    let _ = tx.open_url(url);
                }
                tx.live_only();
            }
            ReleaseIntent::Refresh
                if binding.surface != Surface::Home
                    && self.engine_live()
                    && self.release_ui.can_refresh() =>
            {
                self.dispatch(Command::RefreshReleases);
            }
            ReleaseIntent::BrowseAll if self.can_browse_releases(binding.surface) => {
                self.navigate(Page::Releases)
            }
            _ => tx.live_only(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::state::Connection;
    use super::*;
    use neuromita::presentation::ReleasesSnapshot;
    use std::sync::Arc;

    #[test]
    fn release_refresh_revalidates_surface_navigation_and_feed_state() {
        let (mut s, mut rx) = State::fixture_with_command_channel();
        s.connection = Connection::Connected("fixture".into());
        s.navigate(Page::Releases);
        let old = s.release_read(Surface::Full).unwrap().binding;
        s.navigate(Page::Home);
        let home = s.release_read(Surface::Home).unwrap().binding;
        s.navigate(Page::Releases);
        let current = s.release_read(Surface::Full).unwrap().binding;
        let mut tx = rune::Tx::default();
        assert!(s.release_read(Surface::Updates).is_none());
        s.release_intent(old, ReleaseIntent::Refresh, &mut tx);
        s.release_intent(home, ReleaseIntent::Refresh, &mut tx);
        s.release_ui.observe(Arc::new(ReleasesSnapshot {
            state: ReleaseLoadState::Loading,
            closed: false,
            records: Arc::from([]),
        }));
        s.release_intent(current, ReleaseIntent::Refresh, &mut tx);
        s.release_ui.observe(Arc::new(ReleasesSnapshot {
            state: ReleaseLoadState::Ready,
            closed: true,
            records: Arc::from([]),
        }));
        s.release_intent(current, ReleaseIntent::Refresh, &mut tx);
        assert!(rx.try_recv().is_err());
        s.release_ui.observe(Arc::new(ReleasesSnapshot {
            state: ReleaseLoadState::Ready,
            closed: false,
            records: Arc::from([]),
        }));
        s.release_intent(current, ReleaseIntent::Refresh, &mut tx);
        assert!(matches!(rx.try_recv(), Ok(Command::RefreshReleases)));
    }

    #[test]
    fn stale_home_browse_cannot_reopen_releases_after_returning_home() {
        let mut s = State::fixture();
        let old = s.release_read(Surface::Home).unwrap().binding;
        s.navigate(Page::About);
        s.navigate(Page::Home);
        s.release_intent(old, ReleaseIntent::BrowseAll, &mut rune::Tx::default());
        assert_eq!(s.mount(), Mount::Page(Page::Home));
        let current = s.release_read(Surface::Home).unwrap().binding;
        s.release_intent(current, ReleaseIntent::BrowseAll, &mut rune::Tx::default());
        assert_eq!(s.mount(), Mount::Page(Page::Releases));
    }
}

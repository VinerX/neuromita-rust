//! Shared filesystem operation protocol; each capability owns its pending receipt.
use super::{
    file_work::FileWork,
    settings_state::Tab,
    state::{Page, State},
};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FolderKind {
    Gallery,
    BeatCache,
}

struct FolderIntent {
    path: PathBuf,
    navigation_epoch: u64,
    beat_epoch: Option<(u64, u64)>,
}

#[derive(Default)]
pub(super) struct FolderWork(Option<(FolderIntent, FileWork<()>)>);

impl FolderWork {
    pub fn pending(&self) -> bool {
        self.0.is_some()
    }

    fn poll(&mut self) -> Option<(FolderIntent, Result<(), String>)> {
        let receipt = self.0.as_ref()?.1.poll()?;
        let (intent, _) = self.0.take().expect("polled folder task");
        Some((intent, receipt))
    }
}

impl FolderKind {
    fn visible(self, s: &State) -> bool {
        match self {
            Self::Gallery => s.mount().page() == Some(Page::Gallery),
            Self::BeatCache => s.beat_cache_mounted(),
        }
    }

    fn current_path(self, s: &State) -> Option<&Path> {
        if !self.visible(s) {
            return None;
        }
        match self {
            Self::Gallery => s.gallery_ui.model().directory(),
            Self::BeatCache if s.engine_live() => s
                .beats()
                .view()?
                .as_ref()
                .ok()
                .map(|view| view.cache_root.as_path()),
            _ => None,
        }
    }

    fn work(self, s: &mut State) -> &mut FolderWork {
        match self {
            Self::Gallery => &mut s.gallery_ui.folder,
            Self::BeatCache => &mut s.beat_cache_folder_work,
        }
    }
}

fn prepare_folder(kind: FolderKind, path: &Path) -> Result<(), String> {
    let result = match kind {
        FolderKind::Gallery => match std::fs::create_dir(path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
            result => result,
        },
        FolderKind::BeatCache => std::fs::create_dir_all(path),
    };
    result.map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
pub(super) struct LogsBinding {
    mount: super::shell_route::MountLease,
    source: u64,
}

pub(super) enum LogsIntent {
    Activity(super::state::activity::Activity),
    Refresh,
    Copy,
    Diagnostics,
    OpenFolder,
}

pub(super) struct LogsRead<'a> {
    pub binding: LogsBinding,
    pub path: Option<&'a Path>,
    pub loading: bool,
    pub empty: bool,
    pub error: Option<&'a str>,
    pub folder_error: Option<&'a str>,
    pub document_epoch: u64,
}

impl State {
    pub(super) fn open_gallery_folder(&mut self, tx: &mut rune::Tx) {
        self.open_resource_folder(FolderKind::Gallery, tx);
    }

    pub(super) fn open_beat_cache_folder(&mut self, tx: &mut rune::Tx) {
        if self.beats().ticket().is_some() {
            tx.live_only();
            return;
        }
        self.open_resource_folder(FolderKind::BeatCache, tx);
    }

    fn folder_error(&mut self, kind: FolderKind, error: String) {
        match kind {
            FolderKind::Gallery => {
                self.gallery_ui.set_folder_error(Some(error));
            }
            FolderKind::BeatCache => self.error = Some(error),
        }
    }

    fn open_resource_folder(&mut self, kind: FolderKind, tx: &mut rune::Tx) {
        if kind.work(self).pending() {
            tx.live_only();
            return;
        }
        let Some(path) = kind.current_path(self).map(Path::to_path_buf) else {
            tx.live_only();
            return;
        };
        if kind == FolderKind::Gallery {
            self.gallery_ui.set_folder_error(None);
        }
        let intent = FolderIntent {
            path: path.clone(),
            navigation_epoch: self.navigation_epoch(),
            beat_epoch: (kind == FolderKind::BeatCache).then(|| self.beat_scope()),
        };
        match FileWork::spawn("neuromita-open-folder", self.resource_handle(), move || {
            prepare_folder(kind, &path)
        }) {
            Ok(work) => {
                kind.work(self).0 = Some((intent, work));
                tx.request_poll();
            }
            Err(error) => self.folder_error(kind, error),
        }
    }

    fn poll_folder(&mut self, kind: FolderKind, tx: &mut rune::Tx) -> bool {
        let Some((intent, result)) = kind.work(self).poll() else {
            return false;
        };
        if intent.navigation_epoch == self.navigation_epoch()
            && kind.current_path(self) == Some(intent.path.as_path())
            && intent
                .beat_epoch
                .is_none_or(|scope| self.beat_scope() == scope)
            && let Err(error) =
                result.and_then(|()| tx.open_path(&intent.path).map_err(|e| e.to_string()))
        {
            self.folder_error(kind, error);
        }
        // A stale receipt may clear a visible busy indicator, but never dirties another page.
        kind.visible(self)
    }

    pub(super) fn logs_read(&self) -> Option<LogsRead<'_>> {
        let mount = self.mount_lease(super::shell_route::Mount::Page(Page::Logs))?;
        let log = self.log_ui.model();
        Some(LogsRead {
            binding: LogsBinding {
                mount,
                source: log.source_epoch(),
            },
            path: log.path(),
            loading: log.loading(),
            empty: log.is_empty(),
            error: log.error(),
            folder_error: log.folder_error(),
            document_epoch: log.epoch(),
        })
    }

    pub(super) fn logs_document(&self) -> &rune_kit::AnsiLog {
        self.log_ui.document()
    }

    pub(super) fn logs_intent(
        &mut self,
        binding: LogsBinding,
        intent: LogsIntent,
        tx: &mut rune::Tx,
    ) {
        if !self.admits_mount(binding.mount) || self.log_ui.model().source_epoch() != binding.source
        {
            tx.live_only();
            return;
        }
        match intent {
            LogsIntent::Refresh => {
                if !self.refresh_resource(Page::Logs) {
                    tx.live_only();
                }
            }
            LogsIntent::Copy => {
                if self.log_ui.model().error().is_none() && !self.log_ui.is_empty() {
                    tx.copy(self.log_ui.copy_text());
                }
                tx.live_only();
            }
            LogsIntent::Diagnostics => self.open_sandbox_diagnostics(),
            LogsIntent::Activity(activity) => {
                if !self.open_activity(activity) {
                    tx.live_only();
                }
            }
            LogsIntent::OpenFolder => {
                let Some(folder) = self.log_ui.model().path().and_then(Path::parent) else {
                    tx.live_only();
                    return;
                };
                let error = tx.open_path(folder).err().map(|e| e.to_string());
                if !self.log_ui.set_folder_error(error) {
                    tx.live_only();
                }
            }
        }
    }

    fn start_log_read(&mut self, interactive: bool) -> bool {
        self.log_ui.start_read(interactive, self.resource_handle())
    }

    pub(super) fn poll_resources(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        self.poll_thumbnail_retry(now, tx);
        let mounted = self.mount();
        let media_changed = match mounted.page() {
            Some(Page::Sandbox) => self.sandbox_ui.poll_media_ready(),
            Some(Page::Settings)
                if mounted.settings()
                    == Some(Tab::Section(neuromita::settings::SettingsArea::Characters)) =>
            {
                self.characters_ui
                    .data
                    .inspector_mut()
                    .is_some_and(|inspector| inspector.poll_preview_ready())
            }
            _ => false,
        };
        let gallery_active = mounted.page() == Some(Page::Gallery);
        let logs_active = mounted.page() == Some(Page::Logs);
        let handle = self.resource_handle();
        let gallery_changed = self.gallery_ui.tick(gallery_active, now, tx, handle);
        let file_changed = gallery_changed
            | self.poll_schema_file()
            | self.poll_folder(FolderKind::Gallery, tx)
            | self.poll_folder(FolderKind::BeatCache, tx)
            | (self.log_ui.poll_read() && logs_active)
            | self.gallery_ui.poll(gallery_active);
        let (refresh, wake) = self
            .log_ui
            .tick(logs_active && self.log_ui.model().path().is_some(), now);
        if let Some(duration) = wake {
            tx.wake_after(duration);
        }
        let log_changed = refresh && self.start_log_read(false);
        file_changed || log_changed || media_changed
    }

    pub fn refresh_resource(&mut self, page: Page) -> bool {
        if self.mount().page() != Some(page) {
            return false;
        }
        let Some(handle) = self.resource_handle() else {
            return false;
        };
        match page {
            Page::Logs => self.start_log_read(true),
            Page::Gallery => self.gallery_ui.refresh(Some(handle)),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{log_reader::LogCursor, log_state::LogUi};
    use super::*;
    use std::time::Duration;
    #[test]
    fn folder_work_only_publishes_to_the_current_navigation_scope() {
        let root = std::env::temp_dir().join(format!("neuromita-folder-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let first = root.join("stale");
        let second = root.join("current");
        let mut s = State::fixture();
        s.gallery_ui.bind(first.clone(), None);
        s.navigate(Page::Gallery);
        let mut rt = rune::Runtime::new(
            s,
            super::super::view,
            (1120.0, 680.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(State::poll_resources);
        rt.update_if(|s, tx| {
            s.open_gallery_folder(tx);
            assert!(s.gallery_ui.folder.pending());
            // Invalidate before any receipt can be consumed, even if the worker has finished.
            s.navigate(Page::Home);
            s.navigate(Page::Gallery);
            true
        });
        fn drain(rt: &mut rune::Runtime<State>) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while rt.state.gallery_ui.folder.pending() {
                rt.frame(0.016);
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            rt.frame(0.016);
        }
        drain(&mut rt);
        assert!(first.is_dir());
        assert!(rt.take_path_requests().is_empty());
        assert!(rt.state.gallery_ui.model().photos().is_ok());
        rt.update_if(|s, tx| {
            s.gallery_ui.bind(second.clone(), None);
            s.open_gallery_folder(tx);
            true
        });
        drain(&mut rt);
        assert!(second.is_dir());
        assert_eq!(
            rt.take_path_requests(),
            vec![rune::PathRequest {
                path: second,
                action: rune::PathAction::Open
            }]
        );
        let nested = root.join("cache/beat/index");
        prepare_folder(FolderKind::BeatCache, &nested).unwrap();
        assert!(nested.is_dir());
        prepare_folder(FolderKind::BeatCache, &nested).unwrap();
        prepare_folder(FolderKind::Gallery, &first).unwrap();
        let file = root.join("not-a-folder");
        std::fs::write(&file, b"fixture").unwrap();
        assert!(prepare_folder(FolderKind::Gallery, &file).is_err());
        assert!(prepare_folder(FolderKind::BeatCache, &file).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn independent_folder_owners_do_not_block_or_dirty_hidden_pages() {
        use super::super::state::Connection;
        use neuromita::{game_link::BeatCacheView, settings::SettingsArea};
        let root =
            std::env::temp_dir().join(format!("rune-independent-folders-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let gallery = root.join("Gallery");
        let beat = root.join("cache/beat");
        let mut s = State::fixture();
        s.gallery_ui.bind(gallery.clone(), None);
        s.navigate(Page::Gallery);
        s.open_gallery_folder(&mut rune::Tx::default());
        assert!(s.gallery_ui.folder.pending());
        s.navigate(Page::Settings);
        s.select_settings_tab(Tab::Section(SettingsArea::Games));
        s.set_settings_section_open("game-beat", true);
        s.preview = false;
        s.connection = Connection::Connected("fixture".into());
        s.seed_beat_cache_view(BeatCacheView {
            cache_root: beat.clone(),
            media_root: None,
            enabled: false,
            ready: false,
            stats: Default::default(),
        });
        s.open_beat_cache_folder(&mut rune::Tx::default());
        assert!(
            s.gallery_ui.folder.pending() && s.beat_cache_folder_work.pending(),
            "each owner has its own single flight"
        );
        s.navigate(Page::Home);
        let mut rt = rune::Runtime::new(
            s,
            super::super::view,
            (1120., 680.),
            rune::Env::new(true, 1.),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let baseline = rt.stats.rebuilds;
        rt.poll = Some(State::poll_resources);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while rt.state.gallery_ui.folder.pending() || rt.state.beat_cache_folder_work.pending() {
            rt.frame(0.016);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, baseline);
        assert!(gallery.is_dir() && beat.is_dir());
        assert!(rt.take_path_requests().is_empty());
        println!(
            "two independent authorized workers completed; hidden receipts: 0 root rebuilds, 0 shell requests"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn log_poll_is_page_scoped_and_does_not_catch_up_after_a_stall() {
        let mut r = LogUi::default();
        assert_eq!(r.tick(false, 0.0), (false, None));
        assert_eq!(r.tick(true, 0.0), (false, Some(Duration::from_secs(2))));
        assert_eq!(
            r.tick(true, 0.5),
            (false, Some(Duration::from_millis(1500)))
        );
        assert_eq!(r.tick(true, 2.0), (true, Some(Duration::from_secs(2))));
        assert_eq!(r.tick(true, 9.0), (true, Some(Duration::from_secs(2))));
        assert_eq!(r.tick(true, 9.0), (false, Some(Duration::from_secs(2))));
        assert_eq!(r.tick(false, 9.5), (false, None));
        assert_eq!(r.tick(false, 20.0), (false, None));
        assert_eq!(r.tick(true, 20.0), (false, Some(Duration::from_secs(2))));
    }
    #[test]
    fn log_worker_does_not_rebuild_on_idle_and_rejects_rebound_source() {
        let root = std::env::temp_dir().join(format!("rune-log-worker-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("session.log");
        let other = root.join("other.log");
        std::fs::write(&path, "INFO first\n").unwrap();
        std::fs::write(&other, "WARN new source\n").unwrap();
        let mut s = State::fixture();
        s.navigate(Page::Logs);
        s.log_ui.bind(path.clone());
        let mut rt = rune::Runtime::new(
            s,
            super::super::view,
            (1120.0, 680.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(State::poll_resources);
        fn drain(rt: &mut rune::Runtime<State>) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while rt.state.log_ui.reading() {
                rt.frame(0.0);
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            rt.frame(0.0);
        }
        rt.update_if(|s, _| {
            assert!(!s.start_log_read(false));
            assert!(!s.log_ui.model().loading());
            assert!(s.start_log_read(true));
            assert!(s.log_ui.model().loading());
            assert!(!s.start_log_read(true));
            true
        });
        drain(&mut rt);
        assert!(!rt.state.log_ui.model().loading());
        assert_eq!(rt.state.log_ui.copy_text(), "INFO first");
        rt.settle_all();
        rt.frame(0.0);
        let baseline = rt.stats.rebuilds;
        for _ in 0..3 {
            rt.update_if(|s, _| s.start_log_read(false));
            drain(&mut rt);
            assert_eq!(
                rt.stats.rebuilds, baseline,
                "idle log poll rebuilt the root"
            );
        }
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"DEBUG second\n")
            .unwrap();
        rt.update_if(|s, _| s.start_log_read(false));
        drain(&mut rt);
        assert_eq!(rt.state.log_ui.copy_text(), "INFO first\nDEBUG second");
        println!("3 unchanged periodic reads: zero root rebuilds; append delivered");
        rt.update_if(|s, _| {
            s.start_log_read(false);
            s.log_ui.bind(other.clone());
            s.start_log_read(true);
            true
        });
        drain(&mut rt);
        assert_eq!(rt.state.log_ui.copy_text(), "WARN new source");
        rt.update_if(|s, _| {
            s.navigate(Page::Home);
            true
        });
        rt.frame(0.0);
        assert!(!rt.state.log_ui.scheduled());
        assert!(!rt.state.log_ui.reading());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn log_tail_is_bounded_and_uses_exact_source() {
        let root = std::env::temp_dir().join(format!("rune-resources-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("session.log");
        std::fs::write(
            &path,
            (0..1000)
                .map(|i| format!("line {i} {}\n", "x".repeat(150)))
                .collect::<String>(),
        )
        .unwrap();
        let (_, delta) = LogCursor::default().read(&path).unwrap();
        let mut log = LogUi::default();
        log.observe(Ok(delta));
        let text = log.copy_text();
        assert!(text.lines().count() <= 500);
        assert!(text.len() <= 65536);
        assert!(text.lines().last().unwrap().starts_with("line 999 "));
        assert!(text.lines().next().unwrap().starts_with("line "));
        let exact = format!("first complete\n{}\n", "x\n".repeat(200));
        std::fs::write(&path, format!("{}\n{exact}", "x".repeat(65535))).unwrap();
        let (_, delta) = LogCursor::default().read(&path).unwrap();
        log.observe(Ok(delta));
        assert!(log.copy_text().starts_with("first complete\n"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

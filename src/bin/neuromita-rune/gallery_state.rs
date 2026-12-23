//! Gallery owns display-sized thumbnails, one original preview and its async directory scan.
#[cfg(test)]
use super::features::gallery::PAGE_SIZE;
pub(super) use super::features::gallery::Photo;
use super::features::gallery::{Action, Gallery};
use super::{file_work::FileWork, state::State};
use rune::{AppHandle, Image, ImageCache, ImageLimits, Waker};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

const THUMB_PT: f32 = 240.0;
const MAX_THUMB_SIDE: u32 = 512;
const SOURCE_SIDE: u32 = 8192;
const SOURCE_PIXELS: u64 = (SOURCE_SIDE as u64) * (SOURCE_SIDE as u64);

fn scan(directory: &Path) -> Result<Vec<Photo>, String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut photos = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if !matches!(
            path.extension()
                .and_then(|v| v.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
        ) {
            continue;
        }
        if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        photos.push(Photo {
            path,
            modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            bytes: metadata.len(),
        });
    }
    photos.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.path.cmp(&a.path))
    });
    Ok(photos)
}

fn directory_stamp(path: &Path) -> Result<Option<SystemTime>, String> {
    match std::fs::metadata(path).and_then(|metadata| metadata.modified()) {
        Ok(time) => Ok(Some(time)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn photo_directory(
    config: &neuromita::launcher::LauncherConfig,
    source: Option<PathBuf>,
) -> PathBuf {
    let root = source.unwrap_or_else(|| {
        neuromita::launcher::LauncherApi::install(config)
            .ok()
            .and_then(|install| install.executable.parent().map(Path::to_owned))
            .unwrap_or_else(|| config.install_root.clone())
    });
    root.join("Gallery")
}

fn thumbnail_side(scale: f32) -> u32 {
    super::image_policy::physical_side(THUMB_PT, scale, MAX_THUMB_SIDE)
}

fn thumbnail_limits() -> ImageLimits {
    super::image_policy::static_limits(MAX_THUMB_SIDE, SOURCE_PIXELS)
}

pub(super) struct GalleryUi {
    model: Gallery,
    pub folder: super::resource_state::FolderWork,
    pub thumbs: Vec<(usize, Image)>,
    preview: Option<Image>,
    pub zoom: rune_kit::StageZoom,
    thumb_side: u32,
    ready_count: usize,
    waker: Waker,
    cache: ImageCache,
    work: Option<(uuid::Uuid, FileWork<GalleryScan>)>,
    automatic: bool,
    stamp: Option<Option<SystemTime>>,
    probe: Option<FileWork<Option<SystemTime>>>,
    next_probe: Option<f64>,
}

struct GalleryScan {
    stamp: Option<SystemTime>,
    photos: Vec<Photo>,
}

impl Default for GalleryUi {
    fn default() -> Self {
        let waker: Waker = Arc::new(|| {});
        Self {
            model: Default::default(),
            folder: Default::default(),
            thumbs: Vec::new(),
            preview: None,
            zoom: Default::default(),
            thumb_side: thumbnail_side(1.0),
            ready_count: 0,
            cache: ImageCache::new(waker.clone()),
            waker,
            work: None,
            automatic: false,
            stamp: None,
            probe: None,
            next_probe: None,
        }
    }
}

impl GalleryUi {
    pub fn bind_launcher(
        &mut self,
        config: &neuromita::launcher::LauncherConfig,
        handle: AppHandle<State>,
    ) {
        let source = std::env::var_os("NEUROMITA_PHOTO_ROOT").filter(|root| !root.is_empty());
        self.bind(
            photo_directory(config, source.map(PathBuf::from)),
            Some(handle),
        );
    }

    pub fn bind(&mut self, directory: PathBuf, wake: Option<AppHandle<State>>) {
        if !self.model.bind(directory) {
            return;
        }
        self.work = None;
        self.stamp = None;
        self.probe = None;
        self.next_probe = None;
        self.folder = Default::default();
        self.clear_images();
        self.waker = Arc::new(move || {
            if let Some(handle) = &wake {
                handle.wake();
            }
        });
        self.cache = ImageCache::new(self.waker.clone());
    }

    pub fn model(&self) -> &Gallery {
        &self.model
    }
    pub fn set_folder_error(&mut self, error: Option<String>) -> bool {
        self.model.set_folder_error(error)
    }
    pub fn loading(&self) -> bool {
        self.model.loading()
    }
    pub fn count(&self) -> usize {
        self.model.count()
    }
    pub fn pages(&self) -> usize {
        self.model.pages()
    }
    pub fn photo(&self, index: usize) -> Option<&Photo> {
        self.model.photo(index)
    }
    pub fn selected(&self) -> Option<(usize, &Image)> {
        self.model.selected().zip(self.preview.as_ref())
    }

    fn ready_images(&self) -> usize {
        self.thumbs
            .iter()
            .filter(|(_, image)| image.is_ready())
            .count()
            + usize::from(self.preview.as_ref().is_some_and(|image| image.is_ready()))
    }

    fn rebuild_thumbs(&mut self) {
        self.thumbs.clear();
        for index in self.model.visible_indices() {
            if let Some(photo) = self.model.photo(index) {
                let image = self.cache.file_scaled_with_limits(
                    &photo.path,
                    self.thumb_side as f32,
                    1.0,
                    thumbnail_limits(),
                );
                self.thumbs.push((index, image));
            }
        }
        self.ready_count = self.ready_images();
    }

    pub fn set_scale(&mut self, scale: f32) -> bool {
        let side = thumbnail_side(scale);
        if self.thumb_side == side {
            return false;
        }
        self.thumb_side = side;
        if self.model.selected().is_some() {
            return false;
        }
        self.rebuild_thumbs();
        !self.thumbs.is_empty()
    }

    pub fn enter(&mut self) {
        if self.model.selected().is_none() && self.thumbs.is_empty() {
            self.rebuild_thumbs();
        }
    }

    fn clear_images(&mut self) {
        self.preview = None;
        self.thumbs.clear();
        self.zoom = Default::default();
        self.ready_count = 0;
    }

    pub fn leave(&mut self) {
        self.model.leave();
        self.clear_images();
    }

    fn project_selection(&mut self) {
        self.clear_images();
        if let Some(photo) = self.model.selected().and_then(|i| self.model.photo(i)) {
            self.preview = Some(self.cache.file(&photo.path, THUMB_PT, 1.0));
            self.ready_count = self.ready_images();
        } else {
            self.rebuild_thumbs();
        }
    }

    pub fn act(&mut self, epoch: u64, action: Action) -> bool {
        if !self.model.act(epoch, action) {
            return false;
        }
        self.project_selection();
        true
    }

    fn show_visible(&mut self, epoch: u64, expected: &Photo) -> bool {
        if !self.model.select(epoch, expected) {
            return false;
        }
        self.project_selection();
        true
    }

    fn project_scan(&mut self, active: bool) {
        self.clear_images();
        self.cache = ImageCache::new(self.waker.clone());
        if active {
            self.rebuild_thumbs();
        }
    }

    #[cfg(test)]
    pub fn replace(&mut self, result: Result<Vec<Photo>, String>, active: bool) {
        self.model.replace(result);
        self.project_scan(active);
    }

    pub fn refresh(&mut self, wake: Option<AppHandle<State>>) -> bool {
        let ticket = uuid::Uuid::new_v4();
        let Some(path) = self.model.begin_scan(ticket) else {
            return false;
        };
        self.automatic = false;
        self.probe = None;
        match FileWork::spawn("neuromita-gallery-scan", wake, move || {
            Ok(GalleryScan {
                stamp: directory_stamp(&path)?,
                photos: scan(&path)?,
            })
        }) {
            Ok(work) => self.work = Some((ticket, work)),
            Err(error) => {
                self.model.complete_scan(ticket, Err(error));
                self.project_scan(true);
            }
        }
        true
    }

    pub fn tick(
        &mut self,
        active: bool,
        now: f64,
        tx: &mut rune::Tx,
        handle: Option<AppHandle<State>>,
    ) -> bool {
        if !active || self.model.selected().is_some() || handle.is_none() || !now.is_finite() {
            self.next_probe = None;
            self.probe = None;
            return false;
        }
        let Some(path) = self.model.directory() else {
            return false;
        };
        const INTERVAL: f64 = 2.0;
        let deadline = self.next_probe.get_or_insert(now + INTERVAL);
        let due = now >= *deadline;
        if due {
            *deadline = now + INTERVAL;
        }
        tx.wake_after(std::time::Duration::from_secs_f64(
            (*deadline - now).max(0.0),
        ));
        if let Some(result) = self.probe.as_ref().and_then(FileWork::poll) {
            self.probe = None;
            if result.ok() != self.stamp {
                let started = self.refresh(handle);
                self.automatic = started;
                return started;
            }
        }
        if due && self.work.is_none() && self.probe.is_none() {
            let path = path.to_owned();
            self.probe = FileWork::spawn("neuromita-gallery-stat", handle, move || {
                directory_stamp(&path)
            })
            .ok();
        }
        false
    }

    pub fn poll(&mut self, active: bool) -> bool {
        let defer = self.automatic && active && self.model.selected().is_some();
        let result = self
            .work
            .as_ref()
            .filter(|_| !defer)
            .and_then(|(ticket, work)| work.poll().map(|result| (*ticket, result)));
        let mut changed = false;
        if let Some((ticket, result)) = result {
            self.work = None;
            self.stamp = result.as_ref().ok().map(|scan| scan.stamp);
            let reuse = self.automatic
                && result.as_ref().is_ok_and(|scan| {
                    self.model.photos().as_ref().is_ok_and(|old| {
                        let versions: std::collections::HashMap<_, _> =
                            old.iter().map(|photo| (&photo.path, photo)).collect();
                        scan.photos.iter().all(|photo| {
                            versions
                                .get(&photo.path)
                                .is_none_or(|previous| *previous == photo)
                        })
                    })
                });
            changed = self
                .model
                .complete_scan(ticket, result.map(|scan| scan.photos));
            if changed {
                if reuse && active {
                    self.rebuild_thumbs();
                } else {
                    self.project_scan(active);
                }
            }
        }
        let ready = self.ready_images();
        changed |= self.ready_count != ready;
        self.ready_count = ready;
        active && changed
    }
}

#[derive(Clone, Copy)]
pub(super) struct GalleryBinding {
    mount: super::shell_route::MountLease,
    revision: u64,
}
impl GalleryBinding {
    pub(super) fn stage_key(self) -> String {
        format!("gallery-stage-{}-{}", self.mount.epoch(), self.revision)
    }
}

pub(super) enum GalleryIntent<'a> {
    Navigate(Action),
    Select(&'a Photo),
    Open(&'a Photo),
    Refresh,
    OpenFolder,
    Scale(f32),
}

/// Borrowed render projection. No mutable owner, worker or cache is exposed.
pub(super) struct GalleryRead<'a> {
    pub binding: GalleryBinding,
    pub directory: Option<&'a Path>,
    pub folder_pending: bool,
    pub folder_error: Option<&'a str>,
    pub loading: bool,
    pub count: usize,
    pub page: usize,
    pub pages: usize,
    pub newest_first: bool,
    pub scan_error: Option<&'a str>,
    pub thumbnails: &'a [(usize, Image)],
    pub selected: Option<(usize, &'a Image)>,
    pub zoom: &'a rune_kit::StageZoom,
    model: &'a Gallery,
}

impl GalleryRead<'_> {
    pub fn photo(&self, index: usize) -> Option<&Photo> {
        self.model.photo(index)
    }
}

impl State {
    pub(super) fn gallery_read(&self) -> Option<GalleryRead<'_>> {
        use super::{shell_route::Mount, state::Page};
        let mount = self.mount_lease(Mount::Page(Page::Gallery))?;
        let ui = &self.gallery_ui;
        let model = ui.model();
        Some(GalleryRead {
            binding: GalleryBinding {
                mount,
                revision: model.epoch(),
            },
            directory: model.directory(),
            folder_pending: ui.folder.pending(),
            folder_error: model.folder_error(),
            loading: model.loading(),
            count: model.count(),
            page: model.page(),
            pages: model.pages(),
            newest_first: model.newest_first(),
            scan_error: model.photos().as_ref().err().map(String::as_str),
            thumbnails: &ui.thumbs,
            selected: ui.selected(),
            zoom: &ui.zoom,
            model,
        })
    }

    // Stage keys retire on mount/selection changes; Rune may still call a retired drag for cancellation.
    pub(super) fn gallery_stage_zoom(&mut self) -> &mut rune_kit::StageZoom {
        &mut self.gallery_ui.zoom
    }

    pub(super) fn gallery_intent(
        &mut self,
        binding: GalleryBinding,
        intent: GalleryIntent<'_>,
        tx: &mut rune::Tx,
    ) {
        if !self.admits_mount(binding.mount) {
            tx.live_only();
            return;
        }
        if !matches!(intent, GalleryIntent::Scale(_))
            && self.gallery_ui.model().epoch() != binding.revision
        {
            tx.live_only();
            return;
        }
        match intent {
            GalleryIntent::Navigate(action) => {
                if !self.gallery_ui.act(binding.revision, action) {
                    tx.live_only();
                }
            }
            GalleryIntent::Select(photo) => {
                if !self.gallery_ui.show_visible(binding.revision, photo) {
                    tx.live_only();
                }
            }
            GalleryIntent::Open(photo) => {
                let Some(path) = self.gallery_ui.model().open_path(binding.revision, photo) else {
                    tx.live_only();
                    return;
                };
                if let Err(error) = tx.open_path(path) {
                    self.error = Some(error.to_string());
                } else {
                    tx.live_only();
                }
            }
            GalleryIntent::Refresh => {
                if !self.refresh_resource(super::state::Page::Gallery) {
                    tx.live_only();
                }
            }
            GalleryIntent::OpenFolder => self.open_gallery_folder(tx),
            GalleryIntent::Scale(scale) => {
                if !self.gallery_ui.set_scale(scale) {
                    tx.live_only();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_policy_respects_device_scale_and_memory_ceiling() {
        assert_eq!(thumbnail_side(1.0), 240);
        assert_eq!(thumbnail_side(1.25), 300);
        assert_eq!(thumbnail_side(2.0), 480);
        assert_eq!(thumbnail_side(3.0), 512);
        assert_eq!(thumbnail_side(f32::NAN), 240);
        let limits = thumbnail_limits();
        assert_eq!(limits.max_side(), MAX_THUMB_SIDE);
        assert_eq!(limits.max_alloc(), 1024 * 1024);
        assert_eq!(limits.max_source_alloc(), 256 * 1024 * 1024);
        assert!(limits.first_frame_only());
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("rune-gallery-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn drain_scan(gallery: &mut GalleryUi, active: bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while gallery.loading() {
            let changed = gallery.poll(active);
            if !active {
                assert!(!changed, "hidden scan invalidated view");
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn refresh_uses_new_pixels_even_if_retiring_handle_keeps_old_path_alive() {
        let root = TempDir::new();
        let other = TempDir::new();
        let path = root.0.join("a.png");
        rune::render::write_png(&path, 800, 400, &vec![255; 800 * 400 * 4]).unwrap();
        std::fs::write(other.0.join("only-new.jpg"), b"fixture").unwrap();
        let mut gallery = GalleryUi::default();
        gallery.bind(root.0.clone(), None);
        assert!(gallery.refresh(None));
        drain_scan(&mut gallery, true);
        let old = gallery.thumbs[0].1.clone();
        assert_eq!(old.wait().unwrap(), [240, 120]);
        rune::render::write_png(&path, 400, 800, &vec![255; 800 * 400 * 4]).unwrap();
        assert!(gallery.refresh(None));
        drain_scan(&mut gallery, true);
        let fresh = &gallery.thumbs[0].1;
        assert_eq!(fresh.wait().unwrap(), [120, 240]);
        assert_eq!(old.size(), Some([240, 120]));
        // Both workers can finish, but only the currently owned receiver can publish.
        assert!(gallery.refresh(None));
        gallery.bind(other.0.clone(), None);
        assert!(gallery.refresh(None));
        drain_scan(&mut gallery, false);
        assert!(gallery.thumbs.is_empty() && gallery.selected().is_none());
        assert_eq!(gallery.photo(0).unwrap().path, other.0.join("only-new.jpg"));
        assert_eq!(gallery.count(), 1);
    }

    #[test]
    fn decoded_thumbnail_page_has_a_constructive_mip_budget() {
        let root = TempDir::new();
        let path = root.0.join("first.png");
        rune::render::write_png(&path, 1024, 1024, &vec![255; 1024 * 1024 * 4]).unwrap();
        for i in 1..PAGE_SIZE {
            std::fs::copy(&path, root.0.join(format!("photo-{i}.png"))).unwrap();
        }
        let mut gallery = GalleryUi::default();
        gallery.replace(scan(&root.0), true);
        let measure = |g: &GalleryUi, expected: u32| -> usize {
            assert_eq!(g.thumbs.len(), PAGE_SIZE);
            g.thumbs
                .iter()
                .map(|(_, image)| {
                    assert_eq!(image.wait().unwrap(), [expected, expected]);
                    assert!(!image.is_animated());
                    image.decoded_bytes()
                })
                .sum()
        };
        let one = measure(&gallery, 240);
        assert!(gallery.set_scale(1.25));
        let fractional = measure(&gallery, 300);
        assert!(gallery.set_scale(3.0));
        let capped = measure(&gallery, 512);
        let mip_pixels: usize = (0..=9).map(|level| (512usize >> level).pow(2)).sum();
        assert!(capped <= PAGE_SIZE * mip_pixels * 4);
        println!(
            "gallery 16 images: 1x={one} bytes, 1.25x={fractional}, 3x capped={capped}, ceiling={}",
            PAGE_SIZE * mip_pixels * 4
        );
        let photo = gallery.photo(0).unwrap().clone();
        assert!(gallery.show_visible(gallery.model().epoch(), &photo));
        assert!(gallery.thumbs.is_empty());
        let original = &gallery.selected().unwrap().1;
        assert_eq!(original.wait().unwrap(), [1024, 1024]);
        println!("one original preview={} bytes", original.decoded_bytes());
        gallery.leave();
        assert!(gallery.selected().is_none() && gallery.thumbs.is_empty());
        gallery.enter();
        assert_eq!(gallery.thumbs.len(), PAGE_SIZE);
    }

    #[test]
    fn gallery_selection_uses_visible_identity_not_stale_position() {
        let root = TempDir::new();
        for name in ["a.png", "b.png"] {
            rune::render::write_png(&root.0.join(name), 8, 8, &vec![127; 8 * 8 * 4]).unwrap();
        }
        let mut photos = scan(&root.0).unwrap();
        let old = photos[0].clone();
        let other = photos[1].clone();
        assert_ne!(old.key(), other.key());
        let mut state = State::fixture();
        state.navigate(super::super::state::Page::Gallery);
        let retired = state.gallery_read().unwrap().binding;
        photos.swap(0, 1);
        state.gallery_ui.replace(Ok(photos.clone()), true);
        state.gallery_intent(
            retired,
            GalleryIntent::Select(&old),
            &mut rune::Tx::default(),
        );
        assert!(state.gallery_ui.selected().is_none());
        state.gallery_intent(
            state.gallery_read().unwrap().binding,
            GalleryIntent::Select(&old),
            &mut rune::Tx::default(),
        );
        assert_eq!(state.gallery_ui.selected().unwrap().0, 1);
        assert_eq!(state.gallery_ui.photo(1), Some(&old));
        state
            .gallery_ui
            .act(state.gallery_ui.model().epoch(), Action::Close);
        photos[1].bytes += 1;
        state.gallery_ui.replace(Ok(photos), true);
        state.gallery_intent(
            state.gallery_read().unwrap().binding,
            GalleryIntent::Select(&old),
            &mut rune::Tx::default(),
        );
        assert!(state.gallery_ui.selected().is_none());
        let old_mount = state.gallery_read().unwrap().binding;
        state.navigate(super::super::state::Page::Home);
        state.navigate(super::super::state::Page::Gallery);
        state.gallery_intent(
            old_mount,
            GalleryIntent::Select(&other),
            &mut rune::Tx::default(),
        );
        assert!(state.gallery_ui.selected().is_none());
        let mut rt = rune::Runtime::new(
            state,
            super::super::view,
            (1120., 680.),
            rune::Env::new(true, 1.),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update(|_, tx| tx.focus(&other.key(), true));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some(other.key().as_str()));
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.gallery_ui.selected().unwrap().0, 0);
        rt.update(|s, tx| {
            s.gallery_intent(
                s.gallery_read().unwrap().binding,
                GalleryIntent::Open(&old),
                tx,
            )
        });
        rt.frame(0.016);
        assert!(rt.take_path_requests().is_empty());
        rt.update(|s, tx| {
            s.gallery_intent(
                s.gallery_read().unwrap().binding,
                GalleryIntent::Open(&other),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(
            rt.take_path_requests(),
            vec![rune::PathRequest {
                path: other.path,
                action: rune::PathAction::Open
            }]
        );
    }

    #[test]
    fn visible_grid_detects_creation_after_an_empty_scan() {
        let root = TempDir::new();
        let directory = root.0.join("Gallery");
        let host = rune::App::new(rune::AppSpec::new(
            "Gallery test",
            (800.0, 600.0),
            State::fixture,
            super::super::view,
        ));
        let mut gallery = GalleryUi::default();
        gallery.bind(directory.clone(), None);
        gallery.refresh(None);
        drain_scan(&mut gallery, true);
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("selfie.png"), b"fixture").unwrap();
        let mut tx = rune::Tx::default();
        gallery.tick(false, 0.0, &mut tx, Some(host.handle()));
        assert!(gallery.next_probe.is_none() && gallery.probe.is_none());
        gallery.tick(true, 0.0, &mut tx, Some(host.handle()));
        assert!(gallery.probe.is_none());
        gallery.tick(true, 2.0, &mut tx, Some(host.handle()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while gallery.count() == 0 {
            gallery.tick(true, 2.1, &mut tx, Some(host.handle()));
            gallery.poll(true);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let epoch = gallery.model().epoch();
        gallery.tick(true, 4.1, &mut tx, Some(host.handle()));
        while gallery.probe.is_some() {
            gallery.tick(true, 4.2, &mut tx, Some(host.handle()));
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(!gallery.loading());
        assert_eq!(gallery.model().epoch(), epoch);
    }

    #[cfg(windows)]
    #[test]
    fn nested_player_uses_gallery_beside_executable() {
        let root = TempDir::new();
        let player = root.0.join("player");
        std::fs::create_dir(&player).unwrap();
        std::fs::write(player.join("NeuroMita.exe"), b"MZfixture").unwrap();
        let config = neuromita::launcher::LauncherConfig::new(root.0.clone());
        assert_eq!(
            photo_directory(&config, None),
            player.canonicalize().unwrap().join("Gallery")
        );
    }

    #[test]
    fn editor_photo_root_is_independent_of_launcher_and_vision() {
        let root = TempDir::new();
        let config = neuromita::launcher::LauncherConfig::new(root.0.join("install"));
        let editor = root.0.join("editor");
        let gallery = photo_directory(&config, Some(editor.clone()));
        assert_eq!(gallery, editor.join("Gallery"));
        assert_eq!(directory_stamp(&gallery).unwrap(), None);
        std::fs::create_dir_all(&gallery).unwrap();
        assert!(directory_stamp(&gallery).unwrap().is_some());
        std::fs::create_dir(editor.join("Vision")).unwrap();
        std::fs::write(editor.join("Vision/frame.png"), b"frame").unwrap();
        std::fs::write(gallery.join("selfie.png"), b"photo").unwrap();
        assert_eq!(scan(&gallery).unwrap().len(), 1);
    }

    #[test]
    fn scan_ignores_non_photos_and_directory_entries() {
        let root = std::env::temp_dir().join(format!("rune-gallery-scan-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("selfie.jpg"), b"fixture").unwrap();
        std::fs::write(root.join("not-photo.txt"), b"not an image").unwrap();
        std::fs::create_dir(root.join("folder.png")).unwrap();
        let photos = scan(&root).unwrap();
        assert_eq!(photos.len(), 1);
        assert_eq!(photos[0].path.file_name().unwrap(), "selfie.jpg");
        assert_eq!(photos[0].bytes, 7);
        std::fs::remove_dir_all(root).unwrap();
    }
}

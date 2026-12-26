use super::{
    features::chat::ChangeKind,
    image_policy::{physical_side, static_limits},
    state::{Page, State},
};
use crate::desktop_common::{
    contracts::capture::View,
    contracts::{ChatOrigin, Command},
};
use neuromita::{
    presentation::ConversationChange,
    request::TimelineFence,
    timeline::{EventId, domain::MessageRole},
};
use rune::{AppHandle, Image, ImageCache};
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

mod menus;
mod message_surface;
pub(super) use super::features::chat::disclosure::InspectorTab;
use super::features::chat::disclosure::{Disclosure, InspectorView, Publication, RosterMenu};
pub(super) use menus::{AttachmentIntent, InspectorBinding, InspectorIntent, RosterIntent};

pub(super) struct StagedFile {
    pub id: Uuid,
    pub path: String,
    pub preview: Option<Image>,
}

impl StagedFile {
    pub fn new(path: String, preview: Option<Image>) -> Self {
        Self {
            id: Uuid::new_v4(),
            path,
            preview,
        }
    }
}

const THUMB_CAP: u32 = 512;
const TIMELINE_SOURCE_PIXELS: u64 = 16 * 1024 * 1024;
const LOCAL_SOURCE_PIXELS: u64 = 8192 * 8192;

#[derive(Clone, Copy, PartialEq, Eq)]
struct MediaScale {
    tile: u32,
    capture: u32,
    file: u32,
}
impl MediaScale {
    fn new(scale: f32) -> Self {
        Self {
            tile: physical_side(128.0, scale, THUMB_CAP),
            capture: physical_side(120.0, scale, THUMB_CAP),
            file: physical_side(64.0, scale, THUMB_CAP),
        }
    }
}

#[derive(Default)]
struct MediaReadiness {
    capture: usize,
    file: bool,
    dialog: bool,
}

pub(super) struct SandboxUi {
    inspector: Disclosure<InspectorView>,
    pub(in crate::desktop) history_filter_mode: Option<bool>,
    all_mitas_history: Disclosure<bool>,
    pub chat_at_bottom: bool,
    pub stream_region: rune::RetainedRegion,
    pub messages: super::sandbox_messages::MessageUi,
    pub thumbnail_retry: super::sandbox_thumbnails::ThumbnailRetry,
    pub message_timezone: Option<chrono_tz::Tz>,
    roster_menu: RosterMenu,
    pub diagnostics: super::sandbox_diagnostics::DiagnosticsUi,
    attach_menu: Disclosure<bool>,
    file_dialog: Option<Uuid>,
    capture_preview: Disclosure<bool>,
    pub images: Vec<Image>,
    pub file: Option<StagedFile>,
    cache: ImageCache,
    waker: rune::Waker,
    media_scale: MediaScale,
    readiness: MediaReadiness,
}

impl Default for SandboxUi {
    fn default() -> Self {
        Self {
            inspector: Default::default(),
            history_filter_mode: None,
            all_mitas_history: Default::default(),
            chat_at_bottom: true,
            stream_region: Default::default(),
            messages: Default::default(),
            thumbnail_retry: Default::default(),
            message_timezone: iana_time_zone::get_timezone()
                .ok()
                .and_then(|zone| zone.parse().ok()),
            roster_menu: Default::default(),
            diagnostics: Default::default(),
            attach_menu: Default::default(),
            file_dialog: None,
            capture_preview: Default::default(),
            images: Vec::new(),
            file: None,
            cache: ImageCache::new(Arc::new(|| {})),
            waker: Arc::new(|| {}),
            media_scale: MediaScale::new(1.0),
            readiness: MediaReadiness::default(),
        }
    }
}

impl SandboxUi {
    pub fn install_waker(&mut self, handle: AppHandle<State>) {
        self.waker = Arc::new(move || handle.wake());
        self.cache = ImageCache::new(self.waker.clone());
    }

    fn file_preview(&self, path: &str) -> Option<Image> {
        neuromita::timeline::file_attachments::file_media_type(std::path::Path::new(path))
            .starts_with("image/")
            .then(|| {
                ImageCache::new(self.waker.clone()).file_scaled_with_limits(
                    path,
                    self.media_scale.file as f32,
                    1.0,
                    static_limits(THUMB_CAP, LOCAL_SOURCE_PIXELS),
                )
            })
    }

    fn refresh_capture_images(&mut self, view: Option<&View>) {
        self.images = view
            .filter(|v| v.preview_id.is_some())
            .into_iter()
            .flat_map(|v| v.frames.iter())
            .map(|frame| {
                self.cache.load_scaled_with_limits(
                    frame.bytes(),
                    self.media_scale.capture as f32,
                    1.0,
                    static_limits(THUMB_CAP, LOCAL_SOURCE_PIXELS),
                )
            })
            .collect();
        self.readiness.capture = self.images.iter().filter(|image| image.is_ready()).count();
    }

    fn refresh_file_preview(&mut self) {
        if let Some(file) = &self.file {
            let preview = self.file_preview(&file.path);
            self.readiness.file = preview.as_ref().is_some_and(Image::is_ready);
            self.file.as_mut().unwrap().preview = preview;
        }
    }

    pub fn enter_media(&mut self, view: Option<&View>) {
        self.refresh_capture_images(view);
        self.refresh_file_preview();
    }

    pub fn leave_surface(&mut self) {
        self.dismiss_menus();
        self.messages.clear_dialogs();
        self.messages.thumbnails = Default::default();
        self.leave_media();
        self.thumbnail_retry.reset();
        self.diagnostics = Default::default();
    }

    pub fn leave_media(&mut self) {
        self.images.clear();
        if let Some(file) = &mut self.file {
            file.preview = None;
        }
        self.readiness = MediaReadiness::default();
    }

    pub fn set_media_scale(&mut self, scale: f32, view: Option<&View>) -> bool {
        let next = MediaScale::new(scale);
        let old = std::mem::replace(&mut self.media_scale, next);
        if old == next {
            return false;
        }
        if old.tile != next.tile {
            self.messages.thumbnails.invalidate_decodes();
        }
        if old.capture != next.capture {
            self.refresh_capture_images(view);
        }
        if old.file != next.file {
            self.refresh_file_preview();
        }
        true
    }

    pub fn poll_media_ready(&mut self) -> bool {
        let capture = self.images.iter().filter(|image| image.is_ready()).count();
        let file = self
            .file
            .as_ref()
            .and_then(|file| file.preview.as_ref())
            .is_some_and(Image::is_ready);
        let dialog = self
            .messages
            .image
            .as_ref()
            .and_then(|slot| slot.result.as_ref())
            .and_then(|result| result.as_ref().ok())
            .is_some_and(Image::is_ready);
        let changed = capture > self.readiness.capture
            || (file && !self.readiness.file)
            || (dialog && !self.readiness.dialog);
        self.readiness = MediaReadiness {
            capture,
            file,
            dialog,
        };
        changed | self.messages.thumbnails.poll_ready()
    }

    pub(super) fn capture_preview_changed(&mut self, view: Option<&View>, active: bool) {
        self.capture_preview.set(false);
        if active {
            self.refresh_capture_images(view);
        }
    }

    pub fn selection_changed(&mut self) {
        self.dismiss_menus();
        self.messages.selection_changed();
        self.thumbnail_retry.reset();
        self.diagnostics = Default::default();
        self.file = None;
        self.capture_preview.set(false);
        self.images.clear();
        self.readiness = MediaReadiness::default();
    }

    pub(in crate::desktop) fn history_publication(&self) -> Publication<bool> {
        self.all_mitas_history.publication()
    }

    pub(in crate::desktop) fn set_all_mitas_history(&mut self, enabled: bool) {
        if self.all_mitas_history.set(enabled) {
            self.diagnostics = Default::default();
            self.messages.selection_changed();
            self.chat_at_bottom = true;
        }
    }

    pub fn interrupted(&mut self) {
        self.selection_changed();
    }

    pub fn decoded(&self) -> bool {
        !self.images.is_empty()
            && self
                .images
                .iter()
                .all(|i| i.is_ready() && i.error().is_none())
    }

    pub fn clear_sent_file(&mut self, id: Uuid) {
        if self.file.as_ref().is_some_and(|file| file.id == id) {
            self.file = None;
            self.readiness.file = false;
        }
    }
}

impl State {
    pub(in crate::desktop) fn staged_file(&self) -> Option<&StagedFile> {
        self.sandbox_ui.file.as_ref()
    }
    pub(in crate::desktop) fn discard_staged_file(
        &mut self,
        binding: super::state::ChatSurfaceStamp,
        id: Uuid,
    ) {
        if self.chat_surface_current(binding) && self.media_idle() {
            self.sandbox_ui.clear_sent_file(id);
        }
    }
    pub(in crate::desktop) fn capture_preview_read(&self) -> (bool, &[Image]) {
        (
            self.sandbox_ui.capture_preview.view(),
            &self.sandbox_ui.images,
        )
    }
    pub(in crate::desktop) fn capture_preview_binding(
        &self,
    ) -> super::features::chat::disclosure::Publication<bool> {
        self.sandbox_ui.capture_preview.publication()
    }
    pub(in crate::desktop) fn capture_preview_toggle(
        &mut self,
        scope: super::state::ChatSurfaceStamp,
        revision: u64,
        id: Uuid,
        binding: super::features::chat::disclosure::Publication<bool>,
    ) {
        if self.chat_surface_current(scope)
            && self.capture_action_revision() == revision
            && self.capture_view().and_then(|v| v.preview_id) == Some(id)
            && self.sandbox_ui.capture_preview.admits(binding)
        {
            self.sandbox_ui.capture_preview.set(!binding.value());
        }
    }
    pub(in crate::desktop) fn sandbox_at_bottom(&self) -> bool {
        self.sandbox_ui.chat_at_bottom
    }
    pub(in crate::desktop) fn sandbox_scroll_observed(
        &mut self,
        scope: super::state::ChatSurfaceStamp,
        at: bool,
    ) -> bool {
        if !self.chat_surface_current(scope) {
            return false;
        }
        let changed = self.sandbox_ui.chat_at_bottom != at;
        self.sandbox_ui.chat_at_bottom = at;
        changed
    }
    pub(in crate::desktop) fn sandbox_stream_region(&self) -> &rune::RetainedRegion {
        &self.sandbox_ui.stream_region
    }

    pub fn sandbox_open_image(&mut self, id: EventId, part: usize) {
        if !self.sandbox_connected() || self.mount().page() != Some(Page::Sandbox) {
            return;
        }
        let Some(snapshot) = self.chat().conversation().snapshot() else {
            return;
        };
        let Some(asset) = self
            .chat()
            .conversation()
            .history()
            .message(snapshot, id)
            .and_then(|message| super::features::chat::media::image_reference(message, part))
        else {
            return;
        };
        let fence = TimelineFence {
            at: snapshot.at,
            selection: snapshot.selection,
        };
        let origin = self.origin().expect("live sandbox");
        let ticket = Uuid::new_v4();
        if self.dispatch(Command::ReadMessageImage(origin, fence, id, part, ticket)) {
            self.sandbox_ui.readiness.dialog = false;
            self.sandbox_ui.messages.image.open(
                ticket,
                super::sandbox_messages::MessageImage {
                    event: id,
                    part,
                    asset,
                    result: None,
                },
            );
        }
    }

    pub fn sandbox_image_result(&mut self, ticket: Uuid, result: Result<Vec<u8>, String>) -> bool {
        let fence = self
            .chat()
            .conversation()
            .snapshot()
            .map(|s| TimelineFence {
                at: s.at,
                selection: s.selection,
            });
        let ui = &mut self.sandbox_ui;
        let limits = static_limits(1280, TIMELINE_SOURCE_PIXELS);
        if let Some(image) = ui
            .messages
            .image
            .at_mut(ticket)
            .filter(|image| image.result.is_none())
        {
            image.result = Some(
                result.map(|bytes| ui.cache.load_scaled_with_limits(bytes, 1280.0, 1.0, limits)),
            );
            ui.readiness.dialog = image
                .result
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(Image::is_ready);
            return true;
        }
        ui.messages.thumbnails.receive(ticket, fence, || {
            result.map(|bytes| {
                ui.cache.load_scaled_with_limits(
                    bytes,
                    ui.media_scale.tile as f32,
                    1.0,
                    static_limits(THUMB_CAP, TIMELINE_SOURCE_PIXELS),
                )
            })
        })
    }

    pub fn sandbox_thumbnail_visibility(
        &mut self,
        origin: Option<ChatOrigin>,
        selection: neuromita::timeline::selection::TimelineSelection,
        key: super::features::chat::media::ThumbnailKey,
        visible: bool,
    ) {
        if self.mount().page() != Some(Page::Sandbox)
            || !self.sandbox_connected()
            || self.origin() != origin
        {
            return;
        }
        let Some(snapshot) = self.chat().conversation().snapshot() else {
            return;
        };
        if snapshot.selection != selection
            || (visible
                && !key.matches(
                    self.chat()
                        .conversation()
                        .history()
                        .message(snapshot, key.event),
                ))
        {
            return;
        }
        self.sandbox_ui.messages.thumbnails.visibility(key, visible);
        self.queue_thumbnail();
    }

    pub fn sandbox_message_edit(&mut self, id: EventId) {
        if self.mount().page() != Some(Page::Sandbox)
            || self.group_busy()
            || !self.sandbox_live()
            || !self.media_idle()
            || self.sandbox_ui.file.is_some()
        {
            return;
        }
        let Some(snapshot) = self.chat().conversation().snapshot() else {
            return;
        };
        let Some(message) = self
            .chat()
            .conversation()
            .history()
            .message(snapshot, id)
            .filter(|message| {
                snapshot.actionable_messages.contains(&id)
                    && message.role == MessageRole::User
                    && message.speaker.as_deref() == Some("player")
                    && message
                        .fields
                        .get("content")
                        .is_some_and(serde_json::Value::is_string)
            })
        else {
            return;
        };
        self.sandbox_ui.messages.edit.open(
            Uuid::new_v4(),
            super::sandbox_messages::MessageEdit {
                event: id,
                fence: TimelineFence {
                    at: snapshot.at,
                    selection: snapshot.selection,
                },
                original: message.content.clone(),
                text: rune::TextEdit::new(&message.content),
            },
        );
    }

    pub fn sandbox_save_message_edit(&mut self) {
        let Some((session, edit)) = self.sandbox_ui.messages.edit.read() else {
            return;
        };
        if edit.text.text.trim().is_empty() || edit.text.text == edit.original {
            return;
        }
        let Some(snapshot) = self.chat().conversation().snapshot() else {
            return;
        };
        let same_original = snapshot.selection == edit.fence.selection
            && snapshot.actionable_messages.contains(&edit.event)
            && self
                .chat()
                .conversation()
                .history()
                .message(snapshot, edit.event)
                .is_some_and(|m| {
                    m.role == MessageRole::User
                        && m.speaker.as_deref() == Some("player")
                        && m.content == edit.original
                        && m.fields
                            .get("content")
                            .is_some_and(serde_json::Value::is_string)
                });
        if !same_original {
            self.error = Some("Original message changed; cancel and reopen the editor".into());
            return;
        }
        let (id, fence, text) = (
            edit.event,
            TimelineFence {
                at: snapshot.at,
                selection: snapshot.selection,
            },
            edit.text.text.clone(),
        );
        if self.sandbox_message_change(
            ChangeKind::Revise(id),
            fence,
            ConversationChange::ReviseMessage(id, text),
        ) {
            let ticket = self
                .chat()
                .operations()
                .change()
                .expect("admitted revision")
                .ticket;
            assert!(
                self.sandbox_ui.messages.edit.rebind(session, ticket),
                "admitted editor still owned"
            );
        }
    }

    pub(in crate::desktop) fn chat_message_visible(
        &self,
        snapshot: &neuromita::presentation::ConversationSnapshot,
        message: &neuromita::timeline::domain::ProjectedMessage,
    ) -> bool {
        self.hidden_chat_through()
            .is_none_or(|through| message.sequence > through)
            && (!snapshot.hardcore
                || self.all_mitas_history()
                || self
                    .chat()
                    .conversation()
                    .history()
                    .includes(message, &snapshot.participants))
    }

    pub fn sandbox_diagnostics(&mut self) {
        let request = self.chat().conversation().snapshot().and_then(|snapshot| {
            snapshot
                .messages
                .iter()
                .rev()
                .filter(|message| message.role == MessageRole::Assistant)
                .filter(|message| self.chat_message_visible(snapshot, message))
                .find_map(|message| message.diagnostic_request())
        });
        self.open_request_diagnostics(request, super::sandbox_diagnostics::Section::Prompt);
    }

    pub(super) fn visible_diagnostic_reply(
        &self,
        id: neuromita::request::RequestId,
    ) -> Option<crate::desktop_common::contracts::DiagnosticReply> {
        use crate::desktop_common::contracts::DiagnosticReply;
        if self.personal.active {
            let (_, thread) = self.personal.current()?;
            let snapshot = thread.history.as_deref()?;
            return DiagnosticReply::from_history(snapshot, id, false, |message| {
                thread.rows.includes(message, &snapshot.participants)
            });
        }
        let snapshot = self.chat().conversation().snapshot()?;
        DiagnosticReply::from_history(snapshot, id, true, |message| {
            self.chat_message_visible(snapshot, message)
        })
    }

    pub(super) fn reconcile_diagnostic_reply(&mut self) {
        if let Some(reply) = self.sandbox_ui.diagnostics.reply()
            && self.visible_diagnostic_reply(reply.request) != Some(reply)
        {
            self.sandbox_ui.diagnostics = Default::default();
        }
    }

    pub(super) fn open_request_diagnostics(
        &mut self,
        request: Option<neuromita::request::RequestId>,
        section: super::sandbox_diagnostics::Section,
    ) {
        if !self.sandbox_connected() {
            return;
        }
        let origin = self.origin().expect("connected sandbox");
        let ticket = Uuid::new_v4();
        let target = request.and_then(|id| self.visible_diagnostic_reply(id));
        let missing = target.is_none()
            && (request.is_some()
                || self.game_history_read_only()
                || self.all_mitas_history()
                || self.hidden_chat_through().is_some());
        if missing || self.dispatch(Command::DiagnosticView(origin, ticket, target)) {
            self.sandbox_ui.set_inspector_tab(InspectorTab::Debug);
            self.sandbox_ui.set_inspector_open(false);
            self.sandbox_ui
                .diagnostics
                .begin_at(ticket, section, target);
            if missing {
                self.sandbox_ui.diagnostics.observe(ticket, None);
            }
        }
    }

    pub fn sandbox_open_character_settings(&mut self, history: bool) {
        let Some(character) = self.inspector_character() else {
            return;
        };
        if !self.navigate_settings(super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Characters,
        )) {
            return;
        }
        self.character_select(character);
        if history && self.characters_ui.profile().selected() == character {
            self.character_history(0, true);
        }
    }

    pub(super) fn can_attach(&self) -> bool {
        self.mount().page() == Some(Page::Sandbox)
            && self.sandbox_live()
            && !self.group_busy()
            && self.media_idle()
            && self.sandbox_ui.file.is_none()
            && self.sandbox_ui.file_dialog.is_none()
    }

    pub(super) fn choose_sandbox_file(&mut self, title: String, tx: &mut rune::Tx) {
        if !self.can_attach() {
            tx.live_only();
            return;
        }
        let Some(origin) = self.origin() else {
            tx.live_only();
            return;
        };
        let scope = self.chat_surface_stamp();
        let ticket = Uuid::new_v4();
        self.sandbox_ui.set_attach_menu_open(false);
        self.sandbox_ui.file_dialog = Some(ticket);
        tx.open_file(
            rune::FileDialogOptions {
                title,
                ..Default::default()
            },
            move |s: &mut State, result, tx| {
                if s.sandbox_ui.file_dialog != Some(ticket) {
                    tx.live_only();
                    return;
                }
                s.sandbox_ui.file_dialog = None;
                if !s.chat_surface_current(scope) || !s.can_attach() {
                    tx.live_only();
                    return;
                }
                match result {
                    Ok(Some(path)) => s.stage_file(origin, path),
                    Ok(None) => {}
                    Err(error) => s.error = Some(error.to_string()),
                }
            },
        );
    }

    pub fn stage_file(&mut self, origin: ChatOrigin, path: PathBuf) {
        if self.group_busy()
            || self.mount().page() != Some(Page::Sandbox)
            || self.origin() != Some(origin)
            || !self.sandbox_live()
            || !self.media_idle()
        {
            return;
        }
        self.sandbox_ui.file_dialog = None;
        match path.into_os_string().into_string() {
            Ok(path) => {
                let preview = self.sandbox_ui.file_preview(&path);
                self.sandbox_ui.readiness.file = preview.as_ref().is_some_and(Image::is_ready);
                self.sandbox_ui.file = Some(StagedFile::new(path, preview));
            }
            Err(_) => self.error = Some("File path is not valid Unicode".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_preview_is_bounded_dpi_aware_and_released_without_losing_path() {
        let path = std::env::temp_dir().join(format!("rune-staged-{}.png", Uuid::new_v4()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        rune::render::write_png(&path, 800, 400, &vec![255; 800 * 400 * 4]).unwrap();
        let mut ui = SandboxUi::default();
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        ui.waker = Arc::new(move || {
            let _ = wake_tx.send(());
        });
        let path_text = path.to_str().unwrap().to_owned();
        ui.file = Some(StagedFile::new(path_text.clone(), None));
        ui.enter_media(None);
        let first = ui.file.as_ref().unwrap().preview.as_ref().unwrap().clone();
        assert_eq!(first.wait().unwrap(), [64, 32]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !first.is_ready() {
            wake_rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .expect("staged preview ready notification");
        }
        ui.readiness.file = false; // completion since last observation
        assert!(ui.poll_media_ready());
        assert!(!ui.poll_media_ready());
        assert!(ui.set_media_scale(1.25, None));
        assert_eq!(
            ui.file
                .as_ref()
                .unwrap()
                .preview
                .as_ref()
                .unwrap()
                .wait()
                .unwrap(),
            [80, 40]
        );
        assert!(!ui.set_media_scale(1.25, None));
        ui.leave_media();
        assert!(ui.file.as_ref().unwrap().preview.is_none());
        assert_eq!(ui.file.as_ref().unwrap().path, path_text);
        rune::render::write_png(&path, 400, 800, &vec![255; 400 * 800 * 4]).unwrap();
        ui.enter_media(None);
        assert_eq!(
            ui.file
                .as_ref()
                .unwrap()
                .preview
                .as_ref()
                .unwrap()
                .wait()
                .unwrap(),
            [40, 80]
        );
        assert_eq!(first.size(), Some([64, 32]));
        assert!(ui.set_media_scale(100.0, None));
        assert_eq!(
            ui.file
                .as_ref()
                .unwrap()
                .preview
                .as_ref()
                .unwrap()
                .wait()
                .unwrap(),
            [256, 512]
        );
        ui.leave_media();
        assert!(ui.file.as_ref().unwrap().preview.is_none());
        assert!(!ui.poll_media_ready());
    }
}

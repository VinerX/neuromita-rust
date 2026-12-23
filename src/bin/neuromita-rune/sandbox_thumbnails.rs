//! Bounded viewport projection of canonical image parts; never an asset store.
use super::features::chat::media::ThumbnailKey;
use neuromita::{
    request::TimelineFence,
    timeline::{EventId, domain::ProjectedMessage},
};
use rune::Image;
use std::collections::VecDeque;
use uuid::Uuid;

const MAX_CACHED: usize = 24;

const RETRY_DELAY: f64 = 0.1;
const RETRY_WAKE: rune::WakeKey = rune::WakeKey::new(0x4e4d_5448_554d_4201);

#[derive(Default, Debug, PartialEq)]
enum RetryState {
    #[default]
    Idle,
    Requested,
    At(f64),
    Closed,
}

/// The retry timer belongs to the Sandbox owner, not to an individual cached image.
#[derive(Default)]
pub(super) struct ThumbnailRetry {
    state: RetryState,
    armed: Option<f64>,
}
impl ThumbnailRetry {
    pub fn reset(&mut self) {
        self.state = RetryState::Idle;
    }
    pub fn can_send(&self) -> bool {
        self.state == RetryState::Idle
    }
    pub fn waiting(&self) -> bool {
        matches!(self.state, RetryState::Requested | RetryState::At(_))
    }
    pub fn record<T>(
        &mut self,
        result: Result<(), tokio::sync::mpsc::error::TrySendError<T>>,
    ) -> bool {
        use tokio::sync::mpsc::error::TrySendError;
        match result {
            Ok(()) => {
                self.reset();
                true
            }
            Err(TrySendError::Full(_)) => {
                self.state = RetryState::Requested;
                false
            }
            Err(TrySendError::Closed(_)) => {
                self.state = RetryState::Closed;
                false
            }
        }
    }
    pub fn due(&mut self, active: bool, now: f64) -> bool {
        if !active {
            self.reset();
            return false;
        }
        if matches!(self.state, RetryState::At(due) if now >= due) {
            self.reset();
            true
        } else {
            false
        }
    }
    pub fn sync_wake(&mut self, now: f64, tx: &mut rune::Tx) {
        if self.state == RetryState::Requested {
            self.state = RetryState::At(now + RETRY_DELAY);
        }
        let next = match self.state {
            RetryState::At(due) => Some(due),
            _ => None,
        };
        if self.armed != next {
            if let Some(due) = next {
                tx.wake_at_key(RETRY_WAKE, due);
            } else {
                tx.cancel_wake(RETRY_WAKE);
            }
            self.armed = next;
        }
    }
}

struct CachedThumbnail {
    key: ThumbnailKey,
    result: Result<Image, String>,
    ready_observed: bool,
}

impl CachedThumbnail {
    fn new(key: ThumbnailKey, result: Result<Image, String>) -> Self {
        let ready_observed = result.as_ref().map_or(true, Image::is_ready);
        Self {
            key,
            result,
            ready_observed,
        }
    }
}

#[derive(Default)]
pub(super) struct Thumbnails {
    visible: Vec<ThumbnailKey>,
    cached: VecDeque<CachedThumbnail>,
    pending: Option<(Uuid, TimelineFence, ThumbnailKey)>,
    fence: Option<TimelineFence>,
}

impl Thumbnails {
    #[cfg(test)]
    pub fn resource_counts(&self) -> (usize, usize, usize) {
        (
            self.cached.len(),
            self.cached
                .iter()
                .filter(|e| {
                    e.result
                        .as_ref()
                        .is_ok_and(|image| image.is_ready() && image.error().is_none())
                })
                .count(),
            usize::from(self.pending.is_some()),
        )
    }

    #[cfg(test)]
    pub(crate) fn wait_cached_decodes(&self) {
        for entry in &self.cached {
            entry
                .result
                .as_ref()
                .expect("fixture thumbnail receipt")
                .wait()
                .expect("fixture thumbnail decode");
        }
    }

    pub fn selection_changed(&mut self) {
        self.pending = None;
    }

    /// A pending receipt still contains original bytes; decode it with the new scale.
    pub fn invalidate_decodes(&mut self) {
        self.cached.clear();
    }

    /// Worker wakes may arrive after an eviction or navigation. Only a completion
    /// still owned by a visible entry invalidates its placeholder in the view.
    pub fn poll_ready(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.cached {
            if !entry.ready_observed && entry.result.as_ref().is_ok_and(Image::is_ready) {
                entry.ready_observed = true;
                changed |= self.visible.contains(&entry.key);
            }
        }
        changed
    }

    pub fn get(&self, key: &ThumbnailKey) -> Option<&Result<Image, String>> {
        self.cached
            .iter()
            .find(|entry| &entry.key == key)
            .map(|entry| &entry.result)
    }

    pub fn visibility(&mut self, key: ThumbnailKey, visible: bool) {
        if visible {
            if !self.visible.contains(&key) {
                self.visible.push(key.clone());
            }
            if let Some(i) = self.cached.iter().position(|entry| entry.key == key) {
                let entry = self.cached.remove(i).expect("located entry");
                self.cached.push_back(entry);
            }
        } else {
            self.visible.retain(|k| k != &key);
            self.cached
                .retain(|entry| entry.key != key || entry.result.is_ok());
        }
    }

    pub fn hide_series(&mut self, event: EventId) {
        self.hide_events(|id| id == event);
    }

    pub fn hide_events(&mut self, hidden: impl Fn(EventId) -> bool) {
        self.visible.retain(|key| !hidden(key.event));
        self.cached
            .retain(|entry| !hidden(entry.key.event) || entry.result.is_ok());
    }

    pub fn observe<'a>(
        &mut self,
        fence: TimelineFence,
        lookup: impl Fn(EventId) -> Option<&'a ProjectedMessage>,
    ) {
        self.advance_fence(fence);
        self.visible.retain(|k| k.matches(lookup(k.event)));
        self.cached
            .retain(|entry| entry.key.matches(lookup(entry.key.event)));
    }

    fn advance_fence(&mut self, fence: TimelineFence) {
        if self.fence != Some(fence) {
            self.cached.retain(|entry| entry.result.is_ok());
            self.fence = Some(fence);
        }
    }

    pub fn next(&self) -> Option<ThumbnailKey> {
        if self.pending.is_some() {
            return None;
        }
        if self.cached.len() == MAX_CACHED
            && self
                .cached
                .iter()
                .all(|entry| self.visible.contains(&entry.key))
        {
            return None;
        }
        self.visible
            .iter()
            .find(|key| self.get(key).is_none())
            .cloned()
    }

    pub fn begin(&mut self, ticket: Uuid, fence: TimelineFence, key: ThumbnailKey) {
        debug_assert!(self.pending.is_none());
        if self.cached.len() == MAX_CACHED {
            let index = self
                .cached
                .iter()
                .position(|entry| !self.visible.contains(&entry.key))
                .expect("admitted thumbnail has cache capacity");
            self.cached.remove(index);
        }
        self.pending = Some((ticket, fence, key));
    }

    /// Consume the one outstanding receipt, but only admit pixels for the still-visible exact prefix.
    pub fn receive(
        &mut self,
        ticket: Uuid,
        fence: Option<TimelineFence>,
        decode: impl FnOnce() -> Result<Image, String>,
    ) -> bool {
        if !self
            .pending
            .as_ref()
            .is_some_and(|(id, _, _)| *id == ticket)
        {
            return false;
        }
        let (_, expected, key) = self.pending.take().expect("matching receipt");
        if Some(expected) == fence && self.visible.contains(&key) {
            debug_assert!(self.cached.len() < MAX_CACHED);
            self.cached.push_back(CachedThumbnail::new(key, decode()));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::timeline::{
        ContextAnchor,
        domain::{BranchId, TimelineAssetRef},
        selection::TimelineSelection,
    };

    fn key() -> ThumbnailKey {
        ThumbnailKey {
            event: EventId::new(),
            part: 0,
            asset: TimelineAssetRef {
                digest: "fixture".into(),
                size: 1,
                media_type: "image/png".into(),
            },
        }
    }
    fn fence(through: u64) -> TimelineFence {
        let id = Uuid::nil();
        TimelineFence {
            at: ContextAnchor {
                branch_id: id,
                through,
            },
            selection: TimelineSelection {
                branch_id: BranchId(id),
                generation: 1,
            },
        }
    }
    #[test]
    fn saturated_command_channel_retries_once_per_deadline_and_cancels() {
        let (send, mut recv) = tokio::sync::mpsc::channel(1);
        send.try_send(1).unwrap();
        let mut retry = ThumbnailRetry::default();
        let mut tx = rune::Tx::default();
        assert!(!retry.record(send.try_send(2)));
        assert!(!retry.can_send());
        retry.sync_wake(10.0, &mut tx);
        assert_eq!(retry.armed, Some(10.1));
        assert!(!retry.due(true, 10.05));
        retry.sync_wake(10.05, &mut tx);
        assert_eq!(retry.armed, Some(10.1));
        assert!(retry.due(true, 10.1));
        assert!(!retry.record(send.try_send(2)));
        retry.sync_wake(10.1, &mut tx);
        assert!((retry.armed.unwrap() - 10.2).abs() < 1e-12);
        assert_eq!(recv.try_recv(), Ok(1));
        assert!(retry.due(true, 10.21));
        assert!(retry.record(send.try_send(2)));
        retry.sync_wake(10.21, &mut tx);
        assert_eq!(retry.armed, None);
        assert_eq!(recv.try_recv(), Ok(2));
        drop(recv);
        assert!(!retry.record(send.try_send(3)));
        assert!(!retry.can_send());
        assert!(!retry.due(true, 20.0));
        retry.sync_wake(20.0, &mut tx);
        assert_eq!(retry.armed, None);
        retry.reset();
        assert!(retry.can_send());
        let (send, _recv) = tokio::sync::mpsc::channel(1);
        send.try_send(4).unwrap();
        assert!(!retry.record(send.try_send(5)));
        retry.sync_wake(21.0, &mut tx);
        assert!(!retry.due(false, 21.01));
        retry.sync_wake(21.01, &mut tx);
        assert_eq!(retry.armed, None);
        assert!(retry.can_send());
    }

    #[test]
    fn queue_is_single_flight_and_rejects_stale_or_hidden_receipts() {
        let mut ui = Thumbnails::default();
        let key = key();
        let ticket = Uuid::new_v4();
        ui.visibility(key.clone(), true);
        assert_eq!(ui.next(), Some(key.clone()));
        ui.begin(ticket, fence(1), key.clone());
        assert_eq!(ui.next(), None);
        assert!(!ui.receive(Uuid::new_v4(), Some(fence(1)), || panic!("wrong ticket")));
        assert!(ui.receive(ticket, Some(fence(2)), || panic!("stale prefix")));
        assert_eq!(ui.next(), Some(key.clone()));
        ui.begin(ticket, fence(2), key.clone());
        ui.visibility(key.clone(), false);
        assert!(ui.receive(ticket, Some(fence(2)), || panic!("offscreen")));
        assert!(ui.get(&key).is_none());
    }
    #[test]
    fn failed_read_retries_on_new_anchor_without_spinning_on_same_anchor() {
        let mut ui = Thumbnails::default();
        let key = key();
        let ticket = Uuid::new_v4();
        ui.advance_fence(fence(1));
        ui.visibility(key.clone(), true);
        ui.begin(ticket, fence(1), key.clone());
        assert!(ui.receive(ticket, Some(fence(1)), || Err("stale read".into())));
        assert!(ui.get(&key).is_some());
        assert_eq!(ui.next(), None);
        ui.advance_fence(fence(1));
        assert_eq!(ui.next(), None);
        ui.advance_fence(fence(2));
        assert_eq!(ui.next(), Some(key.clone()));
        let ticket = Uuid::new_v4();
        ui.begin(ticket, fence(2), key.clone());
        ui.receive(ticket, Some(fence(2)), || Err("unavailable".into()));
        ui.hide_series(key.event);
        ui.visibility(key.clone(), true);
        assert_eq!(ui.next(), Some(key));
    }

    #[test]
    fn bounded_cache_evicts_only_offscreen_entries_and_clears_hidden_assets() {
        let mut ui = Thumbnails::default();
        let mut keys = Vec::new();
        for _ in 0..MAX_CACHED {
            let key = key();
            ui.visibility(key.clone(), true);
            let ticket = Uuid::new_v4();
            let next = ui.next().unwrap();
            ui.begin(ticket, fence(1), next);
            ui.receive(ticket, Some(fence(1)), || Err("fixture".into()));
            keys.push(key);
        }
        let extra = key();
        ui.visibility(extra.clone(), true);
        assert_eq!(ui.next(), None);
        // A failed tile can be retried after leaving and returning to the viewport.
        ui.visibility(keys[0].clone(), false);
        assert_eq!(ui.next(), Some(extra));
        ui.observe(fence(1), |_| None);
        assert!(ui.cached.is_empty() && ui.visible.is_empty());
    }

    #[test]
    fn dpi_change_preserves_visible_keys_and_single_flight() {
        let mut ui = Thumbnails::default();
        let a = key();
        let b = key();
        ui.visibility(a.clone(), true);
        ui.visibility(b.clone(), true);
        let ticket = Uuid::new_v4();
        ui.begin(ticket, fence(1), a.clone());
        assert!(ui.receive(ticket, Some(fence(1)), || Err("old scale".into())));
        let pending = Uuid::new_v4();
        ui.begin(pending, fence(1), b.clone());
        ui.invalidate_decodes();
        assert!(ui.get(&a).is_none());
        assert!(ui.next().is_none());
        assert!(ui.receive(pending, Some(fence(1)), || Err("new scale".into())));
        assert!(ui.get(&b).is_some());
        assert_eq!(ui.next(), Some(a));
    }

    #[test]
    fn completed_decode_invalidates_only_current_visible_entries_once() {
        let path = std::env::temp_dir().join(format!("rune-thumb-ready-{}.png", Uuid::new_v4()));
        rune::render::write_png(&path, 4, 4, &[255; 64]).unwrap();
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let cache = rune::ImageCache::new(std::sync::Arc::new(move || {
            let _ = wake_tx.send(());
        }));
        let image = cache.file_scaled_with_limits(
            &path,
            4.0,
            1.0,
            super::super::image_policy::static_limits(512, 16 * 1024 * 1024),
        );
        image.wait().unwrap();
        std::fs::remove_file(path).unwrap();
        // CPU decode publication can precede the ready transition in a headless cache.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !image.is_ready() {
            wake_rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .expect("thumbnail ready notification");
        }
        let mut ui = Thumbnails::default();
        let visible = key();
        let hidden = key();
        ui.visibility(visible.clone(), true);
        // Model a decode that completed between receipt admission and the next poll.
        ui.cached.push_back(CachedThumbnail {
            key: visible.clone(),
            result: Ok(image.clone()),
            ready_observed: false,
        });
        ui.cached.push_back(CachedThumbnail {
            key: hidden.clone(),
            result: Ok(image),
            ready_observed: false,
        });
        assert!(ui.poll_ready());
        assert!(!ui.poll_ready());
        ui.cached[1].ready_observed = false;
        assert!(
            !ui.poll_ready(),
            "offscreen completion cannot invalidate the view"
        );
        ui.visibility(hidden, true);
        assert!(
            !ui.poll_ready(),
            "visibility already invalidates the placeholder"
        );
        ui.invalidate_decodes();
        assert!(!ui.poll_ready());
    }

    #[test]
    fn decoded_thumbnail_cache_has_constructive_mip_budget() {
        use super::super::image_policy::{physical_side, static_limits};
        let root = std::env::temp_dir().join(format!("rune-thumb-budget-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let path = root.join("source.png");
        let mut sources = Vec::new();
        let mut pixels = vec![255; 600 * 600 * 4];
        for n in 0..MAX_CACHED {
            pixels[0] = n as u8;
            rune::render::write_png(&path, 600, 600, &pixels).unwrap();
            sources.push(std::fs::read(&path).unwrap());
        }
        let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
        let mut totals = Vec::new();
        for scale in [1.0, 1.25, 5.0] {
            let side = physical_side(128.0, scale, 512);
            let mut ui = Thumbnails::default();
            let mut ids = std::collections::HashSet::new();
            let mut bytes = 0;
            for source in &sources {
                let key = key();
                let ticket = Uuid::new_v4();
                ui.visibility(key.clone(), true);
                assert_eq!(ui.next(), Some(key.clone()));
                ui.begin(ticket, fence(1), key.clone());
                assert!(ui.receive(ticket, Some(fence(1)), || Ok(
                    cache.load_scaled_with_limits(
                        source.as_slice(),
                        side as f32,
                        1.0,
                        static_limits(512, 16 * 1024 * 1024)
                    )
                )));
                let image = ui.get(&key).unwrap().as_ref().unwrap();
                assert_eq!(image.wait().unwrap(), [side, side]);
                assert!(!image.is_animated());
                assert!(
                    ids.insert(image.id()),
                    "fixture must contain distinct image payloads"
                );
                bytes += image.decoded_bytes();
            }
            let extra = key();
            ui.visibility(extra, true);
            assert!(ui.next().is_none());
            let max_mips = (0..=9)
                .map(|level| (512usize >> level).pow(2))
                .sum::<usize>()
                * 4;
            assert!(bytes <= MAX_CACHED * max_mips);
            totals.push(bytes);
            ui.invalidate_decodes();
            assert!(ui.cached.is_empty());
            assert!(ui.next().is_some());
        }
        assert!(totals[0] < totals[1] && totals[1] < totals[2]);
        println!(
            "24 distinct Sandbox images: 1x={} B, 1.25x={} B, 5x capped={} B",
            totals[0], totals[1], totals[2]
        );
    }
}

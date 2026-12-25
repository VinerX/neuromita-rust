use crate::{
    character::CharacterId,
    settings::{CaptureSettings, SettingsSnapshot},
    video_capture::{CapturedJpeg, VideoCapture, VideoSource},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

// Delivery is serialized with withdrawal. Consumers must be nonblocking and never reenter Hub.
type FrameConsumer = Arc<dyn Fn(&CapturedJpeg) -> bool + Send + Sync>;

pub(crate) struct Hub {
    capture: Option<VideoCapture>,
    source: VideoSource,
    consumer: Option<FrameConsumer>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    owners: HashMap<CharacterId, Uuid>,
    requests: HashSet<Uuid>,
    capture: Option<Worker>,
}

struct Worker {
    settings: CaptureSettings,
    stop: CancellationToken,
    observed: Arc<Mutex<bool>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.cancel();
        *self.observed.lock().expect("desktop observation poisoned") = false;
    }
}

impl Worker {
    fn start(
        capture: VideoCapture,
        source: VideoSource,
        settings: CaptureSettings,
        consume: FrameConsumer,
    ) -> Self {
        let worker = Self {
            settings: settings.clone(),
            stop: CancellationToken::new(),
            observed: Arc::default(),
        };
        let observed = worker.observed.clone();
        let stop = worker.stop.clone();
        tokio::spawn(async move {
            let interval = Duration::from_millis(u64::from(settings.interval_ms));
            loop {
                let frame = tokio::select! {
                    biased;
                    _ = stop.cancelled() => return,
                    result = capture.capture(&source, 1, &settings, &stop) =>
                        result.ok().and_then(|mut frames| frames.pop()),
                };
                {
                    let mut current = observed.lock().expect("desktop observation poisoned");
                    if stop.is_cancelled() {
                        return;
                    }
                    *current = false;
                    if let Some(frame) = frame {
                        if !consume(&frame) {
                            stop.cancel();
                            return;
                        }
                        *current = true;
                    }
                }
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep(interval) => {}
                }
            }
        });
        worker
    }
}

fn permitted(settings: &SettingsSnapshot) -> bool {
    let link = settings.values.game_link;
    let prefs = &settings.values.capture;
    !settings.closed
        && link.enabled
        && link.desktop_allowed
        && link.desktop_watch_allowed
        && !link.ignore_requests
        && prefs.game_images_allowed
        && prefs.screen_allowed
}

impl State {
    fn reconcile(&mut self, hub: &Hub, settings: &SettingsSnapshot) {
        let prefs = &settings.values.capture;
        let Some((capture, consumer)) = hub.capture.as_ref().zip(hub.consumer.as_ref()) else {
            self.capture = None;
            return;
        };
        if !permitted(settings) || self.requests.is_empty() {
            self.capture = None;
        } else if self
            .capture
            .as_ref()
            .is_none_or(|worker| worker.settings != *prefs)
        {
            self.capture = None;
            self.capture = Some(Worker::start(
                capture.clone(),
                hub.source.clone(),
                prefs.clone(),
                consumer.clone(),
            ));
        }
    }

    fn release(&mut self, id: Uuid) {
        self.requests.remove(&id);
        if self.requests.is_empty() {
            self.capture = None;
        }
    }

    fn watching(&self) -> bool {
        self.capture.as_ref().is_some_and(|worker| {
            *worker
                .observed
                .lock()
                .expect("desktop observation poisoned")
        })
    }
}

impl Hub {
    pub(crate) fn new(capture: Option<VideoCapture>) -> Self {
        Self {
            capture,
            source: VideoSource::Screen,
            // Desktop turns currently carry state only. A watch request is not a frame consumer.
            consumer: None,
            state: Mutex::default(),
        }
    }

    pub(in crate::game_link) fn owns(&self, character: CharacterId) -> bool {
        self.state
            .lock()
            .expect("desktop hub poisoned")
            .owners
            .contains_key(&character)
    }

    pub(super) fn acquire(&self, character: CharacterId) -> Option<Lease<'_>> {
        let mut state = self.state.lock().expect("desktop hub poisoned");
        let entry = state.owners.entry(character);
        if let std::collections::hash_map::Entry::Vacant(slot) = entry {
            let id = Uuid::new_v4();
            slot.insert(id);
            Some(Lease {
                hub: self,
                id,
                character,
            })
        } else {
            None
        }
    }
}

pub(super) struct Lease<'a> {
    hub: &'a Hub,
    pub id: Uuid,
    pub character: CharacterId,
}

impl Lease<'_> {
    pub(super) fn watch(&self, requested: bool, settings: &SettingsSnapshot) -> bool {
        let mut state = self.hub.state.lock().expect("desktop hub poisoned");
        if requested {
            state.requests.insert(self.id);
        } else {
            state.release(self.id);
        }
        state.reconcile(self.hub, settings);
        state.watching()
    }

    pub(super) fn observing(&self) -> bool {
        let state = self.hub.state.lock().expect("desktop hub poisoned");
        state.requests.contains(&self.id) && state.watching()
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut state = self.hub.state.lock().expect("desktop hub poisoned");
        state.release(self.id);
        state.owners.remove(&self.character);
    }
}

#[cfg(test)]
mod observation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AppSettings, PersistenceState};
    pub(super) fn settings() -> SettingsSnapshot {
        SettingsSnapshot {
            closed: false,
            revision: 0,
            values: AppSettings::initial_profile(),
            persisted_revision: None,
            persistence: PersistenceState::Pending,
        }
    }

    #[test]
    fn permission_requires_explicit_opt_in_and_every_gate() {
        let mut snapshot = settings();
        assert!(!permitted(&snapshot));
        snapshot.values.game_link.desktop_watch_allowed = true;
        assert!(permitted(&snapshot));
        for change in [
            (|s: &mut AppSettings| s.game_link.enabled = false) as fn(&mut AppSettings),
            |s| s.game_link.desktop_allowed = false,
            |s| s.game_link.ignore_requests = true,
            |s| s.capture.screen_allowed = false,
            |s| s.capture.game_images_allowed = false,
        ] {
            let mut denied = snapshot.clone();
            change(&mut denied.values);
            assert!(!permitted(&denied));
        }
    }

    #[test]
    fn leases_are_exclusive_and_disconnect_releases_only_this_client() {
        let hub = Hub::new(None);
        let mut snapshot = settings();
        snapshot.values.game_link.desktop_watch_allowed = true;
        let a = hub.acquire(CharacterId::Kind).unwrap();
        let b = hub.acquire(CharacterId::Crazy).unwrap();
        assert!(hub.acquire(CharacterId::Crazy).is_none());
        assert!(!a.watch(true, &snapshot));
        assert!(!b.watch(true, &snapshot));
        a.watch(false, &snapshot);
        assert_eq!(hub.state.lock().unwrap().requests, HashSet::from([b.id]));
        a.watch(true, &snapshot);
        drop(b);
        assert_eq!(hub.state.lock().unwrap().requests, HashSet::from([a.id]));
        assert!(hub.owns(CharacterId::Kind));
        assert!(!hub.owns(CharacterId::Crazy));
        drop(a);
        assert!(hub.state.lock().unwrap().requests.is_empty());
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg in PATH; synthetic video only"]
    async fn last_withdrawal_cancels_the_real_encoder_and_clears_the_frame() {
        let hub = Hub {
            capture: Some(VideoCapture::test_ffmpeg()),
            source: VideoSource::Fixture,
            consumer: Some(Arc::new(|frame| !frame.bytes().is_empty())),
            state: Mutex::default(),
        };
        let mut prefs = settings();
        prefs.values.game_link.desktop_watch_allowed = true;
        let a = hub.acquire(CharacterId::Kind).unwrap();
        let b = hub.acquire(CharacterId::Mila).unwrap();
        assert!(!a.watch(true, &prefs));
        b.watch(true, &prefs);
        tokio::time::timeout(Duration::from_secs(10), async {
            while !a.observing() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let (token, observed) = {
            let state = hub.state.lock().unwrap();
            let worker = state.capture.as_ref().unwrap();
            (worker.stop.clone(), worker.observed.clone())
        };
        assert!(a.watch(false, &prefs));
        assert!(!a.observing());
        assert!(b.observing());
        assert!(!token.is_cancelled());
        drop(b);
        assert!(token.is_cancelled());
        assert!(!*observed.lock().unwrap());
        assert!(!a.watch(true, &prefs));
        prefs.values.capture.screen_allowed = false;
        assert!(!a.watch(true, &prefs));
        assert!(hub.state.lock().unwrap().capture.is_none());
    }
}

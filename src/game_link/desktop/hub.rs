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

pub(crate) trait FrameSource: Clone + Send + 'static {
    type Frame: Send + 'static;

    fn next_frame(
        &self,
        source: &VideoSource,
        settings: &CaptureSettings,
        stop: &CancellationToken,
    ) -> impl Future<Output = Option<Self::Frame>> + Send;
}

impl FrameSource for VideoCapture {
    type Frame = CapturedJpeg;

    async fn next_frame(
        &self,
        source: &VideoSource,
        settings: &CaptureSettings,
        stop: &CancellationToken,
    ) -> Option<Self::Frame> {
        self.capture(source, 1, settings, stop)
            .await
            .ok()
            .and_then(|mut frames| frames.pop())
    }
}

pub(crate) struct Hub<S: FrameSource = VideoCapture> {
    capture: Option<S>,
    source: VideoSource,
    state: Mutex<State<S::Frame>>,
}

struct State<F> {
    owners: HashMap<CharacterId, Uuid>,
    requests: HashSet<Uuid>,
    capture: Option<Worker<F>>,
}

impl<F> Default for State<F> {
    fn default() -> Self {
        Self {
            owners: HashMap::new(),
            requests: HashSet::new(),
            capture: None,
        }
    }
}

struct Worker<F> {
    settings: CaptureSettings,
    stop: CancellationToken,
    latest: Arc<Mutex<Option<F>>>,
}

impl<F> Drop for Worker<F> {
    fn drop(&mut self) {
        self.stop.cancel();
        self.latest.lock().expect("desktop frame poisoned").take();
    }
}

impl<F: Send + 'static> Worker<F> {
    fn start(
        capture: impl FrameSource<Frame = F>,
        source: VideoSource,
        settings: CaptureSettings,
    ) -> Self {
        let worker = Self {
            settings: settings.clone(),
            stop: CancellationToken::new(),
            latest: Arc::default(),
        };
        let latest = worker.latest.clone();
        let stop = worker.stop.clone();
        tokio::spawn(async move {
            let interval = Duration::from_millis(u64::from(settings.interval_ms));
            loop {
                let frame = tokio::select! {
                    biased;
                    _ = stop.cancelled() => return,
                    result = capture.next_frame(&source, &settings, &stop) => result,
                };
                {
                    let mut current = latest.lock().expect("desktop frame poisoned");
                    if stop.is_cancelled() {
                        return;
                    }
                    *current = frame;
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

impl<F: Send + 'static> State<F> {
    fn reconcile(&mut self, hub: &Hub<impl FrameSource<Frame = F>>, settings: &SettingsSnapshot) {
        let prefs = &settings.values.capture;
        if !permitted(settings) || self.requests.is_empty() || hub.capture.is_none() {
            self.capture = None;
        } else if self
            .capture
            .as_ref()
            .is_none_or(|worker| worker.settings != *prefs)
        {
            self.capture = None;
            self.capture = hub
                .capture
                .clone()
                .map(|capture| Worker::start(capture, hub.source.clone(), prefs.clone()));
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
            worker
                .latest
                .lock()
                .expect("desktop frame poisoned")
                .is_some()
        })
    }
}

impl Hub {
    pub(crate) fn new(capture: Option<VideoCapture>) -> Self {
        Self {
            capture,
            source: VideoSource::Screen,
            state: Mutex::default(),
        }
    }
}

impl<S: FrameSource> Hub<S> {
    pub(in crate::game_link) fn owns(&self, character: CharacterId) -> bool {
        self.state
            .lock()
            .expect("desktop hub poisoned")
            .owners
            .contains_key(&character)
    }

    pub(super) fn acquire(&self, character: CharacterId) -> Option<Lease<'_, S>> {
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

pub(super) struct Lease<'a, S: FrameSource = VideoCapture> {
    hub: &'a Hub<S>,
    pub id: Uuid,
    pub character: CharacterId,
}

impl<S: FrameSource> Lease<'_, S> {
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

impl<S: FrameSource> Drop for Lease<'_, S> {
    fn drop(&mut self) {
        let mut state = self.hub.state.lock().expect("desktop hub poisoned");
        state.release(self.id);
        state.owners.remove(&self.character);
    }
}

#[cfg(test)]
mod frame_tests;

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
        let (token, latest) = {
            let state = hub.state.lock().unwrap();
            let worker = state.capture.as_ref().unwrap();
            (worker.stop.clone(), worker.latest.clone())
        };
        assert!(a.watch(false, &prefs));
        assert!(!a.observing());
        assert!(b.observing());
        assert!(!token.is_cancelled());
        drop(b);
        assert!(token.is_cancelled());
        assert!(latest.lock().unwrap().is_none());
        assert!(!a.watch(true, &prefs));
        prefs.values.capture.screen_allowed = false;
        assert!(!a.watch(true, &prefs));
        assert!(hub.state.lock().unwrap().capture.is_none());
    }
}

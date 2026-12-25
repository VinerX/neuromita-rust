use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{mpsc, oneshot};

const WAIT: Duration = Duration::from_secs(3);

struct Probe {
    pending: mpsc::UnboundedReceiver<oneshot::Sender<CapturedJpeg>>,
    captures: usize,
    reads: Arc<AtomicUsize>,
    workers: Vec<CancellationToken>,
}

impl Probe {
    fn setup() -> (Hub, SettingsSnapshot, Self) {
        let (tx, pending) = mpsc::unbounded_channel();
        let hub = Hub {
            capture: Some(VideoCapture::synthetic(tx)),
            source: VideoSource::Fixture,
            consumer: Some(Arc::new(|frame| !frame.bytes().is_empty())),
            state: Mutex::default(),
        };
        let mut prefs = tests::settings();
        prefs.values.game_link.desktop_watch_allowed = true;
        prefs.values.capture.interval_ms = 100;
        let probe = Self {
            pending,
            captures: 0,
            reads: Arc::default(),
            workers: Vec::new(),
        };
        (hub, prefs, probe)
    }

    fn track_worker(&mut self, hub: &Hub) -> Arc<Mutex<bool>> {
        let state = hub.state.lock().unwrap();
        let worker = state.capture.as_ref().unwrap();
        self.workers.push(worker.stop.clone());
        worker.observed.clone()
    }

    async fn next(&mut self) -> oneshot::Sender<CapturedJpeg> {
        let request = tokio::time::timeout(WAIT, self.pending.recv())
            .await
            .expect("worker did not request a frame")
            .unwrap();
        self.captures += 1;
        request
    }

    fn frame(&self) -> CapturedJpeg {
        CapturedJpeg::tracked(self.reads.clone())
    }

    fn counts(&self) -> (usize, usize, usize) {
        let cancelled = self.workers.iter().filter(|t| t.is_cancelled()).count();
        (
            self.captures + self.pending.len(),
            self.reads.load(Ordering::Relaxed),
            cancelled,
        )
    }
}

#[tokio::test]
async fn watch_requests_without_a_frame_consumer_never_start_capture() {
    let (tx, mut pending) = mpsc::unbounded_channel();
    let mut hub = Hub::new(Some(VideoCapture::synthetic(tx)));
    hub.source = VideoSource::Fixture;
    let mut prefs = tests::settings();
    prefs.values.game_link.desktop_watch_allowed = true;
    assert!(permitted(&prefs));
    let a = hub.acquire(CharacterId::Kind).unwrap();
    let b = hub.acquire(CharacterId::Mila).unwrap();
    for allowed in [true, false, true] {
        prefs.values.capture.screen_allowed = allowed;
        assert!(!a.watch(true, &prefs));
        assert!(!b.watch(true, &prefs));
        assert!(hub.state.lock().unwrap().capture.is_none());
        tokio::task::yield_now().await;
        assert!(pending.is_empty());
        assert!(!a.observing() && !b.observing());
    }
    assert!(!a.watch(false, &prefs));
    drop(b);
    assert!(hub.state.lock().unwrap().requests.is_empty());
    assert!(matches!(
        pending.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn declined_frame_stops_capture_without_reporting_observation() {
    let (mut hub, prefs, mut probe) = Probe::setup();
    hub.consumer = Some(Arc::new(|_| false));
    let lease = hub.acquire(CharacterId::Kind).unwrap();
    assert!(!lease.watch(true, &prefs));
    let observed = probe.track_worker(&hub);
    let first = probe.next().await;
    first.send(probe.frame()).unwrap();
    tokio::time::timeout(WAIT, probe.workers[0].cancelled())
        .await
        .expect("capture continued after the consumer declined the frame");
    assert!(!lease.observing());
    assert!(!*observed.lock().unwrap());
    assert_eq!(probe.counts(), (1, 0, 1));
    assert_eq!(Arc::strong_count(&probe.reads), 1);
}

#[tokio::test]
async fn shared_status_does_not_grant_observation_after_withdrawal() {
    let (hub, prefs, mut probe) = Probe::setup();
    let a = hub.acquire(CharacterId::Kind).unwrap();
    let b = hub.acquire(CharacterId::Mila).unwrap();
    assert!(!a.watch(true, &prefs));
    assert!(!b.watch(true, &prefs));
    let observed = probe.track_worker(&hub);
    let first = probe.next().await;
    assert!(!a.observing() && !b.observing());
    first.send(probe.frame()).unwrap();

    // The next request implies the previous frame has been published.
    let mut second = probe.next().await;
    assert!(*observed.lock().unwrap());
    assert_eq!(Arc::strong_count(&probe.reads), 1);
    assert!(a.observing() && b.observing());
    assert!(a.watch(false, &prefs));
    assert!(!a.observing());
    assert!(b.observing());
    assert_eq!(probe.counts(), (2, 1, 0));

    assert!(!b.watch(false, &prefs));
    assert!(!a.observing() && !b.observing());
    assert!(!*observed.lock().unwrap());
    tokio::time::timeout(WAIT, second.closed())
        .await
        .expect("pending capture was not dropped");
    assert_eq!(probe.counts(), (2, 1, 1));
    assert_eq!(Arc::strong_count(&probe.reads), 1);
}

#[tokio::test]
async fn revoking_desktop_consent_stops_all_observers_with_screen_still_allowed() {
    let (hub, mut prefs, mut probe) = Probe::setup();
    let a = hub.acquire(CharacterId::Kind).unwrap();
    let b = hub.acquire(CharacterId::Mila).unwrap();
    assert!(!a.watch(true, &prefs));
    assert!(!b.watch(true, &prefs));
    let observed = probe.track_worker(&hub);
    let first = probe.next().await;
    first.send(probe.frame()).unwrap();
    let mut pending = probe.next().await;
    assert!(a.observing() && b.observing());

    prefs.values.game_link.desktop_watch_allowed = false;
    assert!(prefs.values.capture.screen_allowed);
    assert!(!a.watch(true, &prefs));
    assert!(!a.observing() && !b.observing());
    assert!(!*observed.lock().unwrap());
    assert!(!b.watch(true, &prefs));
    assert!(hub.state.lock().unwrap().capture.is_none());
    tokio::time::timeout(WAIT, pending.closed())
        .await
        .expect("desktop consent withdrawal did not stop capture");
    assert_eq!(probe.counts(), (2, 1, 1));
    assert_eq!(Arc::strong_count(&probe.reads), 1);
}

#[tokio::test]
async fn denial_while_waiting_discards_late_frame_even_after_restart() {
    let (hub, mut prefs, mut probe) = Probe::setup();
    let lease = hub.acquire(CharacterId::Kind).unwrap();
    assert!(!lease.watch(true, &prefs));
    let old = probe.track_worker(&hub);
    let late = probe.next().await;

    prefs.values.capture.screen_allowed = false;
    assert!(!lease.watch(true, &prefs));
    assert!(hub.state.lock().unwrap().capture.is_none());
    assert!(!lease.observing());
    assert_eq!(probe.counts(), (1, 0, 1));

    // On the single-thread runtime both cancellation and the reply are ready
    // before the old worker is polled again.
    late.send(probe.frame()).unwrap();
    prefs.values.capture.screen_allowed = true;
    assert!(!lease.watch(true, &prefs));
    let fresh = probe.track_worker(&hub);
    assert!(!Arc::ptr_eq(&old, &fresh));
    let next = probe.next().await;
    tokio::time::timeout(WAIT, async {
        while Arc::strong_count(&old) > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancelled worker still holds the old slot");
    assert!(!*old.lock().unwrap());
    assert!(!*fresh.lock().unwrap());
    assert!(!lease.observing());
    assert_eq!(Arc::strong_count(&probe.reads), 1);
    assert_eq!(probe.counts(), (2, 0, 1));

    next.send(probe.frame()).unwrap();
    let mut pending = probe.next().await;
    assert!(lease.observing());
    drop(lease);
    tokio::time::timeout(WAIT, pending.closed())
        .await
        .expect("disconnect did not cancel capture");
    assert!(!*fresh.lock().unwrap());
    assert_eq!(probe.counts(), (3, 1, 2));
}

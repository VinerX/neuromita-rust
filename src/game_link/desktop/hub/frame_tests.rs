use super::*;
use tokio::sync::{mpsc, oneshot};

type Payload = &'static [u8];
type Completion = Box<dyn FnOnce() -> Payload + Send>;
type Request = oneshot::Sender<Completion>;
type Requests = mpsc::UnboundedReceiver<Request>;
type Slot = Arc<Mutex<Option<Payload>>>;

#[derive(Clone)]
struct Synthetic(mpsc::UnboundedSender<Request>);

impl FrameSource for Synthetic {
    type Frame = Payload;

    async fn next_frame(
        &self,
        _: &VideoSource,
        _: &CaptureSettings,
        _: &CancellationToken,
    ) -> Option<Payload> {
        let (reply, result) = oneshot::channel();
        self.0.send(reply).ok()?;
        let complete = result.await.ok()?;
        Some(complete())
    }
}

fn fixture() -> (Arc<Hub<Synthetic>>, Requests, SettingsSnapshot) {
    let (tx, rx) = mpsc::unbounded_channel();
    let hub = Hub {
        capture: Some(Synthetic(tx)),
        source: VideoSource::Fixture,
        state: Mutex::default(),
    };
    let mut prefs = tests::settings();
    prefs.values.game_link.desktop_watch_allowed = true;
    (Arc::new(hub), rx, prefs)
}

fn worker(hub: &Hub<Synthetic>) -> (CancellationToken, Slot) {
    let state = hub.state.lock().unwrap();
    let worker = state.capture.as_ref().unwrap();
    (worker.stop.clone(), worker.latest.clone())
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("desktop worker did not progress")
}

async fn wait_until(ready: impl Fn() -> bool) {
    bounded(async {
        while !ready() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test]
async fn subscribers_share_one_frame_until_the_last_withdrawal() {
    let (hub, mut requests, prefs) = fixture();
    let a = hub.acquire(CharacterId::Kind).unwrap();
    let b = hub.acquire(CharacterId::Crazy).unwrap();
    assert!(!a.watch(true, &prefs));
    let pending = bounded(requests.recv()).await.unwrap();
    let (stop, latest) = worker(&hub);
    assert!(!b.watch(true, &prefs));
    assert!(Arc::ptr_eq(&latest, &worker(&hub).1));
    assert!(pending.send(Box::new(|| b"shared")).is_ok());
    wait_until(|| a.observing()).await;
    assert!(b.observing());

    let watching_for_ack = a.watch(false, &prefs);
    assert!(watching_for_ack);
    assert!(!a.observing());
    assert!(b.observing());
    assert!(!stop.is_cancelled());
    assert_eq!(*latest.lock().unwrap(), Some(b"shared".as_slice()));

    assert!(!b.watch(false, &prefs));
    assert!(stop.is_cancelled());
    assert!(latest.lock().unwrap().is_none());
    assert!(!b.observing());
    assert!(hub.state.lock().unwrap().capture.is_none());
}

#[tokio::test]
async fn denial_while_waiting_cancels_the_source_and_restarts_empty() {
    let (hub, mut requests, mut prefs) = fixture();
    let a = hub.acquire(CharacterId::Kind).unwrap();
    let b = hub.acquire(CharacterId::Crazy).unwrap();
    a.watch(true, &prefs);
    b.watch(true, &prefs);
    let mut pending = bounded(requests.recv()).await.unwrap();
    let (stop, latest) = worker(&hub);

    prefs.values.game_link.desktop_watch_allowed = false;
    assert!(!a.watch(true, &prefs));
    assert!(stop.is_cancelled());
    bounded(pending.closed()).await;
    assert!(hub.state.lock().unwrap().capture.is_none());
    assert!(!a.observing() && !b.observing());

    prefs.values.game_link.desktop_watch_allowed = true;
    assert!(!b.watch(true, &prefs));
    let fresh = bounded(requests.recv()).await.unwrap();
    let (new_stop, new_latest) = worker(&hub);
    assert!(!Arc::ptr_eq(&latest, &new_latest));
    assert!(fresh.send(Box::new(|| b"fresh")).is_ok());
    wait_until(|| b.observing()).await;
    assert!(a.observing());
    assert!(latest.lock().unwrap().is_none());
    assert_eq!(*new_latest.lock().unwrap(), Some(b"fresh".as_slice()));
    drop(a);
    assert!(b.observing());
    drop(b);
    assert!(new_stop.is_cancelled());
    assert!(new_latest.lock().unwrap().is_none());
}

#[tokio::test]
async fn frame_returned_after_revocation_cannot_repopulate_the_old_slot() {
    let (hub, mut requests, mut prefs) = fixture();
    let lease = hub.acquire(CharacterId::Mila).unwrap();
    lease.watch(true, &prefs);
    let pending = bounded(requests.recv()).await.unwrap();
    let (stop, latest) = worker(&hub);

    // Revoke inside the winning poll, after select! checked cancellation.
    prefs.values.capture.screen_allowed = false;
    let owner = hub.clone();
    let late: Completion = Box::new(move || {
        owner.state.lock().unwrap().reconcile(&owner, &prefs);
        b"late"
    });
    assert!(pending.send(late).is_ok());
    wait_until(|| Arc::strong_count(&latest) == 1).await;
    assert!(stop.is_cancelled());
    assert!(latest.lock().unwrap().is_none());
    assert!(!lease.observing());
    assert!(hub.state.lock().unwrap().capture.is_none());
}

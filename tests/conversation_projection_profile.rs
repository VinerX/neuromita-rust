#![cfg(feature = "sqlite-system")]

use neuromita::{
    api::ChatApi,
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    generation::{GenerationProvider, ResponseGenerator, gemini::GeminiProvider},
    presentation::{ChatScope, ConversationPresenter, ConversationSnapshot},
    timeline::conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

struct CountingAllocator;
static ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static REALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static FREED: AtomicU64 = AtomicU64::new(0);
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn record_alloc(ptr: *mut u8, size: usize) {
    if !ptr.is_null() && ENABLED.load(SeqCst) {
        ALLOCS.fetch_add(1, SeqCst);
        BYTES.fetch_add(size as u64, SeqCst);
    }
}
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        record_alloc(ptr, layout.size());
        ptr
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        record_alloc(ptr, layout.size());
        ptr
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let result = unsafe { System.realloc(ptr, layout, size) };
        if !result.is_null() && ENABLED.load(SeqCst) {
            REALLOCS.fetch_add(1, SeqCst);
            BYTES.fetch_add(size as u64, SeqCst);
            FREED.fetch_add(layout.size() as u64, SeqCst);
        }
        result
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ENABLED.load(SeqCst) {
            FREED.fetch_add(layout.size() as u64, SeqCst);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

struct Profile(std::path::PathBuf);
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct AllocationSample {
    allocs: u64,
    reallocs: u64,
    bytes: u64,
    freed: u64,
}
struct AllocationWindow;
impl AllocationWindow {
    fn start() -> Self {
        assert!(!ENABLED.load(SeqCst));
        ALLOCS.store(0, SeqCst);
        REALLOCS.store(0, SeqCst);
        BYTES.store(0, SeqCst);
        FREED.store(0, SeqCst);
        ENABLED.store(true, SeqCst);
        Self
    }
    fn finish(self) -> AllocationSample {
        ENABLED.store(false, SeqCst);
        AllocationSample {
            allocs: ALLOCS.load(SeqCst),
            reallocs: REALLOCS.load(SeqCst),
            bytes: BYTES.load(SeqCst),
            freed: FREED.load(SeqCst),
        }
    }
}
impl Drop for AllocationWindow {
    fn drop(&mut self) {
        ENABLED.store(false, SeqCst);
    }
}

fn append(scope: ChatScope, ordinal: usize) {
    let mut message = ConversationMessage::new(
        format!("projection-profile-{ordinal}"),
        ConversationSpeaker::Player,
        serde_json::json!(format!(
            "message {ordinal}: {}",
            "history payload ".repeat(12)
        )),
        [scope.selection.character],
    );
    message.audience = ConversationAudience::player_to(scope.selection.character);
    ChatApi::publish_conversation_message(message).unwrap();
}
fn assert_shared(a: &ConversationSnapshot, b: &ConversationSnapshot) {
    assert_eq!(a.at, b.at);
    assert_eq!(a.selection, b.selection);
    assert!(Arc::ptr_eq(&a.messages, &b.messages));
    assert!(Arc::ptr_eq(&a.actionable_messages, &b.actionable_messages));
    assert!(Arc::ptr_eq(&a.participants, &b.participants));
    assert!(Arc::ptr_eq(&a.accepted_replies, &b.accepted_replies));
}
fn sample(
    rows: usize,
    phase: &str,
    mode: &str,
    index: usize,
    elapsed: Duration,
    a: AllocationSample,
    s: &ConversationSnapshot,
) {
    println!(
        "sample,{rows},{phase},{mode},{index},{},{},{},{},{},{},{},{}",
        elapsed.as_nanos(),
        a.allocs,
        a.reallocs,
        a.bytes,
        a.freed,
        s.messages.len(),
        s.requests.requests.len(),
        s.requests.revision
    );
}
async fn measured(
    p: &ConversationPresenter,
    scope: ChatScope,
    count: bool,
) -> (ConversationSnapshot, Duration, AllocationSample) {
    let window = count.then(AllocationWindow::start);
    let start = Instant::now();
    let snapshot = p.snapshot_scope(scope, None).await.unwrap();
    let elapsed = start.elapsed();
    let allocations = window.map(AllocationWindow::finish).unwrap_or_default();
    (snapshot, elapsed, allocations)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "manual persistent SQLite timing and process-wide allocator profile"]
async fn persistent_presenter_profile() {
    let profile = Profile(std::env::temp_dir().join(format!(
        "neuromita-presenter-profile-{}",
        uuid::Uuid::new_v4()
    )));
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let limit = NonZeroUsize::new(16).unwrap();
    let config = ApplicationConfig::persistent_unconfigured(
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
        &profile.0,
    )
    .unwrap();
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let api = app.presenter();
    let p = &api.conversation;
    let scope = api.selection.scope();
    let sizes = std::env::var("NEUROMITA_PROFILE_ROWS").unwrap_or_else(|_| "50,1000,10000".into());
    let mut ordinal = 0;
    println!(
        "kind,target_rows,phase,mode,sample,ns,allocs,reallocs,requested_bytes,freed_bytes,actual_rows,requests,request_revision"
    );
    for size in sizes.split(',').map(|s| s.parse::<usize>().unwrap()) {
        assert!(size > ordinal);
        let seed_start = Instant::now();
        while ordinal < size {
            append(scope, ordinal);
            ordinal += 1;
        }
        println!("seed,{size},ns,{}", seed_start.elapsed().as_nanos());
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (mut current, elapsed, a) = measured(p, scope, false).await;
        assert_eq!(current.messages.len(), ordinal);
        sample(size, "first_cold", "timing", 0, elapsed, a, &current);
        for _ in 0..8 {
            assert_shared(&current, &p.snapshot_scope(scope, None).await.unwrap());
        }
        for count in [false, true] {
            let mode = if count { "allocation" } else { "timing" };
            for i in 0..32 {
                let (next, elapsed, a) = measured(p, scope, count).await;
                assert_shared(&current, &next);
                sample(size, "warm", mode, i, elapsed, a, &next);
            }
            for i in 0..5 {
                append(scope, ordinal);
                ordinal += 1;
                let (next, elapsed, a) = measured(p, scope, count).await;
                assert_ne!(current.at, next.at);
                assert!(!Arc::ptr_eq(&current.messages, &next.messages));
                assert_eq!(next.messages.len(), ordinal);
                assert_eq!(current.messages.len() + 1, next.messages.len());
                sample(size, "durable_append", mode, i, elapsed, a, &next);
                current = next;
            }
        }
        let window = AllocationWindow::start();
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let elapsed = start.elapsed();
        sample(
            size,
            "idle_control",
            "allocation",
            0,
            elapsed,
            window.finish(),
            &current,
        );
    }
    app.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "manual group and accepted effect SQLite profile"]
async fn persistent_group_effect_profile() {
    use neuromita::{
        character::{CharacterId, state::CharacterBehavior},
        presentation::ChatRoster,
        timeline::domain::{CausalLink, CausalRelation, EventDraft, EventKind, TimelineRepository},
        timeline::storage::SqliteTimelineRepository,
    };
    use serde_json::json;
    let profile = Profile(
        std::env::temp_dir().join(format!("neuromita-group-profile-{}", uuid::Uuid::new_v4())),
    );
    let provider: Arc<dyn GenerationProvider> = Arc::new(GeminiProvider::new().unwrap());
    let limit = NonZeroUsize::new(16).unwrap();
    let config = ApplicationConfig::persistent_unconfigured(
        ResponseGenerator::new([provider]).unwrap(),
        RuntimeLimits {
            request_queue: limit,
            discovery_buffer: limit,
            character_commands: limit,
            presenter_updates: limit,
            retained_finished: limit,
        },
        "127.0.0.1:0".parse().unwrap(),
        &profile.0,
    )
    .unwrap();
    let app = ApplicationLifecycle::start(config).await.unwrap();
    let api = app.presenter();
    let p = &api.conversation;
    let crazy = CharacterId::Crazy;
    let kind = CharacterId::Kind;
    let roster = ChatRoster::new([crazy, kind]).unwrap();
    let scope = api
        .selection
        .select_roster(api.selection.scope().selection, roster)
        .await
        .unwrap();
    let branch = app.timeline_selection().branch_id;
    let mut repo = SqliteTimelineRepository::open(profile.0.join("timeline.sqlite3")).unwrap();
    let mut ordinal = 0usize;
    let mut append_until = |target: usize| {
        assert_eq!(target % 2, 0);
        while ordinal < target {
            let end = (ordinal + 128).min(target);
            let mut drafts = Vec::new();
            while ordinal < end {
                let speaker = if ordinal.is_multiple_of(4) {
                    crazy
                } else {
                    kind
                };
                let mut player = EventDraft::new(EventKind::PlayerMessage);
                player.actor = Some("player".into());
                player.observers.extend([crazy, kind]);
                player.payload.insert("message".into(),json!({"content":format!("input {ordinal} {}","history payload ".repeat(12)),"participants":["player",crazy.as_str(),kind.as_str()]}));
                let mut reply = EventDraft::new(EventKind::CharacterMessage);
                reply.actor = Some(speaker.to_string());
                reply.observers.extend([crazy, kind]);
                reply.payload.insert("message".into(),json!({"content":format!("reply {ordinal} {}","history payload ".repeat(12)),"participants":["player",crazy.as_str(),kind.as_str()]}));
                reply
                    .payload
                    .insert("request_id".into(), json!(uuid::Uuid::new_v4()));
                reply.payload.insert("reply_to".into(), json!(player.id.0));
                reply.links.push(CausalLink {
                    relation: CausalRelation::ReplyTo,
                    event_id: player.id,
                });
                let mut effect = EventDraft::new(EventKind::CharacterStateChanged);
                effect.actor = Some(speaker.to_string());
                effect.observers.insert(speaker);
                effect.payload.insert(
                    "state".into(),
                    json!(CharacterBehavior {
                        attitude: 50.0 + (ordinal % 80) as f64 / 4.0,
                        boredom: 10.0,
                        stress: 5.0
                    }),
                );
                effect.links.push(CausalLink {
                    relation: CausalRelation::CausedBy,
                    event_id: reply.id,
                });
                drafts.extend([player, reply, effect]);
                ordinal += 2;
            }
            let head = repo.branch(branch).unwrap().head_sequence;
            repo.append(
                branch,
                head,
                &format!("group-profile:{ordinal}"),
                json!({}),
                drafts,
            )
            .unwrap();
        }
    };
    let sizes =
        std::env::var("NEUROMITA_GROUP_PROFILE_ROWS").unwrap_or_else(|_| "50,1000,10000".into());
    println!(
        "kind,target_rows,phase,mode,sample,ns,allocs,reallocs,requested_bytes,freed_bytes,actual_rows,requests,request_revision"
    );
    for size in sizes.split(',').map(|s| s.parse::<usize>().unwrap()) {
        let seed_start = Instant::now();
        append_until(size);
        println!("seed,{size},ns,{}", seed_start.elapsed().as_nanos());
        let (mut current, elapsed, a) = measured(p, scope, false).await;
        assert_eq!(current.messages.len(), size);
        assert_eq!(current.actionable_messages.len(), size);
        assert_eq!(current.accepted_replies.len(), size / 2);
        sample(size, "first_cold", "timing", 0, elapsed, a, &current);
        for _ in 0..8 {
            assert_shared(&current, &p.snapshot_scope(scope, None).await.unwrap());
        }
        let mut target = size;
        for count in [false, true] {
            let mode = if count { "allocation" } else { "timing" };
            for i in 0..32 {
                let (next, elapsed, a) = measured(p, scope, count).await;
                assert_shared(&current, &next);
                sample(size, "warm", mode, i, elapsed, a, &next);
            }
            for i in 0..5 {
                target += 2;
                append_until(target);
                let (next, elapsed, a) = measured(p, scope, count).await;
                assert_ne!(current.at, next.at);
                assert_eq!(next.messages.len(), target);
                assert_eq!(next.actionable_messages.len(), target);
                assert_eq!(next.accepted_replies.len(), target / 2);
                sample(size, "durable_append", mode, i, elapsed, a, &next);
                current = next;
            }
        }
        let window = AllocationWindow::start();
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        sample(
            size,
            "idle_control",
            "allocation",
            0,
            start.elapsed(),
            window.finish(),
            &current,
        );
    }
    app.shutdown().await.unwrap();
}

enum ProfileStreamStep {
    Reset(String),
    Delta(String),
}
struct ProfileStreamProvider(tokio::sync::Mutex<tokio::sync::mpsc::Receiver<ProfileStreamStep>>);
impl GenerationProvider for ProfileStreamProvider {
    fn kind(&self) -> neuromita::generation::ProviderKind {
        neuromita::generation::ProviderKind::Gemini
    }
    fn generate(
        &self,
        _: neuromita::generation::GenerationInput,
        _: neuromita::generation::ProviderTemplate,
    ) -> neuromita::generation::ProviderFuture<'_> {
        Box::pin(async {
            Ok(neuromita::generation::StructuredResponse::spoken(
                "profile complete",
            ))
        })
    }
    fn generate_observed<'a>(
        &'a self,
        _: neuromita::generation::GenerationInput,
        _: neuromita::generation::ProviderTemplate,
        observer: &'a mut dyn neuromita::generation::GenerationObserver,
    ) -> neuromita::generation::ProviderFuture<'a> {
        Box::pin(async move {
            let mut steps = self.0.lock().await;
            observer.stream_body_started();
            while let Some(step) = steps.recv().await {
                match step {
                    ProfileStreamStep::Reset(text) => {
                        observer.stream_reset();
                        observer.stream_delta(&text);
                    }
                    ProfileStreamStep::Delta(text) => observer.stream_delta(&text),
                }
            }
            Ok(neuromita::generation::StructuredResponse::spoken(
                "profile complete",
            ))
        })
    }
}

async fn wait_stream_revision(
    model: &mut tokio::sync::watch::Receiver<Arc<neuromita::presentation::ChatModel>>,
    id: neuromita::request::RequestId,
    after: u64,
    len: usize,
) -> Arc<neuromita::presentation::ChatModel> {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let current = Arc::clone(&model.borrow_and_update());
            if current.revision > after
                && current.requests.iter().any(|r| {
                    r.metadata.id == id
                        && r.snapshot
                            .streamed_json
                            .as_ref()
                            .is_some_and(|s| s.len() == len)
                })
            {
                return current;
            }
            assert!(
                !current
                    .requests
                    .iter()
                    .any(|r| r.metadata.id == id && r.snapshot.state.is_terminal()),
                "request ended before stream sample: {:?}",
                current.requests
            );
            model.changed().await.unwrap();
        }
    })
    .await
    .expect("stream sample was not published")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "manual real request observation and scoped snapshot profile"]
async fn active_request_projection_profile() {
    use neuromita::{
        generation::{
            GenerationPreset, ProviderTemplate,
            gemini::{GeminiTemplate, GenerationSettings},
        },
        timeline::{
            domain::{EventDraft, EventKind, TimelineRepository},
            storage::SqliteTimelineRepository,
        },
    };
    use serde_json::json;
    let sizes =
        std::env::var("NEUROMITA_STREAM_PROFILE_ROWS").unwrap_or_else(|_| "50,10000".into());
    println!(
        "kind,rows,payload,phase,mode,sample,ns,allocs,reallocs,requested_bytes,freed_bytes,model_revision"
    );
    for size in sizes.split(',').map(|s| s.parse::<usize>().unwrap()) {
        let profile = Profile(
            std::env::temp_dir().join(format!("neuromita-stream-profile-{}", uuid::Uuid::new_v4())),
        );
        let (steps, receive) = tokio::sync::mpsc::channel(1);
        let provider: Arc<dyn GenerationProvider> =
            Arc::new(ProfileStreamProvider(tokio::sync::Mutex::new(receive)));
        let settings = GenerationSettings::new(0.7, 512, Duration::from_secs(120)).unwrap();
        let preset = GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::new(
                "http://127.0.0.1:9",
                "profile-model",
                "fixture-key",
                settings,
            )
            .unwrap(),
        ));
        let limit = NonZeroUsize::new(16).unwrap();
        let config = ApplicationConfig::persistent(
            preset,
            ResponseGenerator::new([provider]).unwrap(),
            RuntimeLimits {
                request_queue: limit,
                discovery_buffer: limit,
                character_commands: limit,
                presenter_updates: limit,
                retained_finished: limit,
            },
            "127.0.0.1:0".parse().unwrap(),
            &profile.0,
        )
        .unwrap();
        let app = ApplicationLifecycle::start(config).await.unwrap();
        let api = app.presenter();
        let p = &api.conversation;
        let scope = api.selection.scope();
        let branch = app.timeline_selection().branch_id;
        let mut repo = SqliteTimelineRepository::open(profile.0.join("timeline.sqlite3")).unwrap();
        for start in (0..size).step_by(128) {
            let end = (start + 128).min(size);
            let drafts = (start..end)
                .map(|i| {
                    let mut draft = EventDraft::new(EventKind::PlayerMessage);
                    draft.actor = Some("player".into());
                    draft.observers.insert(scope.selection.character);
                    draft.payload.insert(
                        "content".into(),
                        json!(format!("message {i}: {}", "history payload ".repeat(12))),
                    );
                    draft
                })
                .collect();
            repo.append(
                branch,
                repo.branch(branch).unwrap().head_sequence,
                &format!("stream-profile:{start}"),
                json!({}),
                drafts,
            )
            .unwrap();
        }
        let handle = p
            .reply(scope.selection.character, "stream profile input".into())
            .unwrap();
        let id = handle.id();
        let mut model = p.observe_requests();
        let initial = "{\"segments\":[{\"text\":\"initial".to_owned();
        let before = model.borrow().revision;
        let len = initial.len();
        steps.send(ProfileStreamStep::Reset(initial)).await.unwrap();
        wait_stream_revision(&mut model, id, before, len).await;
        let history = p.snapshot_scope(scope, None).await.unwrap();
        assert_eq!(history.messages.len(), size + 1);
        for payload in [1024, 8192, 32768] {
            let base = format!("{{\"segments\":[{{\"text\":\"{}", "x".repeat(payload));
            for count in [false, true] {
                let mode = if count { "allocation" } else { "timing" };
                for i in 0..16 {
                    let before = model.borrow().revision;
                    steps
                        .send(ProfileStreamStep::Reset(base.clone()))
                        .await
                        .unwrap();
                    let reset = wait_stream_revision(&mut model, id, before, base.len()).await;
                    let delta = ProfileStreamStep::Delta("y".into());
                    let window = count.then(AllocationWindow::start);
                    let start = Instant::now();
                    steps.send(delta).await.unwrap();
                    let current =
                        wait_stream_revision(&mut model, id, reset.revision, base.len() + 1).await;
                    let elapsed = start.elapsed();
                    let a = window.map(AllocationWindow::finish).unwrap_or_default();
                    println!(
                        "stream_sample,{size},{payload},publication,{mode},{i},{},{},{},{},{},{}",
                        elapsed.as_nanos(),
                        a.allocs,
                        a.reallocs,
                        a.bytes,
                        a.freed,
                        current.revision
                    );
                    let (snapshot, elapsed, a) = measured(p, scope, count).await;
                    assert_shared(&history, &snapshot);
                    assert!(Arc::ptr_eq(&snapshot.requests, &current));
                    assert_eq!(
                        snapshot
                            .requests
                            .requests
                            .iter()
                            .find(|r| r.metadata.id == id)
                            .unwrap()
                            .snapshot
                            .streamed_text
                            .as_ref()
                            .unwrap()
                            .len(),
                        payload + 1
                    );
                    println!(
                        "stream_sample,{size},{payload},snapshot,{mode},{i},{},{},{},{},{},{}",
                        elapsed.as_nanos(),
                        a.allocs,
                        a.reallocs,
                        a.bytes,
                        a.freed,
                        current.revision
                    );
                }
            }
        }
        let window = AllocationWindow::start();
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let a = window.finish();
        println!(
            "stream_sample,{size},0,idle_control,allocation,0,{},{},{},{},{},{}",
            start.elapsed().as_nanos(),
            a.allocs,
            a.reallocs,
            a.bytes,
            a.freed,
            model.borrow().revision
        );
        handle.cancel();
        drop(steps);
        tokio::time::timeout(Duration::from_secs(20), handle.wait())
            .await
            .unwrap()
            .unwrap();
        app.shutdown().await.unwrap();
    }
}

#[test]
#[ignore = "manual isolated chronology construction, COW append and rank-read profile"]
fn ranked_message_history_residency_profile() {
    use neuromita::timeline::{
        EventId, MessageHistory,
        domain::{EventKind, MessageRole, ProjectedMessage},
    };
    use std::hint::black_box;
    fn row(i: usize) -> Arc<ProjectedMessage> {
        Arc::new(ProjectedMessage {
            diagnostic_request_id: None,
            event_id: EventId(uuid::Uuid::from_u128(i as u128 + 1)),
            request_id: None,
            kind: EventKind::PlayerMessage,
            message_id: i.to_string(),
            external_message_id: None,
            sequence: i as u64 * 3 + 1,
            learned_at: 0,
            occurred_at_unix_ms: 0,
            role: MessageRole::User,
            speaker: Some("player".into()),
            content: "shared fixture payload".into(),
            fields: Default::default(),
        })
    }
    fn measure<T>(f: impl FnOnce() -> T) -> (T, AllocationSample) {
        let window = AllocationWindow::start();
        let value = f();
        let sample = window.finish();
        (value, sample)
    }
    fn print(size: usize, phase: &str, variant: &str, s: &AllocationSample) {
        println!(
            "isolated,{size},{phase},{variant},{},{},{},{},{}",
            s.allocs,
            s.reallocs,
            s.bytes,
            s.freed,
            s.bytes as i128 - s.freed as i128
        );
    }
    fn median(samples: &mut [u128]) -> u128 {
        samples.sort_unstable();
        samples[samples.len() / 2]
    }
    println!(
        "kind,rows,phase,variant,allocs,reallocs,requested_bytes,freed_bytes,net_requested_minus_freed"
    );
    for size in [50, 1000, 10000, 100000] {
        // Payloads and the fixture input are common to both representations,
        // deliberately excluded from the allocation window.
        let source: Vec<_> = (0..size).map(row).collect();
        let extra = row(size);
        let (old_vec, v) = measure(|| Arc::new(source.clone()));
        let (old_tree, t) =
            measure(|| Arc::new(source.iter().cloned().collect::<MessageHistory>()));
        assert_eq!(
            old_tree.iter().collect::<Vec<_>>(),
            old_vec.iter().collect::<Vec<_>>()
        );
        print(size, "construct", "vec", &v);
        print(size, "construct", "radix", &t);
        let (new_vec, v) = measure(|| {
            let mut rows = Vec::with_capacity(size + 1);
            rows.extend(old_vec.iter().cloned());
            rows.push(Arc::clone(&extra));
            Arc::new(rows)
        });
        let (new_tree, t) = measure(|| {
            let mut tree = old_tree.as_ref().clone();
            tree.push(Arc::clone(&extra));
            Arc::new(tree)
        });
        assert_eq!(old_tree.len(), size);
        assert_eq!(new_tree.len(), size + 1);
        assert_eq!(
            new_tree.iter().collect::<Vec<_>>(),
            new_vec.iter().collect::<Vec<_>>()
        );
        assert!(old_tree.structural_prefix_of(&new_tree));
        print(size, "append", "vec", &v);
        print(size, "append", "radix", &t);
        // Viewport-size contiguous reads around a deterministically varied center.
        let mut a = Vec::new();
        let mut b = Vec::new();
        for i in 0..400 {
            let center = (i * 7919) % size;
            let start = center.saturating_sub(20);
            let end = (start + 41).min(size);
            let vec = || {
                let clock = Instant::now();
                for rank in start..end {
                    black_box(&old_vec[black_box(rank)]);
                }
                clock.elapsed().as_nanos()
            };
            let tree = || {
                let clock = Instant::now();
                for rank in start..end {
                    black_box(&old_tree[black_box(rank)]);
                }
                clock.elapsed().as_nanos()
            };
            if i % 2 == 0 {
                a.push(vec());
                b.push(tree());
            } else {
                b.push(tree());
                a.push(vec());
            }
        }
        println!(
            "rank_read,{size},vec_ns,{},radix_ns,{}",
            median(&mut a),
            median(&mut b)
        );
    }
}

use std::{
    sync::{Arc, Barrier, Mutex},
    thread,
    time::{Duration, Instant},
};

use crate::{
    identity::{CharacterId, EventId},
    knowledge::{
        KnowledgeRetrieval,
        embedding::{
            Embedding, EmbeddingFuture, EmbeddingProvider, EmbeddingPurpose, EmbeddingSpace,
        },
        semantic_memory::SemanticMemoryRetriever,
    },
    memory::{MemoryChange, MemoryId, MemoryPriority, MemoryRecord},
    reminder_contract::{ReminderChange, RepeatRule},
    timeline::{
        SessionTimeline, TimelineConfig,
        domain::{BranchId, EventDraft, EventKind, SessionId},
        memory_expiry::MemoryProjection,
        reminder::{self, ReminderIndex},
    },
};
use serde_json::json;

struct Offline(EmbeddingSpace);

impl EmbeddingProvider for Offline {
    fn space(&self) -> &EmbeddingSpace {
        &self.0
    }

    fn embed(&self, _: EmbeddingPurpose, _: String) -> EmbeddingFuture<'_, Embedding> {
        panic!("authoritative reconciliation must not request embeddings")
    }
}

fn seed(timeline: &mut SessionTimeline, size: u64) {
    let record = super::record("2026-01-02T12:00:00", "UTC", RepeatRule::Once);
    let at = record.due;
    let scheduled = reminder::change_draft(&ReminderChange::Scheduled(record), None, at).unwrap();
    timeline.append_test_fact("schedule", scheduled).unwrap();

    let mut memory = MemoryRecord::fact(MemoryId::new(), MemoryPriority::High, "synthetic fact");
    memory.expires_at_unix_ms = Some(2_000_000);
    let mut draft = EventDraft::new(EventKind::CharacterMemoryChanged);
    draft.actor = Some(CharacterId::Crazy.to_string());
    draft.observers.insert(CharacterId::Crazy);
    draft
        .payload
        .insert("change".into(), json!(MemoryChange::Upsert(memory)));
    timeline.append_test_fact("memory", draft).unwrap();

    let mut head = timeline.anchor().through;
    while head < size {
        let count = (size - head).min(1000);
        let events = (0..count)
            .map(|_| {
                let mut event = EventDraft::new(EventKind::UnityEvent);
                event.observers.insert(CharacterId::Kind);
                event.payload.insert("text".into(), json!("Room entered"));
                event
            })
            .collect();
        timeline
            .store
            .append(
                timeline.branch,
                head,
                &format!("batch-{head}"),
                json!({}),
                events,
            )
            .unwrap();
        head += count;
    }
}

#[derive(Clone, Copy)]
enum Job {
    Publish,
    Admit,
    Reminders,
    Expiry,
    Semantic(CharacterId),
}

struct Sample {
    job: Job,
    wait: Duration,
    elapsed: Duration,
    replayed: usize,
    refreshed: bool,
    head: u64,
}

struct Load {
    timeline: Mutex<SessionTimeline>,
    reminders: Mutex<ReminderIndex>,
    memory: Mutex<MemoryProjection>,
    knowledge: KnowledgeRetrieval,
}

impl Load {
    fn warm(mut timeline: SessionTimeline, size: u64) -> Self {
        let provider = Offline(EmbeddingSpace::new("fixture", "offline", "v1", 2).unwrap());
        let retriever = SemanticMemoryRetriever::new(Arc::new(provider), 64).unwrap();
        let knowledge = KnowledgeRetrieval::semantic(Arc::new(retriever));
        let mut reminders = ReminderIndex::default();
        let mut memory = MemoryProjection::default();
        reminders.refresh(&timeline).unwrap();
        assert_eq!(reminders.replayed, size as usize);
        assert_eq!(memory.run(&mut timeline, 0), Ok(0));
        assert_eq!(memory.replayed, size as usize);
        for actor in CharacterId::ALL {
            let turn = timeline.current_primary_turn(actor).unwrap();
            assert_eq!(
                turn,
                timeline
                    .capture_turn(actor, None, timeline.anchor())
                    .unwrap()
            );
            let records = memory.snapshot(&timeline, turn).unwrap();
            assert_eq!(memory.replayed, 0);
            assert_eq!(records.len(), usize::from(actor == CharacterId::Crazy));
            knowledge
                .refresh_authoritative(actor, turn, &records)
                .unwrap();
        }
        Self {
            timeline: Mutex::new(timeline),
            reminders: Mutex::new(reminders),
            memory: Mutex::new(memory),
            knowledge,
        }
    }

    fn measure(&self, job: Job) -> Sample {
        let start = Instant::now();
        let mut timeline = self.timeline.lock().unwrap();
        let wait = start.elapsed();
        let mut replayed = 0;
        let mut refreshed = false;
        match job {
            Job::Publish => timeline
                .publish_player_message(CharacterId::Crazy, EventId::new(), Arc::from("hello"))
                .unwrap(),
            Job::Admit => {
                timeline
                    .admission(CharacterId::Crazy, timeline.selection())
                    .unwrap();
            }
            Job::Reminders => {
                let mut index = self.reminders.lock().unwrap();
                let (_, views) = index.refresh(&timeline).unwrap();
                assert_eq!(views.values().filter_map(|view| view.next_due()).count(), 1);
                replayed = index.replayed;
            }
            Job::Expiry => {
                let mut memory = self.memory.lock().unwrap();
                assert_eq!(memory.run(&mut timeline, 1_000_000), Ok(0));
                replayed = memory.replayed;
            }
            Job::Semantic(actor) => {
                let turn = timeline.current_primary_turn(actor).unwrap();
                if self.knowledge.needs_authoritative_refresh(actor, turn) {
                    let mut memory = self.memory.lock().unwrap();
                    let records = memory.snapshot(&timeline, turn).unwrap();
                    replayed = memory.replayed;
                    drop(memory);
                    self.knowledge
                        .refresh_authoritative(actor, turn, &records)
                        .unwrap();
                    refreshed = true;
                }
            }
        }
        let head = timeline.anchor().through;
        drop(timeline);
        Sample {
            head,
            job,
            wait,
            elapsed: start.elapsed(),
            replayed,
            refreshed,
        }
    }

    fn round(&self, command: Job) -> Vec<Sample> {
        let jobs = [command, Job::Reminders, Job::Expiry]
            .into_iter()
            .chain(CharacterId::ALL.map(Job::Semantic));
        let start = Barrier::new(3 + CharacterId::ALL.len());
        thread::scope(|scope| {
            let workers: Vec<_> = jobs
                .map(|job| {
                    let gate = &start;
                    scope.spawn(move || {
                        gate.wait();
                        self.measure(job)
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        })
    }
}

#[cfg(windows)]
fn process_cpu() -> Duration {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the current process pseudo-handle is valid and all outputs are disjoint.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

#[derive(Default)]
struct Series {
    samples: Vec<Sample>,
    wall: Duration,
    #[cfg(windows)]
    cpu: Duration,
}

impl Series {
    fn collect(&mut self, round: impl FnOnce() -> Vec<Sample>) -> &[Sample] {
        let offset = self.samples.len();
        #[cfg(windows)]
        let cpu = process_cpu();
        let start = Instant::now();
        self.samples.extend(round());
        self.wall += start.elapsed();
        #[cfg(windows)]
        {
            self.cpu += process_cpu() - cpu;
        }
        &self.samples[offset..]
    }

    fn report(&self, size: u64, phase: &str) {
        println!("b1 size={size} phase={phase} rounds_wall={:?}", self.wall);
        #[cfg(windows)]
        println!("b1 size={size} phase={phase} process_cpu={:?}", self.cpu);
        for role in ["command", "reminders", "expiry", "semantic"] {
            let mut waited = Vec::new();
            let mut elapsed = Vec::new();
            let mut replayed = 0;
            let mut refreshed = 0;
            for sample in &self.samples {
                let name = match sample.job {
                    Job::Publish | Job::Admit => "command",
                    Job::Reminders => "reminders",
                    Job::Expiry => "expiry",
                    Job::Semantic(_) => "semantic",
                };
                if name == role {
                    waited.push(sample.wait);
                    elapsed.push(sample.elapsed);
                    replayed += sample.replayed;
                    refreshed += usize::from(sample.refreshed);
                }
            }
            waited.sort_unstable();
            elapsed.sort_unstable();
            let n = waited.len();
            if n == 0 {
                continue;
            }
            let p95 = (95 * n).div_ceil(100) - 1;
            println!(
                "b1 size={size} phase={phase} role={role} n={n} mutex_wait_p95={:?} elapsed_p50={:?} elapsed_p95={:?} replayed={replayed} refreshed={refreshed}",
                waited[p95],
                elapsed[(n - 1) / 2],
                elapsed[p95]
            );
        }
    }
}

fn check_pass(samples: &[Sample], initial: u64, added: usize) {
    let mut reminders = 0;
    let mut memory = 0;
    for sample in samples {
        match sample.job {
            Job::Reminders => reminders += sample.replayed,
            Job::Expiry | Job::Semantic(_) => memory += sample.replayed,
            _ => {}
        }
    }
    assert_eq!(reminders, added);
    assert_eq!(memory, added);
    // A worker can observe several commits in one refresh or revisit the same head.
    for actor in CharacterId::ALL {
        let mut last = initial;
        for sample in samples {
            if matches!(sample.job, Job::Semantic(id) if id == actor) {
                assert!(sample.head >= last);
                assert_eq!(
                    sample.refreshed,
                    sample.head != last,
                    "{actor:?} at {}",
                    sample.head
                );
                last = sample.head;
            }
        }
        assert_eq!(last, initial + added as u64);
    }
}

fn exercise(size: u64, rounds: usize) {
    let dir = std::env::temp_dir().join(format!("b1-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let mut timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
        database: dir.join("synthetic.db"),
        session: SessionId::new(),
        root: BranchId::new(),
    })
    .unwrap();
    seed(&mut timeline, size);
    let load = Load::warm(timeline, size);
    let mut baseline = Series::default();
    let mut changed = Series::default();
    let mut idle = Series::default();
    let mut writes = Series::default();
    for round in 0..rounds {
        let head = size + round as u64;
        baseline.collect(|| vec![load.measure(Job::Publish)]);
        check_pass(changed.collect(|| load.round(Job::Admit)), head, 1);
        check_pass(idle.collect(|| load.round(Job::Admit)), head + 1, 0);
    }
    baseline.report(size, "publish_alone");
    changed.report(size, "admit_one_event");
    idle.report(size, "admit_unchanged");

    // A racing publication can be seen in this round or the next, depending on lock order.
    for _ in 0..rounds {
        writes.collect(|| load.round(Job::Publish));
    }
    writes.report(size, "publish");
    let drain = load.round(Job::Admit);
    writes.samples.extend(drain);
    check_pass(&writes.samples, size + rounds as u64, rounds);
    check_pass(&load.round(Job::Admit), size + 2 * rounds as u64, 0);
    assert_eq!(
        load.timeline.lock().unwrap().anchor().through,
        size + 2 * rounds as u64
    );
    drop(load);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn b1_sqlite_joint_replay_contract() {
    exercise(32, 2);
}

#[test]
#[ignore = "manual B1 SQLite contention measurement; run alone for process CPU"]
fn b1_sqlite_joint_load() {
    for size in [1_000, 10_000, 100_000] {
        exercise(size, 20);
    }
}

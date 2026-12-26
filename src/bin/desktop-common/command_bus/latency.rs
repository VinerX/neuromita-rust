//! Compare dispatch latency with the same Telegram delay and control traffic.
use super::*;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const SAMPLES: usize = 20;
const WAIT: Duration = Duration::from_secs(10);

async fn collect(mut input: mpsc::Receiver<Command>) -> Vec<(Instant, Instant)> {
    let (updates, mut rx) = mpsc::channel(SAMPLES);
    let mut samples = Vec::new();
    for _ in 0..SAMPLES {
        assert!(matches!(
            input.recv().await,
            Some(Command::VoiceInLauncher(true))
        ));
        let started = Instant::now();
        updates
            .try_send(Update::AdminSaved)
            .unwrap_or_else(|_| panic!("fixture full"));
        assert!(matches!(rx.recv().await, Some(Update::AdminSaved)));
        samples.push((started, Instant::now()));
    }
    samples
}

fn report(label: &str, queued: &[(Instant, Duration)], samples: &[(Instant, Instant)]) {
    let mut enqueue = Vec::new();
    let mut start = Vec::new();
    let mut receipt = Vec::new();
    for ((sent, elapsed), (begin, end)) in queued.iter().zip(samples) {
        enqueue.push(*elapsed);
        start.push(*begin - *sent);
        receipt.push(*end - *sent);
    }
    for (phase, mut values) in [("enqueue", enqueue), ("start", start), ("receipt", receipt)] {
        values.sort_unstable();
        let median = (values[9] + values[10]) / 2;
        eprintln!(
            "{label} {phase} n={SAMPLES} median={median:?} p95={:?}",
            values[18]
        );
    }
}

#[tokio::test]
#[ignore = "ten-second Telegram transport delay and dispatch timing"]
async fn telegram_delay_and_input_latency() {
    let (all, mut serial) = DesktopCommands::capture();
    let (send, mut inboxes) = DesktopCommands::split();
    let stop = CancellationToken::new();
    let refresh = tokio::sync::Notify::new();
    let (entered, waiting) = oneshot::channel();
    let mut entered = Some(entered);
    let account = serve_telegram(
        &mut inboxes.telegram,
        &refresh,
        async |cmd| {
            assert!(matches!(cmd, TelegramCommand::Connect { .. }));
            entered.take().unwrap().send(()).unwrap();
            tokio::time::sleep(WAIT).await;
        },
        &stop,
        Duration::ZERO,
        &|_| panic!("unexpected failure"),
    );
    let connect = || {
        Command::Telegram(TelegramCommand::Connect {
            api_id: String::new(),
            api_hash: String::new(),
            phone: String::new(),
        })
    };
    let shared = async {
        assert!(matches!(serial.recv().await, Some(Command::Telegram(_))));
        tokio::time::sleep(WAIT).await;
        collect(serial).await
    };
    let submit = async move {
        all.try_send(connect()).unwrap();
        send.try_send(connect()).unwrap();
        waiting.await.unwrap();
        let mut queued = [Vec::new(), Vec::new()];
        for _ in 0..SAMPLES {
            for (sender, times) in [&all, &send].iter().zip(&mut queued) {
                let sent = Instant::now();
                sender.try_send(Command::VoiceInLauncher(true)).unwrap();
                times.push((sent, sent.elapsed()));
            }
        }
        queued
    };
    let (result, baseline, current, queued) =
        tokio::time::timeout(WAIT + Duration::from_secs(5), async {
            tokio::join!(account, shared, collect(inboxes.input), submit)
        })
        .await
        .unwrap();
    result.unwrap();
    report("shared", &queued[0], &baseline);
    report("separate", &queued[1], &current);
    assert!(current.last().unwrap().1 < baseline[0].0);
}

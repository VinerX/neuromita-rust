//! Slow owners have separate bounded inboxes. The input queue
//! keeps its existing FIFO and its reserved push-to-talk release permits.
use super::contracts::{Command, NativeCommand, TelegramCommand, Update};
use super::receipt_task::{ReceiptKey, UNKNOWN_OUTCOME};
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio_util::sync::CancellationToken;

pub(super) mod durable;

const CAPACITY: usize = 32;

#[derive(Clone)]
pub(crate) struct DesktopCommands {
    input: mpsc::Sender<Command>,
    preferences: mpsc::Sender<Command>,
    history: mpsc::Sender<Command>,
    models: mpsc::Sender<Command>,
    telegram: mpsc::Sender<Command>,
    #[cfg(feature = "rune-ui")]
    inspector: mpsc::Sender<Command>,
}

pub(super) struct Inboxes {
    pub input: mpsc::Receiver<Command>,
    pub preferences: mpsc::Receiver<Command>,
    pub history: mpsc::Receiver<Command>,
    pub models: mpsc::Receiver<Command>,
    pub telegram: mpsc::Receiver<Command>,
    #[cfg(feature = "rune-ui")]
    pub inspector: mpsc::Receiver<Command>,
}

impl Inboxes {
    pub(super) fn close_services(&mut self, publish: &impl Fn(Update)) {
        close_inbox(&mut self.preferences, publish);
        close_inbox(&mut self.history, publish);
        close_inbox(&mut self.models, publish);
        close_inbox(&mut self.telegram, publish);
        #[cfg(feature = "rune-ui")]
        close_inbox(&mut self.inspector, publish);
    }

    pub(super) fn close_all(&mut self, publish: &impl Fn(Update)) {
        self.close_services(publish);
        close_inbox(&mut self.input, publish);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModelOperation {
    #[cfg(feature = "rune-ui")]
    Cleanup(uuid::Uuid),
    #[cfg(feature = "rune-ui")]
    SelectRvc(uuid::Uuid),
}

impl ModelOperation {
    fn for_command(command: &NativeCommand) -> Option<Self> {
        match command {
            #[cfg(feature = "rune-ui")]
            NativeCommand::CleanupNativeRuntime(ticket) => Some(Self::Cleanup(*ticket)),
            #[cfg(feature = "rune-ui")]
            NativeCommand::SelectRvcModelAt(ticket, _) => Some(Self::SelectRvc(*ticket)),
            _ => None,
        }
    }
}

impl ReceiptKey for ModelOperation {
    fn failed(self, error: String) -> Update {
        match self {
            #[cfg(feature = "rune-ui")]
            Self::Cleanup(ticket) => Update::NativeRuntimeCleaned(ticket, Err(error)),
            #[cfg(feature = "rune-ui")]
            Self::SelectRvc(ticket) => Update::RvcSelected(ticket, Err(error)),
        }
    }
}

pub(super) fn reject_queued(command: Command) -> Option<Update> {
    use super::contracts::{DatasetOperation, NativeUpdateOperation};
    use super::receipt_task::{PresetProbeOperation, WorkerOperation};
    let stopped = || String::from("Desktop stopped");
    if let Some(key) = durable::Write::key(&command) {
        return Some(key.failed(stopped()));
    }
    Some(match command {
        Command::Native(command) => ModelOperation::for_command(&command)?.failed(stopped()),
        Command::ChangeGuide { request_id, .. } | Command::RetryGuideChange { request_id } => {
            Update::GuideRejected {
                request_id,
                error: stopped(),
            }
        }
        Command::DiagnosticView(origin, id, _) => Update::DiagnosticView(origin, id, None),
        #[cfg(feature = "rune-ui")]
        Command::CharacterInspector(id, actor, _) => {
            Update::CharacterInspector(id, actor, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::Personal(ticket, _) => ticket.failed(stopped()),
        #[cfg(feature = "rune-ui")]
        Command::Game(request) => {
            use super::contracts::game::{Completion, Observation};
            Update::Game(
                request.scope,
                Observation::Completed {
                    ticket: request.ticket,
                    result: Completion::Failed {
                        error: stopped(),
                        current: None,
                    },
                },
            )
        }
        #[cfg(feature = "rune-ui")]
        Command::PreviewAt(id, origin, ..) => {
            Update::ChangePreviewReceipt(id, origin, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::DecideChangeAt(id, origin, _) => {
            Update::ChangeDecisionReceipt(id, origin, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::SubmitChat(id, origin, _) => Update::ChatReceipt(id, origin, Err(stopped())),
        #[cfg(feature = "rune-ui")]
        Command::CaptureAt(id, origin, _) => Update::CaptureReceipt(id, origin, Err(stopped())),
        #[cfg(feature = "rune-ui")]
        Command::SelectRoster(id, origin, _) => Update::RosterReceipt(id, origin, Err(stopped())),
        #[cfg(feature = "rune-ui")]
        Command::ChatSpeechToggle(id, origin, ..) => {
            Update::ChatSpeechReceipt(id, origin, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::ReadMessageImage(origin, _, _, _, id) => {
            Update::MessageImage(origin, id, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::EditDraft(origin, id, _) => Update::DraftEdited(origin, id, Err(stopped())),
        #[cfg(feature = "rune-ui")]
        Command::ResolveSpeechReview(origin, id, _) => {
            Update::SpeechReviewResolved(origin, id, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::CancelGroup(origin, attempt) | Command::RetryGroup(origin, attempt) => {
            Update::GroupActionError(origin, attempt, stopped())
        }
        Command::CheckNativeUpdate(id) => NativeUpdateOperation::Check(id).failed(stopped()),
        Command::DownloadNativeUpdate(id) => NativeUpdateOperation::Download(id).failed(stopped()),
        #[cfg(feature = "rune-ui")]
        Command::PrepareNativeUpdate(id, _) => NativeUpdateOperation::Prepare(id).failed(stopped()),
        Command::Dataset(id, ..) => DatasetOperation::Query(id).failed(stopped()),
        Command::ExportDataset(id, ..) => DatasetOperation::Export(id).failed(stopped()),
        Command::BeatCache(id, index) => {
            super::beat_jobs::BeatJobs::rejection(id, index, stopped())
        }
        Command::CheckWorkerUpdates(Some(id)) => WorkerOperation(id).failed(stopped()),
        #[cfg(feature = "rune-ui")]
        Command::HubWorkerAt(id, _) => WorkerOperation(id).failed(stopped()),
        #[cfg(feature = "rune-ui")]
        Command::VoiceSetAt(id, _) => super::receipt_task::VoiceSetOperation(id).failed(stopped()),
        #[cfg(feature = "rune-ui")]
        Command::SpeechSelectAt(id, selector) => {
            Update::SpeechSelectionAt(id, selector, Err(stopped()))
        }
        #[cfg(feature = "rune-ui")]
        Command::RemoteVoiceRequest(id, ..) => Update::RemoteVoiceReceipt(id, Err(stopped())),
        #[cfg(feature = "rune-ui")]
        Command::SaveCharacterProfileAt(id, actor, ..) => {
            Update::CharacterProfileReceipt(id, actor, Err(stopped()))
        }
        Command::CheckPreset(id, ..) => PresetProbeOperation(id).failed(stopped()),
        Command::ReadCharacterHistory(id, actor, ..) => {
            Update::CharacterHistory(id, actor, Err(stopped()))
        }
        Command::CharacterMemory(id, actor, _) => {
            Update::CharacterMemory(id, actor, Err(stopped()))
        }
        Command::MemoryRecall(id, ..) => Update::MemoryRecallResult(id, Err(stopped())),
        #[cfg(test)]
        Command::MemoryEdit(id, ..) => Update::MemoryEditError(id, stopped()),
        other => return super::background_jobs::BackgroundJobs::reject_queued(other),
    })
}

#[test]
fn queued_jobs_are_rejected_with_original_ticket_and_kind() {
    use super::contracts::{Update, dataset};
    let id = uuid::Uuid::new_v4();
    assert!(matches!(
        reject_queued(Command::Dataset(id, dataset::Action::Refresh, Default::default())),
        Some(Update::Dataset(ticket, Err(_))) if ticket == id
    ));
    assert!(matches!(
        reject_queued(Command::BeatCache(id, true)),
        Some(Update::BeatFinished(ticket, Some(Err(_)), Err(_))) if ticket == id
    ));
    assert!(matches!(
        reject_queued(Command::DownloadNativeUpdate(id)),
        Some(Update::NativeUpdateDownloaded(ticket, Err(_))) if ticket == id
    ));
    assert!(reject_queued(Command::CancelBeatIndex(id)).is_none());
    #[cfg(feature = "rune-ui")]
    assert!(matches!(
        reject_queued(Command::VoiceSetAt(id, super::contracts::VoiceSetAction::Refresh)),
        Some(Update::VoiceSetAt(ticket, Err(_))) if ticket == id
    ));
}

impl DesktopCommands {
    pub(super) fn split() -> (Self, Inboxes) {
        let (input, main) = mpsc::channel(CAPACITY);
        let (preferences, writes) = mpsc::channel(CAPACITY);
        let (history, actions) = mpsc::channel(CAPACITY);
        let (models, native) = mpsc::channel(CAPACITY);
        let (telegram, account) = mpsc::channel(CAPACITY);
        #[cfg(feature = "rune-ui")]
        let (inspector, inspector_commands) = mpsc::channel(CAPACITY);
        (
            Self {
                input,
                preferences,
                history,
                models,
                telegram,
                #[cfg(feature = "rune-ui")]
                inspector,
            },
            Inboxes {
                input: main,
                preferences: writes,
                history: actions,
                models: native,
                telegram: account,
                #[cfg(feature = "rune-ui")]
                inspector: inspector_commands,
            },
        )
    }

    #[cfg(test)]
    pub(super) fn capture() -> (Self, mpsc::Receiver<Command>) {
        let (input, receiver) = mpsc::channel(CAPACITY);
        (
            Self {
                models: input.clone(),
                preferences: input.clone(),
                history: input.clone(),
                telegram: input.clone(),
                #[cfg(feature = "rune-ui")]
                inspector: input.clone(),
                input,
            },
            receiver,
        )
    }

    pub(crate) fn speech_input(&self) -> &mpsc::Sender<Command> {
        &self.input
    }

    fn destination(&self, command: &Command) -> &mpsc::Sender<Command> {
        if let Some(key) = durable::Write::key(command) {
            return match key {
                durable::Write::History(..) => &self.history,
                _ => &self.preferences,
            };
        }
        match command {
            Command::Native(_) => &self.models,
            Command::Telegram(_) => &self.telegram,
            #[cfg(feature = "rune-ui")]
            Command::CharacterInspector(..) => &self.inspector,
            _ => &self.input,
        }
    }

    pub(crate) fn try_send(&self, command: Command) -> Result<(), TrySendError<()>> {
        self.destination(&command)
            .try_send(command)
            .map_err(|error| match error {
                TrySendError::Full(_) => TrySendError::Full(()),
                TrySendError::Closed(_) => TrySendError::Closed(()),
            })
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.input.is_closed()
    }

    #[cfg(test)]
    pub(crate) fn blocking_send(&self, command: Command) -> Result<(), mpsc::error::SendError<()>> {
        self.destination(&command)
            .blocking_send(command)
            .map_err(|_| mpsc::error::SendError(()))
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.input.capacity()
    }
}

pub(super) fn close_inbox(receive: &mut mpsc::Receiver<Command>, publish: &impl Fn(Update)) {
    receive.close();
    while let Ok(command) = receive.try_recv() {
        if let Some(update) = reject_queued(command) {
            publish(update);
        }
    }
}

pub(super) async fn serve_telegram(
    receive: &mut mpsc::Receiver<Command>,
    refresh: &tokio::sync::Notify,
    mut execute: impl AsyncFnMut(TelegramCommand),
    stop: &CancellationToken,
    grace: std::time::Duration,
    publish: &impl Fn(Update),
) -> Result<(), String> {
    loop {
        let command = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            _ = refresh.notified() => TelegramCommand::RefreshVoice,
            next = receive.recv() => match next {
                Some(Command::Telegram(command)) => command,
                Some(_) => return Err("Unexpected command in Telegram inbox".into()),
                None => break,
            }
        };
        let active = execute(command);
        tokio::pin!(active);
        tokio::select! {
            () = &mut active => {}
            _ = stop.cancelled() => {
                close_inbox(receive, publish);
                if tokio::time::timeout(grace, active).await.is_err() {
                    publish(Update::AdminError(UNKNOWN_OUTCOME.into()));
                }
                return Ok(());
            }
        }
    }
    close_inbox(receive, publish);
    Ok(())
}

pub(super) async fn serve_models(
    receive: &mut mpsc::Receiver<Command>,
    mut execute: impl AsyncFnMut(NativeCommand),
    mut reconcile: impl AsyncFnMut(),
    period: std::time::Duration,
    stop: &CancellationToken,
    grace: std::time::Duration,
    publish: &impl Fn(Update),
) -> Result<(), String> {
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let next = tokio::select! {
            _ = stop.cancelled() => break,
            command = receive.recv() => command,
            _ = tick.tick() => {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    () = reconcile() => continue,
                }
            }
        };
        let Some(command) = next else { break };
        let Command::Native(command) = command else {
            return Err("Unexpected command in model inbox".into());
        };
        let receipt = ModelOperation::for_command(&command);
        if stop.is_cancelled() {
            if let Some(key) = receipt {
                publish(key.failed("Desktop stopped".into()));
            }
            break;
        }
        let active = execute(command);
        tokio::pin!(active);
        tokio::select! {
            () = &mut active => {}
            _ = stop.cancelled() => {
                close_inbox(receive, publish);
                if tokio::time::timeout(grace, active).await.is_err()
                    && let Some(key) = receipt
                {
                    publish(key.failed(UNKNOWN_OUTCOME.into()));
                }
                return Ok(());
            }
        }
    }
    close_inbox(receive, publish);
    Ok(())
}
#[cfg(test)]
mod latency;

#[cfg(test)]
mod tests {
    use super::super::contracts::SpeechHold;
    use super::*;
    use std::time::{Duration, Instant};
    use tokio::sync::oneshot;
    use uuid::Uuid;

    fn model_command(id: usize) -> Command {
        Command::Native(NativeCommand::CleanupNativeRuntime(Uuid::from_u128(
            id as u128,
        )))
    }

    #[tokio::test]
    async fn busy_telegram_does_not_block_control_or_reorder_account_requests() {
        let (send, mut inboxes) = DesktopCommands::split();
        let refresh = tokio::sync::Notify::new();
        let stop = CancellationToken::new();
        let (started, waiting) = oneshot::channel();
        let (release, mut blocked) = oneshot::channel();
        let mut started = Some(started);
        let mut order = Vec::new();
        let run = serve_telegram(
            &mut inboxes.telegram,
            &refresh,
            async |cmd| match cmd {
                TelegramCommand::Disconnect => {
                    if let Some(started) = started.take() {
                        started.send(()).unwrap();
                        (&mut blocked).await.unwrap();
                    }
                }
                TelegramCommand::RefreshVoice => order.push(0),
                TelegramCommand::Code(code) => order.push(code.parse::<usize>().unwrap()),
                _ => panic!("unexpected account command"),
            },
            &stop,
            Duration::from_secs(1),
            &|_| panic!("unexpected update"),
        );
        let input = async {
            send.try_send(Command::Telegram(TelegramCommand::Disconnect))
                .unwrap();
            waiting.await.unwrap();
            for id in 1..=CAPACITY {
                send.try_send(Command::Telegram(TelegramCommand::Code(id.to_string())))
                    .unwrap();
            }
            assert!(matches!(
                send.try_send(Command::Telegram(TelegramCommand::Disconnect)),
                Err(TrySendError::Full(()))
            ));
            refresh.notify_one();
            refresh.notify_one();
            let hold = Uuid::new_v4();
            let permit = send.speech_input().clone().try_reserve_owned().unwrap();
            send.try_send(Command::VoiceInLauncher(true)).unwrap();
            send.try_send(Command::CancelPresetCheck(7)).unwrap();
            permit.send(Command::SpeechPushToTalk(SpeechHold::End { hold }));
            assert!(matches!(
                inboxes.input.recv().await,
                Some(Command::VoiceInLauncher(true))
            ));
            assert!(matches!(
                inboxes.input.recv().await,
                Some(Command::CancelPresetCheck(7))
            ));
            assert!(
                matches!(inboxes.input.recv().await, Some(Command::SpeechPushToTalk(SpeechHold::End { hold: id })) if id == hold)
            );
            release.send(()).unwrap();
            drop(send);
        };
        let (result, ()) =
            tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(run, input) })
                .await
                .unwrap();
        result.unwrap();
        assert_eq!(order, (0..=CAPACITY).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn closing_telegram_drops_queued_secrets_and_reports_unfinished_work_once() {
        let (send, mut inboxes) = DesktopCommands::split();
        let stop = CancellationToken::new();
        send.try_send(Command::Telegram(TelegramCommand::Disconnect))
            .unwrap();
        send.try_send(Command::Telegram(TelegramCommand::Password(
            "fixture".into(),
        )))
        .unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        serve_telegram(
            &mut inboxes.telegram,
            &tokio::sync::Notify::new(),
            async |cmd| {
                assert!(matches!(cmd, TelegramCommand::Disconnect));
                stop.cancel();
                std::future::pending::<()>().await;
            },
            &stop,
            Duration::ZERO,
            &|update| tx.send(update).unwrap(),
        )
        .await
        .unwrap();
        assert!(
            matches!(rx.try_recv(), Ok(Update::AdminError(reason)) if reason == UNKNOWN_OUTCOME)
        );
        assert!(rx.try_recv().is_err());
        assert!(inboxes.telegram.recv().await.is_none());
        assert!(matches!(
            send.try_send(Command::Telegram(TelegramCommand::Disconnect)),
            Err(TrySendError::Closed(()))
        ));
    }

    #[tokio::test]
    async fn blocked_model_lane_preserves_input_release_and_order() {
        let (send, mut inboxes) = DesktopCommands::split();
        let (entered, waiting) = oneshot::channel();
        let (release, mut blocked) = oneshot::channel();
        let mut entered = Some(entered);
        let mut order = Vec::new();
        let stop = CancellationToken::new();
        let run = serve_models(
            &mut inboxes.models,
            async |command| {
                let NativeCommand::CleanupNativeRuntime(ticket) = command else {
                    panic!()
                };
                order.push(ticket.as_u128());
                if let Some(entered) = entered.take() {
                    entered.send(()).unwrap();
                    (&mut blocked).await.unwrap();
                }
            },
            async || {},
            Duration::from_secs(5),
            &stop,
            Duration::from_secs(1),
            &|_| panic!("unexpected rejection"),
        );
        let input = async move {
            send.try_send(model_command(0)).unwrap();
            waiting.await.unwrap();
            let permit = send.speech_input().clone().try_reserve_owned().unwrap();
            for id in 1..=CAPACITY {
                send.try_send(model_command(id)).unwrap();
            }
            assert!(matches!(
                send.try_send(model_command(CAPACITY + 1)),
                Err(TrySendError::Full(()))
            ));
            let hold = Uuid::new_v4();
            let before = Instant::now();
            send.try_send(Command::Refresh).unwrap();
            permit.send(Command::SpeechPushToTalk(SpeechHold::End { hold }));
            assert!(matches!(inboxes.input.recv().await, Some(Command::Refresh)));
            assert!(
                matches!(inboxes.input.recv().await, Some(Command::SpeechPushToTalk(SpeechHold::End{hold:id})) if hold==id)
            );
            eprintln!(
                "input and release with blocked model queue: {:?}",
                before.elapsed()
            );
            release.send(()).unwrap();
        };
        let (result, ()) =
            tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(run, input) })
                .await
                .unwrap();
        result.unwrap();
        assert_eq!(order, (0..=CAPACITY as u128).collect::<Vec<_>>());
    }
    #[tokio::test]
    async fn shutdown_distinguishes_stalled_model_work_from_queued_work() {
        let (send, mut inboxes) = DesktopCommands::split();
        let stop = CancellationToken::new();
        let updates = std::cell::RefCell::new(Vec::new());
        send.try_send(model_command(1)).unwrap();
        send.try_send(model_command(2)).unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            serve_models(
                &mut inboxes.models,
                async |_| {
                    stop.cancel();
                    std::future::pending().await
                },
                async || {},
                Duration::from_secs(5),
                &stop,
                Duration::from_millis(10),
                &|update| updates.borrow_mut().push(update),
            ),
        )
        .await
        .unwrap();
        result.unwrap();
        assert!(matches!(updates.into_inner().as_slice(), [
            Update::NativeRuntimeCleaned(queued, Err(rejected)),
            Update::NativeRuntimeCleaned(active, Err(unknown)),
        ] if queued.as_u128() == 2 && rejected == "Desktop stopped"
             && active.as_u128() == 1 && unknown == UNKNOWN_OUTCOME));
        assert!(matches!(
            send.try_send(model_command(3)),
            Err(TrySendError::Closed(()))
        ));
    }

    #[tokio::test]
    async fn model_control_is_admitted_when_input_is_full() {
        let (send, mut inboxes) = DesktopCommands::split();
        for _ in 0..CAPACITY {
            send.try_send(Command::Refresh).unwrap();
        }
        assert!(matches!(
            send.try_send(Command::Refresh),
            Err(TrySendError::Full(_))
        ));
        send.try_send(model_command(7)).unwrap();
        assert!(
            matches!(inboxes.models.recv().await,Some(Command::Native(NativeCommand::CleanupNativeRuntime(ticket))) if ticket.as_u128()==7)
        );
    }
}

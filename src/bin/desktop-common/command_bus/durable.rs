//! Ordered admission per resource. Slow settings saves and history exports must
//! not own the input loop, including while shutdown drains their receipts.
use super::{Command, ReceiptKey, UNKNOWN_OUTCOME, Update, close_inbox};
use neuromita::character::CharacterId;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Write {
    #[cfg(feature = "rune-ui")]
    Settings(uuid::Uuid),
    Preset(u64),
    Language,
    LocalControl,
    History(u64, CharacterId),
}

impl Write {
    pub(super) fn key(command: &Command) -> Option<Self> {
        match command {
            #[cfg(feature = "rune-ui")]
            Command::SettingsEdit(ticket, _) => Some(Self::Settings(*ticket)),
            Command::PresetEditor(ticket, _) => Some(Self::Preset(*ticket)),
            Command::SetInterfaceLanguage(_) => Some(Self::Language),
            Command::SetLocalControlEnabled(_) => Some(Self::LocalControl),
            Command::CharacterHistoryAction(ticket, actor, _) => {
                Some(Self::History(*ticket, *actor))
            }
            _ => None,
        }
    }
}

impl ReceiptKey for Write {
    fn failed(self, error: String) -> Update {
        match self {
            #[cfg(feature = "rune-ui")]
            Self::Settings(ticket) => Update::SettingsReceipt(ticket, Err(error)),
            Self::Preset(ticket) => Update::PresetEditor(ticket, Err(error)),
            Self::Language => Update::InterfaceLanguageError(error),
            Self::LocalControl => Update::AdminError(error),
            Self::History(ticket, actor) => {
                Update::CharacterHistoryAction(ticket, actor, Err(error))
            }
        }
    }
}

pub(crate) async fn serve(
    receive: &mut mpsc::Receiver<Command>,
    mut execute: impl AsyncFnMut(Command) -> Option<Update>,
    stop: &CancellationToken,
    grace: std::time::Duration,
    publish: &impl Fn(Update),
) {
    loop {
        let command = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            command = receive.recv() => match command { Some(command) => command, None => break },
        };
        let Some(key) = Write::key(&command) else {
            publish(Update::AdminError(
                "Unexpected command in persistence queue".into(),
            ));
            continue;
        };
        let work = execute(command);
        tokio::pin!(work);
        let receipt = tokio::select! {
            result = &mut work => result,
            _ = stop.cancelled() => {
                receive.close();
                tokio::time::timeout(grace, work).await
                    .unwrap_or_else(|_| Some(key.failed(UNKNOWN_OUTCOME.into())))
            }
        };
        if let Some(update) = receipt {
            publish(update);
        }
    }
    close_inbox(receive, publish);
}

#[cfg(test)]
mod tests {
    use super::super::super::contracts::{PresetEditorAction, SpeechHold};
    use super::super::{CAPACITY, DesktopCommands};
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn stalled_preset_write_does_not_hold_input_and_shutdown_retires_fifo() {
        let (sender, mut inboxes) = DesktopCommands::split();
        let stop = CancellationToken::new();
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let mut start = Some(entered);
        let (publish, mut updates) = mpsc::unbounded_channel();
        let create = |id| Command::PresetEditor(id, PresetEditorAction::Create);
        sender.try_send(create(0)).unwrap();
        let send_update = |u| publish.send(u).unwrap();
        let worker = serve(
            &mut inboxes.preferences,
            async |_| {
                start.take().unwrap().send(()).unwrap();
                std::future::pending().await
            },
            &stop,
            Duration::from_millis(10),
            &send_update,
        );
        let other = async {
            waiting.await.unwrap();
            for id in 1..=CAPACITY {
                sender.try_send(create(id as u64)).unwrap();
            }
            assert!(matches!(
                sender.try_send(create(101)),
                Err(mpsc::error::TrySendError::Full(_))
            ));
            sender.try_send(Command::CancelPresetCheck(91)).unwrap();
            let hold = uuid::Uuid::new_v4();
            sender
                .try_send(Command::SpeechPushToTalk(SpeechHold::End { hold }))
                .unwrap();
            assert!(matches!(
                inboxes.input.recv().await,
                Some(Command::CancelPresetCheck(91))
            ));
            assert!(matches!(inboxes.input.recv().await,
                Some(Command::SpeechPushToTalk(SpeechHold::End { hold: h })) if h == hold));
            stop.cancel();
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(worker, other);
        })
        .await
        .unwrap();
        for index in 0..=CAPACITY {
            let Update::PresetEditor(ticket, Err(error)) = updates.try_recv().unwrap() else {
                panic!("wrong receipt")
            };
            assert_eq!(ticket, index as u64);
            assert_eq!(
                error,
                if index == 0 {
                    UNKNOWN_OUTCOME
                } else {
                    "Desktop stopped"
                }
            );
        }
        assert!(updates.try_recv().is_err());
    }
}

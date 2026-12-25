//! Models and the Rune inspector have separate bounded inboxes. The input queue
//! keeps its existing FIFO and its reserved push-to-talk release permits.
use super::contracts::{Command, NativeCommand};
use tokio::sync::mpsc::{self, error::TrySendError};

const CAPACITY: usize = 32;

#[derive(Clone)]
pub(crate) struct DesktopCommands {
    input: mpsc::Sender<Command>,
    models: mpsc::Sender<Command>,
    #[cfg(feature = "rune-ui")]
    inspector: mpsc::Sender<Command>,
}

pub(super) struct Inboxes {
    pub input: mpsc::Receiver<Command>,
    pub models: mpsc::Receiver<Command>,
    #[cfg(feature = "rune-ui")]
    pub inspector: mpsc::Receiver<Command>,
}

impl DesktopCommands {
    pub(super) fn split() -> (Self, Inboxes) {
        let (input, main) = mpsc::channel(CAPACITY);
        let (models, native) = mpsc::channel(CAPACITY);
        #[cfg(feature = "rune-ui")]
        let (inspector, inspector_commands) = mpsc::channel(CAPACITY);
        (
            Self {
                input,
                models,
                #[cfg(feature = "rune-ui")]
                inspector,
            },
            Inboxes {
                input: main,
                models: native,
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
        match command {
            Command::Native(_) => &self.models,
            #[cfg(feature = "rune-ui")]
            Command::CharacterInspector(..) => &self.inspector,
            _ => &self.input,
        }
    }

    pub(crate) fn try_send(&self, command: Command) -> Result<(), TrySendError<Command>> {
        self.destination(&command).try_send(command)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.input.is_closed()
    }

    #[cfg(test)]
    pub(crate) fn blocking_send(
        &self,
        command: Command,
    ) -> Result<(), mpsc::error::SendError<Command>> {
        self.destination(&command).blocking_send(command)
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.input.capacity()
    }
}

pub(super) async fn serve_models(
    receive: &mut mpsc::Receiver<Command>,
    mut execute: impl AsyncFnMut(NativeCommand),
    mut reconcile: impl AsyncFnMut(),
    period: std::time::Duration,
) -> Result<(), String> {
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            command=receive.recv()=>match command {
                Some(Command::Native(command))=>execute(command).await,
                Some(_)=>return Err("Unexpected command in model inbox".into()),
                None=>return Ok(()),
            },
            _=tick.tick()=>reconcile().await,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::super::contracts::SpeechHold;
    use super::*;
    use std::time::{Duration, Instant};
    use tokio::sync::oneshot;
    use uuid::Uuid;

    fn start(id: usize) -> Command {
        Command::Native(NativeCommand::ActivateNativeModel {
            model_id: id.to_string(),
            service: "tts".into(),
            revision: "fixture".into(),
        })
    }

    #[tokio::test]
    async fn blocked_model_lane_preserves_input_release_and_order() {
        let (send, mut inboxes) = DesktopCommands::split();
        let (entered, waiting) = oneshot::channel();
        let (release, mut blocked) = oneshot::channel();
        let mut entered = Some(entered);
        let mut order = Vec::new();
        let run = serve_models(
            &mut inboxes.models,
            async |command| {
                let NativeCommand::ActivateNativeModel { model_id, .. } = command else {
                    panic!()
                };
                order.push(model_id);
                if let Some(entered) = entered.take() {
                    entered.send(()).unwrap();
                    (&mut blocked).await.unwrap();
                }
            },
            async || {},
            Duration::from_secs(5),
        );
        let input = async move {
            send.try_send(start(0)).unwrap();
            waiting.await.unwrap();
            let permit = send.speech_input().clone().try_reserve_owned().unwrap();
            for id in 1..=CAPACITY {
                send.try_send(start(id)).unwrap();
            }
            assert!(matches!(
                send.try_send(start(CAPACITY + 1)),
                Err(TrySendError::Full(Command::Native(_)))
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
        assert_eq!(
            order,
            (0..=CAPACITY).map(|id| id.to_string()).collect::<Vec<_>>()
        );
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
        send.try_send(start(7)).unwrap();
        assert!(
            matches!(inboxes.models.recv().await,Some(Command::Native(NativeCommand::ActivateNativeModel{model_id,..})) if model_id=="7")
        );
    }
}

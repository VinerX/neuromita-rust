//! Application-owned transcript routing, shared by the GUI and local MCP administration.
//! Recognition creates one ticket-admitted event, not a second chat submission path.

use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::{broadcast, mpsc, watch};

use super::{
    session::{SpeechConversation, SpeechFuture, SpeechSessionError},
    ticket::SpeechTicket,
};
use crate::{ai_contract::speech::Transcript, character::CharacterId, voice::AudioArtifact};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedTranscript {
    pub revision: u64,
    pub character: CharacterId,
    pub selection_revision: u64,
    pub transcript: Transcript,
    pub streamed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedPartial {
    pub ticket: uuid::Uuid,
    pub character: CharacterId,
    pub selection_revision: u64,
    pub text: String,
}

const FINAL_CAPACITY: usize = 64;

pub struct SpeechTranscriptHub {
    revision: Mutex<u64>,
    final_consumer: OnceLock<mpsc::Sender<RoutedTranscript>>,
    stream: broadcast::Sender<RoutedTranscript>,
    latest: watch::Sender<Option<RoutedTranscript>>,
    partial: watch::Sender<Option<RoutedPartial>>,
}

impl Default for SpeechTranscriptHub {
    fn default() -> Self {
        let (stream, _) = broadcast::channel(FINAL_CAPACITY);
        let (latest, _) = watch::channel(None);
        Self {
            revision: Mutex::new(0),
            final_consumer: OnceLock::new(),
            stream,
            latest,
            partial: watch::channel(None).0,
        }
    }
}

impl SpeechTranscriptHub {
    /// Only the application draft owner consumes this bounded, reliable queue.
    /// Public observation remains broadcast/latest and cannot block the draft owner.
    pub(crate) fn bind_final_consumer(&self) -> mpsc::Receiver<RoutedTranscript> {
        let (sender, receiver) = mpsc::channel(FINAL_CAPACITY);
        assert!(
            self.final_consumer.set(sender).is_ok(),
            "one speech draft consumer"
        );
        receiver
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RoutedTranscript> {
        self.stream.subscribe()
    }

    pub fn observe(&self) -> watch::Receiver<Option<RoutedTranscript>> {
        self.latest.subscribe()
    }

    pub fn observe_partial(&self) -> watch::Receiver<Option<RoutedPartial>> {
        self.partial.subscribe()
    }

    pub fn latest(&self) -> Option<RoutedTranscript> {
        self.latest.borrow().clone()
    }

    pub fn destination(
        self: &Arc<Self>,
        character: CharacterId,
        selection_revision: u64,
    ) -> Arc<dyn SpeechConversation> {
        Arc::new(RoutedDestination {
            hub: Arc::clone(self),
            character,
            selection_revision,
        })
    }

    fn publish(
        &self,
        character: CharacterId,
        selection_revision: u64,
        transcript: Transcript,
        streamed: bool,
        delivery: Option<mpsc::Permit<'_, RoutedTranscript>>,
    ) {
        let mut revision = self
            .revision
            .lock()
            .expect("speech transcript revision poisoned");
        *revision = revision
            .checked_add(1)
            .expect("speech transcript revision exhausted");
        let event = RoutedTranscript {
            revision: *revision,
            character,
            selection_revision,
            transcript,
            streamed,
        };
        if let Some(delivery) = delivery {
            delivery.send(event.clone());
        }
        self.latest.send_replace(Some(event.clone()));
        let _ = self.stream.send(event);
    }
}

struct RoutedDestination {
    hub: Arc<SpeechTranscriptHub>,
    character: CharacterId,
    selection_revision: u64,
}

impl SpeechConversation for RoutedDestination {
    fn partial(&self, ticket: &SpeechTicket, text: Option<&str>) {
        if let Some(text) = text {
            if text.len() > 65_536 {
                return;
            }
            let _ = ticket.with_current(|| {
                self.hub.partial.send_replace(Some(RoutedPartial {
                    ticket: ticket.id(),
                    character: self.character,
                    selection_revision: self.selection_revision,
                    text: text.into(),
                }));
            });
        } else {
            self.hub.partial.send_if_modified(|current| {
                if current.as_ref().is_some_and(|p| p.ticket == ticket.id()) {
                    *current = None;
                    true
                } else {
                    false
                }
            });
        }
    }

    fn reply<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        self.route(ticket, transcript, false)
    }

    fn reply_streamed<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        self.route(ticket, transcript, true)
    }
}

impl RoutedDestination {
    fn route<'a>(
        &'a self,
        ticket: &'a SpeechTicket,
        transcript: &'a Transcript,
        streamed: bool,
    ) -> SpeechFuture<'a, Option<AudioArtifact>> {
        Box::pin(async move {
            if ticket.with_current(|| ()).is_none() {
                return Ok(None);
            }
            let stop = ticket.cancellation();
            let delivery = if let Some(sender) = self.hub.final_consumer.get() {
                let permit = tokio::select! {
                    biased;
                    _ = stop.cancelled() => return Ok(None),
                    permit = sender.reserve() => permit.map_err(|_| SpeechSessionError::DispatchClosed)?,
                };
                Some(permit)
            } else {
                None
            };
            // A wait for queue capacity never holds the ticket's generation lock.
            // Revalidate after the wait before publishing to either observer.
            ticket.admit(|| {
                self.hub.publish(
                    self.character,
                    self.selection_revision,
                    transcript.clone(),
                    streamed,
                    delivery,
                )
            });
            Ok(None)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ticket::SpeechStream;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn transcript_routes_once_to_shared_gui_and_observer_and_rejects_stale_ticket() {
        let hub = Arc::new(SpeechTranscriptHub::default());
        let mut gui = hub.subscribe();
        let mut observer = hub.observe();
        let stream = SpeechStream::new(CancellationToken::new());
        let destination = hub.destination(CharacterId::Kind, 7);
        let ticket = stream.ticket();
        let words = Transcript {
            text: "recognized text".into(),
            language: Some("ru".into()),
        };
        destination.reply(&ticket, &words).await.unwrap();
        let received = gui.try_recv().unwrap();
        assert_eq!(received.character, CharacterId::Kind);
        assert_eq!(received.selection_revision, 7);
        assert_eq!(received.revision, 1);
        assert!(!received.streamed);
        assert_eq!(received.transcript, words);
        assert_eq!(observer.borrow_and_update().as_ref().unwrap().revision, 1);
        destination.reply(&ticket, &words).await.unwrap();
        assert!(gui.try_recv().is_err());
        stream.invalidate();
        destination.reply(&ticket, &words).await.unwrap();
        assert!(gui.try_recv().is_err());
        destination.reply(&stream.ticket(), &words).await.unwrap();
        assert_eq!(gui.try_recv().unwrap().revision, 2);
        assert_eq!(hub.latest().unwrap().revision, 2);
    }

    #[tokio::test]
    async fn final_consumer_backpressure_preserves_order_and_honors_cancellation() {
        let hub = Arc::new(SpeechTranscriptHub::default());
        let mut final_consumer = hub.bind_final_consumer();
        let mut observer = hub.subscribe();
        let stream = SpeechStream::new(CancellationToken::new());
        let destination = hub.destination(CharacterId::Kind, 7);
        let words = Transcript {
            text: "fixture".into(),
            language: None,
        };
        for _ in 0..FINAL_CAPACITY {
            destination.reply(&stream.ticket(), &words).await.unwrap();
        }
        let current = stream.ticket();
        let accepted = destination.reply(&current, &words);
        tokio::pin!(accepted);
        let wait = std::time::Duration::from_millis(5);
        assert!(tokio::time::timeout(wait, &mut accepted).await.is_err());
        assert_eq!(hub.latest().unwrap().revision, FINAL_CAPACITY as u64);
        assert_eq!(final_consumer.recv().await.unwrap().revision, 1);
        accepted.await.unwrap();
        assert_eq!(hub.latest().unwrap().revision, FINAL_CAPACITY as u64 + 1);

        let stale = stream.ticket();
        let cancelled = destination.reply(&stale, &words);
        tokio::pin!(cancelled);
        assert!(tokio::time::timeout(wait, &mut cancelled).await.is_err());
        stream.invalidate();
        cancelled.await.unwrap();
        assert_eq!(hub.latest().unwrap().revision, FINAL_CAPACITY as u64 + 1);
        for expected in 2..=(FINAL_CAPACITY as u64 + 1) {
            assert_eq!(final_consumer.recv().await.unwrap().revision, expected);
        }
        assert!(final_consumer.try_recv().is_err());
        assert!(matches!(
            observer.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(1))
        ));
    }

    #[tokio::test]
    async fn queued_transcript_rechecks_input_but_keeps_delivery_edits() {
        use crate::audio::controller::{CaptureInput, fixture_settings};
        let initial = fixture_settings();
        let (settings, updates) = watch::channel(initial.clone());
        let input = Arc::new(CaptureInput::new(&initial.values.speech));
        let stream = SpeechStream::with_input(CancellationToken::new(), Some(input.guard(updates)));
        let hub = Arc::new(SpeechTranscriptHub::default());
        let mut consumer = hub.bind_final_consumer();
        let destination = hub.destination(CharacterId::Kind, 7);
        let words = Transcript {
            text: "queued".into(),
            language: None,
        };
        for _ in 0..FINAL_CAPACITY {
            destination.reply(&stream.ticket(), &words).await.unwrap();
        }
        let ticket = stream.ticket();
        let pending = destination.reply_streamed(&ticket, &words);
        tokio::pin!(pending);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), &mut pending)
                .await
                .is_err()
        );
        settings.send_modify(|current| {
            let p = &mut Arc::make_mut(current).values.speech.asr;
            p.instant_send = !p.instant_send;
        });
        assert!(ticket.is_current());
        settings.send_modify(|current| Arc::make_mut(current).values.speech.asr_model = None);
        destination.partial(&ticket, Some("obsolete"));
        assert!(hub.observe_partial().borrow().is_none());
        consumer.recv().await.unwrap();
        pending.await.unwrap();
        assert_eq!(hub.latest().unwrap().revision, FINAL_CAPACITY as u64);
        settings.send_replace(initial);
        assert!(!ticket.is_current());
        assert!(stream.ticket().is_current());
    }

    #[tokio::test]
    async fn cancelled_session_does_not_emit_transcript() {
        let hub = Arc::new(SpeechTranscriptHub::default());
        let stop = CancellationToken::new();
        let stream = SpeechStream::new(stop.clone());
        let ticket = stream.ticket();
        stop.cancel();
        hub.destination(CharacterId::Crazy, 0)
            .reply(
                &ticket,
                &Transcript {
                    text: "private".into(),
                    language: None,
                },
            )
            .await
            .unwrap();
        assert!(hub.latest().is_none());
    }
}

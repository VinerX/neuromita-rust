use super::contracts::SpeechSelector;
use super::receipt_task::TicketTasks;
use neuromita::presentation::{NativeHubApi, SettingsPresenter};
use std::sync::Arc;

pub(super) struct SpeechTasks {
    tasks: TicketTasks<(uuid::Uuid, SpeechSelector), ()>,
}

impl SpeechTasks {
    pub(super) fn new() -> Self {
        Self {
            tasks: TicketTasks::default(),
        }
    }

    pub(super) fn start(
        &mut self,
        ticket: uuid::Uuid,
        selector: SpeechSelector,
        settings: Arc<SettingsPresenter>,
        native: NativeHubApi,
    ) -> Option<(uuid::Uuid, SpeechSelector, Result<(), String>)> {
        let requested = selector.clone();
        self.start_work(ticket, selector, async move {
            match requested {
                SpeechSelector::Model(service, model) => {
                    settings
                        .select_speech_model(Some(&native), service, Some(model))
                        .await
                }
                SpeechSelector::VoiceSet(selection) => {
                    settings.select_voice_set(&native, Some(selection)).await
                }
            }
        })
    }

    fn start_work(
        &mut self,
        ticket: uuid::Uuid,
        selector: SpeechSelector,
        work: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
    ) -> Option<(uuid::Uuid, SpeechSelector, Result<(), String>)> {
        if self.tasks.keys().any(|(active, _)| *active == ticket) {
            return None;
        }
        if self
            .tasks
            .keys()
            .any(|(_, pending)| selector.same_picker(pending))
        {
            return Some((
                ticket,
                selector,
                Err("A selection is already in progress for this picker".into()),
            ));
        }
        self.tasks.start((ticket, selector), work);
        None
    }

    pub(super) fn busy(&self) -> bool {
        self.tasks.busy()
    }

    pub(super) async fn shutdown(
        &mut self,
        grace: std::time::Duration,
        publish: &impl Fn(uuid::Uuid, SpeechSelector, Result<(), String>),
    ) {
        self.tasks
            .drain(grace, |(ticket, selector), result| {
                publish(ticket, selector, result)
            })
            .await;
    }

    pub(super) async fn complete(
        &mut self,
    ) -> Option<(uuid::Uuid, SpeechSelector, Result<(), String>)> {
        let ((ticket, selector), result) = self.tasks.complete().await?;
        Some((ticket, selector, result))
    }
}

#[cfg(test)]
mod speech_task_tests {
    use super::*;
    use neuromita::{ai_runtime::AiService, settings::SpeechModelReference};

    #[tokio::test]
    async fn shutdown_retires_stalled_selection_once_and_keeps_completed_result() {
        let mut tasks = SpeechTasks::new();
        let asr = SpeechSelector::Model(AiService::Asr, SpeechModelReference::rust("asr", "pkg"));
        let tts = SpeechSelector::Model(AiService::Tts, SpeechModelReference::rust("tts", "pkg"));
        let pending = uuid::Uuid::new_v4();
        let done = uuid::Uuid::new_v4();
        tasks.start_work(pending, asr.clone(), std::future::pending());
        tasks.start_work(done, tts.clone(), async { Ok(()) });
        tokio::task::yield_now().await;
        let seen = std::cell::RefCell::new(Vec::new());
        let publish = |ticket, picker, result| seen.borrow_mut().push((ticket, picker, result));
        for _ in 0..2 {
            tasks
                .shutdown(std::time::Duration::from_millis(50), &publish)
                .await;
        }
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 2);
        assert!(seen.contains(&(done, tts, Ok(()))));
        assert!(seen.contains(&(
            pending,
            asr,
            Err(super::super::receipt_task::UNKNOWN_OUTCOME.into())
        )));
        assert!(!tasks.busy());
    }

    #[tokio::test]
    async fn speech_picker_tasks_keep_identity_across_duplicates_conflicts_and_panic() {
        let mut tasks = SpeechTasks::new();
        let asr = SpeechSelector::Model(AiService::Asr, SpeechModelReference::rust("asr", "pkg"));
        let other_asr =
            SpeechSelector::Model(AiService::Asr, SpeechModelReference::rust("other", "pkg"));
        let tts = SpeechSelector::Model(AiService::Tts, SpeechModelReference::rust("tts", "pkg"));
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        let c = uuid::Uuid::new_v4();
        let (send, receive) = tokio::sync::oneshot::channel();
        assert!(
            tasks
                .start_work(a, asr.clone(), async move {
                    receive.await.unwrap();
                    Ok(())
                })
                .is_none()
        );
        assert!(
            tasks
                .start_work(a, asr.clone(), async { panic!("duplicate must not run") })
                .is_none()
        );
        let (ticket, selector, result) = tasks
            .start_work(b, other_asr.clone(), async {
                panic!("conflict must not run")
            })
            .unwrap();
        assert_eq!(ticket, b);
        assert!(selector == other_asr && result.is_err());
        assert!(
            tasks
                .start_work(c, tts.clone(), async { panic!("fixture worker failure") })
                .is_none()
        );
        let (ticket, selector, result) = tasks.complete().await.unwrap();
        assert_eq!(ticket, c);
        assert!(selector == tts && result.is_err());
        send.send(()).unwrap();
        let (ticket, selector, result) = tasks.complete().await.unwrap();
        assert_eq!(ticket, a);
        assert!(selector == asr && result.is_ok());
        assert!(!tasks.busy());
        assert!(tasks.tasks.keys().next().is_none());
    }
}

use super::contracts::{CharacterMemoryAction, Update};
use super::receipt_task::TicketTasks;
use neuromita::{character::CharacterId, memory::MemoryId, presentation::GuiPresenter};
#[cfg(test)]
use neuromita::{character::CharacterMemorySnapshot, memory::MemoryCommand};
use std::future::Future;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type RecallResult = Result<Option<String>, String>;

#[derive(Default)]
struct Recalls {
    tasks: TicketTasks<Uuid, Option<String>>,
}

impl Recalls {
    fn start(&mut self, ticket: Uuid, future: impl Future<Output = RecallResult> + Send + 'static) {
        self.tasks.start(ticket, future);
    }

    async fn next(&mut self) -> Option<Update> {
        let (ticket, result) = self.tasks.complete().await?;
        Some(Update::MemoryRecallResult(ticket, result))
    }

    fn busy(&self) -> bool {
        self.tasks.busy()
    }
}

pub(super) struct MemoryJobs<'a> {
    api: &'a GuiPresenter,
    recalls: Recalls,
    stop: CancellationToken,
}

impl<'a> MemoryJobs<'a> {
    pub(super) fn new(api: &'a GuiPresenter, stop: &CancellationToken) -> Self {
        Self {
            api,
            recalls: Recalls::default(),
            stop: stop.child_token(),
        }
    }

    pub(super) async fn shutdown(&mut self, grace: std::time::Duration, publish: &impl Fn(Update)) {
        self.stop.cancel();
        self.recalls.tasks.abort_all();
        self.recalls
            .tasks
            .drain(grace, |ticket, result| {
                publish(Update::MemoryRecallResult(ticket, result))
            })
            .await;
    }

    pub(super) async fn character_memory(
        &self,
        ticket: Uuid,
        character: CharacterId,
        action: CharacterMemoryAction,
        publish: &impl Fn(Update),
    ) {
        let result =
            super::administration::character_memory(self.api, character, action, &self.stop).await;
        publish(Update::CharacterMemory(ticket, character, result));
    }

    #[cfg(test)]
    pub(super) async fn edit(
        &self,
        edit_id: Uuid,
        expected: CharacterMemorySnapshot,
        commands: Vec<MemoryCommand>,
        publish: &impl Fn(Update),
    ) {
        match self
            .api
            .characters
            .edit_memories(expected.character(), expected, commands)
            .await
        {
            Ok(_) => publish(Update::MemorySaved(edit_id)),
            Err(error) => publish(Update::MemoryEditError(edit_id, error.to_string())),
        }
    }

    pub(super) fn recall(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        memory_id: MemoryId,
        query: String,
    ) {
        let characters = self.api.characters.clone();
        let cancelled = self.stop.clone();
        self.recalls.start(ticket, async move {
            tokio::select! {
                _ = cancelled.cancelled() => Err("Memory recall cancelled".into()),
                result = characters.recall_forgotten(character, memory_id, &query) => result,
            }
        });
    }

    pub(super) fn busy(&self) -> bool {
        self.recalls.busy()
    }

    pub(super) async fn next(&mut self) -> Option<Update> {
        self.recalls.next().await
    }
}

impl Drop for MemoryJobs<'_> {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_recalls_report_original_ticket_even_on_panic() {
        let mut recalls = Recalls::default();
        let slow = Uuid::new_v4();
        let failed = Uuid::new_v4();
        let (send, receive) = tokio::sync::oneshot::channel();
        recalls.start(slow, async move { Ok(Some(receive.await.unwrap())) });
        recalls.start(failed, async { panic!("recall failure") });
        assert!(
            matches!(recalls.next().await, Some(Update::MemoryRecallResult(ticket, Err(e))) if ticket == failed && e.contains("panicked"))
        );
        assert!(recalls.busy());
        send.send("recall result".to_owned()).unwrap();
        assert!(
            matches!(recalls.next().await, Some(Update::MemoryRecallResult(ticket, Ok(Some(text)))) if ticket == slow && text == "recall result")
        );
        assert!(!recalls.busy());
        assert!(recalls.tasks.keys().next().is_none());
    }

    #[tokio::test]
    async fn recall_owner_drop_aborts_admitted_read() {
        struct Guard(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for Guard {
            fn drop(&mut self) {
                if let Some(send) = self.0.take() {
                    let _ = send.send(());
                }
            }
        }
        let mut recalls = Recalls::default();
        let (send, done) = tokio::sync::oneshot::channel();
        let guard = Guard(Some(send));
        recalls.start(Uuid::new_v4(), async move {
            let _guard = guard;
            std::future::pending().await
        });
        drop(recalls);
        tokio::time::timeout(std::time::Duration::from_secs(2), done)
            .await
            .unwrap()
            .unwrap();
    }
}

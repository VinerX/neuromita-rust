use super::contracts::{PersonalAction, PersonalReceipt, PersonalTicket, Update};
use super::receipt_task::{ReceiptKey, TicketTasks};
use neuromita::presentation::{
    ConversationPresenter, PersonalSandboxPresenter, SpeechChatPresenter,
};

impl ReceiptKey for PersonalTicket {
    fn failed(self, error: String) -> Update {
        Update::Personal(PersonalReceipt {
            ticket: self,
            admitted: false,
            failure: None,
            history: Err(error),
        })
    }
}

#[derive(Default)]
pub(super) struct PersonalTasks {
    jobs: TicketTasks<PersonalTicket, PersonalReceipt>,
}

impl PersonalTasks {
    pub(super) fn start(
        &mut self,
        game: ConversationPresenter,
        api: PersonalSandboxPresenter,
        speech: SpeechChatPresenter,
        ticket: PersonalTicket,
        action: PersonalAction,
    ) {
        self.jobs.start(ticket, async move {
            Ok(if matches!(action, PersonalAction::ReadHardcore) {
                let history = tokio::task::spawn_blocking(move || {
                    if ticket.roster.is_group() {
                        return Err("Saved Hardcore history requires one character".into());
                    }
                    game.saved_hardcore(ticket.roster.members().next().expect("nonempty roster"))
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result)
                .map(Box::new);
                PersonalReceipt {
                    ticket,
                    admitted: false,
                    failure: None,
                    history,
                }
            } else {
                run(api, speech, ticket, action).await
            })
        });
    }

    pub(super) async fn next(&mut self) -> Option<Update> {
        let (ticket, result) = self.jobs.complete().await?;
        Some(Self::completion(ticket, result))
    }

    fn completion(ticket: PersonalTicket, result: Result<PersonalReceipt, String>) -> Update {
        result.map_or_else(|error| ticket.failed(error), Update::Personal)
    }

    pub(super) async fn shutdown(&mut self, grace: std::time::Duration, publish: &impl Fn(Update)) {
        self.jobs
            .drain(grace, |ticket, result| {
                publish(Self::completion(ticket, result));
            })
            .await;
    }
}

#[tokio::test]
async fn personal_shutdown_preserves_admitted_reply_and_retires_stalled_read() {
    use neuromita::{character::CharacterId, presentation::ChatRoster};
    use std::{cell::RefCell, time::Duration};
    let mut tasks = PersonalTasks::default();
    let ticket = |actor| PersonalTicket {
        id: uuid::Uuid::new_v4(),
        roster: ChatRoster::single(actor),
    };
    let read = ticket(CharacterId::Crazy);
    let reply = ticket(CharacterId::Kind);
    tasks.jobs.start(read, std::future::pending());
    tasks.jobs.start(reply, async move {
        Ok(PersonalReceipt {
            ticket: reply,
            admitted: true,
            failure: None,
            history: Err("history offline".into()),
        })
    });
    let receipts = RefCell::new(Vec::new());
    let publish = |update| {
        let Update::Personal(receipt) = update else {
            panic!("wrong receipt")
        };
        receipts
            .borrow_mut()
            .push((receipt.ticket, receipt.admitted, receipt.history.err()));
    };
    tasks.shutdown(Duration::from_millis(100), &publish).await;
    tasks.shutdown(Duration::ZERO, &publish).await;
    assert_eq!(
        receipts.into_inner(),
        vec![
            (reply, true, Some("history offline".into())),
            (
                read,
                false,
                Some(super::receipt_task::UNKNOWN_OUTCOME.into())
            ),
        ]
    );
}

async fn run(
    api: PersonalSandboxPresenter,
    speech: SpeechChatPresenter,
    ticket: PersonalTicket,
    action: PersonalAction,
) -> PersonalReceipt {
    let mut admitted = false;
    let mut failure = None;
    if let PersonalAction::Reply(text, visible) = action {
        match api.start_reply(ticket.roster, text, move |request| {
            speech.play_personal_reply(ticket.roster, visible.clone(), request);
        }) {
            Err(error) => failure = Some(error),
            Ok(turn) => {
                admitted = true;
                failure = turn.await.err();
            }
        }
    }
    let history = api
        .snapshot(ticket.roster)
        .await
        .map(Box::new)
        .map_err(|error| error.to_string());
    PersonalReceipt {
        ticket,
        admitted,
        failure,
        history,
    }
}

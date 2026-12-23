use super::contracts::{PersonalAction, PersonalReceipt, PersonalTicket, Update};
use neuromita::presentation::{
    ConversationPresenter, PersonalSandboxPresenter, SpeechChatPresenter,
};
use std::collections::HashMap;
use tokio::task::{Id, JoinSet};

#[derive(Default)]
pub(super) struct PersonalTasks {
    jobs: JoinSet<PersonalReceipt>,
    tickets: HashMap<Id, PersonalTicket>,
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
        let handle = self.jobs.spawn(async move {
            if matches!(action, PersonalAction::ReadHardcore) {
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
            }
        });
        self.tickets.insert(handle.id(), ticket);
    }

    pub(super) async fn next(&mut self) -> Option<Update> {
        let result = self.jobs.join_next_with_id().await?;
        let receipt = match result {
            Ok((id, receipt)) => {
                self.tickets.remove(&id);
                receipt
            }
            Err(error) => PersonalReceipt {
                ticket: self
                    .tickets
                    .remove(&error.id())
                    .expect("registered personal task"),
                admitted: false,
                failure: None,
                history: Err(error.to_string()),
            },
        };
        Some(Update::Personal(receipt))
    }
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

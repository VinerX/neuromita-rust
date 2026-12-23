use super::contracts::{PersonalAction, PersonalReceipt, PersonalTicket, Update};
use neuromita::{
    presentation::{ConversationPresenter, PersonalSandboxPresenter, SpeechChatPresenter},
    request::{RequestOutcome, RequestState},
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
                let history =
                    tokio::task::spawn_blocking(move || game.saved_hardcore(ticket.character))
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
        match api.reply(ticket.character, text) {
            Err(error) => failure = Some(error.to_string()),
            Ok(request) => {
                admitted = true;
                speech.play_personal_reply(ticket.character, visible, &request);
                failure = match request.wait().await {
                    Err(error) => Some(error.to_string()),
                    Ok(snapshot) if snapshot.durable_resolution.is_some() => None,
                    Ok(snapshot) => match &snapshot.state {
                        RequestState::Finished(
                            RequestOutcome::Success(_)
                            | RequestOutcome::VoiceGenerationFailed { .. },
                        ) => None,
                        RequestState::Finished(RequestOutcome::TextGenerationFailed(error)) => {
                            Some(error.to_string())
                        }
                        RequestState::Finished(RequestOutcome::InternalError(error)) => {
                            Some(error.to_string())
                        }
                        _ => Some("Request cancelled".into()),
                    },
                };
            }
        }
    }
    let history = api
        .snapshot(ticket.character)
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

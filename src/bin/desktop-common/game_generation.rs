use super::contracts::{GameGeneration, GenerationIssue, Update};
use neuromita::{
    generation::GenerationError,
    presentation::ChatModel,
    request::{InternalFailureKind, RequestId, RequestOutcome, RequestSource, RequestState},
};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Cursor {
    revision: Option<u64>,
    finished: HashSet<RequestId>,
}

impl Cursor {
    pub(super) fn observe(
        &mut self,
        model: &ChatModel,
        status: impl Fn(RequestId) -> Option<u16>,
        publish: &impl Fn(Update),
    ) {
        if self.revision.replace(model.revision) == Some(model.revision) {
            return;
        }
        // Watch updates can coalesce. Inspect every retained completion once.
        let mut finished = HashSet::new();
        for row in &model.requests {
            let RequestSource::Game(session) = row.metadata.source else {
                continue;
            };
            let RequestState::Finished(outcome) = &row.snapshot.state else {
                continue;
            };
            let request = row.metadata.id;
            finished.insert(request);
            if self.finished.contains(&request) {
                continue;
            }
            let issue = match outcome {
                RequestOutcome::TextGenerationFailed(error) => {
                    Some(classify(error, || status(request)))
                }
                RequestOutcome::Success(_) | RequestOutcome::VoiceGenerationFailed { .. } => None,
                RequestOutcome::InternalError(error) => Some(match error.kind {
                    InternalFailureKind::ContextChanged => GenerationIssue::ContextChanged,
                    InternalFailureKind::Other => GenerationIssue::Internal,
                }),
            };
            publish(Update::GameGeneration(GameGeneration {
                character: row.metadata.character_id,
                session,
                request,
                issue,
            }));
        }
        self.finished = finished;
    }
}

fn classify(error: &GenerationError, status: impl FnOnce() -> Option<u16>) -> GenerationIssue {
    let fallback = match error {
        GenerationError::Retrieval(_) => return GenerationIssue::Retrieval,
        GenerationError::Transport(_) | GenerationError::DeadlineExceeded => {
            GenerationIssue::Connection
        }
        GenerationError::Unavailable(_) | GenerationError::Duplicate(_) => {
            GenerationIssue::Configuration
        }
        GenerationError::Response(_) | GenerationError::EmptySpoken => GenerationIssue::Response,
        GenerationError::Http(code) => return GenerationIssue::Http(*code),
    };
    match status() {
        Some(code @ 400..=599) => GenerationIssue::Http(code),
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::{
        character::CharacterId,
        presentation::RequestView,
        request::{RequestMetadata, RequestSnapshot, TurnIntent},
    };
    use uuid::Uuid;

    #[test]
    fn game_generation_uses_only_typed_diagnostics() {
        let secret = "https://private/?key=secret HTTP 401";
        assert_eq!(
            classify(&GenerationError::Retrieval(secret.into()), || panic!()),
            GenerationIssue::Retrieval
        );
        assert_eq!(
            classify(&GenerationError::Http(503), || panic!()),
            GenerationIssue::Http(503)
        );
        assert_eq!(
            classify(&GenerationError::Transport(secret.into()), || None),
            GenerationIssue::Connection
        );
        assert_eq!(
            classify(&GenerationError::Response(secret.into()), || Some(200)),
            GenerationIssue::Response
        );
        assert_eq!(
            classify(&GenerationError::Response(secret.into()), || Some(503)),
            GenerationIssue::Http(503)
        );
    }

    #[test]
    fn game_generation_coalesced_updates_do_not_replay_or_mix_sources() {
        let session = Uuid::new_v4();
        let row = |source, state| {
            let metadata = RequestMetadata {
                id: RequestId(Uuid::new_v4()),
                character_id: CharacterId::Crazy,
                source,
                intent: TurnIntent::Initiate,
            };
            RequestView {
                metadata: metadata.clone(),
                observation_error: None,
                snapshot: RequestSnapshot {
                    metadata,
                    state,
                    revision: 1,
                    streamed_json: None,
                    streamed_text: None,
                    tool_activity: None,
                    retrieval_stage: None,
                    dataset: Default::default(),
                    cancel_reason: None,
                    durable_resolution: None,
                }
                .into(),
            }
        };
        let failed = RequestState::Finished(RequestOutcome::TextGenerationFailed(
            GenerationError::Http(503),
        ));
        let game = RequestSource::Game(session);
        let mut model = ChatModel {
            closed: false,
            revision: 1,
            discovery_error: None,
            requests: vec![
                row(RequestSource::Presenter, failed.clone()),
                row(RequestSource::Client(session), failed.clone()),
                row(game, RequestState::Cancelled),
                row(game, failed),
                row(
                    game,
                    RequestState::Finished(RequestOutcome::InternalError(
                        neuromita::request::InternalFailure {
                            kind: InternalFailureKind::ContextChanged,
                            message: "private details".into(),
                            partial_text: None,
                        },
                    )),
                ),
                row(
                    game,
                    RequestState::Finished(RequestOutcome::InternalError(
                        neuromita::request::InternalFailure::from(std::sync::Arc::<str>::from(
                            "character state changed since context preparation",
                        )),
                    )),
                ),
            ],
        };
        let mut cursor = Cursor::default();
        let events = std::cell::RefCell::new(Vec::new());
        let publish = |update| {
            let Update::GameGeneration(event) = update else {
                panic!()
            };
            events.borrow_mut().push(event);
        };
        cursor.observe(&model, |_| None, &publish);
        model.revision += 1;
        model.requests.remove(0);
        cursor.observe(&model, |_| None, &publish);
        assert_eq!(
            events.into_inner(),
            [
                GameGeneration {
                    character: model.requests[2].metadata.character_id,
                    session,
                    request: model.requests[2].metadata.id,
                    issue: Some(GenerationIssue::Http(503))
                },
                GameGeneration {
                    character: model.requests[3].metadata.character_id,
                    session,
                    request: model.requests[3].metadata.id,
                    issue: Some(GenerationIssue::ContextChanged)
                },
                GameGeneration {
                    character: model.requests[4].metadata.character_id,
                    session,
                    request: model.requests[4].metadata.id,
                    issue: Some(GenerationIssue::Internal)
                }
            ]
        );
    }
}

//! A mailbox only publishes this draft after Timeline accepts the response.
use super::{
    generation_fusion::{GenerationFusionError, GenerationRetrieval, active_retrieval_facts},
    history_retrieval,
    retrieval_fusion::{FusedHit, RetrievalEvidence, RetrievalKey, RetrievalSource},
};
use crate::{
    identity::EventId,
    settings::HistoryGenerationSettings,
    timeline::{domain::MessageRole, selection::TimelineTurn, view::MitaView},
};

#[derive(Clone)]
struct Reference {
    key: RetrievalKey,
    score: f64,
    age: u8,
    evidence: Vec<RetrievalEvidence>,
}

#[derive(Clone)]
pub(crate) struct Topic {
    turn: TimelineTurn,
    policy: HistoryGenerationSettings,
    refs: Vec<Reference>,
    question: Option<(EventId, u8)>,
}

#[derive(Default)]
pub(crate) struct MailboxTopic(Option<(EventId, Topic)>);

impl MailboxTopic {
    pub fn accept(&mut self, response: EventId, topic: Option<Topic>) {
        self.0 = topic.map(|topic| (response, topic));
    }

    pub fn prepare(
        &self,
        turn: TimelineTurn,
        policy: HistoryGenerationSettings,
        view: &MitaView,
        target: EventId,
    ) -> Topic {
        let mut next = Topic {
            turn,
            policy,
            refs: Vec::new(),
            question: None,
        };
        let messages = view.messages();
        let mut dialogue = messages.iter().rev().filter(|m| {
            matches!(m.role, MessageRole::User | MessageRole::Assistant)
                && m.unity_action_receipt().is_none()
        });
        let Some(current) = dialogue.next().filter(|m| {
            m.event_id == target && m.role == MessageRole::User
                && m.speaker.as_deref() != Some("World")
        }) else { return next };
        if !followup(&current.content) {
            next.question = Some((target, 0));
            return next;
        }
        let Some((accepted, prior)) = &self.0 else {
            return next;
        };
        if prior.policy != policy
            || prior.turn.selection != turn.selection
            || prior.turn.owner != turn.owner
            || prior.turn.character != turn.character
            || prior.turn.context_epoch != turn.context_epoch
            || prior.turn.context_head >= turn.context_head
            || !dialogue.next().is_some_and(|m| {
                m.event_id == *accepted && m.role == MessageRole::Assistant
            })
        {
            return next;
        }
        if let Some((origin, age)) = prior.question {
            // Keep only identity in the mailbox. The current projection decides visibility.
            if age + 1 >= policy.continuity.turns || !dialogue.any(|m| {
                m.event_id == origin && m.role == MessageRole::User && m.speaker == current.speaker
            }) {
                return next;
            }
            next.question = Some((origin, age + 1));
        }
        next.refs.clone_from(&prior.refs);
        next
    }
}

// Conservative standalone cues keep named new subjects out of the old topic.
fn followup(text: &str) -> bool {
    static CUE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?ix)^
            (?:а\s+)?(?:
                (?:что\s+)?(?:потом|дальше) | продолж(?:и|ай) |
                (?:расскажи\s+)?(?:подробнее|подробности(?:\s+этой\s+истории)?) |
                (?:(?:я|очень|хочу,?|чтобы|ты|рассказала?|расскажи|мне|пожалуйста,?)\s+){1,10}подробности\s+этой\s+истории |
                (?:(?:(?:это|должно|быть|тво[её]|воспоминание|история|расскажи)\s+){1,8}о\s+(?:н[её]м|ней)\.\s+)?
                что\s+ещ[её]\s+(?:ты\s+)?помнишь |
                что\s+(?:она|он)\s+(?:сделала?|сказала?) |
                почему\s+(?:она|он|ты|это)(?:\s+так)?(?:\s+(?:сделала?|сказала?))? |
                tell\s+me\s+more | go\s+on | what\s+(?:happened\s+)?next | and\s+then
            )[.!?…]*$",
        )
        .expect("valid follow-up cues")
    });
    CUE.is_match(text.trim())
}

impl Topic {
    pub fn previous_question(&self) -> Option<EventId> {
        self.question.filter(|(_, age)| *age > 0).map(|(id, _)| id)
    }

    pub fn supplement(
        &mut self,
        retrieval: GenerationRetrieval<'_>,
        hits: &mut Vec<FusedHit>,
    ) -> Result<(), GenerationFusionError> {
        let policy = self.policy.continuity;
        let capacity = usize::from(policy.max_records);
        let decay = f64::from(policy.decay_percent) / 100.0;
        let previous = std::mem::take(&mut self.refs);
        self.refs = hits
            .iter()
            .take(capacity)
            .map(|h| Reference {
                key: h.key.clone(),
                score: h.score,
                evidence: h.evidence.clone(),
                age: 0,
            })
            .collect();
        if previous.is_empty() || hits.len() >= retrieval.bounds.limit {
            return Ok(());
        }
        let mut candidates = None;
        let mut retained = 0;
        for mut old in previous {
            old.age += 1;
            let quota = (capacity as f64 * decay.powi(i32::from(old.age))).ceil() as usize;
            if old.age >= policy.turns
                || retained >= quota
                || hits.len() >= retrieval.bounds.limit
                || self.refs.len() >= capacity
                || hits.iter().any(|h| h.key == old.key)
            {
                continue;
            }
            let (content, metadata) = match old.key.source {
                RetrievalSource::Memory => {
                    let Some(record) = active_retrieval_facts(retrieval.memories)
                        .find(|m| m.id.0.to_string() == old.key.id)
                    else {
                        continue;
                    };
                    (record.content.clone(), Default::default())
                }
                RetrievalSource::History => {
                    if candidates.is_none() {
                        candidates = Some(history_retrieval::scoped_candidates(
                            retrieval.view,
                            retrieval.bounds.max_content_chars,
                            Some(retrieval.window),
                        )?);
                    }
                    let Some(message) = candidates
                        .iter()
                        .flatten()
                        .find(|m| m.event_id.0.to_string() == old.key.id)
                    else {
                        continue;
                    };
                    let hit = history_retrieval::hit(
                        retrieval.character,
                        retrieval.view,
                        message,
                        old.score,
                    );
                    (hit.content, hit.metadata)
                }
                _ => continue,
            };
            old.score *= decay;
            hits.push(FusedHit {
                key: old.key.clone(),
                content,
                metadata,
                score: old.score,
                evidence: old.evidence.clone(),
            });
            self.refs.push(old);
            retained += 1;
        }
        self.refs.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::followup;

    #[test]
    fn anonymous_continuations_and_explicit_topics() {
        for text in [
            "Я хочу, чтобы ты рассказал мне подробности этой истории.",
            "А потом?", "Почему она так сделала?", "Tell me more", "What happened next?",
            "Это должно быть воспоминание о нем. Что еще ты помнишь?",
        ] {
            assert!(followup(text), "{text}");
        }
        for text in [
            "Расскажи подробнее о Кепочке", "Что ты сделала с Милой?", "Включи музыку",
            "Mila visited you?", "Расскажи подробнее о Милой", "А потом про кухню?",
        ] {
            assert!(!followup(text), "{text}");
        }
    }
}

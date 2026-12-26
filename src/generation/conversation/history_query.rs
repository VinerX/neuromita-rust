use super::{LlmConversation, message_text};
use crate::{
    character::CharacterContext,
    identity::EventId,
    knowledge::history_selection::{HistoryQueryBudget, QueryExclusions},
    knowledge::history_window::HistoryWindow,
    settings::{HistoryQueryRole, HistoryQueryTail},
    timeline::{
        domain::{EventKind, MessageRole},
        view::MitaView,
    },
};

const QUERY_LIMIT: usize = 2048;
const WITHOUT_TAIL_LIMIT: usize = 512;

impl LlmConversation {
    /// The separate memory search keeps its full query even when the archive
    /// uses the shorter legacy budget without a configured tail.
    pub(crate) fn history_query(
        context: &CharacterContext,
        window: &HistoryWindow,
        focus: Option<EventId>,
        tail: Option<HistoryQueryTail>,
        question: Option<EventId>,
    ) -> (String, Option<String>, HistoryQueryBudget) {
        let event = focus.and_then(|id| event_text(&context.view, id));
        let base = QueryBase {
            input: &context.current_input,
            reaction: context
                .focus
                .reaction
                .as_ref()
                .and_then(|cause| cause.description.as_deref())
                .unwrap_or_default(),
            focus: &context.working_state.focus,
            event: event.as_deref().unwrap_or_default(),
            fallback: &context.description,
        };
        let (recent, exclusions) = recent_messages(&context.view, window, focus, tail, question);
        let (full, mut budget) = base.render(&recent, QUERY_LIMIT);
        if tail.is_none() {
            if budget.used > WITHOUT_TAIL_LIMIT {
                let (compact, budget) = base.render(&[], WITHOUT_TAIL_LIMIT);
                return (full, Some(compact), budget);
            }
            budget.limit = WITHOUT_TAIL_LIMIT;
        }
        budget.exclusions = exclusions;
        (full, None, budget)
    }
}

fn event_text(view: &MitaView, id: EventId) -> Option<String> {
    if let Some(message) = view.message_by_event(id) {
        return message_text(&message.fields);
    }
    view.world_events()
        .into_iter()
        .find(|event| event.event_id == id)
        .map(|event| serde_json::Value::Object(event.payload).to_string())
}

fn recent_messages(
    view: &MitaView,
    window: &HistoryWindow,
    current: Option<EventId>,
    tail: Option<HistoryQueryTail>,
    question: Option<EventId>,
) -> (Vec<String>, Option<QueryExclusions>) {
    let Some(tail) = tail.filter(|tail| tail.messages > 0) else {
        tracing::debug!("history query tail disabled");
        return (Vec::new(), None);
    };
    let mut messages = view.messages();
    messages.reverse();
    let mut excluded = QueryExclusions::default();
    messages.retain(|message| {
        if Some(message.event_id) == current {
            excluded.current += 1;
        } else if !window.is_active(message.event_id) {
            excluded.outside_window += 1;
        } else if message.speaker.as_deref() == Some("World")
            || !matches!(
                (message.kind, message.role),
                (EventKind::PlayerMessage, MessageRole::User)
                    | (EventKind::CharacterMessage, MessageRole::Assistant)
            )
        {
            excluded.non_dialogue += 1;
        } else if matches!(
            (tail.role, message.role),
            (HistoryQueryRole::Player, MessageRole::Assistant)
                | (HistoryQueryRole::Assistant, MessageRole::User)
        ) {
            excluded.wrong_role += 1;
        } else if message.content.trim().is_empty() {
            excluded.empty += 1;
        } else {
            return true;
        }
        false
    });
    if let Some(index) = messages
        .iter()
        .position(|message| Some(message.event_id) == question && message.role == MessageRole::User)
    {
        messages[..=index].rotate_right(1);
    }
    let slots = usize::from(tail.messages);
    excluded.over_slots = messages.len().saturating_sub(slots);
    tracing::debug!(?excluded, "history query exclusions");
    let recent = messages
        .into_iter()
        .take(slots)
        .map(|message| {
            message
                .content
                .trim()
                .chars()
                .take(usize::from(tail.max_chars_per_message))
                .collect()
        })
        .collect();
    (recent, Some(excluded))
}

struct QueryBase<'a> {
    input: &'a str,
    reaction: &'a str,
    focus: &'a str,
    event: &'a str,
    fallback: &'a str,
}

impl QueryBase<'_> {
    fn render(&self, recent: &[String], limit: usize) -> (String, HistoryQueryBudget) {
        let input = self.input.trim();
        let reaction = self.reaction.trim();
        let event = self.event.trim();
        let parts = [
            input,
            if reaction == input { "" } else { reaction },
            self.focus.trim(),
            if event == input || event == reaction {
                ""
            } else {
                event
            },
        ];
        let count = parts.iter().filter(|part| !part.is_empty()).count() + recent.len();
        if count == 0 {
            tracing::debug!(limit, "history query using character description");
            let query: String = self.fallback.trim().chars().take(limit).collect();
            let used = query.chars().count();
            return (
                query,
                HistoryQueryBudget {
                    limit,
                    used,
                    description: used,
                    ..Default::default()
                },
            );
        }
        let lengths = parts.map(|part| part.chars().take(limit).count());
        let messages: Vec<_> = recent.iter().map(|text| text.chars().count()).collect();
        let [input, reaction, focus, event] = lengths;
        let mut shares = [input, reaction, focus, event, messages.iter().sum()];
        distribute(&mut shares, limit - (count - 1));
        let [input, reaction, focus, event, history] = shares;
        let mut allocated = messages;
        distribute(&mut allocated, history);
        tracing::debug!(
            limit, input, reaction, focus, event, history, messages = ?allocated,
            "history query character allocation"
        );

        let mut query = String::new();
        for (text, size) in parts.into_iter().zip(shares) {
            if size > 0 {
                if !query.is_empty() {
                    query.push(' ');
                }
                query.extend(text.chars().take(size));
            }
        }
        for (text, size) in recent.iter().zip(allocated) {
            if !query.is_empty() {
                query.push('\n');
            }
            query.extend(text.chars().take(size));
        }
        let used = shares.iter().sum::<usize>() + count - 1;
        (
            query,
            HistoryQueryBudget {
                limit,
                used,
                input,
                reaction,
                focus,
                event,
                history,
                ..Default::default()
            },
        )
    }
}

// Short sources return unused space to the remaining sources. Stable order
// breaks ties when the budget is not evenly divisible.
fn distribute(lengths: &mut [usize], mut available: usize) {
    let mut order: Vec<_> = (0..lengths.len()).collect();
    order.sort_by_key(|&index| lengths[index]);
    for (position, &index) in order.iter().enumerate() {
        let share = available.div_ceil(order.len() - position);
        lengths[index] = lengths[index].min(share);
        available -= lengths[index];
    }
}

#[cfg(test)]
mod tests;

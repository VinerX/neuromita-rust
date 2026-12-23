//! PyQt memory, graph, schedule and tool disclosure cards for committed effects.
use crate::desktop::theme::*;
use neuromita::{
    character::AcceptedReplyEffect,
    memory::{MemoryChange, MemoryRelation},
};
use rune::{El, col};

struct Palette {
    title: &'static str,
    accent: &'static str,
    text: &'static str,
    background: &'static str,
    border: &'static str,
}

const MEMORY: Palette = Palette {
    title: "memory",
    accent: "#34D399",
    text: "#A7F3D0",
    background: "#34D3990D",
    border: "#34D39933",
};
const SCHEDULE: Palette = Palette {
    title: "schedule",
    accent: "#FBBF24",
    text: "#FDE68A",
    background: "#FBBF240D",
    border: "#FBBF2433",
};
const GRAPH: Palette = Palette {
    title: "graph",
    accent: "#38BDF8",
    text: "#BAE6FD",
    background: "#38BDF80D",
    border: "#38BDF833",
};
const TOOL: Palette = Palette {
    title: "reminder tool result",
    accent: "#A78BFA",
    text: "#DDD6FE",
    background: "#A78BFA0D",
    border: "#A78BFA33",
};

fn card(
    event: neuromita::timeline::EventId,
    palette: Palette,
    entries: Vec<String>,
    size: f32,
) -> Option<El> {
    if entries.is_empty() {
        return None;
    }
    Some(
        col()
            .key(format!("sandbox-effect-{}-{}", event.0, palette.title))
            .w_full()
            .min_w(0.0)
            .padding(10.0)
            .gap(2.0)
            .radius(8.0)
            .fill(c(palette.background))
            .border(1.0, c(palette.border))
            .child(label(palette.title, size, 700.0, palette.accent))
            .children(entries.into_iter().map(|text| {
                label(text, size, 400.0, palette.text)
                    .wrap_anywhere()
                    .selectable(true)
            })),
    )
}

fn relation(value: &MemoryRelation) -> String {
    format!("{} → {} → {}", value.subject, value.predicate, value.object)
}

pub(super) fn cards(
    event: neuromita::timeline::EventId,
    effects: &[AcceptedReplyEffect],
    size: f32,
) -> Vec<El> {
    let mut memory = Vec::new();
    let mut schedule = Vec::new();
    let mut graph = Vec::new();
    let mut tool = Vec::new();
    for effect in effects {
        match effect {
            AcceptedReplyEffect::Memory(change) => match change {
                MemoryChange::Upsert(record) => memory.push(format!("upsert · {}", record.content)),
                MemoryChange::Delete(id) => memory.push(format!("- {}", id.0)),
                MemoryChange::SetProtection { id, protected } => {
                    memory.push(format!("protection {}: {protected}", id.0))
                }
                MemoryChange::UpsertRelation(value) => graph.push(relation(value)),
                MemoryChange::ReplaceExtractedRelations(value) => {
                    graph.push(format!(
                        "source {} · revision {}",
                        value.source.0, value.source_revision
                    ));
                    graph.extend(value.relations.iter().map(relation));
                }
            },
            AcceptedReplyEffect::ReminderScheduled(record) => {
                schedule.push(format!("+ {}", record.summary()))
            }
            AcceptedReplyEffect::ReminderUpdated(record) => {
                schedule.push(format!("~ {}", record.summary()))
            }
            AcceptedReplyEffect::ReminderDeleted(value) => {
                schedule.push(format!("- #{}", value.number))
            }
            AcceptedReplyEffect::ReminderToolResult(value) => tool.push(value.clone()),
        }
    }
    [
        (TOOL, tool),
        (MEMORY, memory),
        (SCHEDULE, schedule),
        (GRAPH, graph),
    ]
    .into_iter()
    .filter_map(|(palette, entries)| card(event, palette, entries, size))
    .collect()
}

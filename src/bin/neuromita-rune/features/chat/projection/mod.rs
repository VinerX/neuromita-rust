//! Immutable, selection-scoped conversation projection and derived indexes.
mod conversation;
mod history;
mod requests;
pub(in crate::desktop) use conversation::{ConversationUi, Observation as ConversationObservation};
pub(in crate::desktop) use history::{HistoryRowKind, HistoryRows};
pub(in crate::desktop) use requests::{RequestPhase, RequestVisual};

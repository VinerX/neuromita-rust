//! Canonical reminder projection, effect encoding and staged resolution over Timeline facts.
mod effects;
#[cfg(test)]
mod index_tests;
mod projection;
mod resolve;
pub(crate) use effects::*;
pub(crate) use projection::{ReminderIndex, ReminderProjection, prompt_reminders_at};
pub(crate) use resolve::{resolve_requests, resolve_tool};

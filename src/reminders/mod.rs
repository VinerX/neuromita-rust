//! Scheduler and delivery owner. Canonical reminder values and Timeline effects are independent.
mod service;
pub use crate::reminder_contract::*;
pub(crate) use service::ReminderService;
pub use service::RemindersHandle;

pub struct RemindersApi;

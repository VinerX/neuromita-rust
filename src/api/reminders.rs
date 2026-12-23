use crate::{
    identity::CharacterId,
    reminders::*,
    runtime::{self, ApiUnavailable},
};

impl RemindersApi {
    fn handle() -> Result<std::sync::Arc<RemindersHandle>, ReminderError> {
        runtime::current()
            .map(|bindings| std::sync::Arc::clone(&bindings.reminders))
            .map_err(|error| match error {
                ApiUnavailable::Uninitialized => ReminderError::Uninitialized,
                ApiUnavailable::Stopped => ReminderError::Stopped,
            })
    }

    pub async fn create(input: CreateReminder) -> Result<ReminderView, ReminderError> {
        Self::handle()?.create(input).await
    }
    pub async fn create_timer(input: CreateTimer) -> Result<ReminderView, ReminderError> {
        Self::handle()?.create_timer(input).await
    }
    pub async fn update(input: UpdateReminder) -> Result<ReminderView, ReminderError> {
        Self::handle()?.update(input).await
    }
    pub async fn delete(
        character: CharacterId,
        number: u64,
    ) -> Result<ReminderView, ReminderError> {
        Self::handle()?.delete(character, number).await
    }
    pub async fn list(character: CharacterId) -> Result<Vec<ReminderView>, ReminderError> {
        Self::handle()?.list(character).await
    }
    pub async fn set_enabled(enabled: bool) -> Result<(), ReminderError> {
        Self::handle()?.set_enabled(enabled).await
    }
    pub async fn set_timezone(timezone: TimeZoneId) -> Result<(), ReminderError> {
        Self::handle()?.set_timezone(timezone).await
    }
    pub async fn retry(delivery: DeliveryId) -> Result<(), ReminderError> {
        Self::handle()?.retry(delivery).await
    }
    pub async fn now() -> Result<UtcInstant, ReminderError> {
        Self::handle()?.now().await
    }
    pub async fn tick() -> Result<usize, ReminderError> {
        Self::handle()?.tick().await
    }
    pub fn snapshot() -> Result<std::sync::Arc<RemindersSnapshot>, ReminderError> {
        Ok(Self::handle()?.snapshot())
    }
    pub fn observe()
    -> Result<tokio::sync::watch::Receiver<std::sync::Arc<RemindersSnapshot>>, ReminderError> {
        Ok(Self::handle()?.observe())
    }
    pub async fn run_tool(
        character: CharacterId,
        command: ReminderToolCommand,
    ) -> Result<ReminderToolReply, ReminderError> {
        Self::handle()?.run_tool(character, command).await
    }
}

impl ReminderTool {
    pub async fn run(
        character: CharacterId,
        command: ReminderToolCommand,
    ) -> Result<ReminderToolReply, ReminderError> {
        RemindersApi::run_tool(character, command).await
    }
}

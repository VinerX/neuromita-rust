use super::contracts::{RemoteVoiceAction, TelegramCommand, Update};
use neuromita::{
    presentation::{GuiPresenter, RemoteVoicePresenter, TelegramPresenter},
    remote_voice::{RemoteVoiceAdminSnapshot, RemoteVoiceCatalogAction},
    telegram_admin::TelegramAdminSnapshot,
};
use tokio::sync::watch;

pub(crate) fn remote_message(phase: &str) -> &'static str {
    match phase {
        "previewing" => "Синтез и воспроизведение…",
        "completed" => "Голос воспроизведён",
        "cancelled" => "Проверка отменена",
        "saved" => "Облачный профиль сохранён",
        "failed" => "Проверка не удалась",
        _ => "",
    }
}

fn execute_remote_voice(
    owner: &neuromita::presentation::RemoteVoicePresenter,
    action: RemoteVoiceAction,
    revision: Option<u64>,
) -> Result<neuromita::remote_voice::RemoteVoiceAdminSnapshot, String> {
    let result = match action {
        RemoteVoiceAction::Preview(text, character, preset) => {
            owner.preview(text, character, preset, revision)
        }
        RemoteVoiceAction::Cancel => match revision {
            Some(revision) => owner.cancel_at_revision(revision),
            None => Ok(owner.cancel()),
        },
        RemoteVoiceAction::Add => owner.change(RemoteVoiceCatalogAction::Add, revision),
        RemoteVoiceAction::Delete => owner.change(RemoteVoiceCatalogAction::Delete, revision),
        RemoteVoiceAction::SelectWithSave(id, preset) => owner.change(
            RemoteVoiceCatalogAction::SelectWithSave(id, preset),
            revision,
        ),
        RemoteVoiceAction::Save(preset) => {
            owner.change(RemoteVoiceCatalogAction::Save(preset), revision)
        }
    };
    result.map_err(|error| error.to_string())
}

pub(super) struct CloudTasks<'a> {
    pub(super) telegram: TelegramTasks<'a>,
    pub(super) remote: RemoteVoiceTasks<'a>,
}

pub(super) struct TelegramTasks<'a> {
    owner: &'a TelegramPresenter,
    updates: watch::Receiver<TelegramAdminSnapshot>,
    closed: bool,
}

pub(super) struct RemoteVoiceTasks<'a> {
    owner: &'a RemoteVoicePresenter,
    updates: watch::Receiver<RemoteVoiceAdminSnapshot>,
    #[cfg(not(feature = "rune-ui"))]
    revision: u64,
}

fn publish_auth(status: TelegramAdminSnapshot, publish: &impl Fn(Update)) {
    publish(Update::TelegramAuth {
        runtime: status.runtime,
        phase: i32::from(status.phase),
        status: format!("Telegram: {}", status.status),
    });
}
impl<'a> CloudTasks<'a> {
    pub(super) fn new(api: &'a GuiPresenter, publish: &impl Fn(Update)) -> Result<Self, String> {
        let owner = api
            .remote_voice
            .as_ref()
            .ok_or("Remote Voice administration was not initialized")?;
        let remote = RemoteVoiceTasks::new(owner, publish);
        let owner = api
            .telegram
            .as_ref()
            .ok_or("Telegram Presenter is not configured")?;
        let telegram = TelegramTasks {
            owner,
            updates: owner.observe(),
            closed: false,
        };
        Ok(Self { telegram, remote })
    }
}

impl<'a> TelegramTasks<'a> {
    pub(super) fn initial(&self, publish: &impl Fn(Update)) {
        publish_auth(self.owner.snapshot(), publish);
    }
    pub(super) async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        if self.closed {
            std::future::pending().await
        } else {
            self.updates.changed().await
        }
    }
    pub(super) fn publish_change(
        &mut self,
        changed: Result<(), watch::error::RecvError>,
        publish: &impl Fn(Update),
    ) {
        if changed.is_ok() {
            publish_auth(self.updates.borrow_and_update().clone(), publish);
        } else {
            self.closed = true;
        }
    }
}

pub(super) async fn execute_telegram(
    owner: &TelegramPresenter,
    command: TelegramCommand,
    publish: &impl Fn(Update),
) {
    let result = match command {
        TelegramCommand::Connect {
            api_id,
            api_hash,
            phone,
        } => owner.connect(&api_id, &api_hash, &phone).await,
        TelegramCommand::Code(code) => owner.submit_code(&code).await,
        TelegramCommand::Password(password) => owner.submit_password(&password).await,
        TelegramCommand::Disconnect => Ok(owner.disconnect().await),
        TelegramCommand::RefreshVoice => owner.refresh_voice().await,
    };
    if let Err(error) = result {
        publish(Update::AdminError(error));
    }
    publish_auth(owner.snapshot(), publish);
}

impl<'a> RemoteVoiceTasks<'a> {
    fn new(owner: &'a RemoteVoicePresenter, publish: &impl Fn(Update)) -> Self {
        let updates = owner.observe();
        #[cfg(not(feature = "rune-ui"))]
        let revision = owner.snapshot().revision;
        #[cfg(not(feature = "rune-ui"))]
        publish(Update::RemoteVoices(owner.config()));
        #[cfg(feature = "rune-ui")]
        publish(Update::RemoteVoiceObserved(owner.configuration_snapshot()));
        Self {
            owner,
            updates,
            #[cfg(not(feature = "rune-ui"))]
            revision,
        }
    }
    pub(super) async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.updates.changed().await
    }
    pub(super) fn publish_change(
        &mut self,
        changed: Result<(), watch::error::RecvError>,
        publish: &impl Fn(Update),
    ) -> Result<(), String> {
        changed.map_err(|_| "Remote Voice observer closed")?;
        #[cfg(not(feature = "rune-ui"))]
        {
            let state = self.updates.borrow_and_update().clone();
            self.revision = state.revision;
            publish(Update::RemoteVoices(self.owner.config()));
            publish(Update::RemoteVoiceState(
                remote_message(&state.phase).into(),
                state.busy,
            ));
        }
        #[cfg(feature = "rune-ui")]
        {
            drop(self.updates.borrow_and_update());
            publish(Update::RemoteVoiceObserved(
                self.owner.configuration_snapshot(),
            ));
        }
        Ok(())
    }
    #[cfg(not(feature = "rune-ui"))]
    pub(super) fn remote_action(&mut self, action: RemoteVoiceAction, publish: &impl Fn(Update)) {
        let expected = (!matches!(&action, RemoteVoiceAction::Cancel)).then_some(self.revision);
        match execute_remote_voice(self.owner, action, expected) {
            Ok(state) => {
                self.revision = state.revision;
                publish(Update::RemoteVoices(self.owner.config()));
                publish(Update::RemoteVoiceState(
                    remote_message(&state.phase).into(),
                    state.busy,
                ));
            }
            Err(error) => publish(Update::RemoteVoiceState(error, self.owner.snapshot().busy)),
        }
    }
    #[cfg(feature = "rune-ui")]
    pub(super) fn remote_request(
        &self,
        ticket: uuid::Uuid,
        revision: u64,
        action: RemoteVoiceAction,
        publish: &impl Fn(Update),
    ) {
        let result = execute_remote_voice(self.owner, action, Some(revision)).map(|_| ());
        publish(Update::RemoteVoiceObserved(
            self.owner.configuration_snapshot(),
        ));
        publish(Update::RemoteVoiceReceipt(ticket, result));
    }
}

use super::{
    contracts::Update,
    receipt_task::{LatestTask, PresetProbeOperation},
};
use neuromita::{
    generation::preset_probe::PresetProbe, presentation::PresetsPresenter, settings::PresetId,
};

pub(super) struct PresetJobs {
    owner: PresetsPresenter,
    checks: LatestTask<PresetProbeOperation>,
}

impl PresetJobs {
    pub(super) fn new(owner: PresetsPresenter) -> Self {
        Self {
            owner,
            checks: LatestTask::new(),
        }
    }

    pub(super) fn check(&mut self, ticket: u64, id: PresetId, probe: PresetProbe) {
        let owner = self.owner.clone();
        self.checks.start(PresetProbeOperation(ticket), async move {
            Update::PresetChecked(ticket, owner.check_connection(id, probe).await)
        });
    }

    pub(super) fn cancel(&mut self, ticket: u64) {
        self.checks.cancel(PresetProbeOperation(ticket));
    }
    pub(super) fn shutdown(&mut self, publish: &impl Fn(Update)) {
        if let Some(update) = self.checks.stop() {
            publish(update);
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.checks.busy()
    }
    pub(super) async fn complete(&mut self) -> Option<Update> {
        self.checks.complete().await
    }
}

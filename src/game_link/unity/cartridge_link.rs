//! Virtual turns use the active Sandbox selection, never an actor's TimelineTurn.
use super::{GameLinkServices, cartridge_runtime as runtime};
use crate::{
    generation::GenerationPreset, identity::SessionId, timeline::selection::TimelineSelection,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Scope {
    session: SessionId,
    selection: TimelineSelection,
}

impl Scope {
    pub(super) fn capture(api: &GameLinkServices) -> Result<Self, String> {
        let settings = api
            .settings
            .snapshot_all()
            .map_err(|_| "settings unavailable")?;
        if settings.closed
            || !settings.values.game_link.enabled
            || settings.values.game_link.ignore_requests
        {
            return Err("Blocked by settings".into());
        }
        let timeline = api.timeline.lock().map_err(|_| "timeline poisoned")?;
        let selection = timeline.selection();
        timeline
            .assert_selection(selection)
            .and_then(|_| timeline.assert_gameplay_ready())
            .and_then(|_| timeline.assert_sandbox_write())
            .map_err(|_| "Cartridge requires an active Sandbox")?;
        Ok(Self {
            session: timeline.session(),
            selection,
        })
    }

    pub(super) fn persist(
        self,
        api: &GameLinkServices,
        character: &str,
        before: &serde_json::Value,
        after: &serde_json::Value,
    ) -> bool {
        let Ok(timeline) = api.timeline.lock() else {
            return false;
        };
        if timeline.session() != self.session {
            return false;
        }
        match timeline.commit_cartridge(self.selection, character, before, after) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "Cartridge history commit rejected");
                false
            }
        }
    }

    pub(super) fn current(self, api: &GameLinkServices) -> bool {
        Self::capture(api).is_ok_and(|scope| scope == self)
    }
}

#[derive(Default)]
pub(super) struct Cartridges {
    active: Option<(Scope, runtime::Runtime)>,
}

pub(super) struct Generation {
    job: runtime::Job,
    preset: GenerationPreset,
}

impl Cartridges {
    pub(super) fn prepare(
        &mut self,
        api: &GameLinkServices,
        turn: runtime::Turn,
        receipt: &mut runtime::Receipt,
        expected: Option<Scope>,
    ) -> Result<(Scope, Generation), String> {
        let scope = Scope::capture(api)?;
        if expected.is_some_and(|original| original != scope) {
            return Err("Cartridge scope changed".into());
        }
        let core = crate::runtime::current().map_err(|_| "Core unavailable")?;
        if !Arc::ptr_eq(&core.chat, &api.chat) || !Arc::ptr_eq(&core.timeline, &api.timeline) {
            return Err("Cartridge Core changed".into());
        }
        let preset = runtime::active_preset(&core.presets)?;
        if self
            .active
            .as_ref()
            .is_some_and(|(previous, _)| *previous != scope)
        {
            self.active = None;
        }
        if self.active.is_none() {
            let history = api
                .timeline
                .lock()
                .map_err(|_| "timeline poisoned")?
                .cartridge_histories(scope.selection)
                .map_err(|e| e.to_string())?;
            let mut runtime = runtime::Runtime::default();
            runtime.restore(&history)?;
            self.active = Some((scope, runtime));
        }
        let (_, runtime) = self.active.as_mut().ok_or("Cartridge scope unavailable")?;
        let (stamp, job) = runtime.start(turn);
        receipt.bind(stamp);
        Ok((scope, Generation { job, preset }))
    }
}

impl Generation {
    pub(super) async fn run(
        self,
        api: &GameLinkServices,
        current: impl Fn() -> bool + Sync,
    ) -> Result<runtime::Reply, runtime::Failure> {
        let Self { job, preset } = self;
        job.run("", &current, |messages| {
            api.generator.generate_virtual(preset, messages, &current)
        })
        .await
    }
}

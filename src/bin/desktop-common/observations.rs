use super::contracts::{ChatOrigin, Update};
use neuromita::{
    audio::controller::SpeechSessionObservation,
    character::CharacterId,
    presentation::{
        ChatScope, ConversationSnapshot, GuiPresenter, ReleasesSnapshot, RuntimeObservation,
        ServerSnapshot,
    },
};
use std::sync::Arc;
use tokio::sync::watch;

/// Independent read models. Their notifications do not invalidate unrelated views.
/// A cursor owns subscriptions, not application state or worker lifetimes.
pub(super) struct DirectViews {
    releases: watch::Receiver<Arc<ReleasesSnapshot>>,
    connections: watch::Receiver<Arc<ServerSnapshot>>,
    speech: watch::Receiver<SpeechSessionObservation>,
    runtime: RuntimeObservation,
}

impl DirectViews {
    pub(super) fn new(api: &GuiPresenter) -> Self {
        Self {
            releases: api.releases.observe(),
            connections: api.connections.observe(),
            speech: api.speech.observe(),
            runtime: api.ai_runtime.observe(),
        }
    }

    pub(super) fn initial(&mut self, publish: &impl Fn(Update)) {
        publish(Update::Releases(self.releases.borrow_and_update().clone()));
        publish(Update::Connections(
            self.connections.borrow_and_update().clone(),
        ));
        publish(Update::speech_session(
            self.speech.borrow_and_update().clone(),
        ));
        self.sample_runtime(publish);
    }

    pub(super) fn sample_runtime(&mut self, publish: &impl Fn(Update)) {
        if let Some(snapshot) = self.runtime.sample() {
            publish(Update::RuntimeStatus(snapshot));
        }
    }

    pub(super) async fn reconcile_runtime(&mut self, publish: &impl Fn(Update)) {
        if let Some(snapshot) = self.runtime.reconcile().await {
            publish(Update::RuntimeStatus(snapshot));
        }
    }

    pub(super) async fn changed(&mut self) -> Result<Update, String> {
        tokio::select! {
            result = self.releases.changed() => {
                result.map_err(|_| "Release observation closed")?;
                Ok(Update::Releases(self.releases.borrow_and_update().clone()))
            }
            result = self.connections.changed() => {
                result.map_err(|_| "Connection observation closed")?;
                Ok(Update::Connections(self.connections.borrow_and_update().clone()))
            }
            result = self.speech.changed() => {
                result.map_err(|_| "Speech session observation closed")?;
                Ok(Update::speech_session(self.speech.borrow_and_update().clone()))
            }
            snapshot = self.runtime.changed() => Ok(Update::RuntimeStatus(snapshot)),
        }
    }
}

/// Last consumed input versions, not another owner of application state.
/// Compare snapshots rather than watch readiness: `changed()` marks a value seen,
/// and several owners may publish while a command or projection is in flight.
#[derive(Clone)]
pub(super) struct CoreViewInputs {
    pub settings: Arc<neuromita::settings::SettingsSnapshot>,
    pub presets_revision: u64,
    pub requests_revision: u64,
    pub scope: ChatScope,
    pub group: Option<neuromita::presentation::GroupTurn>,
    pub debug_character: CharacterId,
}

#[derive(Default)]
pub(super) struct ViewDemand {
    pub timeline: bool,
    pub prompts: bool,
    pub administration: bool,
    pub conversation: bool,
    pub debug: bool,
}

pub(super) struct CoreViewChanges {
    pub settings: bool,
    pub administration: bool,
    pub conversation: bool,
    pub debug: bool,
    pub games: bool,
}

#[derive(Default)]
pub(super) struct CoreViews {
    previous: Option<CoreViewInputs>,
    fence: Option<Result<neuromita::request::TimelineFence, String>>,
    prompt_sets: Vec<neuromita::prompts::PromptSetInfo>,
    conversation: ConversationPublication,
}

impl CoreViews {
    pub(super) fn advance(
        &mut self,
        next: CoreViewInputs,
        demand: ViewDemand,
        read_fence: impl FnOnce() -> Result<neuromita::request::TimelineFence, String>,
        read_prompts: impl FnOnce() -> Vec<neuromita::prompts::PromptSetInfo>,
    ) -> CoreViewChanges {
        let old = self.previous.as_ref();
        let settings = old.is_none_or(|old| !Arc::ptr_eq(&old.settings, &next.settings));
        let presets = old.is_none_or(|old| old.presets_revision != next.presets_revision);
        let requests = old.is_none_or(|old| old.requests_revision != next.requests_revision);
        let scope = old.is_none_or(|old| old.scope != next.scope || old.group != next.group);
        let debug_selection =
            presets || old.is_none_or(|old| old.debug_character != next.debug_character);
        let mut fence_changed = false;
        if demand.timeline || self.fence.is_none() {
            let fence = read_fence();
            fence_changed = self.fence.as_ref() != Some(&fence);
            self.fence = Some(fence);
        }
        let mut prompts_changed = false;
        if demand.prompts || old.is_none() {
            let sets = read_prompts();
            prompts_changed = self.prompt_sets != sets;
            self.prompt_sets = sets;
        }
        self.previous = Some(next);
        CoreViewChanges {
            settings,
            administration: settings || presets || prompts_changed || demand.administration,
            // ConversationSnapshot also carries the shared SettingsSnapshot and preset metadata.
            conversation: settings
                || presets
                || requests
                || scope
                || fence_changed
                || demand.conversation,
            debug: debug_selection || fence_changed || demand.prompts || demand.debug,
            games: fence_changed,
        }
    }

    pub(super) fn administration(&self, api: &GuiPresenter) -> Update {
        let settings = self
            .previous
            .as_ref()
            .expect("observed inputs")
            .settings
            .clone();
        if settings.closed {
            return Update::AdminError(neuromita::settings::SettingsError::Stopped.to_string());
        }
        Update::Administration(Box::new(super::contracts::AdministrationSnapshot {
            settings,
            presets: api.presets.snapshot(),
            prompt_sets: self.prompt_sets.clone(),
        }))
    }
}

/// The inputs noticed before an asynchronous projection are not necessarily the
/// inputs that projection consumed. Retain the identity of the *published* read
/// model separately; a later owner notification may already be represented by it.
#[derive(Default)]
struct ConversationPublication {
    last: Option<ConversationVersion>,
}

struct ConversationVersion {
    origin: ChatOrigin,
    fence: neuromita::request::TimelineFence,
    settings: Arc<neuromita::settings::SettingsSnapshot>,
    requests_revision: u64,
    group: Option<(
        neuromita::presentation::ChatRoster,
        Option<neuromita::presentation::GroupTurn>,
    )>,
    state: neuromita::character::CharacterState,
    preset: Option<neuromita::settings::PresetId>,
    preset_name: Option<String>,
    model: Result<String, String>,
    preset_setup_required: bool,
    read_only: bool,
    hardcore: bool,
}

impl ConversationPublication {
    fn accepts(
        &mut self,
        origin: ChatOrigin,
        snapshot: &ConversationSnapshot,
        force: bool,
    ) -> bool {
        let next = ConversationVersion {
            origin,
            fence: neuromita::request::TimelineFence {
                at: snapshot.at,
                selection: snapshot.selection,
            },
            settings: snapshot.settings.clone(),
            requests_revision: snapshot.requests.revision,
            group: snapshot
                .group
                .as_ref()
                .map(|group| (group.roster, group.turn.clone())),
            state: snapshot.state.clone(),
            preset: snapshot.preset,
            preset_name: snapshot.preset_name.clone(),
            preset_setup_required: snapshot.preset_setup_required,
            read_only: snapshot.read_only,
            hardcore: snapshot.hardcore,
            model: snapshot
                .model
                .as_ref()
                .map(Clone::clone)
                .map_err(ToString::to_string),
        };
        // History, actionability, participants and accepted effects are immutable
        // for the same scope and Timeline fence. They need no second copy here.
        let changed = force
            || self.last.as_ref().is_none_or(|last| {
                last.origin != next.origin
                    || last.fence != next.fence
                    || !Arc::ptr_eq(&last.settings, &next.settings)
                    || last.requests_revision != next.requests_revision
                    || last.group != next.group
                    || last.state != next.state
                    || last.preset != next.preset
                    || last.preset_name != next.preset_name
                    || last.model != next.model
                    || last.preset_setup_required != next.preset_setup_required
                    || last.read_only != next.read_only
                    || last.hardcore != next.hardcore
            });
        if changed {
            self.last = Some(next);
        }
        changed
    }
}

impl CoreViews {
    pub(super) async fn conversation(
        &mut self,
        api: &GuiPresenter,
        scope: ChatScope,
        force: bool,
    ) -> Option<Update> {
        let origin = ChatOrigin {
            character: scope.selection.character,
            selection_revision: scope.selection.revision,
        };
        #[cfg(feature = "rune-ui")]
        let result = api
            .conversation
            .snapshot_scope(scope, api.speech_chat.group_snapshot())
            .await;
        #[cfg(not(feature = "rune-ui"))]
        let result = api.conversation.snapshot(scope.selection.character).await;
        match result {
            Ok(snapshot) => self
                .conversation
                .accepts(origin, &snapshot, force)
                .then(|| Update::Snapshot(origin, Box::new(snapshot))),
            Err(error) => {
                self.conversation.last = None;
                Some(Update::ChatError(origin, error.to_string()))
            }
        }
    }
}

pub(super) async fn character_debug_snapshot(api: &GuiPresenter, character: CharacterId) -> Update {
    let result = neuromita::presentation::project_character_debug(
        &api.characters,
        api.settings.as_ref(),
        api.prompts.as_deref(),
        character,
    )
    .await;
    match result {
        Ok(fields) => Update::CharacterDebug {
            character,
            fields,
            error: None,
        },
        Err(error) => Update::CharacterDebug {
            character,
            fields: Vec::new(),
            error: Some(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::{
        app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
        generation::{
            GenerationPreset, GenerationProvider, ProviderTemplate, ResponseGenerator,
            gemini::{GeminiProvider, GeminiTemplate, GenerationSettings},
        },
    };
    use std::{cell::RefCell, num::NonZeroUsize, time::Duration};

    #[test]
    fn core_views_follow_inputs_without_command_refresh() {
        use neuromita::{
            presentation::{ChatRoster, ChatSelection},
            request::TimelineFence,
            settings::{AppSettings, PersistenceState, SettingsSnapshot},
            timeline::{ContextAnchor, selection::TimelineSelection},
        };
        let character = CharacterId::Crazy;
        let branch = uuid::Uuid::new_v4();
        let mut fence = TimelineFence {
            at: ContextAnchor {
                branch_id: branch,
                through: 0,
            },
            selection: TimelineSelection {
                branch_id: neuromita::timeline::domain::BranchId(branch),
                generation: 0,
            },
        };
        let mut inputs = CoreViewInputs {
            settings: Arc::new(SettingsSnapshot {
                closed: false,
                revision: 0,
                values: AppSettings::initial_profile(),
                persisted_revision: Some(0),
                persistence: PersistenceState::Saved(0),
            }),
            presets_revision: 0,
            requests_revision: 0,
            scope: ChatScope {
                selection: ChatSelection {
                    character,
                    revision: 0,
                },
                roster: ChatRoster::single(character),
            },
            group: None,
            debug_character: character,
        };
        let mut views = CoreViews::default();
        let initial = views.advance(
            inputs.clone(),
            ViewDemand::default(),
            || Ok(fence),
            Vec::new,
        );
        assert!(
            initial.settings
                && initial.administration
                && initial.conversation
                && initial.debug
                && initial.games
        );
        let no_change = views.advance(
            inputs.clone(),
            ViewDemand {
                timeline: true,
                ..Default::default()
            },
            || Ok(fence),
            || panic!("unrelated command must not scan prompts"),
        );
        assert!(
            !no_change.settings
                && !no_change.administration
                && !no_change.conversation
                && !no_change.debug
                && !no_change.games
        );
        inputs.requests_revision += 1;
        let request = views.advance(
            inputs.clone(),
            ViewDemand::default(),
            || panic!("request progress must not read the timeline fence"),
            || panic!("request progress must not scan prompts"),
        );
        assert!(
            request.conversation && !request.administration && !request.debug && !request.games
        );
        inputs.presets_revision += 1;
        Arc::make_mut(&mut inputs.settings).revision += 1;
        let combined = views.advance(
            inputs.clone(),
            ViewDemand::default(),
            || panic!("settings and presets do not need a timeline read"),
            || panic!("unrelated settings must not scan prompts"),
        );
        assert!(
            combined.settings
                && combined.administration
                && combined.conversation
                && combined.debug
                && !combined.games
        );
        fence.at.through += 1;
        let timeline = views.advance(
            inputs.clone(),
            ViewDemand {
                timeline: true,
                ..Default::default()
            },
            || Ok(fence),
            || panic!("timeline write must not scan prompts"),
        );
        assert!(
            timeline.conversation && timeline.debug && timeline.games && !timeline.administration
        );
        let refresh = views.advance(
            inputs.clone(),
            ViewDemand {
                conversation: true,
                ..Default::default()
            },
            || panic!("unchanged fence"),
            || panic!("conversation refresh must not scan prompts"),
        );
        assert!(
            refresh.conversation && !refresh.administration && !refresh.debug && !refresh.games
        );
        inputs.debug_character = CharacterId::Kind;
        let debug = views.advance(
            inputs,
            ViewDemand::default(),
            || panic!("debug selection must not read the conversation fence"),
            || panic!("debug selection must not scan prompts"),
        );
        assert!(debug.debug && !debug.conversation && !debug.administration && !debug.games);
    }

    #[test]
    fn conversation_publication_uses_actual_snapshot_not_pre_projection_versions() {
        use neuromita::{
            presentation::ChatModel,
            settings::{AppSettings, PersistenceState, SettingsSnapshot},
            timeline::{ContextAnchor, domain::BranchId, selection::TimelineSelection},
        };
        let character = CharacterId::Crazy;
        let origin = ChatOrigin {
            character,
            selection_revision: 0,
        };
        let mut snapshot = ConversationSnapshot {
            group: None,
            read_only: false,
            hardcore: false,
            character,
            at: ContextAnchor {
                branch_id: uuid::Uuid::nil(),
                through: 0,
            },
            selection: TimelineSelection {
                branch_id: BranchId(uuid::Uuid::nil()),
                generation: 1,
            },
            state: Default::default(),
            messages: Default::default(),
            actionable_messages: Default::default(),
            participants: Default::default(),
            accepted_replies: Default::default(),
            latest_usage: None,
            requests: Arc::new(ChatModel {
                closed: false,
                revision: 0,
                requests: vec![],
                discovery_error: None,
            }),
            settings: Arc::new(SettingsSnapshot {
                closed: false,
                revision: 0,
                values: AppSettings::initial_profile(),
                persisted_revision: None,
                persistence: PersistenceState::Pending,
            }),
            preset: Default::default(),
            preset_name: None,
            model: Ok("model".into()),
            preset_setup_required: false,
        };
        let mut publication = ConversationPublication::default();
        let pending = snapshot.settings.clone();
        // Persistence may finish after the observation captured Pending but before the
        // actual conversation snapshot is built. That first snapshot already has Saved.
        let settings = Arc::make_mut(&mut snapshot.settings);
        settings.persisted_revision = Some(0);
        settings.persistence = PersistenceState::Saved(0);
        assert!(!Arc::ptr_eq(&pending, &snapshot.settings));
        assert!(publication.accepts(origin, &snapshot, false));
        assert!(!publication.accepts(origin, &snapshot, false));
        // A genuine new owner value, request tick, fence, metadata or selection still publishes.
        Arc::make_mut(&mut snapshot.settings).revision += 1;
        assert!(publication.accepts(origin, &snapshot, false));
        Arc::make_mut(&mut snapshot.requests).revision += 1;
        assert!(publication.accepts(origin, &snapshot, false));
        snapshot.at.through += 1;
        assert!(publication.accepts(origin, &snapshot, false));
        snapshot.model = Ok("changed model".into());
        assert!(publication.accepts(origin, &snapshot, false));
        let other = ChatOrigin {
            character,
            selection_revision: 1,
        };
        assert!(publication.accepts(other, &snapshot, false));
        assert!(!publication.accepts(other, &snapshot, false));
        assert!(publication.accepts(other, &snapshot, true));
        assert!(!publication.accepts(other, &snapshot, false));
    }

    #[tokio::test]
    async fn direct_views_publish_connection_changes_without_unrelated_snapshots() {
        let _serial = crate::CORE_TEST_MUTEX.lock().await;
        let count = NonZeroUsize::new(32).unwrap();
        let preset = GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::new(
                "http://127.0.0.1:1",
                "fixture",
                "fixture",
                GenerationSettings::new(0.7, 512, Duration::from_secs(10)).unwrap(),
            )
            .unwrap(),
        ));
        let generator = ResponseGenerator::new([
            Arc::new(GeminiProvider::new().unwrap()) as Arc<dyn GenerationProvider>
        ])
        .unwrap();
        let app = ApplicationLifecycle::start(ApplicationConfig::minimal(
            preset,
            generator,
            RuntimeLimits {
                request_queue: count,
                discovery_buffer: count,
                character_commands: count,
                presenter_updates: count,
                retained_finished: count,
            },
            "127.0.0.1:0".parse().unwrap(),
        ))
        .await
        .unwrap();
        let mut views = DirectViews::new(app.presenter());
        let initial = RefCell::new(Vec::new());
        views.initial(&|update| initial.borrow_mut().push(update));
        let initial = initial.into_inner();
        assert_eq!(initial.len(), 4);
        assert!(matches!(&initial[0], Update::Releases(_)));
        assert!(
            matches!(&initial[1], Update::Connections(snapshot) if Arc::ptr_eq(snapshot, &app.server().snapshot()))
        );
        assert!(matches!(&initial[2], Update::SpeechSessionStatus(_)));
        assert!(matches!(&initial[3], Update::RuntimeStatus(_)));
        views.sample_runtime(&|_| panic!("unchanged status must not publish twice"));
        let client = tokio::net::TcpStream::connect(app.server().address())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match views.changed().await.unwrap() {
                    Update::Connections(snapshot) if snapshot.connected_clients == 1 => break,
                    Update::Connections(_) => {}
                    _ => panic!("connection notification must not refresh another view"),
                }
            }
        })
        .await
        .unwrap();
        drop(client);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match views.changed().await.unwrap() {
                    Update::Connections(snapshot) if snapshot.connected_clients == 0 => break,
                    Update::Connections(_) => {}
                    _ => panic!("disconnection notification must not refresh another view"),
                }
            }
        })
        .await
        .unwrap();
        app.shutdown().await.unwrap();
    }
}

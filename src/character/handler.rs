use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use thiserror::Error;
use tokio::{
    sync::{Notify, mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[cfg(test)]
use crate::timeline::domain::ActorKey;

use super::{
    CharacterContext, CharacterConversationView, CharacterId, CharacterState, CharacterView,
    model::{Character, GenerationFocus, ReactionCause},
};
use crate::{
    character::memory_access::{
        CharacterMemorySnapshot, MemoryEditResult, edit_memory_with_capacity, read_memory_snapshot,
    },
    character::portable_access::{
        CharacterPortableResult, CharacterPortableSnapshot, import_portable_snapshot,
        read_portable_snapshot,
    },
    character::variables_access::{
        CharacterVariablesSnapshot, edit_variables_snapshot, read_variables_snapshot,
    },
    games::{
        GameError, GameExpectation, GameId, GamePolicy, GameReceipt, GameReply, GameSlot,
        InviteCause, PendingInvite, ReactionInvite, UserGameCommand, seabattle::Side as GameSide,
    },
    identity::{RequestId, SessionId},
    interaction::{TurnIntent, UserInput},
    memory::MemoryCommand,
    settings::{RemindersSettings, SettingsOwner},
    timeline::domain::{AppliedEffect, CharacterBehavior, CharacterOwner},
    timeline::reminder::{ReminderProjection, prompt_reminders_at, resolve_requests},
    timeline::{
        ContextAnchor, ContextCaptureError, ContextPosition, EventId, GeneratedReply,
        SessionTimeline,
        conversation::ConversationAudience,
        selection::{TimelineAdmission, TimelineTurn},
    },
    turn::{ResponseEffect, ResponseSegment, TurnProposal},
    voice::AudioArtifact,
};

pub(crate) trait UnityConnectionPresence: Send + Sync {
    fn is_connected(&self) -> bool;
}

/// Live start permissions sampled by the character owner at admission.
#[derive(Clone)]
pub(crate) struct GameStartGate {
    pub(crate) settings: Arc<crate::settings::SettingsOwner>,
    pub(crate) unity_presence: Option<Arc<dyn UnityConnectionPresence>>,
}

impl GameStartGate {
    pub(crate) fn check(&self, game: GameId) -> Result<(), GameError> {
        let permissions = self
            .settings
            .snapshot::<crate::settings::MinigameSettings>()
            .map_err(|_| GameError::Unavailable)?
            .value;
        let connected = self
            .unity_presence
            .as_ref()
            .is_some_and(|presence| presence.is_connected());
        if permissions.permits_start(game, connected) {
            Ok(())
        } else if permissions.permits_start(game, false) && connected {
            Err(GameError::UnityConnected)
        } else {
            Err(GameError::Disabled)
        }
    }
}

/// Runtime coupling that lets an accepted reply commit reminder effects and
/// wake the owned scheduler without a second schedule authority.
#[derive(Clone)]
pub(crate) struct ReminderBridge {
    pub(crate) settings: Arc<SettingsOwner>,
    pub(crate) wake: Arc<Notify>,
    pub(crate) clock: Arc<dyn crate::reminder_contract::Clock>,
}

#[derive(Debug, Clone, Error)]
pub enum CharacterError {
    #[error("character owner is unavailable")]
    Unavailable,
    #[error("character state changed since context preparation")]
    StaleState,
    #[error("invalid character memory operation: {0}")]
    InvalidMemory(&'static str),
    #[error("invalid character variable operation: {0}")]
    InvalidVariables(&'static str),
    #[error("character operation failed: {0}")]
    Internal(String),
    #[error("invalid mini-game command: {0}")]
    InvalidGame(GameError),
    #[error("character owner does not match the active timeline")]
    OwnerMismatch,
}

#[derive(Debug, Clone)]
pub struct AcceptedResponse {
    pub text: Arc<str>,
    pub segments: Arc<[ResponseSegment]>,
    pub effects: Arc<[AppliedEffect]>,
    pub state_after: CharacterState,
    pub event_id: EventId,
    pub context: ContextAnchor,
    pub audio: Option<AudioArtifact>,
    /// Follow-up reaction requested by an accepted match action.
    pub game_invite: Option<ReactionInvite>,
    pub player_access: Option<crate::relationships::PlayerAccess>,
}

#[derive(Debug, Clone)]
pub(crate) struct AcceptanceContext {
    pub retrieved_facts: Vec<crate::memory::MemoryId>,
    pub anchor: ContextAnchor,
    pub intent: TurnIntent,
    pub state_revision: u64,
    pub turn: TimelineTurn,
    pub game: Option<EventId>,
    pub game_guard: Option<EventId>,
    /// Reject changes to the evidence available to this observer during generation.
    pub require_current_history: bool,
    pub player_relationship: Option<crate::relationships::PlayerProjection>,
    pub memory_capacity: Option<crate::memory::EvictionPolicy>,
}

enum Command {
    Context {
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
        admission: TimelineAdmission,
        reply: oneshot::Sender<Result<CharacterContext, CharacterError>>,
    },
    Accept {
        request: RequestId,
        context: Box<AcceptanceContext>,
        proposed: TurnProposal,
        audience: ConversationAudience,
        reply: oneshot::Sender<Result<AcceptedResponse, CharacterError>>,
    },
    State(oneshot::Sender<Result<CharacterState, CharacterError>>),
    DebugVariables(
        oneshot::Sender<
            Result<std::collections::BTreeMap<String, serde_json::Value>, CharacterError>,
        >,
    ),
    MemorySnapshot(oneshot::Sender<Result<CharacterMemorySnapshot, CharacterError>>),
    VariableSnapshot(oneshot::Sender<Result<CharacterVariablesSnapshot, CharacterError>>),
    PortableSnapshot(oneshot::Sender<Result<CharacterPortableSnapshot, CharacterError>>),
    ImportPortable {
        expected: CharacterPortableSnapshot,
        commands: Vec<MemoryCommand>,
        variables: std::collections::BTreeMap<String, serde_json::Value>,
        reply: oneshot::Sender<Result<CharacterPortableResult, CharacterError>>,
    },
    ImportVariables {
        expected: CharacterVariablesSnapshot,
        values: std::collections::BTreeMap<String, serde_json::Value>,
        reply: oneshot::Sender<Result<CharacterVariablesSnapshot, CharacterError>>,
    },
    EditMemory {
        capacity: Option<crate::memory::EvictionPolicy>,
        expected: CharacterMemorySnapshot,
        commands: Vec<MemoryCommand>,
        reply: oneshot::Sender<Result<MemoryEditResult, CharacterError>>,
    },
    InitializeAndPrepare {
        scope: Option<crate::identity::HardcoreTurnScope>,
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
        admission: TimelineAdmission,
        commands: Vec<MemoryCommand>,
        reply: oneshot::Sender<Result<(CharacterContext, bool), CharacterError>>,
    },
    View {
        at: ContextAnchor,
        reply: oneshot::Sender<Result<CharacterView, CharacterError>>,
    },
    ConversationView {
        at: ContextAnchor,
        reply: oneshot::Sender<Result<CharacterConversationView, CharacterError>>,
    },
    Observe {
        input: UserInput,
        reply: oneshot::Sender<Result<EventId, CharacterError>>,
    },
    Game {
        command: UserGameCommand,
        expected: GameExpectation,
        reply: oneshot::Sender<Result<GameReply, CharacterError>>,
    },
    GameView {
        reply: oneshot::Sender<Result<GameReceipt, CharacterError>>,
    },
}

#[derive(Clone)]
pub struct CharacterHandle {
    exact_scope: Option<crate::identity::HardcoreTurnScope>,
    owner: CharacterOwner,
    commands: mpsc::Sender<Command>,
    memory_updates: watch::Receiver<u64>,
}

impl CharacterHandle {
    pub(crate) fn owner(&self) -> CharacterOwner {
        self.owner
    }

    pub(crate) fn memory_updates(&self) -> watch::Receiver<u64> {
        self.memory_updates.clone()
    }

    pub async fn memories(&self) -> Result<CharacterMemorySnapshot, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::MemorySnapshot(reply))
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn user_variables(&self) -> Result<CharacterVariablesSnapshot, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::VariableSnapshot(reply))
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn portable_snapshot(&self) -> Result<CharacterPortableSnapshot, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::PortableSnapshot(reply))
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn import_portable(
        &self,
        expected: CharacterPortableSnapshot,
        commands: Vec<MemoryCommand>,
        variables: std::collections::BTreeMap<String, serde_json::Value>,
    ) -> Result<CharacterPortableResult, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::ImportPortable {
                expected,
                commands,
                variables,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn import_variables(
        &self,
        expected: CharacterVariablesSnapshot,
        values: std::collections::BTreeMap<String, serde_json::Value>,
    ) -> Result<CharacterVariablesSnapshot, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::ImportVariables {
                expected,
                values,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn edit_memories(
        &self,
        expected: CharacterMemorySnapshot,
        commands: Vec<MemoryCommand>,
    ) -> Result<MemoryEditResult, CharacterError> {
        self.edit_memories_with_capacity(expected, commands, None)
            .await
    }

    pub(crate) async fn edit_memories_with_capacity(
        &self,
        expected: CharacterMemorySnapshot,
        commands: Vec<MemoryCommand>,
        capacity: Option<crate::memory::EvictionPolicy>,
    ) -> Result<MemoryEditResult, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::EditMemory {
                capacity,
                expected,
                commands,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    /// Atomically applies a request's typed character-memory initialization and
    /// captures the resulting Timeline context with a freshly validated epoch.
    /// The operation receives no templates or DSL instructions.
    pub(crate) async fn initialize_and_prepare(
        &self,
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
        admission: TimelineAdmission,
        commands: Vec<MemoryCommand>,
    ) -> Result<(CharacterContext, bool), CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::InitializeAndPrepare {
                scope: self.exact_scope.clone(),
                request,
                guidance,
                intent,
                at,
                admission,
                commands,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn debug_variables(
        &self,
    ) -> Result<std::collections::BTreeMap<String, serde_json::Value>, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::DebugVariables(reply))
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn state(&self) -> Result<CharacterState, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::State(reply))
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub async fn get_context(&self, at: ContextAnchor) -> Result<CharacterView, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::View { at, reply })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }
    pub(crate) async fn conversation_view(
        &self,
        at: ContextAnchor,
    ) -> Result<CharacterConversationView, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::ConversationView { at, reply })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }
    pub async fn observe(&self, input: UserInput) -> Result<EventId, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::Observe { input, reply })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    /// Typed owner command for the character's own mini-game.
    pub async fn game(&self, command: UserGameCommand) -> Result<GameReply, CharacterError> {
        self.game_with_expectation(command, GameExpectation::Any)
            .await
    }

    pub(crate) async fn game_with_expectation(
        &self,
        command: UserGameCommand,
        expected: GameExpectation,
    ) -> Result<GameReply, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::Game {
                command,
                expected,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    /// Read-only snapshot of the character's own match, if it still belongs
    /// to the selected timeline branch.
    pub async fn game_view(&self) -> Result<GameReceipt, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::GameView { reply })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub(crate) async fn prepare(
        &self,
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
        admission: TimelineAdmission,
    ) -> Result<CharacterContext, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::Context {
                request,
                guidance,
                intent,
                at,
                admission,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }

    pub(crate) async fn accept(
        &self,
        request: RequestId,
        context: AcceptanceContext,
        proposed: TurnProposal,
        audience: ConversationAudience,
    ) -> Result<AcceptedResponse, CharacterError> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::Accept {
                request,
                context: Box::new(context),
                proposed,
                audience,
                reply,
            })
            .await
            .map_err(|_| CharacterError::Unavailable)?;
        receive.await.map_err(|_| CharacterError::Unavailable)?
    }
}

#[derive(Clone)]
pub(crate) struct CharacterRegistry {
    pub(crate) memory_projection: crate::timeline::memory_expiry::SharedMemoryProjection,
    timeline: Arc<Mutex<SessionTimeline>>,
    active: Arc<Mutex<PrimaryHandles>>,
    runtime: tokio::runtime::Handle,
    tasks: TaskTracker,
    stop: CancellationToken,
    capacity: usize,
    reminders: Option<ReminderBridge>,
    policy: GamePolicy,
    game_start: Option<GameStartGate>,
}

#[derive(Default)]
struct PrimaryHandles {
    session: Option<SessionId>,
    by_template: HashMap<CharacterId, CharacterHandle>,
}

impl CharacterRegistry {
    #[cfg(test)]
    pub(crate) fn spawn(
        timeline: Arc<Mutex<SessionTimeline>>,
        stop: CancellationToken,
        capacity: usize,
    ) -> (Self, Vec<JoinHandle<()>>) {
        Self::spawn_inner(
            timeline,
            stop,
            capacity,
            Duration::from_secs(60),
            None,
            GamePolicy::default(),
            None,
        )
    }

    pub(crate) fn spawn_personal(
        timeline: Arc<Mutex<SessionTimeline>>,
        stop: CancellationToken,
        capacity: usize,
        policy: GamePolicy,
    ) -> (Self, Vec<JoinHandle<()>>) {
        Self::spawn_inner(
            timeline,
            stop,
            capacity,
            Duration::from_secs(60),
            None,
            policy,
            None,
        )
    }

    pub(crate) fn spawn_with_reminders(
        timeline: Arc<Mutex<SessionTimeline>>,
        stop: CancellationToken,
        capacity: usize,
        reminders: ReminderBridge,
        policy: GamePolicy,
        game_start: GameStartGate,
    ) -> (Self, Vec<JoinHandle<()>>) {
        Self::spawn_inner(
            timeline,
            stop,
            capacity,
            Duration::from_secs(60),
            Some(reminders),
            policy,
            Some(game_start),
        )
    }

    pub(crate) fn now_unix_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    #[cfg(test)]
    pub(crate) fn spawn_with_maintenance_interval(
        timeline: Arc<Mutex<SessionTimeline>>,
        stop: CancellationToken,
        capacity: usize,
        interval: Duration,
    ) -> (Self, Vec<JoinHandle<()>>) {
        Self::spawn_inner(
            timeline,
            stop,
            capacity,
            interval,
            None,
            GamePolicy::default(),
            None,
        )
    }

    fn spawn_inner(
        timeline: Arc<Mutex<SessionTimeline>>,
        stop: CancellationToken,
        capacity: usize,
        interval: Duration,
        reminders: Option<ReminderBridge>,
        policy: GamePolicy,
        game_start: Option<GameStartGate>,
    ) -> (Self, Vec<JoinHandle<()>>) {
        assert!(
            !interval.is_zero(),
            "memory maintenance interval must be positive"
        );
        let projection = crate::timeline::memory_expiry::SharedMemoryProjection::default();
        {
            let mut locked = timeline.lock().expect("timeline lock poisoned");
            projection
                .expire(&mut locked, Self::now_unix_ms())
                .expect("memory expiration maintenance must commit at startup");
        }
        let registry = Self {
            memory_projection: projection.clone(),
            timeline: Arc::clone(&timeline),
            active: Arc::new(Mutex::new(PrimaryHandles::default())),
            runtime: tokio::runtime::Handle::current(),
            tasks: TaskTracker::new(),
            stop: stop.clone(),
            capacity,
            reminders,
            policy,
            game_start,
        };
        drop(
            registry
                .refresh()
                .expect("the active session must have primary actors"),
        );
        let character_tasks = registry.tasks.clone();
        let maintenance = tokio::spawn(async move {
            let mut timer = tokio::time::interval(interval);
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            timer.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = timer.tick() => {
                        let result = {
                            let mut timeline = timeline.lock().expect("timeline lock poisoned");
                            projection.expire(&mut timeline, Self::now_unix_ms())
                        };
                        if let Err(error) = result {
                            tracing::warn!(%error, "periodic memory expiration pass failed");
                        }
                    }
                }
            }
            character_tasks.close();
            character_tasks.wait().await;
        });
        (registry, vec![maintenance])
    }

    fn refresh(&self) -> Result<std::sync::MutexGuard<'_, PrimaryHandles>, CharacterError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| CharacterError::Unavailable)?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| CharacterError::Unavailable)?;
        if self.stop.is_cancelled() {
            return Err(CharacterError::Unavailable);
        }
        let session = timeline.session();
        if active.session != Some(session) {
            let owners = timeline
                .owners()
                .map_err(|error| CharacterError::Internal(error.to_string()))?;
            let mut by_template = HashMap::new();
            for id in CharacterId::ALL {
                let owner = owners
                    .iter()
                    .find(|owner| owner.is_primary() && owner.template() == id)
                    .copied()
                    .ok_or(CharacterError::OwnerMismatch)?;
                let (commands, receive) = mpsc::channel(self.capacity);
                let mut character = Character::create(id);
                character.state = state_at(&timeline, id, timeline.anchor())?;
                let handler = CharacterHandler::new(
                    owner,
                    character,
                    Arc::clone(&self.timeline),
                    self.policy,
                    self.game_start.clone(),
                    self.reminders.clone(),
                );
                let memory_updates = timeline.observe_memory_changes(id);
                by_template.insert(
                    id,
                    CharacterHandle {
                        owner,
                        commands,
                        memory_updates,
                        exact_scope: None,
                    },
                );
                self.tasks
                    .spawn_on(handler.run(receive, self.stop.clone()), &self.runtime);
            }
            *active = PrimaryHandles {
                session: Some(session),
                by_template,
            };
        }
        Ok(active)
    }

    pub(crate) fn for_request(
        &self,
        id: CharacterId,
        scope: Option<&crate::game_context::HardcoreTurnScope>,
    ) -> Option<CharacterHandle> {
        let Some(scope) = scope else {
            return self.get(id);
        };
        let instance = self
            .timeline
            .lock()
            .ok()?
            .for_game_scope(id, Some(scope))
            .ok()?;
        let Some((owner, timeline)) = instance else {
            let mut handle = self.get(id)?;
            handle.exact_scope = Some(scope.clone());
            return Some(handle);
        };
        if self.stop.is_cancelled() || owner.template() != id || owner.is_primary() {
            return None;
        }
        let mut character = Character::create(id);
        character.state = state_at(&timeline, id, timeline.anchor()).ok()?;
        let memory_updates = timeline.observe_memory_changes(id);
        let handler = CharacterHandler::new(
            owner,
            character,
            Arc::new(Mutex::new(timeline)),
            self.policy,
            self.game_start.clone(),
            None,
        );
        let (commands, receive) = mpsc::channel(self.capacity);
        self.tasks
            .spawn_on(handler.run(receive, self.stop.clone()), &self.runtime);
        Some(CharacterHandle {
            owner,
            commands,
            memory_updates,
            exact_scope: Some(scope.clone()),
        })
    }

    pub(crate) fn exact_owner_current(
        &self,
        owner: CharacterOwner,
        scope: &crate::game_context::HardcoreTurnScope,
    ) -> bool {
        let Ok(timeline) = self.timeline.lock() else {
            return false;
        };
        if timeline.session() != owner.session() || scope.character_id != owner.template() {
            return false;
        }
        match timeline.for_game_scope(owner.template(), Some(scope)) {
            Ok(Some((current, _))) => current == owner,
            Ok(None) => owner.is_primary(),
            Err(_) => false,
        }
    }

    pub(crate) async fn wait_for_actor_change(
        &self,
        owner: CharacterOwner,
        scope: &crate::game_context::HardcoreTurnScope,
    ) {
        let mut changes = match self.timeline.lock() {
            Ok(timeline) => timeline.observe_memory_changes(owner.template()),
            Err(_) => return,
        };
        while self.exact_owner_current(owner, scope) {
            if changes.changed().await.is_err() {
                break;
            }
        }
    }

    pub(crate) fn get(&self, id: CharacterId) -> Option<CharacterHandle> {
        let handle = self.refresh().ok()?.by_template.get(&id).cloned()?;
        debug_assert_eq!(handle.owner().template(), id);
        Some(handle)
    }

    #[cfg(test)]
    pub(crate) fn get_by_key(
        &self,
        key: crate::timeline::domain::ActorKey,
    ) -> Option<CharacterHandle> {
        self.refresh()
            .ok()?
            .by_template
            .values()
            .find(|handle| handle.owner().key() == key)
            .cloned()
    }
}

struct InitialTurn<'scope> {
    request: RequestId,
    guidance: Arc<str>,
    intent: TurnIntent,
    at: ContextPosition,
    admission: TimelineAdmission,
    scope: Option<&'scope crate::identity::HardcoreTurnScope>,
}

struct CharacterHandler {
    owner: CharacterOwner,
    character: Character,
    timeline: Arc<Mutex<SessionTimeline>>,
    policy: GamePolicy,
    game_start: Option<GameStartGate>,
    reminders: Option<ReminderBridge>,
}

impl CharacterHandler {
    fn new(
        owner: CharacterOwner,
        character: Character,
        timeline: Arc<Mutex<SessionTimeline>>,
        policy: GamePolicy,
        game_start: Option<GameStartGate>,
        reminders: Option<ReminderBridge>,
    ) -> Self {
        debug_assert_eq!(character.id, owner.template());
        Self {
            owner,
            character,
            timeline,
            policy,
            game_start,
            reminders,
        }
    }

    #[cfg(test)]
    fn for_character(
        character: Character,
        timeline: Arc<Mutex<SessionTimeline>>,
        policy: GamePolicy,
        game_start: Option<GameStartGate>,
        reminders: Option<ReminderBridge>,
    ) -> Self {
        let owner = timeline
            .lock()
            .expect("timeline lock poisoned")
            .owners()
            .expect("actor bindings must load")
            .into_iter()
            .find(|owner| owner.is_primary() && owner.template() == character.id)
            .expect("session must own a primary actor for every template");
        Self::new(owner, character, timeline, policy, game_start, reminders)
    }

    fn assert_owner(&self, timeline: &SessionTimeline) -> Result<(), CharacterError> {
        if timeline.session() != self.owner.session() || self.character.id != self.owner.template()
        {
            return Err(CharacterError::OwnerMismatch);
        }
        Ok(())
    }

    fn assert_owner_turn(
        &self,
        timeline: &SessionTimeline,
        turn: TimelineTurn,
    ) -> Result<(), CharacterError> {
        self.assert_owner(timeline)?;
        if turn.character != self.owner.template() || turn.owner != self.owner.key() {
            return Err(CharacterError::OwnerMismatch);
        }
        Ok(())
    }

    fn check_game_start(&self, game: GameId) -> Result<(), CharacterError> {
        if !self.policy.enabled {
            return Err(CharacterError::InvalidGame(GameError::Disabled));
        }
        if let Some(gate) = &self.game_start {
            gate.check(game).map_err(CharacterError::InvalidGame)?;
        }
        Ok(())
    }

    async fn run(mut self, mut commands: mpsc::Receiver<Command>, stop: CancellationToken) {
        loop {
            let command = tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                command = commands.recv() => match command { Some(command) => command, None => break },
            };
            match command {
                Command::Context {
                    request,
                    guidance,
                    intent,
                    at,
                    admission,
                    reply,
                } => {
                    let _ =
                        reply.send(self.context_admitted(request, guidance, intent, at, admission));
                }
                Command::Accept {
                    request,
                    context,
                    proposed,
                    audience,
                    reply,
                } => {
                    let _ = reply.send(self.accept(request, *context, proposed, audience));
                }
                Command::MemorySnapshot(reply) => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|timeline| {
                            self.assert_owner(&timeline)?;
                            read_memory_snapshot(&timeline, self.character.id)
                                .map_err(|error| CharacterError::Internal(error.to_string()))
                        });
                    let _ = reply.send(result);
                }
                Command::VariableSnapshot(reply) => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|timeline| {
                            self.assert_owner(&timeline)?;
                            read_variables_snapshot(&timeline, self.character.id)
                                .map_err(|error| CharacterError::Internal(error.to_string()))
                        });
                    let _ = reply.send(result);
                }
                Command::PortableSnapshot(reply) => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|timeline| {
                            self.assert_owner(&timeline)?;
                            read_portable_snapshot(&timeline, self.character.id)
                                .map_err(|error| CharacterError::Internal(error.to_string()))
                        });
                    let _ = reply.send(result);
                }
                Command::ImportPortable {
                    expected,
                    commands,
                    variables,
                    reply,
                } => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|mut timeline| {
                            self.assert_owner(&timeline)?;
                            import_portable_snapshot(
                                &mut timeline,
                                self.character.id,
                                &expected,
                                &commands,
                                &variables,
                            )
                            .map_err(|error| match error {
                                crate::timeline::domain::TimelineError::ConcurrentWrite => {
                                    CharacterError::StaleState
                                }
                                crate::timeline::domain::TimelineError::Invalid(reason) => {
                                    CharacterError::InvalidMemory(reason)
                                }
                                other => CharacterError::Internal(other.to_string()),
                            })
                        });
                    let _ = reply.send(result);
                }
                Command::ImportVariables {
                    expected,
                    values,
                    reply,
                } => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|mut timeline| {
                            self.assert_owner(&timeline)?;
                            timeline
                                .assert_sandbox_write()
                                .map_err(|error| CharacterError::Internal(error.to_string()))?;
                            edit_variables_snapshot(
                                &mut timeline,
                                self.character.id,
                                &expected,
                                &values,
                            )
                            .map_err(|error| match error {
                                crate::timeline::domain::TimelineError::ConcurrentWrite => {
                                    CharacterError::StaleState
                                }
                                crate::timeline::domain::TimelineError::Invalid(reason) => {
                                    CharacterError::InvalidVariables(reason)
                                }
                                other => CharacterError::Internal(other.to_string()),
                            })
                        });
                    let _ = reply.send(result);
                }
                Command::EditMemory {
                    capacity,
                    expected,
                    commands,
                    reply,
                } => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|mut timeline| {
                            self.assert_owner(&timeline)?;
                            timeline
                                .assert_sandbox_write()
                                .map_err(|error| CharacterError::Internal(error.to_string()))?;
                            edit_memory_with_capacity(
                                &mut timeline,
                                self.character.id,
                                &expected,
                                &commands,
                                capacity,
                            )
                            .map_err(|error| match error {
                                crate::timeline::domain::TimelineError::ConcurrentWrite => {
                                    CharacterError::StaleState
                                }
                                crate::timeline::domain::TimelineError::Invalid(reason) => {
                                    CharacterError::InvalidMemory(reason)
                                }
                                other => CharacterError::Internal(other.to_string()),
                            })
                        });
                    let _ = reply.send(result);
                }
                Command::InitializeAndPrepare {
                    scope,
                    request,
                    guidance,
                    intent,
                    at,
                    admission,
                    commands,
                    reply,
                } => {
                    let result = self.initialize_and_prepare(
                        InitialTurn {
                            request,
                            guidance,
                            intent,
                            at,
                            admission,
                            scope: scope.as_ref(),
                        },
                        &commands,
                    );
                    let _ = reply.send(result);
                }
                Command::DebugVariables(reply) => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|timeline| {
                            self.assert_owner(&timeline)?;
                            timeline
                                .character_debug_variables(self.character.id)
                                .map_err(|error| CharacterError::Internal(error.to_string()))
                        });
                    let _ = reply.send(result);
                }
                Command::State(reply) => {
                    let state = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|timeline| {
                            self.assert_owner(&timeline)?;
                            state_at(&timeline, self.character.id, timeline.anchor())
                        });
                    if let Ok(ref state) = state {
                        self.character.state = state.clone();
                    }
                    let _ = reply.send(state);
                }
                Command::View { at, reply } => {
                    let _ = reply.send(self.view(at));
                }
                Command::ConversationView { at, reply } => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|timeline| {
                            self.assert_owner(&timeline)?;
                            timeline
                                .inspect_conversation_at(self.character.id, at)
                                .map_err(CharacterError::Internal)
                        });
                    let _ = reply.send(result);
                }
                Command::Observe { input, reply } => {
                    let result = self
                        .timeline
                        .lock()
                        .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))
                        .and_then(|mut timeline| {
                            self.assert_owner(&timeline)?;
                            timeline
                                .observe(
                                    self.character.id,
                                    input.event_id(),
                                    Arc::clone(input.text()),
                                )
                                .map_err(CharacterError::Internal)
                        });
                    let _ = reply.send(result);
                }
                Command::Game {
                    command,
                    expected,
                    reply,
                } => {
                    let _ = reply.send(self.game_command_at(command, expected));
                }
                Command::GameView { reply } => {
                    let _ = reply.send(self.game_view());
                }
            }
        }
    }

    fn stale_preparation(
        &self,
        request: RequestId,
        stage: &'static str,
        reason: &'static str,
    ) -> CharacterError {
        tracing::warn!(target: "neuromita::diagnostics::context_preparation",
            request_id = %request, character = %self.character.id, stage, reason,
            "character context preparation invalidated");
        CharacterError::StaleState
    }

    fn preparation_timeline_reason(error: &crate::timeline::domain::TimelineError) -> &'static str {
        use crate::timeline::domain::TimelineError;

        match error {
            TimelineError::ConcurrentWrite => "concurrent_write",
            TimelineError::NotFound => "not_found",
            TimelineError::Conflict => "conflict",
            TimelineError::Invalid(_) => "invalid",
            TimelineError::Storage(_) => "storage",
            TimelineError::SnapshotPublicationUncertain { .. } => "snapshot_publication_uncertain",
        }
    }

    fn check_preparation_admission(
        &self,
        timeline: &SessionTimeline,
        admission: TimelineAdmission,
        request: RequestId,
        stage: &'static str,
    ) -> Result<(), CharacterError> {
        use crate::timeline::domain::TimelineError;

        timeline
            .assert_admission(self.character.id, admission)
            .map_err(|error| {
                // Refine only a rejected admission using local evidence, without rereading storage.
                let reason = match &error {
                    TimelineError::ConcurrentWrite
                        if timeline.selection() != admission.selection =>
                    {
                        "selection_changed"
                    }
                    TimelineError::ConcurrentWrite
                        if *timeline.observe_context_epoch(self.character.id).borrow()
                            != admission.context_epoch =>
                    {
                        "local_epoch_mismatch"
                    }
                    _ => Self::preparation_timeline_reason(&error),
                };
                self.stale_preparation(request, stage, reason)
            })
    }

    fn initialize_and_prepare(
        &mut self,
        initial: InitialTurn<'_>,
        commands: &[MemoryCommand],
    ) -> Result<(CharacterContext, bool), CharacterError> {
        let InitialTurn {
            request,
            guidance,
            intent,
            at,
            admission,
            scope,
        } = initial;
        let (updated_admission, applied) = {
            let mut timeline = self
                .timeline
                .lock()
                .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))?;
            self.assert_owner(&timeline)?;
            self.check_preparation_admission(
                &timeline,
                admission,
                request,
                "initialization_admission",
            )?;
            if !matches!(at, ContextPosition::Latest) {
                return Err(CharacterError::Internal(
                    "prompt initialization is not allowed at a historical anchor".into(),
                ));
            }
            let expected = read_memory_snapshot(&timeline, self.character.id)
                .map_err(|error| CharacterError::Internal(error.to_string()))?;
            let edit = super::memory_access::initialize_prompt_memory(
                &mut timeline,
                self.character.id,
                &expected,
                commands,
                scope,
            )
            .map_err(|error| match error {
                crate::timeline::domain::TimelineError::ConcurrentWrite => {
                    self.stale_preparation(request, "initialize_memory", "concurrent_write")
                }
                crate::timeline::domain::TimelineError::Invalid(reason) => {
                    CharacterError::InvalidMemory(reason)
                }
                other => CharacterError::Internal(other.to_string()),
            })?;
            let updated = timeline
                .admission(self.character.id, admission.selection)
                .map_err(|error| {
                    self.stale_preparation(
                        request,
                        "refresh_admission",
                        Self::preparation_timeline_reason(&error),
                    )
                })?;
            (updated, !edit.applied.is_empty())
        };
        let context = self.context_admitted(request, guidance, intent, at, updated_admission)?;
        Ok((context, applied))
    }

    #[cfg(test)]
    fn context(
        &mut self,
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
    ) -> Result<CharacterContext, CharacterError> {
        let admission = {
            let timeline = self.timeline.lock().expect("timeline mutex poisoned");
            timeline
                .admission(self.character.id, timeline.selection())
                .unwrap()
        };
        self.context_admitted(request, guidance, intent, at, admission)
    }

    fn context_admitted(
        &mut self,
        request: RequestId,
        guidance: Arc<str>,
        intent: TurnIntent,
        at: ContextPosition,
        admission: TimelineAdmission,
    ) -> Result<CharacterContext, CharacterError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))?;
        self.assert_owner(&timeline)?;
        self.check_preparation_admission(&timeline, admission, request, "context_admission")?;
        let captured =
            timeline
                .capture_context(self.character.id, at)
                .map_err(|error| match error {
                    ContextCaptureError::StaleKnowledge => {
                        self.stale_preparation(request, "capture_context", "stale_knowledge")
                    }
                    ContextCaptureError::Invalid(reason) => CharacterError::Internal(reason),
                })?;
        let anchor = captured.read_version.anchor;
        let game_guard = if anchor == timeline.anchor() {
            captured.game_token
        } else {
            timeline
                .game_at(self.character.id, timeline.anchor())
                .map_err(CharacterError::Internal)?
                .1
        };
        let state = captured.state;
        let working_state = captured.working_state;
        let now = CharacterRegistry::now_unix_ms();
        let memories = captured.memories.generation_at(now);
        let memory_relations = captured.memories.relations_at(now);
        let memory_islands = captured.memories.islands_at(now);
        let reminders = match &self.reminders {
            Some(_) => prompt_reminders_at(&timeline, anchor, self.character.id)
                .map_err(|error| CharacterError::Internal(error.to_string()))?,
            None => Vec::new(),
        };
        let reaction = match intent {
            TurnIntent::Reply(event) | TurnIntent::React(event) => Some(
                captured
                    .known
                    .iter()
                    .find(|item| item.fact.draft.id == event)
                    .ok_or_else(|| {
                        CharacterError::Internal("cause not known at captured context".into())
                    })?
                    .fact
                    .clone(),
            ),
            TurnIntent::Initiate => None,
        }
        .map(|fact| ReactionCause {
            event_id: fact.draft.id,
            kind: fact.draft.kind,
            description: fact
                .draft
                .payload
                .get("content")
                .and_then(serde_json::Value::as_str)
                .map(Arc::from),
        });
        let turn = timeline
            .capture_turn(
                self.character.id,
                match intent {
                    TurnIntent::Reply(id) | TurnIntent::React(id) => Some(id),
                    TurnIntent::Initiate => None,
                },
                anchor,
            )
            .map_err(|error| CharacterError::Internal(error.to_string()))?;
        timeline.assert_turn(turn).map_err(|error| {
            self.stale_preparation(
                request,
                "assert_turn",
                Self::preparation_timeline_reason(&error),
            )
        })?;
        let variables = std::collections::BTreeMap::from([
            (
                "CHARACTER_ID".to_owned(),
                serde_json::json!(self.character.id.to_string()),
            ),
            (
                "CURRENT_INPUT".to_owned(),
                serde_json::json!(guidance.as_ref()),
            ),
            ("attitude".to_owned(), serde_json::json!(state.attitude)),
            ("boredom".to_owned(), serde_json::json!(state.boredom)),
            ("stress".to_owned(), serde_json::json!(state.stress)),
            (
                "ACCEPTED_REPLIES".to_owned(),
                serde_json::json!(state.accepted_replies),
            ),
        ]);
        let mut variables = variables;
        variables.extend(captured.variables.clone());
        let mut player_relationship = crate::relationships::project(
            &captured.known,
            &captured.view,
            turn.owner,
            crate::relationships::IslandSource::active(&captured.memories, now),
        )
        .map_err(|e| CharacterError::Internal(e.to_string()))?;
        timeline
            .settle_player_projection(&mut player_relationship, turn.owner, anchor.through)
            .map_err(|e| CharacterError::Internal(e.to_string()))?;
        Ok(CharacterContext {
            player_relationship,
            character_id: self.character.id,
            variables,
            description: Arc::clone(&self.character.description),
            prompt: Arc::clone(&self.character.prompt),
            runtime_context: None,
            state,
            working_state,
            memories,
            memory_relations,
            memory_islands,
            view: captured.view,
            game: captured.game.projection(GameSide::Mita),
            reminders,
            current_input: guidance,
            focus: GenerationFocus { intent, reaction },
            anchor,
            turn,
            game_key: captured.game_token,
            game_guard,
        })
    }

    fn accept(
        &mut self,
        request: RequestId,
        context: AcceptanceContext,
        proposed: TurnProposal,
        audience: ConversationAudience,
    ) -> Result<AcceptedResponse, CharacterError> {
        let stale = |reason: &'static str| {
            tracing::warn!(target: "neuromita::diagnostics::acceptance",
                request_id = %request, reason, "response rejected after context changed");
            CharacterError::StaleState
        };
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))?;
        self.assert_owner_turn(&timeline, context.turn)?;
        let current_at = timeline.anchor();
        if (context.require_current_history || context.player_relationship.is_some())
            && (context.anchor.through != context.turn.context_head
                || context.anchor.branch_id != context.turn.selection.branch_id.0
                || !timeline
                    .history_unchanged_for(context.turn, current_at)
                    .map_err(|error| CharacterError::Internal(error.to_string()))?)
        {
            return Err(stale("observed_history"));
        }
        let current = timeline
            .inspect_context_at(self.character.id, current_at)
            .map_err(CharacterError::Internal)?;
        self.character.state = current.state;
        if context.state_revision != self.character.state.revision {
            return Err(stale("character_revision"));
        }
        timeline
            .assert_turn(context.turn)
            .map_err(|_| stale("turn"))?;
        if context.game_guard != current.game_token {
            return Err(stale("game_guard"));
        }
        let branch = timeline.selection().branch_id;
        let mut next_game = current.game;
        let mut game_effects = Vec::new();
        let mut pending_invite = None;
        if let Some(actions) = proposed.effects().iter().find_map(|effect| match effect {
            ResponseEffect::Game(actions) => Some(actions.as_slice()),
            _ => None,
        }) {
            if actions.contains(&crate::games::ModelGameAction::Start) {
                self.check_game_start(GameId::SeaBattle)?;
            }
            if context.game != current.game_token {
                return Err(stale("game_action"));
            }
            let applied = next_game
                .apply_model(branch, actions, uuid::Uuid::new_v4().as_u128() as u64)
                .map_err(CharacterError::InvalidGame)?;
            for fact in applied.facts {
                game_effects.push(AppliedEffect::GameAdvanced(fact));
            }
            pending_invite = applied.invite;
        }
        if let TurnIntent::React(cause) = context.intent
            && self.reminders.is_some()
        {
            let selection = timeline.selection();
            let facts = timeline
                .reminder_facts(selection)
                .map_err(|error| CharacterError::Internal(error.to_string()))?;
            let projection =
                ReminderProjection::from_facts(selection.branch_id, self.character.id, &facts)
                    .map_err(|error| CharacterError::Internal(error.to_string()))?;
            if let Some(delivery) = projection.delivery_by_event(cause)
                && !matches!(
                    delivery.state,
                    crate::reminder_contract::DeliveryState::Pending
                        | crate::reminder_contract::DeliveryState::Retrying
                )
            {
                return Err(stale("delivery"));
            }
        }
        let current_behavior = CharacterBehavior {
            attitude: self.character.state.attitude,
            boredom: self.character.state.boredom,
            stress: self.character.state.stress,
        };
        let mut effects = Vec::with_capacity(proposed.effects().len());
        let mut relationship_patch = None;
        let mut current_memories = current.memories;
        let first_hits: Vec<_> = context
            .retrieved_facts
            .iter()
            .copied()
            .filter(|id| current_memories.mark_retrieved(*id))
            .collect();
        for effect in proposed.effects().iter() {
            match effect {
                ResponseEffect::DescribeImage(target, text) => {
                    let visible = current
                        .view
                        .message_by_event(target.event)
                        .and_then(crate::timeline::domain::ImageDescriptionTarget::capture);
                    if visible.as_ref() == Some(target) {
                        effects.push(AppliedEffect::ImageDescribed(target.clone(), text.clone()));
                    }
                }
                ResponseEffect::ChangeCharacterState(delta) => {
                    let state = current_behavior.apply(*delta).ok_or_else(|| {
                        CharacterError::Internal("invalid character state change".into())
                    })?;
                    effects.push(AppliedEffect::CharacterStateChanged(state));
                }
                ResponseEffect::ChangeCharacterVariables(changed) => {
                    crate::timeline::character_projection::validate_character_variables(changed)
                        .map_err(CharacterError::InvalidMemory)?;
                    effects.push(AppliedEffect::CharacterVariablesChanged(changed.clone()));
                }
                ResponseEffect::UpdatePlayerRelationship(patch) => {
                    let TurnIntent::Reply(cause) = context.intent else {
                        return Err(stale("relationship_cause"));
                    };
                    if context.player_relationship.is_none()
                        || relationship_patch.is_some()
                        || !patch.valid()
                        || (!patch.temporary.is_empty()
                            && context
                                .player_relationship
                                .as_ref()
                                .and_then(|p| p.time_ms)
                                .is_none())
                        || !current.view.message_by_event(cause).is_some_and(|m| {
                            m.kind == crate::timeline::domain::EventKind::PlayerMessage
                        })
                    {
                        return Err(CharacterError::Internal(
                            "unavailable player relationship update".into(),
                        ));
                    }
                    relationship_patch = Some(patch);
                }
                ResponseEffect::ReplaceWorkingState(state) => {
                    effects.push(AppliedEffect::CharacterWorkingStateReplaced(state.clone()));
                }
                ResponseEffect::MutateMemory(commands) => {
                    let changes = current_memories
                        .resolve_model(commands, context.memory_capacity)
                        .map_err(|reason| CharacterError::Internal(reason.into()))?;
                    effects.extend(
                        changes
                            .into_iter()
                            .map(AppliedEffect::CharacterMemoryChanged),
                    );
                }
                ResponseEffect::Game(_) => {}
                ResponseEffect::MutateReminders(requests) => {
                    let Some(bridge) = &self.reminders else {
                        return Err(CharacterError::Internal(
                            "reminder settings are not wired".into(),
                        ));
                    };
                    let settings = bridge
                        .settings
                        .snapshot::<RemindersSettings>()
                        .map_err(|error| CharacterError::Internal(error.to_string()))?
                        .value;
                    let now = bridge.clock.now();
                    if !settings.enabled {
                        return Err(CharacterError::Internal(
                            "reminders are disabled in settings".into(),
                        ));
                    }
                    let selection = timeline.selection();
                    let facts = timeline
                        .reminder_facts(selection)
                        .map_err(|error| CharacterError::Internal(error.to_string()))?;
                    let mut projection = ReminderProjection::from_facts(
                        selection.branch_id,
                        self.character.id,
                        &facts,
                    )
                    .map_err(|error| CharacterError::Internal(error.to_string()))?;
                    let captured_anchor = ContextAnchor {
                        branch_id: context.turn.selection.branch_id.0,
                        through: context.turn.context_head,
                    };
                    let captured_facts = timeline
                        .reminder_facts_at(captured_anchor)
                        .map_err(|error| CharacterError::Internal(error.to_string()))?;
                    let captured = ReminderProjection::from_facts(
                        context.turn.selection.branch_id,
                        self.character.id,
                        &captured_facts,
                    )
                    .map_err(|error| CharacterError::Internal(error.to_string()))?;
                    if captured.reminder_state() != projection.reminder_state() {
                        return Err(stale("reminder_state"));
                    }
                    let (changes, diagnostic) = resolve_requests(
                        &mut projection,
                        self.character.id,
                        requests,
                        now,
                        &settings.timezone,
                        settings.policy,
                    )
                    .map_err(|error| {
                        CharacterError::Internal(format!("invalid reminder effects: {error}"))
                    })?;
                    effects.extend(changes.into_iter().map(AppliedEffect::ReminderChanged));
                    if let Some(text) = diagnostic {
                        effects.push(AppliedEffect::ReminderToolResult(text));
                    }
                }
            }
        }
        let has_game_effects = proposed
            .effects()
            .iter()
            .any(|effect| matches!(effect, ResponseEffect::Game(_)));
        effects.extend(game_effects);
        let player_relationship = context.player_relationship;
        if let Some(projection) = &player_relationship
            && (relationship_patch.is_some() || projection.initial_source.is_some())
        {
            let TurnIntent::Reply(cause) = context.intent else {
                return Err(stale("relationship_cause"));
            };
            if projection.initial_source.is_some()
                && projection.initial_source
                    != crate::relationships::IslandSource::active(
                        &current_memories,
                        CharacterRegistry::now_unix_ms(),
                    )
            {
                return Err(stale("relationship_source"));
            }
            effects.push(AppliedEffect::RelationshipChanged(
                crate::relationships::RelationshipChange::player(
                    context.turn.owner,
                    cause,
                    relationship_patch.cloned().unwrap_or_default(),
                    projection.initial_source,
                    projection.time_ms,
                ),
            ));
        }
        let persisted_segments = proposed
            .segments()
            .iter()
            .map(|segment| segment.sanitized_for_persistence())
            .collect::<Vec<_>>();
        let accepted = timeline
            .append_reply_tracked(
                GeneratedReply {
                    request,
                    intent: context.intent,
                    turn: context.turn,
                    expected_revision: context.state_revision,
                    content: serde_json::to_value(&persisted_segments).map_err(|error| {
                        CharacterError::Internal(format!(
                            "invalid accepted message segments: {error}"
                        ))
                    })?,
                    audience,
                    effects: effects.clone(),
                },
                crate::timeline::ReplyCommit {
                    game: has_game_effects.then(|| next_game.clone()),
                    expected_head: current_at.through,
                },
                &first_hits,
            )
            .map_err(|error| match error {
                crate::timeline::domain::TimelineError::ConcurrentWrite => {
                    stale("concurrent_write")
                }
                other => CharacterError::Internal(other.to_string()),
            })?;
        for event in &accepted.game {
            next_game.record_event(*event);
        }
        let game_invite = pending_invite.and_then(|pending| {
            Self::resolve_invite(pending, &accepted.game, next_game.last_event())
        });
        self.character.state = state_at(&timeline, self.character.id, timeline.anchor())?;
        if proposed
            .effects()
            .iter()
            .any(|effect| matches!(effect, ResponseEffect::MutateReminders(_)))
            && let Some(bridge) = &self.reminders
        {
            bridge.wake.notify_one();
        }
        Ok(AcceptedResponse {
            player_access: player_relationship.map(|state| {
                crate::relationships::PlayerAccess::accepted(
                    context.turn,
                    timeline.anchor().through,
                    state,
                    relationship_patch,
                )
            }),
            state_after: self.character.state.clone(),
            text: Arc::clone(proposed.text()),
            segments: Arc::from(proposed.segments()),
            effects: effects.into(),
            event_id: accepted.message,
            context: context.anchor,
            audio: None,
            game_invite,
        })
    }

    fn resolve_invite(
        pending: PendingInvite,
        events: &[EventId],
        last_event: Option<EventId>,
    ) -> Option<ReactionInvite> {
        let event_id = match pending.cause {
            InviteCause::Fact(index) => events.get(index).copied(),
            InviteCause::LastEvent => last_event,
        }?;
        Some(ReactionInvite {
            event_id,
            instruction: pending.instruction,
            auto_gated: pending.auto_gated,
        })
    }

    #[cfg(test)]
    fn game_command(&mut self, command: UserGameCommand) -> Result<GameReply, CharacterError> {
        self.game_command_at(command, GameExpectation::Any)
    }

    fn game_command_at(
        &mut self,
        command: UserGameCommand,
        expected: GameExpectation,
    ) -> Result<GameReply, CharacterError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))?;
        self.assert_owner(&timeline)?;
        let branch = timeline.selection().branch_id;
        if let Some(game) = command.starting_game() {
            self.check_game_start(game)?;
        }
        let at = timeline.anchor();
        let (mut next, _) = timeline
            .game_at(self.character.id, at)
            .map_err(CharacterError::Internal)?;
        if !expected.accepts(next.position(branch)) {
            return Err(CharacterError::InvalidGame(GameError::StaleState));
        }
        let applied = next
            .apply_user(branch, command)
            .map_err(CharacterError::InvalidGame)?;
        let events = timeline
            .append_game_facts(self.character.id, &applied.facts, &mut next, at.through)
            .map_err(|error| CharacterError::Internal(error.to_string()))?;
        for event in &events {
            next.record_event(*event);
        }
        let invite = applied
            .invite
            .and_then(|pending| Self::resolve_invite(pending, &events, next.last_event()));
        let receipt = Self::game_receipt(branch, &next, next.projection(GameSide::Player), events);
        Ok(GameReply { receipt, invite })
    }

    fn game_view(&mut self) -> Result<GameReceipt, CharacterError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))?;
        self.assert_owner(&timeline)?;
        let (game, _) = timeline
            .game_at(self.character.id, timeline.anchor())
            .map_err(CharacterError::Internal)?;
        Ok(Self::game_receipt(
            timeline.selection().branch_id,
            &game,
            game.projection(GameSide::Player),
            Vec::new(),
        ))
    }

    fn game_receipt(
        branch: crate::identity::BranchId,
        slot: &GameSlot,
        view: Option<crate::games::GameProjection>,
        events: Vec<EventId>,
    ) -> GameReceipt {
        let position = slot.position(branch);
        GameReceipt {
            game: slot
                .active_game()
                .unwrap_or(crate::games::GameId::SeaBattle),
            branch: position.branch,
            key: position.key,
            next_generation: position.next_generation,
            view,
            chess: slot.chess_projection(),
            events,
            auto_reactions: position.auto_reactions,
        }
    }
    fn view(&self, at: ContextAnchor) -> Result<CharacterView, CharacterError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| CharacterError::Internal("timeline lock poisoned".into()))?;
        self.assert_owner(&timeline)?;
        let captured = timeline
            .inspect_context_at(self.character.id, at)
            .map_err(CharacterError::Internal)?;
        Ok(CharacterView {
            read_version: captured.read_version,
            accepted_replies: super::accepted_reply::project_accepted_replies(
                self.character.id,
                &captured.known,
                &captured.view.messages(),
                &captured.accepted_state_changes,
            )
            .map_err(|error| CharacterError::Internal(error.to_string()))?,
            character_id: self.character.id,
            description: Arc::clone(&self.character.description),
            prompt: Arc::clone(&self.character.prompt),
            state: captured.state,
            working_state: captured.working_state,
            game: captured.game.projection(GameSide::Mita),
            memories: captured.memories.list(),
            memory_relations: captured.memories.relations(),
            memory_islands: captured.memories.islands(),
            view: captured.view,
        })
    }
}

fn state_at(
    timeline: &SessionTimeline,
    character: CharacterId,
    at: ContextAnchor,
) -> Result<CharacterState, CharacterError> {
    timeline
        .character_state_at(character, at)
        .map_err(|error| CharacterError::Internal(error.to_string()))
}

#[cfg(test)]
mod turn_tests {
    mod relationships;
    use super::*;
    use crate::generation::ProposedResponse;
    use crate::timeline::domain::{BranchId, EventDraft, EventKind};

    fn handler() -> CharacterHandler {
        CharacterHandler::for_character(
            Character::create(CharacterId::Crazy),
            Arc::new(Mutex::new(SessionTimeline::new())),
            GamePolicy::default(),
            None,
            None,
        )
    }

    fn game_proposal() -> TurnProposal {
        let mut response = crate::generation::StructuredResponse::spoken("placed");
        response.attitude_change = 5.0;
        response.segments[0].commands = vec!["PlaceShip,A1,4,H".into()];
        TurnProposal::from_structured(response).unwrap()
    }

    #[test]
    fn stale_game_context_rejects_a_reply_without_game_commands() {
        let mut handler = handler();
        handler
            .game_command(UserGameCommand::Start {
                auto_reactions: false,
            })
            .unwrap();
        let (request, context) = prepare(&mut handler);
        handler
            .game_command(UserGameCommand::SetAutoReactions(true))
            .unwrap();
        let before = handler.timeline.lock().unwrap().anchor();
        let mut response = crate::generation::StructuredResponse::spoken("stale game commentary");
        response.attitude_change = 5.0;
        let result = handler.accept(
            request,
            acceptance(&context),
            TurnProposal::from_structured(response).unwrap(),
            ConversationAudience::private_to(CharacterId::Crazy),
        );
        assert!(matches!(result, Err(CharacterError::StaleState)));
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
    }

    #[test]
    fn game_token_rejects_flag_change_and_epoch_rejects_game_proposal_atomically() {
        let mut handler = handler();
        handler
            .game_command(UserGameCommand::Start {
                auto_reactions: false,
            })
            .unwrap();
        let (request, context) = prepare(&mut handler);
        handler
            .game_command(UserGameCommand::SetAutoReactions(true))
            .unwrap();
        let before = handler.timeline.lock().unwrap().anchor();
        let result = handler.accept(
            request,
            acceptance(&context),
            game_proposal(),
            ConversationAudience::private_to(CharacterId::Crazy),
        );
        assert!(matches!(result, Err(CharacterError::StaleState)));
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
        let (request, context) = prepare(&mut handler);
        {
            let mut timeline = handler.timeline.lock().unwrap();
            let selection = timeline.selection();
            timeline
                .reset_character_context(selection, CharacterId::Crazy, EventId::new())
                .unwrap();
        }
        let before = handler.timeline.lock().unwrap().anchor();
        let result = handler.accept(
            request,
            acceptance(&context),
            game_proposal(),
            ConversationAudience::private_to(CharacterId::Crazy),
        );
        assert!(matches!(result, Err(CharacterError::StaleState)));
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
    }

    #[test]
    fn private_game_commit_rejects_a_head_changed_after_preparation() {
        let mut handler = handler();
        handler
            .game_command(UserGameCommand::Start {
                auto_reactions: false,
            })
            .unwrap();
        let mut timeline = handler.timeline.lock().unwrap();
        let at = timeline.anchor();
        let (mut next, _) = timeline.game_at(CharacterId::Crazy, at).unwrap();
        let applied = next
            .apply_user(
                timeline.selection().branch_id,
                UserGameCommand::SetAutoReactions(true),
            )
            .unwrap();
        timeline
            .publish_player_message(
                CharacterId::Crazy,
                EventId::new(),
                Arc::from("concurrent write"),
            )
            .unwrap();
        let before = timeline.anchor();
        assert!(matches!(
            timeline.append_game_facts(CharacterId::Crazy, &applied.facts, &mut next, at.through),
            Err(crate::timeline::domain::TimelineError::ConcurrentWrite)
        ));
        assert_eq!(timeline.anchor(), before);
        assert!(
            !timeline
                .game_at(CharacterId::Crazy, before)
                .unwrap()
                .0
                .auto_reactions()
        );
    }

    #[test]
    fn private_game_snapshot_boundary_rejects_leaks_bad_replay_and_unknown_fields() {
        use crate::timeline::domain::{SessionId, TimelineStore};
        use serde_json::json;
        let mut handler = handler();
        handler
            .game_command(UserGameCommand::Start {
                auto_reactions: false,
            })
            .unwrap();
        handler
            .game_command(UserGameCommand::PlaceShip {
                coord: crate::games::seabattle::Coordinate::parse("A1").unwrap(),
                length: 4,
                orientation: crate::games::seabattle::Orientation::Horizontal,
            })
            .unwrap();
        let timeline = handler.timeline.lock().unwrap();
        let (game, _) = timeline
            .game_at(CharacterId::Crazy, timeline.anchor())
            .unwrap();
        let canonical = serde_json::to_value(game).unwrap();
        let mut store = TimelineStore::new();
        let branch = BranchId::new();
        store.create_session(SessionId::new(), branch).unwrap();
        for mode in 0..6 {
            let mut draft = EventDraft::new(EventKind::GameStateCaptured);
            draft.actor = Some("mita".into());
            draft.observers.insert(CharacterId::Crazy);
            let mut state = canonical.clone();
            match mode {
                0 => {
                    draft.observers.insert(CharacterId::Kind);
                }
                1 => {
                    state["unknown"] = json!(true);
                }
                2 => {
                    state["current"]["game"]["actions"][0]["start"] = json!("K11");
                }
                3 => {
                    state["current"]["game"]["actions"][0]["length"] = json!(5);
                }
                4 => {
                    state["current"]["generation"] = json!(123);
                }
                _ => {
                    draft.actor = Some("kind-mita".into());
                }
            }
            draft.payload.insert("game_state".into(), state);
            assert!(
                store
                    .append(branch, 0, &format!("bad:{mode}"), json!({}), vec![draft])
                    .is_err(),
                "mode {mode}"
            );
            assert!(store.world(branch).unwrap().is_empty());
        }
    }

    fn prepare(handler: &mut CharacterHandler) -> (RequestId, CharacterContext) {
        let request = RequestId::new();
        let event = EventId::new();
        handler
            .timeline
            .lock()
            .unwrap()
            .publish_player_message(CharacterId::Crazy, event, Arc::from("hello"))
            .unwrap();
        let context = handler
            .context(
                request,
                Arc::from(""),
                TurnIntent::Reply(event),
                ContextPosition::Latest,
            )
            .unwrap();
        (request, context)
    }

    fn acceptance(context: &CharacterContext) -> AcceptanceContext {
        AcceptanceContext {
            anchor: context.anchor,
            intent: context.focus.intent,
            state_revision: context.state.revision,
            turn: context.turn,
            game: context.game_key,
            game_guard: context.game_guard,
            require_current_history: false,
            player_relationship: None,
            memory_capacity: None,
            retrieved_facts: Vec::new(),
        }
    }

    fn accept(
        handler: &mut CharacterHandler,
        request: RequestId,
        context: AcceptanceContext,
    ) -> Result<AcceptedResponse, CharacterError> {
        handler.accept(
            request,
            context,
            ProposedResponse::from_structured(crate::generation::StructuredResponse::spoken(
                "answer",
            ))
            .unwrap(),
            ConversationAudience::private_to(CharacterId::Crazy),
        )
    }

    fn accept_with_state_change(
        handler: &mut CharacterHandler,
        request: RequestId,
        context: AcceptanceContext,
        attitude: f64,
        boredom: f64,
        stress: f64,
    ) -> Result<AcceptedResponse, CharacterError> {
        let mut structured = crate::generation::StructuredResponse::spoken("stateful reply");
        structured.attitude_change = attitude;
        structured.boredom_change = boredom;
        structured.stress_change = stress;
        handler.accept(
            request,
            context,
            ProposedResponse::from_structured(structured).unwrap(),
            ConversationAudience::private_to(CharacterId::Crazy),
        )
    }

    #[test]
    fn image_description_follows_accepted_visible_frame_only() {
        use crate::timeline::domain::ImageDescriptionTarget;
        use serde_json::json;
        for scenario in ["accepted", "edited", "hidden", "rejected"] {
            let mut handler = handler();
            let request = RequestId::new();
            let mut frame = EventDraft::new(EventKind::PlayerMessage);
            let id = frame.id;
            frame.actor = Some("player".into());
            frame
                .observers
                .extend([CharacterId::Crazy, CharacterId::Kind]);
            frame.payload.insert("content".into(), json!([
                {"type":"text","text":"look"},
                {"type":"image","asset":{"digest":"a".repeat(64),"size":42,"media_type":"image/png"}}
            ]));
            handler
                .timeline
                .lock()
                .unwrap()
                .append_test_fact("frame", frame)
                .unwrap();
            let context = handler
                .context(
                    request,
                    Arc::from(""),
                    TurnIntent::Reply(id),
                    ContextPosition::Latest,
                )
                .unwrap();
            let target =
                ImageDescriptionTarget::capture(context.view.message_by_event(id).unwrap())
                    .unwrap();
            let mut proposal = TurnProposal::validated(
                Arc::from("answer"),
                vec![crate::turn::ResponseSegment::spoken("answer")],
                vec![ResponseEffect::DescribeImage(target, "blue cup".into())],
            );
            if scenario == "rejected" {
                proposal = proposal.with_character_variables(std::collections::BTreeMap::from([(
                    "CURRENT_INPUT".into(),
                    json!("forged"),
                )]));
            }
            if scenario == "edited" || scenario == "hidden" {
                let mut change = if scenario == "edited" {
                    let mut edit = EventDraft::new(EventKind::MessageRevised);
                    edit.payload.insert("event_id".into(), json!(id.0));
                    edit.payload
                        .insert("message".into(), json!({"content":"new text"}));
                    edit
                } else {
                    let mut hide = EventDraft::new(EventKind::MessageHidden);
                    hide.payload.insert("event_ids".into(), json!([id.0]));
                    hide
                };
                change.observers.insert(CharacterId::Crazy);
                handler
                    .timeline
                    .lock()
                    .unwrap()
                    .append_test_fact("change", change)
                    .unwrap();
            }
            let before = handler.timeline.lock().unwrap().anchor();
            let result = handler.accept(
                request,
                acceptance(&context),
                proposal,
                ConversationAudience::private_to(CharacterId::Crazy),
            );
            let timeline = handler.timeline.lock().unwrap();
            let after = timeline.anchor();
            if scenario == "rejected" {
                assert!(result.is_err());
                assert_eq!(before, after);
            } else {
                result.unwrap();
            }
            let crazy = timeline
                .inspect_context_at(CharacterId::Crazy, after)
                .unwrap();
            let kind = timeline
                .inspect_context_at(CharacterId::Kind, after)
                .unwrap();
            let visible = crazy.view.message_by_event(id);
            assert_eq!(visible.is_none(), scenario == "hidden");
            assert_eq!(
                visible.and_then(|m| m.image_description()).as_deref(),
                (scenario == "accepted").then_some("blue cup")
            );
            if scenario == "edited" {
                assert_eq!(visible.unwrap().content, "new text");
            }
            assert!(
                kind.view
                    .message_by_event(id)
                    .unwrap()
                    .image_description()
                    .is_none()
            );
            assert!(
                context
                    .view
                    .message_by_event(id)
                    .unwrap()
                    .image_description()
                    .is_none()
            );
        }
    }

    #[test]
    fn post_dsl_variable_changes_are_atomic_and_character_scoped() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let mut changes = std::collections::BTreeMap::new();
        changes.insert("Love".into(), serde_json::json!(22.5));
        changes.insert("secretTrial".into(), serde_json::json!(true));
        let rejected = ProposedResponse::from_structured(
            crate::generation::StructuredResponse::spoken("not accepted"),
        )
        .unwrap()
        .with_character_variables(changes.clone());
        let before = handler.timeline.lock().unwrap().anchor();
        let mut invalid = changes.clone();
        invalid.insert("CURRENT_INPUT".into(), serde_json::json!("forged"));
        let rejected = rejected.with_character_variables(invalid);
        let error = handler.accept(
            request,
            acceptance(&context),
            rejected,
            ConversationAudience::private_to(CharacterId::Crazy),
        );
        assert!(error.is_err());
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
        assert!(
            handler
                .timeline
                .lock()
                .unwrap()
                .inspect_context_at(CharacterId::Crazy, before)
                .unwrap()
                .variables
                .is_empty()
        );
        let (request, context) = prepare(&mut handler);
        let valid = ProposedResponse::from_structured(
            crate::generation::StructuredResponse::spoken("accepted"),
        )
        .unwrap()
        .with_character_variables(changes);
        handler
            .accept(
                request,
                acceptance(&context),
                valid,
                ConversationAudience::private_to(CharacterId::Crazy),
            )
            .unwrap();
        let timeline = handler.timeline.lock().unwrap();
        let latest = timeline.anchor();
        let current = timeline
            .inspect_context_at(CharacterId::Crazy, latest)
            .unwrap();
        assert_eq!(current.variables["Love"], 22.5);
        assert_eq!(current.variables["secretTrial"], true);
        let debug = timeline
            .character_debug_variables(CharacterId::Crazy)
            .unwrap();
        assert_eq!(debug["Love"], 22.5);
        assert_eq!(debug["secretTrial"], true);
        assert_eq!(debug["attitude"], serde_json::json!(current.state.attitude));
        let other_debug = timeline
            .character_debug_variables(CharacterId::Kind)
            .unwrap();
        assert!(!other_debug.contains_key("Love"));
        assert!(
            timeline
                .inspect_context_at(CharacterId::Kind, latest)
                .unwrap()
                .variables
                .is_empty()
        );
        assert!(
            timeline
                .inspect_context_at(CharacterId::Crazy, before)
                .unwrap()
                .variables
                .is_empty()
        );
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn post_dsl_variables_survive_sqlite_reopen() {
        use crate::timeline::{TimelineConfig, domain::SessionId};
        let path = std::env::temp_dir().join(format!("neuro-postdsl-{}.db", uuid::Uuid::new_v4()));
        let root = BranchId::new();
        let session = SessionId::new();
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let mut owner = CharacterHandler::for_character(
                Character::create(CharacterId::Crazy),
                Arc::new(Mutex::new(timeline)),
                GamePolicy::default(),
                None,
                None,
            );
            let (request, context) = prepare(&mut owner);
            let proposal = ProposedResponse::from_structured(
                crate::generation::StructuredResponse::spoken("persistent"),
            )
            .unwrap()
            .with_character_variables(std::collections::BTreeMap::from([(
                "Love".into(),
                serde_json::json!(101),
            )]));
            owner
                .accept(
                    request,
                    acceptance(&context),
                    proposal,
                    ConversationAudience::private_to(CharacterId::Crazy),
                )
                .unwrap();
        }
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let current = timeline
                .inspect_context_at(CharacterId::Crazy, timeline.anchor())
                .unwrap();
            assert_eq!(current.variables["Love"], 101);
            assert!(
                timeline
                    .inspect_context_at(CharacterId::Kind, timeline.anchor())
                    .unwrap()
                    .variables
                    .is_empty()
            );
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn state_change_is_atomic_with_reply_and_survives_context_reset() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let before = context.anchor;
        let response = accept_with_state_change(
            &mut handler,
            request,
            acceptance(&context),
            80.0,
            -80.0,
            1.235,
        )
        .unwrap();
        let after = handler.timeline.lock().unwrap().anchor();
        assert_eq!(after.through, before.through + 2);
        let state = &handler.character.state;
        assert_eq!(state.accepted_replies, 1);
        assert_eq!(state.attitude, 66.0);
        assert_eq!(state.boredom, 4.0);
        assert_eq!(state.stress, 6.24);
        assert_eq!(
            response.effects.as_ref(),
            &[AppliedEffect::CharacterStateChanged(CharacterBehavior {
                attitude: 66.0,
                boredom: 4.0,
                stress: 6.24,
            })]
        );
        let timeline = handler.timeline.lock().unwrap();
        assert_ne!(response.event_id, EventId::default());
        assert_eq!(
            state_at(&timeline, CharacterId::Crazy, before)
                .unwrap()
                .attitude,
            60.0
        );
        assert_eq!(
            state_at(&timeline, CharacterId::Kind, after)
                .unwrap()
                .attitude,
            60.0
        );
        drop(timeline);
        let reset = EventId::new();
        {
            let mut timeline = handler.timeline.lock().unwrap();
            let expected = timeline.selection();
            timeline
                .reset_character_context(expected, CharacterId::Crazy, reset)
                .unwrap();
            let now = timeline.anchor();
            assert_eq!(
                state_at(&timeline, CharacterId::Crazy, now)
                    .unwrap()
                    .attitude,
                66.0
            );
            assert_eq!(
                state_at(&timeline, CharacterId::Crazy, now)
                    .unwrap()
                    .accepted_replies,
                1
            );
        }
    }

    #[test]
    fn rejected_stale_response_does_not_change_state_or_append_side_effects() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let token = acceptance(&context);
        {
            let mut timeline = handler.timeline.lock().unwrap();
            let mut reset = EventDraft::new(EventKind::CharacterContextReset);
            reset.observers.insert(CharacterId::Crazy);
            timeline
                .append_test_fact("cancel-before-accept", reset)
                .unwrap();
        }
        let before = handler.timeline.lock().unwrap().anchor().through;
        assert!(matches!(
            accept_with_state_change(&mut handler, request, token, 2.0, 2.0, 2.0),
            Err(CharacterError::StaleState)
        ));
        assert_eq!(handler.timeline.lock().unwrap().anchor().through, before);
        assert_eq!(handler.character.state.attitude, 60.0);
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn sqlite_state_change_reopens_with_same_values_and_one_commit() {
        use crate::timeline::{TimelineConfig, domain::SessionId};
        let path =
            std::env::temp_dir().join(format!("neuromita-effects-{}.db", uuid::Uuid::new_v4()));
        let root = BranchId::new();
        let session = SessionId::new();
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let mut handler = CharacterHandler::for_character(
                Character::create(CharacterId::Crazy),
                Arc::new(Mutex::new(timeline)),
                GamePolicy::default(),
                None,
                None,
            );
            let (request, context) = prepare(&mut handler);
            accept_with_state_change(&mut handler, request, acceptance(&context), 3.2, -1.0, 2.0)
                .unwrap();
            assert_eq!(handler.timeline.lock().unwrap().anchor().through, 3);
        }
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let at = timeline.anchor();
            assert_eq!(at.through, 3);
            let state = state_at(&timeline, CharacterId::Crazy, at).unwrap();
            assert_eq!(state.accepted_replies, 1);
            assert_eq!(state.attitude, 63.2);
            assert_eq!(state.boredom, 9.0);
            assert_eq!(state.stress, 7.0);
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn reselect_same_branch_invalidates_pending_acceptance() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let token = acceptance(&context);
        {
            let mut timeline = handler.timeline.lock().unwrap();
            let current = timeline.selection();
            timeline
                .select_branch(BranchId(current.branch_id.0), current)
                .unwrap();
        }
        assert!(matches!(
            accept(&mut handler, request, token),
            Err(CharacterError::StaleState)
        ));
        assert_eq!(handler.character.state.accepted_replies, 0);
        assert_eq!(handler.timeline.lock().unwrap().events().len(), 1);
    }

    #[test]
    fn reset_invalidates_pending_turn_but_later_unrelated_fact_does_not() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let token = acceptance(&context);
        {
            let mut timeline = handler.timeline.lock().unwrap();
            timeline
                .append_test_fact("unrelated", EventDraft::new(EventKind::UnityEvent))
                .unwrap();
        }
        assert!(accept(&mut handler, request, token).is_ok());
        let (request, context) = prepare(&mut handler);
        let token = acceptance(&context);
        {
            let mut timeline = handler.timeline.lock().unwrap();
            let mut reset = EventDraft::new(EventKind::CharacterContextReset);
            reset.observers.insert(CharacterId::Crazy);
            timeline.append_test_fact("reset", reset).unwrap();
        }
        assert!(matches!(
            accept(&mut handler, request, token),
            Err(CharacterError::StaleState)
        ));
    }

    #[test]
    fn accepted_state_survives_reset_and_hidden_history() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let reply = accept(&mut handler, request, acceptance(&context)).unwrap();
        let before_reset = handler.timeline.lock().unwrap().anchor();
        assert_eq!(
            state_at(
                &handler.timeline.lock().unwrap(),
                CharacterId::Crazy,
                before_reset
            )
            .unwrap()
            .accepted_replies,
            1
        );
        {
            let mut timeline = handler.timeline.lock().unwrap();
            let mut hidden = EventDraft::new(EventKind::MessageHidden);
            hidden.observers.insert(CharacterId::Crazy);
            hidden.payload.insert(
                "event_ids".into(),
                serde_json::json!([reply.event_id.0.to_string()]),
            );
            timeline.append_test_fact("hide-accepted", hidden).unwrap();
            let mut reset = EventDraft::new(EventKind::CharacterContextReset);
            reset.observers.insert(CharacterId::Crazy);
            timeline
                .append_test_fact("reset-after-accepted", reset)
                .unwrap();
            let now = timeline.anchor();
            assert_eq!(
                timeline
                    .accepted_replies_at(CharacterId::Crazy, now)
                    .unwrap(),
                1
            );
            assert_eq!(
                timeline
                    .accepted_replies_at(CharacterId::Kind, now)
                    .unwrap(),
                0
            );
        }
        let (next_request, next_context) = prepare(&mut handler);
        assert_eq!(next_context.state.accepted_replies, 1);
        assert_eq!(next_context.state.revision, 1);
        assert_eq!(next_context.view.messages().len(), 1);
        assert_eq!(next_context.view.messages()[0].content, "hello");
        accept(&mut handler, next_request, acceptance(&next_context)).unwrap();
        assert_eq!(handler.character.state.accepted_replies, 2);
        assert_eq!(
            handler.view(before_reset).unwrap().state.accepted_replies,
            1
        );
    }

    #[test]
    fn reactive_context_includes_later_known_dialogue_and_world_knowledge() {
        use crate::timeline::domain::MessageRole;
        let mut handler = handler();
        let cause = EventId::new();
        {
            let mut timeline = handler.timeline.lock().unwrap();
            timeline
                .observe(CharacterId::Crazy, cause, Arc::from("door opened"))
                .unwrap();
            timeline
                .publish_player_message(
                    CharacterId::Crazy,
                    EventId::new(),
                    Arc::from("later, unrelated user input"),
                )
                .unwrap();
            let mut note = EventDraft::new(EventKind::SessionNote);
            note.observers.insert(CharacterId::Crazy);
            note.payload
                .insert("content".into(), serde_json::json!("weather became rainy"));
            timeline.append_test_fact("world-note", note).unwrap();
        }
        let request = RequestId::new();
        let context = handler
            .context(
                request,
                Arc::from("react to the door"),
                TurnIntent::React(cause),
                ContextPosition::Latest,
            )
            .unwrap();
        assert_eq!(context.anchor.through, 3);
        assert_eq!(context.view.count(), 3);
        let messages = context.view.messages();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].content, "door opened");
        assert_eq!(messages[1].role, MessageRole::User);
        assert_eq!(messages[1].content, "later, unrelated user input");
        assert_eq!(messages[2].role, MessageRole::System);
        assert_eq!(messages[2].content, "weather became rainy");
        assert_eq!(context.current_input.as_ref(), "react to the door");

        let earlier = handler
            .timeline
            .lock()
            .unwrap()
            .capture_context(
                CharacterId::Crazy,
                ContextPosition::At(ContextAnchor {
                    branch_id: context.anchor.branch_id,
                    through: 1,
                }),
            )
            .unwrap();
        assert_eq!(earlier.view.messages().len(), 1);
    }

    #[test]
    fn reacting_to_cause_not_known_at_snapshot_has_no_side_effect() {
        let mut handler = handler();
        let cause = EventId::new();
        let old = handler.timeline.lock().unwrap().anchor();
        handler
            .timeline
            .lock()
            .unwrap()
            .observe(CharacterId::Crazy, cause, Arc::from("door opened"))
            .unwrap();
        let result = handler.context(
            RequestId::new(),
            Arc::from("react"),
            TurnIntent::React(cause),
            ContextPosition::At(old),
        );
        assert!(matches!(result, Err(CharacterError::Internal(_))));
        assert_eq!(handler.timeline.lock().unwrap().anchor().through, 1);
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn persisted_accepted_state_survives_reopen_and_reset() {
        use crate::timeline::{TimelineConfig, domain::SessionId};
        let path =
            std::env::temp_dir().join(format!("neuromita-state-{}.db", uuid::Uuid::new_v4()));
        let root = BranchId::new();
        let session = SessionId::new();
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let mut handler = CharacterHandler::for_character(
                Character::create(CharacterId::Crazy),
                Arc::new(Mutex::new(timeline)),
                GamePolicy::default(),
                None,
                None,
            );
            let (request, context) = prepare(&mut handler);
            accept(&mut handler, request, acceptance(&context)).unwrap();
            let mut timeline = handler.timeline.lock().unwrap();
            let mut reset = EventDraft::new(EventKind::CharacterContextReset);
            reset.observers.insert(CharacterId::Crazy);
            timeline.append_test_fact("persisted-reset", reset).unwrap();
        }
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let mut handler = CharacterHandler::for_character(
                Character::create(CharacterId::Crazy),
                Arc::new(Mutex::new(timeline)),
                GamePolicy::default(),
                None,
                None,
            );
            let (request, context) = prepare(&mut handler);
            assert_eq!(context.state.accepted_replies, 1);
            assert_eq!(context.view.count(), 1);
            accept(&mut handler, request, acceptance(&context)).unwrap();
            assert_eq!(handler.character.state.accepted_replies, 2);
        }
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn context_preparation_distinguishes_stale_kind_reply_without_logging_content() {
        use std::collections::BTreeMap;
        use tracing_subscriber::layer::SubscriberExt;

        type Fields = BTreeMap<String, String>;

        #[derive(Clone, Default)]
        struct Events(Arc<Mutex<Vec<Fields>>>);

        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Events {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _: tracing_subscriber::layer::Context<'_, S>,
            ) {
                if event.metadata().target() == "neuromita::diagnostics::context_preparation" {
                    let mut fields = BTreeMap::new();
                    event.record(
                        &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                            fields.insert(field.name().to_owned(), format!("{value:?}"));
                        },
                    );
                    self.0.lock().unwrap().push(fields);
                }
            }
        }

        let kind = CharacterId::Kind;
        let mut handler = CharacterHandler::for_character(
            Character::create(kind),
            Arc::new(Mutex::new(SessionTimeline::new())),
            GamePolicy::default(),
            None,
            None,
        );
        let input = EventId::new();
        let (original, at, current, after_reset) = {
            let mut timeline = handler.timeline.lock().unwrap();
            timeline
                .publish_player_message(kind, input, Arc::from("private-player-marker"))
                .unwrap();
            let selection = timeline.selection();
            let original = timeline.admission(kind, selection).unwrap();
            let at = timeline.anchor();
            timeline
                .reset_character_context(selection, kind, EventId::new())
                .unwrap();
            (
                original,
                at,
                timeline.admission(kind, selection).unwrap(),
                timeline.anchor(),
            )
        };
        let events = Events::default();
        let subscriber = tracing_subscriber::registry().with(events.clone());
        tracing::subscriber::with_default(subscriber, || {
            for (admission, position, stage, reason) in [
                (
                    original,
                    ContextPosition::Latest,
                    "context_admission",
                    "local_epoch_mismatch",
                ),
                (
                    current,
                    ContextPosition::At(at),
                    "capture_context",
                    "stale_knowledge",
                ),
            ] {
                let request = RequestId::new();
                let result = handler.context_admitted(
                    request,
                    Arc::from("private-guidance-marker"),
                    TurnIntent::Reply(input),
                    position,
                    admission,
                );
                assert!(matches!(result, Err(CharacterError::StaleState)));
                let captured = std::mem::take(&mut *events.0.lock().unwrap());
                assert_eq!(captured.len(), 1);
                let fields = &captured[0];
                assert_eq!(fields.len(), 5);
                assert!(fields["request_id"] == request.to_string());
                assert!(fields["character"] == "Kind");
                assert!(fields["stage"] == format!("{stage:?}"));
                assert!(fields["reason"] == format!("{reason:?}"));
                assert!(fields["message"] == "character context preparation invalidated");
            }
        });
        assert_eq!(handler.timeline.lock().unwrap().anchor(), after_reset);
    }

    #[test]
    fn context_preparation_omits_timeline_error_payloads() {
        use crate::timeline::domain::TimelineError;

        for (error, expected) in [
            (TimelineError::Invalid("private-message-marker"), "invalid"),
            (
                TimelineError::Storage("private-secret-marker".into()),
                "storage",
            ),
            (
                TimelineError::SnapshotPublicationUncertain {
                    destination: "private-path-marker".into(),
                    cause: "private-cause-marker".into(),
                },
                "snapshot_publication_uncertain",
            ),
        ] {
            assert!(CharacterHandler::preparation_timeline_reason(&error) == expected);
        }
    }

    #[test]
    fn prepared_context_uses_single_prefix_and_does_not_repeat_new_input() {
        let mut handler = handler();
        let original = EventId::new();
        {
            let mut timeline = handler.timeline.lock().unwrap();
            timeline
                .observe(CharacterId::Crazy, original, Arc::from("seen by Mita"))
                .unwrap();
        }
        let input_id = EventId::new();
        handler
            .timeline
            .lock()
            .unwrap()
            .publish_player_message(CharacterId::Crazy, input_id, Arc::from("new request"))
            .unwrap();
        let snapshot = handler
            .context(
                RequestId::new(),
                Arc::from(""),
                TurnIntent::Reply(input_id),
                ContextPosition::Latest,
            )
            .unwrap();
        assert_eq!(snapshot.anchor.through, 2);
        assert_eq!(snapshot.view.through, snapshot.anchor.through);
        assert_eq!(snapshot.view.branch.0, snapshot.anchor.branch_id);
        assert_eq!(snapshot.view.count(), 2);
        assert!(snapshot.view.contains(&original.0.to_string()));
        assert!(snapshot.view.contains(&input_id.0.to_string()));
        assert!(snapshot.current_input.is_empty());
        assert_eq!(handler.timeline.lock().unwrap().anchor().through, 2);

        let old = handler.view(snapshot.anchor).unwrap();
        assert_eq!(old.view.count(), 2);
        assert_eq!(old.view.through, snapshot.anchor.through);
        assert_eq!(old.read_version.anchor, snapshot.anchor);
        let first = handler.timeline.lock().unwrap().anchor();
        let empty = handler
            .view(ContextAnchor {
                through: 0,
                ..first
            })
            .unwrap();
        assert_eq!(empty.view.count(), 0);
        assert_eq!(empty.state.accepted_replies, 0);
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn concurrent_sqlite_selection_change_invalidates_pending_acceptance() {
        use crate::timeline::selection::TimelineSelectionRepository;
        use crate::timeline::{
            TimelineConfig, domain::SessionId, storage::SqliteTimelineRepository,
        };
        let path =
            std::env::temp_dir().join(format!("neuromita-turn-pin-{}.db", uuid::Uuid::new_v4()));
        let root = BranchId::new();
        let session = SessionId::new();
        let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
            database: path.clone(),
            session,
            root,
        })
        .unwrap();
        let mut handler = CharacterHandler::for_character(
            Character::create(CharacterId::Crazy),
            Arc::new(Mutex::new(timeline)),
            GamePolicy::default(),
            None,
            None,
        );
        let (request, context) = prepare(&mut handler);
        let token = acceptance(&context);
        let mut other = SqliteTimelineRepository::open(&path).unwrap();
        let previous = other.selection().unwrap().unwrap();
        other.select_branch(root, Some(previous)).unwrap();
        assert!(matches!(
            accept(&mut handler, request, token),
            Err(CharacterError::StaleState)
        ));
        drop(other);
        drop(handler);
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }

    #[tokio::test]
    async fn registry_binds_every_template_to_one_owner_in_the_active_session() {
        let timeline = Arc::new(Mutex::new(SessionTimeline::new()));
        let session = timeline.lock().unwrap().session();
        let stop = CancellationToken::new();
        let (registry, tasks) = CharacterRegistry::spawn(Arc::clone(&timeline), stop.clone(), 8);
        let mut actors = std::collections::BTreeSet::new();
        for id in CharacterId::ALL {
            let handle = registry.get(id).expect("every template owns one handle");
            let owner = handle.owner();
            assert_eq!(owner.session(), session);
            assert_eq!(owner.template(), id);
            assert!(actors.insert(owner.actor()), "actors must be distinct");
            assert_eq!(
                registry
                    .get_by_key(owner.key())
                    .expect("owner key resolves")
                    .owner(),
                owner
            );
        }
        stop.cancel();
        for task in tasks {
            task.await.unwrap();
        }
    }

    #[test]
    fn accept_rejects_a_turn_captured_for_another_template() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let before = handler.timeline.lock().unwrap().anchor();
        let mut token = acceptance(&context);
        token.turn.character = CharacterId::Kind;
        assert!(matches!(
            accept(&mut handler, request, token),
            Err(CharacterError::OwnerMismatch)
        ));
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
        assert_eq!(handler.character.state.accepted_replies, 0);
    }

    #[test]
    fn accept_rejects_a_turn_from_another_instance_of_the_same_template() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let before = handler.timeline.lock().unwrap().anchor();
        let mut token = acceptance(&context);
        token.turn.owner = ActorKey::new(handler.owner.session(), crate::identity::ActorId::new());
        assert!(matches!(
            accept(&mut handler, request, token),
            Err(CharacterError::OwnerMismatch)
        ));
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
        assert_eq!(handler.character.state.accepted_replies, 0);
    }

    #[test]
    fn accept_rejects_an_owner_bound_to_another_session() {
        let mut handler = handler();
        let (request, context) = prepare(&mut handler);
        let token = acceptance(&context);
        let before = handler.timeline.lock().unwrap().anchor();
        handler.owner = CharacterOwner::instance(
            ActorKey::new(
                crate::timeline::domain::SessionId::new(),
                crate::identity::ActorId::new(),
            ),
            CharacterId::Crazy,
        );
        assert!(matches!(
            accept(&mut handler, request, token),
            Err(CharacterError::OwnerMismatch)
        ));
        assert_eq!(handler.timeline.lock().unwrap().anchor(), before);
    }

    #[cfg(feature = "sqlite-system")]
    #[tokio::test]
    async fn registry_restores_actor_bindings_after_sqlite_reopen() {
        use crate::timeline::{TimelineConfig, domain::SessionId};
        let path =
            std::env::temp_dir().join(format!("neuromita-actors-{}.db", uuid::Uuid::new_v4()));
        let session = SessionId::new();
        let root = BranchId::new();
        let first = {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let stop = CancellationToken::new();
            let (registry, tasks) =
                CharacterRegistry::spawn(Arc::new(Mutex::new(timeline)), stop.clone(), 8);
            let owners: Vec<_> = CharacterId::ALL
                .into_iter()
                .map(|id| registry.get(id).unwrap().owner())
                .collect();
            stop.cancel();
            for task in tasks {
                task.await.unwrap();
            }
            owners
        };
        {
            let timeline = SessionTimeline::from_config(TimelineConfig::Sqlite {
                database: path.clone(),
                session,
                root,
            })
            .unwrap();
            let stop = CancellationToken::new();
            let (registry, tasks) =
                CharacterRegistry::spawn(Arc::new(Mutex::new(timeline)), stop.clone(), 8);
            for (index, id) in CharacterId::ALL.into_iter().enumerate() {
                assert_eq!(registry.get(id).unwrap().owner(), first[index]);
            }
            stop.cancel();
            for task in tasks {
                task.await.unwrap();
            }
        }
        for suffix in ["", "-shm", "-wal"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
    }
}

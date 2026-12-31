use std::sync::{Arc, Weak};

use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::*;
use crate::{
    character::{AcceptanceContext, CharacterError, CharacterRegistry},
    finetune::{
        CaptureScope, CaptureStatus, FineTuneCaptureObserver, FineTuneCollector, SampleOutcome,
    },
    games::GamePolicy,
    generation::{
        GenerationError, GenerationObserver, GenerationRequest, LlmConversation, PreparedRequest,
        ProviderReply, ResponseGenerator,
    },
    interaction::TurnIntent,
    knowledge::{
        continuity::MailboxTopic,
        document_generation::select_for_generation as select_document_generation,
        generation_fusion::{
            GenerationRetrieval, select_lexical_generation, select_private_generation,
        },
        history_generation::render_archived_history_evidence,
        history_retrieval::{
            SemanticHistorySearchConfig, search_archived_history, search_archived_history_fts,
        },
        history_window::HistoryWindow,
        retrieval_fusion::{FusionMode, RetrievalMethod},
        runtime::KnowledgeRuntime,
    },
    settings::HistoryGenerationMode,
    timeline::selection::TimelineSelection,
    voice::{VoiceError, VoiceOptions, VoiceProvider},
};

pub(crate) trait ProviderDispatchFence: Send + Sync {
    fn validate_knowledge(
        &self,
        turn: crate::timeline::selection::TimelineTurn,
        latest: bool,
    ) -> Result<(), crate::timeline::domain::TimelineError>;
    fn before_provider(
        &self,
        request: RequestId,
        admission: crate::timeline::selection::TimelineAdmission,
        protocol: Option<RegenerateProtocol>,
    ) -> Result<(), String>;
}

#[derive(Clone)]
pub(crate) struct MessageHandler {
    pub(crate) characters: CharacterRegistry,
    pub(crate) registry: Arc<RequestRegistry>,
    pub(crate) generator: Arc<ResponseGenerator>,
    pub(crate) knowledge: Arc<KnowledgeRuntime>,
    pub(crate) isolated_history: bool,
    pub(crate) voice: Arc<dyn VoiceProvider>,
    pub(crate) admission: Weak<ChatApiState>,
    pub(crate) prompt_preparation: super::prompt_preparation::PromptPreparation,
    pub(crate) finetune: Option<FineTuneCollector>,
    pub(crate) selection_updates: watch::Receiver<TimelineSelection>,
    pub(crate) context_updates: watch::Receiver<u64>,
    pub(crate) games: Arc<GamePolicy>,
    pub(crate) assets: Option<Arc<crate::timeline::storage::assets::TimelineAssetStore>>,
    pub(crate) dispatch_fence: Arc<dyn ProviderDispatchFence>,
}

impl MessageHandler {
    pub(crate) async fn run_queue(
        self,
        mut queue: mpsc::Receiver<RequestId>,
        stop: CancellationToken,
    ) {
        // A template has one mailbox. A pending turn for one exact actor must
        // not block a sibling, but turns for the same life stay in FIFO order.
        let mut jobs = tokio::task::JoinSet::new();
        let mut active = std::collections::HashMap::new();
        let mut pending = std::collections::VecDeque::<(RequestId, Arc<RequestRecord>)>::new();
        let limit = queue.max_capacity();
        let topic = Arc::new(std::sync::Mutex::new(MailboxTopic::default()));
        loop {
            if stop.is_cancelled() {
                break;
            }
            let ready = pending
                .iter()
                .position(|(_, record)| active.values().all(|scope| scope != &record.exact_scope));
            let Some(index) = ready else {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    result = jobs.join_next_with_id(), if !jobs.is_empty() => {
                        let task_id = match result.expect("nonempty generation set") {
                            Ok((task_id, ())) => task_id,
                            Err(error) => {
                                tracing::error!(panicked = error.is_panic(), "request task terminated");
                                error.id()
                            }
                        };
                        active.remove(&task_id);
                    }
                    item = queue.recv(), if active.len() + pending.len() <= limit
                        && !active.values().any(Option::is_none) => {
                        let Some(id) = item else { break };
                        if let Some(record) = self.registry.get(id) {
                            pending.push_back((id, record));
                        }
                    }
                }
                continue;
            };
            let (id, record) = pending.remove(index).expect("pending generation");
            let scope = record.exact_scope.clone();
            let Some(message) = record.try_start() else {
                continue;
            };
            let handler = self.clone();
            let topic = topic.clone();
            let stopping = stop.clone();
            let span = tracing::info_span!("generation", request_id = %id,
                character = %record.snapshot().metadata.character_id);
            let task = jobs.spawn(
                async move {
                    let _guard = WorkGuard(Arc::clone(&record));
                    tracing::info!("request started");
                    handler
                        .process(Arc::clone(&record), message, topic, stopping)
                        .await;
                    let snapshot = record.snapshot();
                    let outcome = match &snapshot.state {
                        RequestState::Cancelled => "cancelled",
                        RequestState::Finished(RequestOutcome::Success(_)) => "success",
                        RequestState::Finished(RequestOutcome::TextGenerationFailed(_)) => {
                            "text_error"
                        }
                        RequestState::Finished(RequestOutcome::VoiceGenerationFailed {
                            ..
                        }) => "voice_error",
                        RequestState::Finished(RequestOutcome::InternalError(_)) => {
                            "internal_error"
                        }
                        RequestState::Pending | RequestState::Processing(_) => "incomplete",
                    };
                    tracing::info!(outcome, "request finished");
                }
                .instrument(span),
            );
            active.insert(task.id(), scope);
        }
        queue.close();
        for (_, record) in pending {
            record.cancel_with_reason(CancelReason::QueueDrain);
            record.finish_cancelled();
        }
        while let Some(result) = jobs.join_next().await {
            if let Err(error) = result {
                tracing::error!(
                    panicked = error.is_panic(),
                    "generation failed during shutdown"
                );
            }
        }
        while let Some(id) = queue.recv().await {
            if let Some(record) = self.registry.get(id) {
                record.cancel_with_reason(CancelReason::QueueDrain);
                record.finish_cancelled();
            }
        }
    }

    async fn process(
        &self,
        record: Arc<RequestRecord>,
        message: Box<dyn GenerationCommand>,
        mailbox: Arc<std::sync::Mutex<MailboxTopic>>,
        stop: CancellationToken,
    ) {
        let id = record.snapshot().metadata.id;
        let exact = record.exact_scope.as_ref();
        let Some(character) = self.characters.for_request(message.character_id(), exact) else {
            record.finish(RequestOutcome::InternalError(
                record.failure("active character owner unavailable".into()),
            ));
            return;
        };
        let owner = character.owner();
        let settings = record.admitted_settings();
        let roleplay = settings
            .values
            .dialogue
            .roleplay_mode
            .for_speaker(message.character_id());
        let actor = message.character_id();
        let profile = actor.runtime_profile();
        let destination = if matches!(message.source(), RequestSource::Game(_)) {
            VoiceDestination::Game
        } else {
            VoiceDestination::Launcher
        };
        let qualitative_relationships = message
            .game_context()
            .is_some_and(|game| game.qualitative_relationships);
        let prepared = tokio::select! {
            biased;
            _ = record.cancellation.cancelled() => { record.finish_cancelled(); return; }
            _ = stop.cancelled() => {
                record.cancel_with_reason(CancelReason::Shutdown);
                record.finish_cancelled();
                return;
            }
            result = self.prompt_preparation.prepare(
                &character,
                id,
                Arc::from(message.guidance()),
                message.intent(),
                message.at(),
                record.admission(),
                roleplay,
                qualitative_relationships,
                record.admitted_prompt(),
            ) => result,
        };
        let (mut context, prompt, post_dsl, variable_updates) = match prepared {
            Ok(prepared) => (
                prepared.context,
                prepared.prompt,
                prepared.post_dsl,
                prepared.variable_updates,
            ),
            Err(super::prompt_preparation::PromptPreparationError::Character(
                CharacterError::StaleState,
            )) => {
                record.cancel_with_reason(CancelReason::ContextChanged);
                record.finish_cancelled();
                return;
            }
            Err(error) => {
                record.finish(RequestOutcome::InternalError(
                    record.failure(error.to_string()),
                ));
                return;
            }
        };
        context.runtime_context = message.game_context().cloned().map(|mut runtime| {
            if !settings.values.dialogue.game_master_enabled {
                runtime.scene_directives = None;
            }
            Arc::new(runtime)
        });
        if let Some(runtime) = context.runtime_context.as_ref() {
            context.player_relationship.time_ms = runtime.relationship_time_ms;
            context.player_relationship.life = runtime.hardcore_scope.clone();
            context.player_relationship.social = runtime.relationship_social.clone();
            context.player_relationship.fit_participants();
        }
        let voice_options = destination.options(&settings, actor);
        let turn = context.turn;
        let mut acceptance = AcceptanceContext {
            retrieved_facts: Vec::new(),
            anchor: context.anchor,
            intent: context.focus.intent,
            state_revision: context.state.revision,
            turn: context.turn,
            game: context.game_key,
            game_guard: context.game_guard,
            memory_capacity: settings.values.memory.eviction_policy(),
            qualitative_relationships,
            player_relationship: context
                .player_relationship_enabled()
                .then(|| context.player_relationship.clone()),
            require_current_history: settings.values.history_generation.mode
                != HistoryGenerationMode::Off
                || settings.values.history_generation.limit_without_retrieval,
        };
        record.prepared(context.clone());
        let preset = record.admitted_preset();
        record.set_redaction_values(preset.diagnostic_redaction_values());
        record.set_preset_description(format!("{:?}", preset));
        let mut observer = self
            .finetune
            .as_ref()
            .filter(|collector| exact.is_none() && collector.enabled())
            .map(|collector| {
                collector.observer(CaptureScope {
                    request_id: id,
                    character_id: message.character_id().to_string(),
                    intent: message.intent(),
                    source: message.source(),
                })
            });
        let admitted_documents = settings
            .values
            .document_generation
            .sources
            .get(&message.character_id())
            .filter(|_| !self.isolated_history && exact.is_none() && profile.knowledge_enabled)
            .cloned()
            .map(|source| (message.character_id(), source));
        let turn_epoch = acceptance.turn.context_epoch;
        let context_invalidated = || async {
            if let Some(scope) = exact {
                self.characters.wait_for_actor_change(owner, scope).await;
            } else {
                context_epoch_changed(self.context_updates.clone(), turn_epoch).await;
            }
        };
        let mut topic = None;
        let generated = tokio::select! {
            biased;
            _ = record.cancellation.cancelled() => Err(GenerationStop::Cancelled(None)),
            _ = stop.cancelled() => Err(GenerationStop::Cancelled(Some(CancelReason::Shutdown))),
            _ = selection_changed(self.selection_updates.clone(), acceptance.turn.selection) => {
                Err(GenerationStop::Cancelled(Some(CancelReason::SelectionChanged)))
            }
            _ = context_invalidated() => Err(GenerationStop::Cancelled(Some(CancelReason::ContextChanged))),
            response = async {
                let focus = match context.focus.intent {
                    TurnIntent::Reply(id) | TurnIntent::React(id) => Some(id),
                    TurnIntent::Initiate => None,
                };
                use crate::knowledge::history_selection::{HistoryRoute, HistorySelection, RetrievalMonitor, RetrievalStage, Selection};
                let history_policy = settings.values.history_generation;
                let relations = if history_policy.use_relations { context.memory_relations.as_slice() } else { &[] };
                let mut game_selection = None;
                if !profile.knowledge_enabled {
                    record.history_route(HistoryRoute::KnowledgeDisabled);
                } else if history_policy.mode == HistoryGenerationMode::Off {
                    record.history_route(HistoryRoute::HistoryDisabled);
                }
                let mut reservation = crate::knowledge::memory_context::MemoryReservation::default();
                let (history_window, selected) = if !profile.knowledge_enabled {
                    let window = profile.history_message_limit.map(|limit| HistoryWindow::capture(&context.view, focus, limit));
                    (window, None)
                } else if exact.is_some() || self.isolated_history {
                    if context.actor_key() != owner.key()
                        || context.view.branch != context.turn.selection.branch_id
                        || context.view.through != context.turn.context_head
                        || exact.is_some_and(|scope| {
                            owner.session() != scope.session_id || context.character_id != scope.character_id
                                || context.turn.selection.branch_id != scope.branch_id
                        })
                    {
                        return Err(GenerationError::Retrieval("Private history scope changed".into()).into());
                    }
                    if history_policy.mode != HistoryGenerationMode::Off {
                        let validate = || async {
                            let latest = character.memories().await.map_err(|_| {
                                GenerationError::Retrieval("Private history snapshot unavailable".into())
                            })?;
                            if latest.anchor() != context.anchor || latest.selection != context.turn.selection
                                || latest.context_epoch != context.turn.context_epoch
                                || exact.is_some_and(|scope| !self.characters.exact_owner_current(owner, scope))
                            {
                                return Err(GenerationError::Retrieval("Private history lease expired".into()));
                            }
                            Ok(())
                        };
                        validate().await?;
                        let window = HistoryWindow::for_retrieval(&context.view, focus, history_policy);
                        if history_policy.continuity.enabled
                            && let TurnIntent::Reply(target) = context.focus.intent
                        {
                            topic = Some(mailbox.lock().expect("topic mailbox").prepare(
                                context.turn, history_policy, &context.view, target,
                            ));
                        }
                        let question = topic.as_ref().and_then(|topic| topic.previous_question());
                        let tail = history_policy.query_tail.unwrap_or(crate::settings::HistoryQueryTail {
                            messages: 0, ..Default::default()
                        });
                        let (query, _, budget) = LlmConversation::history_query(&context, &window, focus, Some(tail), question);
                        record.history_route(HistoryRoute::Private);
                        let mut trace = HistorySelection::new(history_policy, window.archived_count());
                        trace.query_budget = Some(Box::new(budget));
                        let mut total_us = None;
                        let retrieval = GenerationRetrieval::new(&context, &window, &query, history_policy);
                        let result = crate::knowledge::history_selection::timed(&mut total_us,
                            select_private_generation(&mut trace, |stage| record.retrieval_stage(Some(stage)),
                                &self.knowledge, retrieval, topic.as_mut())).await;
                        trace.timing.total_us = total_us;
                        record.retrieval_stage(None);
                        validate().await?;
                        if result.is_err() {
                            trace.outcome = Selection::Failed;
                            trace.candidates.clear();
                        }
                        record.history_selection(trace);
                        let selected = result.map_err(|_| GenerationError::Retrieval("private history retrieval failed".into()))?;
                        reservation = selected.reservation;
                        ((selected.uses_archive || !history_policy.search_history).then_some(window), selected.text)
                    } else {
                        let query = LlmConversation::memory_query(&context);
                        let facts = crate::knowledge::KnowledgeRetrieval::lexical()
                            .select_with_relations_at(context.character_id, &context.memories,
                                &context.memory_islands, relations, &query, context.turn)
                            .await.map_err(|_| GenerationError::Retrieval("private memory retrieval failed".into()))?;
                        reservation = facts.reservation;
                        (None, facts.text)
                    }
                } else {
                    let started = std::time::Instant::now();
                    let progress = |stage| record.retrieval_stage(Some(stage));
                    let mut timing = Default::default();
                    // Off still includes local facts, without acquiring the embedding/reranking runtime.
                    let lexical_only = matches!(history_policy.mode, HistoryGenerationMode::Off | HistoryGenerationMode::KeywordFts)
                        || (!history_policy.search_memory && matches!(history_policy.mode, HistoryGenerationMode::Keyword | HistoryGenerationMode::Fts));
                    let lease = if lexical_only {None} else {Some(match self.knowledge.try_read() {
                        Some(ready) => ready,
                        None => {
                            let loaded = RetrievalMonitor { timing: &mut timing, progress: &progress }
                                .measure(RetrievalStage::WaitingForModels, self.knowledge.read()).await;
                            record.retrieval_stage(None);
                            loaded.map_err(|error| GenerationError::Retrieval(format!("knowledge runtime unavailable: {error}")))?
                        }
                    })};
                    let lexical = crate::knowledge::KnowledgeRetrieval::lexical();
                    let knowledge = lease.as_deref().unwrap_or(&lexical);
                    let history_window = (history_policy.mode != HistoryGenerationMode::Off).then(|| {
                        HistoryWindow::for_retrieval(&context.view, focus, history_policy)
                    });
                    let checks_knowledge = !knowledge.is_lexical() || history_policy.mode != HistoryGenerationMode::Off;
                    let latest = matches!(message.at(), crate::timeline::ContextPosition::Latest);
                    if checks_knowledge {
                        self.dispatch_fence.validate_knowledge(context.turn, latest).map_err(GenerationStop::knowledge)?;
                    }
                    let joint_semantic = !knowledge.is_lexical()
                        && history_policy.mode.vector();
                    let joint_lexical = knowledge.is_lexical()
                        && matches!(history_policy.mode, HistoryGenerationMode::Keyword | HistoryGenerationMode::Fts | HistoryGenerationMode::KeywordFts);
                    if latest && history_policy.continuity.enabled && (joint_lexical || joint_semantic)
                        && let TurnIntent::Reply(target) = context.focus.intent
                    {
                        topic = Some(mailbox.lock().expect("topic mailbox").prepare(
                            context.turn, history_policy, &context.view, target,
                        ));
                    }
                    let question = topic.as_ref().and_then(|topic| topic.previous_question());
                    let tail = history_policy.query_tail.or_else(|| question.map(|_| Default::default()));
                    let (query, compact_history, query_budget) = match history_window.as_ref() {
                        Some(window) => {
                            let (query, compact, budget) = LlmConversation::history_query(&context, window, focus, tail, question);
                            (query, compact, Some(Box::new(budget)))
                        }
                        None => (LlmConversation::memory_query(&context), None, None),
                    };
                    let searchable = if history_policy.mode == HistoryGenerationMode::Off || history_policy.search_memory {
                        context.memories.as_slice()
                    } else { &[] };
                    let mut selected = if joint_lexical || joint_semantic {
                        None
                    } else {
                        let facts = knowledge
                            .select_with_relations_at(context.character_id, searchable, &context.memory_islands, relations, &query, context.turn)
                            .await
                            .map_err(|error| GenerationError::Retrieval(
                                format!("knowledge retrieval failed: {error}")
                            ))?;
                        reservation = facts.reservation;
                        facts.text
                    };
                    if let Some(window) = history_window.as_ref() {
                        let history_query = compact_history.as_ref().unwrap_or(&query);
                        let retrieval = GenerationRetrieval::new(&context, window, history_query, history_policy);
                        let bounds = retrieval.bounds;
                        let joint_search = joint_semantic || joint_lexical;
                        record.history_route(if joint_search { HistoryRoute::Joint } else { HistoryRoute::Separate });
                        let mut trace = HistorySelection::new(history_policy, window.archived_count());
                        trace.timing = timing;
                        trace.query_budget = query_budget;
                        if trace.archived == 0 { trace.outcome = Selection::EmptyArchive; }
                        if history_query.is_empty() {
                            if trace.archived != 0 {
                                trace.outcome = Selection::EmptyQuery;
                            }
                            if joint_search {
                                selected = crate::knowledge::memory_context::render_memory_islands(retrieval.islands);
                            }
                        } else if joint_semantic {
                            let joint = knowledge.select_joint_semantic_generation(
                                retrieval,
                                topic.as_mut(),
                                context.turn,
                                &mut trace,
                                &progress,
                            ).await;
                            record.retrieval_stage(None);
                            let joint = joint.map_err(|error| GenerationError::Retrieval(
                                format!("combined semantic generation evidence rejected: {error}")
                            ))?;
                            reservation = joint.reservation;
                            selected = joint.text;
                        } else {
                            let config = if joint_lexical { bounds.lexical_candidates() } else { bounds };
                            let history_result = match history_policy.mode {
                                HistoryGenerationMode::Off => unreachable!(),
                                HistoryGenerationMode::Keyword | HistoryGenerationMode::KeywordFts => {
                                    search_archived_history(context.character_id, &context.view, window, history_query, config)
                                }
                                HistoryGenerationMode::Fts => {
                                    search_archived_history_fts(context.character_id, &context.view, window, history_query, config)
                                }
                                HistoryGenerationMode::VectorFts | HistoryGenerationMode::VectorKeywordFts => return Err(GenerationError::Retrieval("Combined vector search requires an embedding model".into()).into()),
                                HistoryGenerationMode::Vector | HistoryGenerationMode::Fusion => {
                                    knowledge.search_archived_history_semantic_at(
                                        context.character_id, &context.view, window, history_query,
                                        SemanticHistorySearchConfig {
                                            bounds: config,
                                            mode: if history_policy.mode == HistoryGenerationMode::Vector {
                                                FusionMode::VectorOnly
                                            } else {
                                                FusionMode::Union
                                            },
                                            minimum_cosine: None,
                                        },
                                        context.turn,
                                    ).await
                                }
                            }.map_err(|error| GenerationError::Retrieval(format!(
                                "selected history retrieval failed: {error}"
                            )))?;
                            if joint_lexical {
                                let method = if history_policy.mode == HistoryGenerationMode::Fts {
                                    RetrievalMethod::Fts
                                } else {
                                    RetrievalMethod::Keyword
                                };
                                let joint = select_lexical_generation(
                                    retrieval,
                                    &history_result,
                                    method,
                                    topic.as_mut(),
                                    &mut trace,
                                ).map_err(|error| GenerationError::Retrieval(format!(
                                    "combined generation evidence rejected: {error}"
                                )))?;
                                reservation = joint.reservation;
                                selected = joint.text;
                            } else {
                                let evidence = render_archived_history_evidence(
                                context.character_id, &context.view, window, &history_result,
                                usize::from(history_policy.max_results),
                                usize::from(history_policy.max_content_chars),
                                ).map_err(|error| GenerationError::Retrieval(format!(
                                    "history evidence rejected: {error}"
                                )))?;
                                trace.separate_history(&history_result);
                                if let Some(evidence) = evidence {
                                    match &mut selected {
                                        Some(text) => { text.push('\n'); text.push_str(&evidence); }
                                        None => selected = Some(evidence),
                                    }
                                }
                            }
                        }
                        trace.timing.total_us = Some(started.elapsed().as_micros().try_into().unwrap_or(u64::MAX));
                        game_selection = Some(trace);
                    }
                    drop(lease);
                    if let Some(source) = settings.values.document_generation.sources.get(&context.character_id) {
                        let source = source.clone();
                        let character = context.character_id;
                        let document_query = query.chars().take(512).collect::<String>();
                        let max_results = usize::from(settings.values.document_generation.max_results);
                        let max_content_chars = usize::from(settings.values.document_generation.max_content_chars);
                        let documents = tokio::task::spawn_blocking(move || {
                            select_document_generation(character, &source.root, &source.index, &document_query, max_results, max_content_chars)
                        }).await.map_err(|error| GenerationError::Retrieval(format!(
                            "document retrieval task failed: {error}"
                        )))?.map_err(|error| GenerationError::Retrieval(format!(
                            "selected document retrieval failed: {error}"
                        )))?;
                        if let Some(documents) = documents {
                            match &mut selected {
                                Some(text) => { text.push('\n'); text.push_str(&documents); }
                                None => selected = Some(documents),
                            }
                        }
                    }
                    if checks_knowledge {
                        self.dispatch_fence.validate_knowledge(context.turn, latest).map_err(GenerationStop::knowledge)?;
                    }
                    (history_window, selected)
                };
                let history_window = history_window.or_else(|| {
                    (profile.knowledge_enabled && history_policy.mode == HistoryGenerationMode::Off
                        && history_policy.limit_without_retrieval)
                        .then(|| HistoryWindow::capture(&context.view, focus, history_policy.active_messages.into()))
                });
                if exact.is_none() && profile.knowledge_enabled && history_window.is_some() {
                    let latest = character.memories().await.map_err(|error| {
                        GenerationError::Retrieval(format!("history selection check failed: {error}"))
                    })?;
                    if latest.anchor() != context.anchor {
                        return Err(GenerationStop::Cancelled(Some(CancelReason::ContextChanged)));
                    }
                }
                if let Some(trace) = game_selection {
                    record.history_selection(trace);
                }
                let mut tools = settings.values.tools.clone();
                if !profile.tools_enabled {
                    tools.enabled = false;
                    tools.max_depth = 0;
                }
                // Consent may have changed while this turn was queued or retrieving context.
                let current_capture = self.admission.upgrade().and_then(|state| state.current_capture());
                context.view.restrict_images(|message| {
                    super::image_access::allowed(&settings.values.capture, current_capture.as_ref(), message)
                });
                if profile.knowledge_enabled && history_policy.mode != HistoryGenerationMode::Off {
                    acceptance.retrieved_facts = reservation.retrieved_facts(&context.memories);
                }
                let active_memory = if profile.knowledge_enabled {
                    reservation.fill(&context.memories, settings.values.memory.into())
                } else {
                    Default::default()
                };
                if let Some(budget) = active_memory.overflow {
                    record.memory_budget(budget);
                }
                let request = GenerationRequest::new(context, preset, selected)
                    .with_diagnostic_id(id)
                    .with_active_memory(active_memory.text)
                    .with_retries(settings.values.dialogue.retries)
                    .with_timing(settings.values.dialogue.timing)
                    .with_image_history(
                        exact.is_none() && settings.values.dialogue.image_inline_description,
                        settings.values.dialogue.history_image_keep_recent,
                    )
                    .with_image_quality(settings.values.dialogue.image_quality)
                    .with_image_description_detail(settings.values.dialogue.image_description_detail)
                    .with_history_window(history_window)
                    .with_inline_graph(profile.knowledge_enabled && history_policy.inline_graph && history_policy.mode != HistoryGenerationMode::Off)
                    .with_model_memory_policy(settings.values.memory.model_add_policy())
                    .with_prompt(prompt)
                    .with_post_dsl(post_dsl)
                    .with_prompt_variables(variable_updates)
                    .with_tools(tools)
                    .with_assets(self.assets.clone());
                if exact.is_some_and(|scope| !self.characters.exact_owner_current(owner, scope)) {
                    return Err(GenerationError::Response("Hardcore actor lease expired".into()).into());
                }
                self.dispatch_fence
                    .before_provider(id, record.admission(), record.regenerate_protocol())
                    .map_err(GenerationError::Response)?;
                let mut combined = RecordObserver {
                    voice: &self.voice,
                    options: voice_options.as_ref(),
                    roleplay,
                    record: &record,
                    capture: observer.as_mut(),
                };
                let response = self.generator.generate_observed(request, &mut combined).await?;
                if let Some((character, source)) = admitted_documents {
                    tokio::task::spawn_blocking(move || {
                        crate::knowledge::document_index::load_verified(
                            &source.root,
                            character,
                            &source.index,
                        )
                    })
                    .await
                    .map_err(|error| GenerationError::Response(format!(
                        "post-generation document verification task failed: {error}"
                    )))?
                    .map_err(|error| GenerationError::Response(format!(
                        "selected document evidence changed before acceptance: {error}"
                    )))?;
                }
                Ok(response)
            } => response,
        };
        let capture = self.persist_observation(observer.as_ref());
        if capture.sample_id.is_some() || capture.warning.is_some() {
            record.dataset_capture(capture.sample_id, capture.warning.clone());
        }
        let proposed = match generated {
            Ok(proposed) => proposed,
            Err(GenerationStop::Failed(error)) => {
                self.finish_dataset_outcome(
                    &record,
                    &capture,
                    None,
                    SampleOutcome::AcceptanceFailed,
                );
                record.finish(RequestOutcome::TextGenerationFailed(error));
                return;
            }
            Err(GenerationStop::Cancelled(reason)) => {
                if let Some(reason) = reason {
                    record.cancel_with_reason(reason);
                }
                self.finish_dataset_outcome(
                    &record,
                    &capture,
                    None,
                    SampleOutcome::CancelledBeforeAccept,
                );
                record.finish_cancelled();
                return;
            }
        };
        let text = Arc::clone(proposed.text());
        if !record.text_ready(Arc::clone(&text)) {
            self.finish_dataset_outcome(
                &record,
                &capture,
                None,
                SampleOutcome::CancelledBeforeAccept,
            );
            record.finish_cancelled();
            return;
        }
        let speech = voice_options.and_then(|options| {
            let spoken = roleplay.speech(text);
            (!spoken.trim().is_empty()).then_some((options, spoken))
        });
        if !record.begin_accepting() {
            self.finish_dataset_outcome(
                &record,
                &capture,
                None,
                SampleOutcome::CancelledBeforeAccept,
            );
            record.finish_cancelled();
            return;
        }
        let turn_selection = acceptance.turn.selection;
        let mut accepted = match character
            .accept(id, acceptance, proposed, message.audience().clone())
            .await
        {
            Ok(response) => {
                let event_id = response.event_id;
                mailbox
                    .lock()
                    .expect("topic mailbox")
                    .accept(turn, event_id, topic);
                response
            }
            Err(error) => {
                self.finish_dataset_outcome(
                    &record,
                    &capture,
                    None,
                    SampleOutcome::AcceptanceFailed,
                );
                let mut failure = record.failure(error.to_string());
                if matches!(error, CharacterError::StaleState) {
                    failure.kind = InternalFailureKind::ContextChanged;
                }
                record.finish(RequestOutcome::InternalError(failure));
                return;
            }
        };
        if !record.mark_applied() {
            return;
        }
        if let Some(invite) = accepted.game_invite.clone()
            && let Some(admission) = self.admission.upgrade()
            && let Some(Err(error)) = admission.submit_game_invite(
                &self.games,
                message.character_id(),
                invite,
                RequestSource::GameFollowUp,
            )
        {
            tracing::warn!(%error, "game follow-up reaction was not admitted");
        }
        let same_target = |current: &crate::settings::SettingsSnapshot| {
            destination.current(actor, &settings, current)
        };
        let speech = speech.and_then(|(options, text)| {
            let updates = self.admission.upgrade()?.observe_delivery_settings()?;
            let active = same_target(&updates.borrow());
            active.then_some((options, text, updates))
        });
        let voice_attempted = speech.is_some();
        let voice_result = match speech {
            None => {
                tracing::debug!("voice synthesis skipped");
                Ok(None)
            }
            Some((options, text, mut updates)) => {
                record.generating_voice(accepted.event_id);
                tracing::info!("voice synthesis started");
                let voice = Arc::clone(&self.voice);
                let mut voice_task =
                    tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                        voice.synthesize(text, options).await
                    }));
                let result = tokio::select! {
                    biased;
                    _ = record.cancellation.cancelled() => None,
                    _ = stop.cancelled() => {
                        record.cancel_with_reason(CancelReason::Shutdown);
                        None
                    }
                    _ = selection_changed(self.selection_updates.clone(), turn_selection) => {
                        record.cancel_with_reason(CancelReason::SelectionChanged);
                        None
                    }
                    _ = context_invalidated() => {
                        record.cancel_with_reason(CancelReason::ContextChanged);
                        None
                    }
                    _ = updates.wait_for(|current| !same_target(current)) => None,
                    result = &mut voice_task => Some(result),
                };
                match result {
                    None => {
                        voice_task.abort();
                        let _ = voice_task.await;
                        Ok(None)
                    }
                    Some(_) if !same_target(&updates.borrow()) => Ok(None),
                    Some(result) => match result {
                        Ok(Ok(audio)) => {
                            tracing::info!(bytes = audio.bytes.len(), "voice synthesis completed");
                            Ok(Some(audio))
                        }
                        Ok(Err(error)) => {
                            tracing::warn!("voice synthesis failed; see request diagnostics");
                            Err(error)
                        }
                        Err(error) => Err(VoiceError::Generation(format!(
                            "voice worker stopped: {error}"
                        ))),
                    },
                }
            }
        };
        let voice_result = if voice_attempted && record.voice_finished() {
            Ok(None)
        } else {
            voice_result
        };
        let (audio, voice_error) = match voice_result {
            Ok(audio) => (audio, None),
            Err(error) => (None, Some(error)),
        };
        self.finish_dataset_outcome(
            &record,
            &capture,
            Some(accepted.event_id),
            if voice_error.is_some() {
                SampleOutcome::AcceptedVoiceFailed
            } else {
                SampleOutcome::Accepted
            },
        );
        accepted.audio = audio;
        let outcome = match voice_error {
            Some(error) => RequestOutcome::VoiceGenerationFailed {
                response: accepted,
                error,
            },
            None => RequestOutcome::Success(accepted),
        };
        record.finish(outcome);
    }

    fn finish_dataset_outcome(
        &self,
        record: &Arc<RequestRecord>,
        capture: &CaptureStatus,
        accepted_event_id: Option<crate::timeline::EventId>,
        outcome: SampleOutcome,
    ) {
        let (Some(collector), Some(sample_id)) = (&self.finetune, capture.sample_id) else {
            return;
        };
        if let Err(error) = collector.enqueue_outcome(
            sample_id,
            record.snapshot().metadata.id,
            accepted_event_id,
            outcome,
        ) {
            let warning = match capture.warning.as_deref() {
                Some(warning) => format!("{warning}; dataset outcome: {error}"),
                None => format!("dataset outcome: {error}"),
            };
            record.dataset_capture(Some(sample_id), Some(Arc::from(warning)));
        }
    }

    fn persist_observation(&self, observer: Option<&FineTuneCaptureObserver>) -> CaptureStatus {
        let (Some(collector), Some(observer)) = (&self.finetune, observer) else {
            return CaptureStatus::default();
        };
        let Some(captured) = observer.captured() else {
            return observer.status().clone();
        };
        collector
            .enqueue(captured)
            .unwrap_or_else(|error| CaptureStatus {
                sample_id: None,
                warning: Some(Arc::from(error.to_string())),
            })
    }
}

enum GenerationStop {
    Failed(GenerationError),
    Cancelled(Option<CancelReason>),
}

impl From<GenerationError> for GenerationStop {
    fn from(error: GenerationError) -> Self {
        Self::Failed(error)
    }
}

impl GenerationStop {
    fn knowledge(error: crate::timeline::domain::TimelineError) -> Self {
        match error {
            crate::timeline::domain::TimelineError::ConcurrentWrite => {
                Self::Cancelled(Some(CancelReason::ContextChanged))
            }
            other => Self::Failed(GenerationError::Retrieval(other.to_string())),
        }
    }
}

async fn context_epoch_changed(mut updates: watch::Receiver<u64>, captured: u64) {
    loop {
        if *updates.borrow_and_update() != captured {
            return;
        }
        if updates.changed().await.is_err() {
            return;
        }
    }
}

async fn selection_changed(
    mut updates: watch::Receiver<TimelineSelection>,
    captured: TimelineSelection,
) {
    loop {
        if *updates.borrow_and_update() != captured {
            return;
        }
        if updates.changed().await.is_err() {
            return;
        }
    }
}

struct WorkGuard(Arc<RequestRecord>);

struct RecordObserver<'a> {
    voice: &'a Arc<dyn VoiceProvider>,
    options: Option<&'a VoiceOptions>,
    roleplay: crate::settings::RoleplayMode,
    record: &'a RequestRecord,
    capture: Option<&'a mut FineTuneCaptureObserver>,
}

impl GenerationObserver for RecordObserver<'_> {
    fn retry_scheduled(&mut self, status: Option<u16>, next: usize, total: u8, delay_ms: u64) {
        tracing::warn!(
            target: "neuromita::diagnostics::provider",
            request_id = %self.record.snapshot().metadata.id, http_status = status, next_attempt = next,
            max_attempts = total, delay_ms, "provider retry scheduled"
        );
    }

    fn request_prepared(&mut self, request: PreparedRequest) {
        if let Some(capture) = &mut self.capture {
            capture.request_prepared(request.clone());
        }
        self.record.provider_requested(request);
    }

    fn stream_delta(&mut self, delta: &str) {
        self.record.stream_delta(delta);
    }

    fn stream_reset(&mut self) {
        self.record.stream_reset();
    }

    fn tool_opener(&mut self, depth: usize, text: &str) -> bool {
        self.record.queue_tool_opener(depth, text, || {
            let options = self.options?.clone();
            let spoken = self.roleplay.speech(Arc::from(text));
            if spoken.trim().is_empty() {
                return None;
            }
            let voice = self.voice.clone();
            Some(Box::pin(
                async move { voice.synthesize(spoken, options).await },
            ))
        })
    }

    fn tool_started(
        &mut self,
        name: &str,
        args: &serde_json::Map<String, serde_json::Value>,
        spoken: &str,
    ) {
        self.record.tool_started(name, args, spoken);
    }

    fn tool_finished(&mut self) {
        self.record.tool_finished();
    }

    fn response_received(&mut self, response: ProviderReply) {
        if let Some(capture) = &mut self.capture {
            capture.response_received(response.clone());
        }
        self.record.provider_replied(response);
    }

    fn failed(&mut self, error: &GenerationError) {
        if let Some(capture) = &mut self.capture {
            capture.failed(error);
        }
        self.record.provider_failed(error);
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        if !self.0.snapshot().state.is_terminal() {
            self.0.finish(RequestOutcome::InternalError(
                self.0.failure("request worker stopped unexpectedly".into()),
            ));
        }
    }
}

#[cfg(test)]
mod knowledge_fence_tests {
    use super::*;
    use crate::identity::{CharacterId, EventId};
    use crate::timeline::{SessionTimeline, domain::TimelineError};

    #[test]
    fn latest_head_advance_cancels_before_dispatch_without_relaxing_the_fence() {
        let mut timeline = SessionTimeline::new();
        let turn = timeline
            .capture_turn(CharacterId::Kind, None, timeline.anchor())
            .unwrap();
        timeline.assert_knowledge_turn(turn, true).unwrap();
        timeline
            .observe(CharacterId::Crazy, EventId::new(), "private".into())
            .unwrap();
        timeline.assert_knowledge_turn(turn, false).unwrap();
        let error = timeline.assert_knowledge_turn(turn, true).unwrap_err();
        assert!(matches!(
            GenerationStop::knowledge(error),
            GenerationStop::Cancelled(Some(CancelReason::ContextChanged))
        ));
    }

    #[test]
    fn storage_error_with_identical_text_is_still_a_retrieval_failure() {
        let message = TimelineError::ConcurrentWrite.to_string();
        assert!(matches!(
            GenerationStop::knowledge(TimelineError::Storage(message)),
            GenerationStop::Failed(GenerationError::Retrieval(_))
        ));
    }
}

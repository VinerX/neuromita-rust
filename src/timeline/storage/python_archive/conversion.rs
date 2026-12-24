use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use super::assets::{AssetCatalog, contains_python_media, convert_message_content};
use super::{BoundPythonArchive, PythonArchiveError, PythonEvent};
use crate::identity::{CharacterId, EventId};
use crate::timeline::domain::{
    ActorKey, Branch, BranchId, BranchInfo, CausalLink, CausalRelation, CharacterOwner, EventDraft,
    EventKind, Receipt, SessionId, SessionProvenance, TimelineError, TimelineFact, TimelineStore,
};

/// Detached canonical facts and receipts. No Timeline/SQLite/AssetStore writes take place.
/// Unsupported Python semantics cause a hard error rather than a lossy import.
#[derive(Debug)]
pub struct PreparedPythonCanonical {
    session: SessionId,
    branches: Vec<Branch>,
    provenance: SessionProvenance,
}

impl PreparedPythonCanonical {
    pub(super) fn matches_session(&self, destination: &TimelineStore, existing: &[Branch]) -> bool {
        if destination.session_provenance(self.session) != Some(&self.provenance)
            || destination.owners(self.session).len() != CharacterId::ALL.len()
            || CharacterId::ALL
                .into_iter()
                .any(|id| destination.primary_owner(self.session, id).is_none())
        {
            return false;
        }
        let branches = existing
            .iter()
            .filter(|branch| branch.info.session_id == self.session)
            .map(|branch| (branch.info.id, branch))
            .collect::<HashMap<_, _>>();
        branches.len() == self.branches.len()
            && self.branches.iter().all(|expected| {
                branches.get(&expected.info.id).is_some_and(|actual| {
                    actual.info == expected.info
                        && actual.events == expected.events
                        && actual.receipts == expected.receipts
                })
            })
    }

    pub fn session_id(&self) -> SessionId {
        self.session
    }

    pub fn fact(&self, id: EventId) -> Option<&TimelineFact> {
        self.branches
            .iter()
            .flat_map(|branch| &branch.events)
            .find(|fact| fact.draft.id == id)
    }

    #[cfg(feature = "sqlite-system")]
    pub(crate) fn into_private_receipts(
        mut self,
    ) -> Result<Vec<(String, Receipt)>, PythonArchiveError> {
        if self.branches.len() != 1 {
            return Err(PythonArchiveError::Invalid("expected one private branch"));
        }
        let mut receipts = self
            .branches
            .remove(0)
            .receipts
            .into_iter()
            .collect::<Vec<_>>();
        receipts.sort_by_key(|(_, r)| r.result.first().map(|f| f.sequence));
        Ok(receipts)
    }

    pub fn receipt_count(&self) -> usize {
        self.branches
            .iter()
            .map(|branch| branch.receipts.len())
            .sum()
    }

    pub fn provenance(&self) -> &SessionProvenance {
        &self.provenance
    }
}

impl BoundPythonArchive<'_> {
    /// A Python session predates native actor identity, so its one-time import
    /// mints the primary instance each template needs. Nothing else reuses this.
    fn legacy_primary_owners(session: SessionId) -> Vec<CharacterOwner> {
        CharacterId::ALL
            .into_iter()
            .map(|template| {
                CharacterOwner::primary(
                    ActorKey::new(session, crate::identity::ActorId::new()),
                    template,
                )
            })
            .collect()
    }

    fn verified_replay(
        &self,
        assets: &crate::timeline::storage::assets::TimelineAssetStore,
    ) -> Result<SessionId, PythonArchiveError> {
        for reference in self.source.assets.values() {
            assets
                .verify(reference)
                .map_err(|_| PythonArchiveError::Invalid("imported asset missing or corrupt"))?;
        }
        Ok(self.native_session())
    }

    /// Revalidate the current destination, stage verified binaries, and atomically
    /// install the complete canonical session with its exact Python provenance.
    /// If native publication fails, staged orphan blobs may remain, but no
    /// partial Timeline facts or receipts are exposed.
    pub fn import_memory(
        &self,
        destination: &mut TimelineStore,
        assets: &crate::timeline::storage::assets::TimelineAssetStore,
    ) -> Result<SessionId, PythonArchiveError> {
        let (bound, replay) = self.source.check_memory(destination, &self.observers)?;
        if replay {
            return bound.verified_replay(assets);
        }
        let prepared = bound.prepare_canonical()?;
        let owners = Self::legacy_primary_owners(prepared.session);
        bound.stage_assets(assets)?;
        let session = prepared.session;
        destination
            .install_archive_branches_with_provenance(
                prepared.branches,
                Some(prepared.provenance),
                owners,
            )
            .map_err(native_install_error)?;
        Ok(session)
    }

    /// SQLite validates collisions again inside its write transaction. Asset
    /// staging precedes that transaction; a failed commit never publishes a
    /// partial session even when content-addressed orphan files remain.
    #[cfg(feature = "sqlite-system")]
    pub fn import_sqlite(
        &self,
        destination: &mut crate::timeline::storage::SqliteTimelineRepository,
        assets: &crate::timeline::storage::assets::TimelineAssetStore,
    ) -> Result<SessionId, PythonArchiveError> {
        let (bound, replay) = self.source.check_sqlite(destination, &self.observers)?;
        if replay {
            return bound.verified_replay(assets);
        }
        let prepared = bound.prepare_canonical()?;
        let owners = Self::legacy_primary_owners(prepared.session);
        bound.stage_assets(assets)?;
        let session = prepared.session;
        match destination.archive_install_with_provenance(
            prepared.branches,
            Some(prepared.provenance),
            owners,
        ) {
            Ok(()) => Ok(session),
            Err(TimelineError::Conflict) => {
                // Another writer may have published the same archive after our snapshot.
                let (winner, replay) = self.source.check_sqlite(destination, &self.observers)?;
                if replay {
                    winner.verified_replay(assets)
                } else {
                    Err(native_install_error(TimelineError::Conflict))
                }
            }
            Err(error) => Err(native_install_error(error)),
        }
    }

    /// Transform only known semantically equivalent Python events to native drafts
    /// and receipts. Verify the detached result with the *native* replay validator.
    /// A revelation is a distinct fact at the original disclosure sequence.
    pub fn prepare_canonical(&self) -> Result<PreparedPythonCanonical, PythonArchiveError> {
        let id_map = self
            .source
            .identities
            .events
            .iter()
            .map(|id| (id.source.as_str(), EventId(id.candidate_uuid)))
            .collect::<HashMap<_, _>>();
        let branch_map = self
            .source
            .identities
            .branches
            .iter()
            .map(|id| (id.source.as_str(), BranchId(id.candidate_uuid)))
            .collect::<HashMap<_, _>>();
        let session = self.native_session();
        let event_lookup = self
            .source
            .envelope
            .events
            .iter()
            .map(|event| (event.event_id.as_str(), event))
            .collect::<HashMap<_, _>>();
        // Python keeps the first learned_at until reset, whereas a native
        // revelation replaces it. Never silently reorder previously known facts.
        if self.source.disclosure_sites().iter().any(|site| {
            site.witnesses
                .iter()
                .any(|witness| witness.target_known_before)
        }) {
            return Err(PythonArchiveError::Invalid(
                "disclosure would change first acquisition",
            ));
        }
        let mut drafts = HashMap::new();
        for event in &self.source.envelope.events {
            let draft = native_draft(
                event,
                &id_map,
                &self.observers,
                &branch_map,
                &self.source.envelope.branches,
                &event_lookup,
                &self.source.assets,
            )?;
            drafts.insert(event.event_id.as_str(), draft);
        }
        let mut receipts: HashMap<&str, HashMap<String, Receipt>> = HashMap::new();
        for operation in &self.source.envelope.operations {
            let mut result = Vec::with_capacity(operation.event_ids.len());
            let mut receipt_drafts = Vec::with_capacity(operation.event_ids.len());
            for source_id in &operation.event_ids {
                let event = event_lookup
                    .get(source_id.as_str())
                    .ok_or(PythonArchiveError::Invalid("receipt source event missing"))?;
                let draft = drafts
                    .get(source_id.as_str())
                    .ok_or(PythonArchiveError::Invalid("receipt native event missing"))?
                    .clone();
                result.push(TimelineFact {
                    session_id: session,
                    branch_id: *branch_map
                        .get(operation.branch_id.as_str())
                        .ok_or(PythonArchiveError::Invalid("receipt branch missing"))?,
                    sequence: event.sequence,
                    draft: draft.clone(),
                });
                receipt_drafts.push(draft);
            }
            let command = operation
                .intent
                .get("command")
                .cloned()
                .ok_or(PythonArchiveError::Invalid("receipt command missing"))?;
            if !command.is_object() {
                return Err(PythonArchiveError::Invalid("receipt command not an object"));
            }
            receipts
                .entry(operation.branch_id.as_str())
                .or_default()
                .insert(
                    operation.key.clone(),
                    Receipt::new(command, receipt_drafts, result),
                );
        }
        let mut branches = Vec::with_capacity(self.source.envelope.branches.len());
        for branch in &self.source.envelope.branches {
            let id =
                *branch_map
                    .get(branch.branch_id.as_str())
                    .ok_or(PythonArchiveError::Invalid(
                        "native branch identity missing",
                    ))?;
            let events = self
                .source
                .envelope
                .events
                .iter()
                .filter(|event| event.branch_id == branch.branch_id)
                .map(|event| {
                    Ok(TimelineFact {
                        session_id: session,
                        branch_id: id,
                        sequence: event.sequence,
                        draft: drafts
                            .get(event.event_id.as_str())
                            .ok_or(PythonArchiveError::Invalid("native event missing"))?
                            .clone(),
                    })
                })
                .collect::<Result<Vec<_>, PythonArchiveError>>()?;
            let mut events = events;
            events.sort_by_key(|fact| fact.sequence);
            branches.push(Branch {
                info: BranchInfo {
                    id,
                    session_id: session,
                    parent: branch
                        .parent_branch_id
                        .as_ref()
                        .map(|parent| {
                            branch_map.get(parent.as_str()).copied().ok_or(
                                PythonArchiveError::Invalid("native parent identity missing"),
                            )
                        })
                        .transpose()?,
                    fork_sequence: branch.fork_sequence,
                    head_sequence: branch.head_sequence,
                    checkpoint: branch
                        .checkpoint_id
                        .as_ref()
                        .map(|checkpoint| {
                            id_map.get(checkpoint.as_str()).copied().ok_or(
                                PythonArchiveError::Invalid("native checkpoint identity missing"),
                            )
                        })
                        .transpose()?,
                },
                events,
                receipts: receipts
                    .remove(branch.branch_id.as_str())
                    .unwrap_or_default(),
            });
        }
        TimelineStore::validate_archive_receipts(&branches)
            .map_err(|_| PythonArchiveError::Invalid("native receipt replay rejected"))?;
        let provenance = self.provenance();
        TimelineStore::load_persisted_with_provenance(
            branches.clone(),
            vec![(session, provenance.clone())],
        )
        .map_err(|_| PythonArchiveError::Invalid("native session invariants rejected"))?;
        Ok(PreparedPythonCanonical {
            session,
            branches,
            provenance,
        })
    }
}

fn native_install_error(error: TimelineError) -> PythonArchiveError {
    match error {
        TimelineError::Conflict => PythonArchiveError::Invalid("native session identity conflict"),
        _ => PythonArchiveError::Invalid("native session installation failed"),
    }
}

fn native_draft(
    event: &PythonEvent,
    identities: &HashMap<&str, EventId>,
    observers: &BTreeMap<String, CharacterId>,
    branches: &HashMap<&str, BranchId>,
    branch_info: &[super::PythonBranch],
    events: &HashMap<&str, &PythonEvent>,
    assets: &AssetCatalog,
) -> Result<EventDraft, PythonArchiveError> {
    let kind = match event.kind.as_str() {
        "PlayerMessage" => EventKind::PlayerMessage,
        "CharacterMessage" => EventKind::CharacterMessage,
        "CharacterObservation" => EventKind::CharacterObservation,
        "SessionNote" => EventKind::SessionNote,
        "Checkpoint" => EventKind::Checkpoint,
        "BranchCreated" => EventKind::BranchCreated,
        "UnityEvent" => EventKind::UnityEvent,
        "GameStarted" => EventKind::GameStarted,
        "GameAction" => EventKind::GameAction,
        "GameEnded" => EventKind::GameEnded,
        "PlayerInactive" => EventKind::PlayerInactive,
        "ProactiveOpportunity" => EventKind::ProactiveOpportunity,
        "CharacterJoined" => EventKind::CharacterJoined,
        "CharacterLeft" => EventKind::CharacterLeft,
        "CharacterContextReset" => EventKind::CharacterContextReset,
        "EventObserved" => EventKind::CharacterKnowledgeRevealed,
        "MessageHidden" => EventKind::MessageHidden,
        "MessageRevised" => EventKind::MessageRevised,
        "MessageRestored" => EventKind::MessageRestored,
        _ => {
            return Err(PythonArchiveError::Invalid(
                "Python event semantics not representable in Rust",
            ));
        }
    };
    let mut payload = event
        .payload
        .as_object()
        .cloned()
        .ok_or(PythonArchiveError::Invalid("event payload not an object"))?;
    if kind == EventKind::CharacterKnowledgeRevealed {
        // Native knowledge grants are private and system-owned. Splitting a group
        // or discarding other links would change Python sequence/receipt identity.
        let [(relation, target)] = event.links.as_slice() else {
            return Err(PythonArchiveError::Invalid("unsupported disclosure links"));
        };
        if relation != "observes"
            || !payload.is_empty()
            || event.actor_id.is_some()
            || event.observers.len() != 1
        {
            return Err(PythonArchiveError::Invalid(
                "unsupported disclosure scope or metadata",
            ));
        }
        let target = identities
            .get(target.as_str())
            .ok_or(PythonArchiveError::Invalid("missing disclosure target"))?;
        payload.insert("event_ids".into(), json!([target.0]));
    } else if matches!(
        kind,
        EventKind::PlayerMessage
            | EventKind::CharacterMessage
            | EventKind::CharacterObservation
            | EventKind::SessionNote
    ) {
        convert_message_content(&mut payload, assets, false)?;
    } else if kind == EventKind::MessageHidden {
        if payload.len() != 1 {
            return Err(PythonArchiveError::Invalid(
                "unsupported Python hide payload",
            ));
        }
        let source_ids = payload
            .get("event_ids")
            .and_then(Value::as_array)
            .ok_or(PythonArchiveError::Invalid("Python hide targets missing"))?;
        let targets = source_ids
            .iter()
            .map(|id| {
                let source = id
                    .as_str()
                    .ok_or(PythonArchiveError::Invalid("Python hide target invalid"))?;
                identities
                    .get(source)
                    .map(|id| id.0.to_string())
                    .ok_or(PythonArchiveError::Invalid("Python hide target missing"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        payload.insert("event_ids".into(), json!(targets));
    } else if matches!(kind, EventKind::MessageRevised | EventKind::MessageRestored) {
        let required_fields = if kind == EventKind::MessageRevised {
            2
        } else {
            1
        };
        if payload.len() != required_fields {
            return Err(PythonArchiveError::Invalid(
                "unsupported Python presentation payload",
            ));
        }
        let source =
            payload
                .get("event_id")
                .and_then(Value::as_str)
                .ok_or(PythonArchiveError::Invalid(
                    "Python presentation target missing",
                ))?;
        let target = identities.get(source).ok_or(PythonArchiveError::Invalid(
            "Python presentation target unknown",
        ))?;
        if kind == EventKind::MessageRevised {
            let original = events.get(source).ok_or(PythonArchiveError::Invalid(
                "Python revision original missing",
            ))?;
            let changes = payload
                .get_mut("message")
                .and_then(Value::as_object_mut)
                .ok_or(PythonArchiveError::Invalid(
                    "Python revision changes missing",
                ))?;
            if let Some(external_id) = changes.get("message_id") {
                if original.payload.get("message_id") != Some(external_id) {
                    return Err(PythonArchiveError::Invalid(
                        "Python revision identity changed",
                    ));
                }
                changes.remove("message_id");
            }
            convert_message_content(&mut payload, assets, true)?;
        }
        payload.insert("event_id".into(), json!(target.0.to_string()));
    } else if contains_python_media(&event.payload) {
        return Err(PythonArchiveError::Invalid(
            "Python media requires typed native conversion",
        ));
    }
    let actor = event
        .actor_id
        .as_ref()
        .map(|actor| match actor.as_str() {
            "Player" | "player" => Ok("Player".to_owned()),
            "World" if kind == EventKind::SessionNote && !observers.contains_key(actor) => {
                Ok(actor.clone())
            }
            _ => observers
                .get(actor)
                .map(|id| id.as_str().to_owned())
                .ok_or(PythonArchiveError::Invalid("unbound Python actor")),
        })
        .transpose()?;
    let witnessed = event
        .observers
        .iter()
        .map(|id| {
            observers
                .get(id)
                .copied()
                .ok_or(PythonArchiveError::Invalid("unbound Python witness"))
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let links = event
        .links
        .iter()
        .filter(|(relation, _)| relation != "observes")
        .map(|(relation, target)| {
            Ok(CausalLink {
                relation: match relation.as_str() {
                    "reply_to" => CausalRelation::ReplyTo,
                    "react_to" => CausalRelation::ReactTo,
                    "caused_by" => CausalRelation::CausedBy,
                    _ => return Err(PythonArchiveError::Invalid("unsupported causal relation")),
                },
                event_id: *identities
                    .get(target.as_str())
                    .ok_or(PythonArchiveError::Invalid("native causal target missing"))?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if kind == EventKind::BranchCreated {
        let checkpoint = payload
            .get("checkpoint_id")
            .and_then(Value::as_str)
            .ok_or(PythonArchiveError::Invalid("fork checkpoint missing"))?;
        let checkpoint = identities
            .get(checkpoint)
            .ok_or(PythonArchiveError::Invalid(
                "native fork checkpoint missing",
            ))?;
        let parent = branch_info
            .iter()
            .find(|branch| branch.branch_id == event.branch_id)
            .and_then(|branch| branch.parent_branch_id.as_deref())
            .and_then(|id| branches.get(id))
            .ok_or(PythonArchiveError::Invalid("fork parent identity missing"))?;
        payload = json!({
            "parent_branch_id": parent.0.to_string(),
            "checkpoint_id": checkpoint.0.to_string(),
        })
        .as_object()
        .expect("known object")
        .clone();
    }
    let unix_microseconds = super::exact_time(&event.occurred_at)?.unix_microseconds;
    let occurred_at_unix_ms = u64::try_from(unix_microseconds.div_euclid(1000))
        .map_err(|_| PythonArchiveError::Invalid("native timestamp range"))?;
    let external_message_id = payload
        .get("message_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    Ok(EventDraft {
        id: *identities
            .get(event.event_id.as_str())
            .ok_or(PythonArchiveError::Invalid("native event identity missing"))?,
        kind,
        payload,
        actor,
        observers: witnessed,
        links,
        external_message_id,
        occurred_at_unix_ms,
        schema_version: event.schema_version,
    })
}

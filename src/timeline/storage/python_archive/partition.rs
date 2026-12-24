//! Partition only independently owned histories of a single Hardcore run.
//! The caller has already checked the full archive, including operation intents.
use super::{
    InspectedPythonArchive, PythonArchiveError, PythonEvent, PythonOperation, canonical_intent,
    inspect_python_archive,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, PythonArchiveError>;
use PythonArchiveError::Invalid;

#[derive(Default)]
struct Stream {
    events: Vec<PythonEvent>,
    operations: Vec<PythonOperation>,
}

impl InspectedPythonArchive {
    pub(crate) fn separate_instances(
        self,
        private: &BTreeSet<String>,
        head: u64,
    ) -> Result<(Self, BTreeMap<String, Self>)> {
        if private.is_empty() {
            return Ok((self, BTreeMap::new()));
        }
        let mut header = self.envelope;
        if header.branches.len() != 1
            || header.branches[0].head_sequence != head
            || !header.assets.is_empty()
        {
            return Err(Invalid(
                "private histories require one branch without attachments",
            ));
        }
        let mut streams = BTreeMap::<Option<String>, Stream>::new();
        streams.insert(None, Stream::default());
        let mut routes = BTreeMap::new();
        let mut events = std::mem::take(&mut header.events);
        events.sort_by_key(|e| e.sequence);
        for mut event in events {
            let route = event
                .observers
                .iter()
                .find(|id| private.contains(*id))
                .cloned();
            if route.is_some() && (event.observers.len() != 1 || event.sequence == head)
                || event
                    .actor_id
                    .as_ref()
                    .is_some_and(|id| private.contains(id) && Some(id) != route.as_ref())
            {
                return Err(Invalid("ambiguous private observer or stale world"));
            }
            routes.insert(event.event_id.clone(), route.clone());
            let stream = streams.entry(route).or_default();
            event.sequence = stream.events.len() as u64 + 1;
            stream.events.push(event);
        }
        let lookup = streams
            .values()
            .flat_map(|s| &s.events)
            .map(|e| (e.event_id.clone(), canonical_intent(e)))
            .collect::<BTreeMap<_, _>>();
        for op in std::mem::take(&mut header.operations) {
            let mut groups = BTreeMap::<Option<String>, Vec<String>>::new();
            for id in op.event_ids {
                groups
                    .entry(
                        routes
                            .get(&id)
                            .ok_or(Invalid("missing receipt route"))?
                            .clone(),
                    )
                    .or_default()
                    .push(id);
            }
            let command = &op.intent["command"];
            if groups.is_empty() || (groups.len() > 1 && command != &json!({})) {
                return Err(Invalid("cannot split compound operation"));
            }
            for (route, ids) in groups {
                let events = ids.iter().map(|id| &lookup[id]).collect::<Vec<_>>();
                streams
                    .get_mut(&route)
                    .ok_or(Invalid("unknown owner"))?
                    .operations
                    .push(PythonOperation {
                        key: op.key.clone(),
                        branch_id: op.branch_id.clone(),
                        event_ids: ids,
                        intent: json!({"events":events,"command":command}),
                    });
            }
        }
        let inspect = |stream: Stream| {
            let mut envelope = header.clone();
            envelope.branches[0].head_sequence = stream.events.len() as u64;
            envelope.events = stream.events;
            envelope.operations = stream.operations;
            inspect_python_archive(
                &serde_json::to_vec(&envelope).map_err(|_| PythonArchiveError::Encoding)?,
            )
        };
        let primary = inspect(
            streams
                .remove(&None)
                .ok_or(Invalid("missing primary stream"))?,
        )?;
        let mut journals = BTreeMap::new();
        for (route, stream) in streams {
            journals.insert(
                route.ok_or(Invalid("missing private owner"))?,
                inspect(stream)?,
            );
        }
        Ok((primary, journals))
    }
}

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use thiserror::Error;
use tokio::sync::broadcast;

use super::{record::AdmittedConfiguration, *};
use crate::timeline::selection::TimelineAdmission;

fn accepted_response(complete: bool, requested: bool, outcome: Option<&DiagnosticOutcome>) -> bool {
    complete
        && requested
        && matches!(
            outcome,
            Some(
                DiagnosticOutcome::Success { .. }
                    | DiagnosticOutcome::PartialError { .. }
                    | DiagnosticOutcome::AcceptedElsewhere { .. }
            )
        )
}

impl RequestTrace {
    fn has_accepted_response(&self) -> bool {
        accepted_response(
            self.complete,
            self.provider_request.is_some(),
            self.outcome.as_ref(),
        )
    }
}

impl DiagnosticView {
    fn archived_for(&self, id: RequestId) -> bool {
        self.request.id == id.0
            && self.schema_version == diagnostics::DIAGNOSTIC_SCHEMA_VERSION
            && accepted_response(
                self.complete,
                self.provider_request.is_some(),
                self.outcome.as_ref(),
            )
    }
}

fn complete_answer(complete: bool, answer: Option<&BoundedText>) -> Option<String> {
    let answer = answer?;
    (complete && !answer.truncated && !answer.text.trim().is_empty()).then(|| answer.text.clone())
}

impl RequestRegistry {
    pub(crate) fn formatted_answer(
        &self,
        id: RequestId,
        owner: crate::character::CharacterId,
        compact: bool,
    ) -> Option<String> {
        self.answer(id, owner)
            .map(|answer| format_answer(answer, compact))
    }

    fn answer(&self, id: RequestId, owner: crate::character::CharacterId) -> Option<String> {
        #[derive(serde::Deserialize)]
        struct Identity {
            id: uuid::Uuid,
            character: crate::character::CharacterId,
        }
        #[derive(serde::Deserialize)]
        struct Response {
            complete: bool,
            answer_text: Option<BoundedText>,
        }
        #[derive(serde::Deserialize)]
        struct Entry {
            schema_version: u32,
            request: Identity,
            complete: bool,
            outcome: Option<DiagnosticOutcome>,
            provider_request: Option<serde::de::IgnoredAny>,
            provider_response: Option<Response>,
        }
        let archive = self.inner.diagnostic_archive.as_ref()?;
        if let Some(trace) = self.trace(id)
            && trace.metadata.character_id == owner
            && trace.has_accepted_response()
            && let Some(response) = &trace.provider_response
            && let Some(answer) = complete_answer(response.complete, response.answer_text.as_ref())
        {
            return Some(answer);
        }
        if let Some(view) = archive.pending(id) {
            if view.request.character != owner || !view.archived_for(id) {
                return None;
            }
            let response = view.provider_response.as_ref()?;
            return complete_answer(response.complete, response.answer_text.as_ref());
        }
        let bytes = archive.read(id).ok()?;
        let entry: Entry = serde_json::from_slice(&bytes).ok()?;
        if entry.request.id != id.0
            || entry.request.character != owner
            || entry.schema_version != diagnostics::DIAGNOSTIC_SCHEMA_VERSION
            || !accepted_response(
                entry.complete,
                entry.provider_request.is_some(),
                entry.outcome.as_ref(),
            )
        {
            return None;
        }
        let response = entry.provider_response?;
        complete_answer(response.complete, response.answer_text.as_ref())
    }
}

fn format_answer(answer: String, compact: bool) -> String {
    if serde_json::from_str::<serde_json::Value>(&answer).is_err() {
        return answer;
    }
    // Preserve key order, duplicate keys, numeric literals and string escapes.
    let mut formatted = String::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut previous = None;
    for ch in answer.chars() {
        if quoted {
            formatted.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        if ch.is_ascii_whitespace() {
            continue;
        }
        let closing = matches!(ch, '}' | ']');
        let after_open = matches!(previous, Some('{' | '['));
        if closing {
            depth -= 1;
        }
        if compact && (depth > 1 || (closing && depth == 1)) {
            if previous == Some(',') {
                formatted.push(' ');
            }
        } else if (closing != after_open) || previous == Some(',') {
            formatted.push('\n');
            formatted.extend(std::iter::repeat_n(' ', depth * 2));
        }
        formatted.push(ch);
        match ch {
            '{' | '[' => depth += 1,
            ':' => formatted.push(' '),
            '"' => quoted = true,
            _ => {}
        }
        previous = Some(ch);
    }
    formatted
}

pub(crate) struct RequestRegistry {
    inner: Arc<RegistryInner>,
}

pub(crate) struct RegistryInner {
    records: Mutex<HashMap<RequestId, Arc<RequestRecord>>>,
    accepted: Mutex<Option<broadcast::Sender<RequestHandle>>>,
    diagnostics: Mutex<DiagnosticsStore>,
    diagnostic_archive: Option<Arc<RequestArchive>>,
}

impl RegistryInner {
    pub(crate) fn complete(&self, record: &RequestRecord) {
        let mut records = self.records.lock().expect("registry mutex poisoned");
        let mut archive_view = None;
        if let Some(mut trace) = record.take_trace() {
            let accepted = trace.has_accepted_response();
            archive_view = trace.take_archive_view(accepted);
            self.diagnostics
                .lock()
                .expect("diagnostics mutex poisoned")
                .complete(Arc::new(trace));
        }
        records.remove(&record.snapshot().metadata.id);
        drop(records);
        if let (Some(archive), Some(view)) = (&self.diagnostic_archive, archive_view) {
            archive.enqueue(view);
        }
    }

    fn archived_view(&self, id: RequestId) -> Option<DiagnosticView> {
        let archive = self.diagnostic_archive.as_ref()?;
        if let Some(view) = archive.pending(id) {
            return view.archived_for(id).then(|| (*view).clone());
        }
        let bytes = match archive.read(id) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(request_id = %id, %error, "request context archive read failed");
                return None;
            }
        };
        match serde_json::from_slice::<DiagnosticView>(&bytes) {
            Ok(mut view) if view.archived_for(id) => {
                view.archive_copy = Some(archive.opened_copy(id, &bytes));
                Some(view)
            }
            _ => {
                tracing::warn!(request_id = %id, "invalid archived request context");
                None
            }
        }
    }

    pub(crate) fn archives_diagnostics(&self) -> bool {
        self.diagnostic_archive
            .as_ref()
            .is_some_and(|archive| archive.enabled())
    }

    pub(crate) fn diagnostics_limits(&self) -> DiagnosticsLimits {
        self.diagnostics
            .lock()
            .expect("diagnostics mutex poisoned")
            .limits()
    }

    pub(crate) fn diagnostic(&self, id: RequestId) -> DiagnosticsLookup {
        let active = self
            .records
            .lock()
            .expect("registry mutex poisoned")
            .get(&id)
            .cloned();
        if let Some(trace) = active.and_then(|record| record.trace()) {
            return DiagnosticsLookup::Trace(trace);
        }
        self.diagnostics
            .lock()
            .expect("diagnostics mutex poisoned")
            .find(id)
    }

    pub(crate) fn diagnostic_latest(&self, scope: DiagnosticScope) -> Option<Arc<RequestTrace>> {
        let active = self
            .records
            .lock()
            .expect("registry mutex poisoned")
            .values()
            .filter_map(|record| record.trace())
            .filter(|trace| scope.allows(trace.metadata.character_id, trace.metadata.source))
            .max_by_key(|trace| trace.timing.started_at_unix_ms);
        let completed = self
            .diagnostics
            .lock()
            .expect("diagnostics mutex poisoned")
            .latest(scope);
        match (active, completed) {
            (Some(active), Some(completed)) => Some(
                if active.timing.started_at_unix_ms >= completed.timing.started_at_unix_ms {
                    active
                } else {
                    completed
                },
            ),
            (active, completed) => active.or(completed),
        }
    }

    pub(crate) fn diagnostic_recent(
        &self,
        scope: DiagnosticScope,
        limit: usize,
    ) -> Vec<RequestTraceSummary> {
        let mut rows: Vec<_> = self
            .records
            .lock()
            .expect("registry mutex poisoned")
            .values()
            .filter_map(|record| record.trace())
            .filter(|trace| scope.allows(trace.metadata.character_id, trace.metadata.source))
            .map(|trace| trace.summary())
            .collect();
        rows.extend(
            self.diagnostics
                .lock()
                .expect("diagnostics mutex poisoned")
                .recent(scope, limit),
        );
        rows.sort_by_key(|row| std::cmp::Reverse(row.started_at_unix_ms));
        rows.truncate(limit.max(1));
        rows
    }

    pub(crate) fn diagnostic_errors(
        &self,
        scope: DiagnosticScope,
        limit: usize,
    ) -> Vec<DiagnosticErrorSummary> {
        let records = self.records.lock().expect("registry mutex poisoned");
        let mut errors: Vec<_> = records
            .values()
            .filter(|record| record.snapshot().is_resolved())
            .filter_map(|record| record.trace())
            .filter(|trace| scope.allows(trace.metadata.character_id, trace.metadata.source))
            .filter_map(|trace| trace.error_history_entry())
            .collect();
        errors.sort_by_key(|error| std::cmp::Reverse(error.at_unix_ms));
        errors.extend(
            self.diagnostics
                .lock()
                .expect("diagnostics mutex poisoned")
                .errors(scope, limit),
        );
        errors.truncate(limit.max(1));
        errors
    }
}

pub struct RequestDiscovery {
    pub active: Vec<RequestHandle>,
    accepted: broadcast::Receiver<RequestHandle>,
}

#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error(
        "request discovery lagged by {0} notifications; resubscribe to recover active requests"
    )]
    Lagged(u64),
    #[error("request discovery closed")]
    Closed,
}

impl RequestDiscovery {
    pub(crate) fn try_next(&mut self) -> Option<Result<RequestHandle, DiscoveryError>> {
        match self.accepted.try_recv() {
            Ok(handle) => Some(Ok(handle)),
            Err(broadcast::error::TryRecvError::Lagged(count)) => {
                Some(Err(DiscoveryError::Lagged(count)))
            }
            Err(_) => None,
        }
    }

    pub async fn next(&mut self) -> Result<RequestHandle, DiscoveryError> {
        self.accepted.recv().await.map_err(|error| match error {
            broadcast::error::RecvError::Lagged(count) => DiscoveryError::Lagged(count),
            broadcast::error::RecvError::Closed => DiscoveryError::Closed,
        })
    }
}

impl RequestRegistry {
    #[cfg(test)]
    pub(crate) fn new(discovery_capacity: usize) -> Self {
        Self::new_with_diagnostics(discovery_capacity, DiagnosticsLimits::default())
    }

    #[cfg(test)]
    pub(crate) fn new_with_diagnostics(
        discovery_capacity: usize,
        limits: DiagnosticsLimits,
    ) -> Self {
        Self::with_archive(discovery_capacity, limits, None)
    }

    pub(crate) fn with_archive(
        discovery_capacity: usize,
        limits: DiagnosticsLimits,
        diagnostic_archive: Option<Arc<RequestArchive>>,
    ) -> Self {
        let (accepted, _) = broadcast::channel(discovery_capacity);
        Self {
            inner: Arc::new(RegistryInner {
                records: Mutex::new(HashMap::new()),
                accepted: Mutex::new(Some(accepted)),
                diagnostics: Mutex::new(DiagnosticsStore::new(limits)),
                diagnostic_archive,
            }),
        }
    }

    pub(crate) fn diagnostics_access(&self, scope: DiagnosticScope) -> DiagnosticsAccess {
        DiagnosticsAccess::new(Arc::downgrade(&self.inner), scope)
    }

    #[cfg(test)]
    pub(crate) fn register(
        &self,
        message: Box<dyn GenerationCommand>,
        id: RequestId,
        admission: TimelineAdmission,
    ) -> RequestHandle {
        let AdmittedConfiguration {
            settings,
            preset,
            prompt,
        } = test_configuration();
        self.register_with_configuration(message, id, admission, settings, preset, prompt)
    }

    #[cfg(test)]
    pub(crate) fn register_with_configuration(
        &self,
        message: Box<dyn GenerationCommand>,
        id: RequestId,
        admission: TimelineAdmission,
        settings: Arc<crate::settings::SettingsSnapshot>,
        preset: crate::generation::GenerationPreset,
        prompt: Option<Arc<crate::prompts::PromptSetSnapshot>>,
    ) -> RequestHandle {
        self.register_with_regenerate_protocol(
            message,
            id,
            admission,
            AdmittedConfiguration {
                settings,
                preset,
                prompt,
            },
            None,
            None,
        )
    }

    pub(crate) fn register_with_regenerate_protocol(
        &self,
        message: Box<dyn GenerationCommand>,
        id: RequestId,
        admission: TimelineAdmission,
        configuration: AdmittedConfiguration,
        protocol: Option<RegenerateProtocol>,
        cancel_ingress: Option<Arc<dyn super::RegenerateCancellation>>,
    ) -> RequestHandle {
        let record = RequestRecord::new(
            message,
            id,
            admission,
            configuration,
            Arc::downgrade(&self.inner),
            cancel_ingress,
            protocol,
        );
        let handle = record.handle();
        let mut records = self.inner.records.lock().expect("registry mutex poisoned");
        records.insert(handle.id(), record);
        if let Some(accepted) = &*self
            .inner
            .accepted
            .lock()
            .expect("discovery mutex poisoned")
        {
            let _ = accepted.send(handle.clone());
        }
        handle
    }

    pub(crate) fn get(&self, id: RequestId) -> Option<Arc<RequestRecord>> {
        self.inner
            .records
            .lock()
            .expect("registry mutex poisoned")
            .get(&id)
            .cloned()
    }

    pub(crate) fn trace(&self, id: RequestId) -> Option<Arc<RequestTrace>> {
        match self.inner.diagnostic(id) {
            DiagnosticsLookup::Trace(trace) => Some(trace),
            DiagnosticsLookup::Expired { .. } | DiagnosticsLookup::Missing => None,
        }
    }
    pub(crate) async fn remove_archive_copy(&self, copy: ArchiveCopy) -> std::io::Result<()> {
        self.inner
            .diagnostic_archive
            .as_ref()
            .ok_or_else(|| std::io::Error::other("archive unavailable"))?
            .remove(copy)
            .await
    }

    pub(crate) fn diagnostic_view(&self, id: RequestId) -> Option<DiagnosticView> {
        self.inner
            .archived_view(id)
            .or_else(|| self.trace(id).map(|trace| trace.view()))
    }

    pub(crate) fn observe(&self) -> RequestDiscovery {
        let records = self.inner.records.lock().expect("registry mutex poisoned");
        let accepted = self
            .inner
            .accepted
            .lock()
            .expect("discovery mutex poisoned")
            .as_ref()
            .expect("request registry is open")
            .subscribe();
        let active = records
            .values()
            .filter(|record| !record.snapshot().is_resolved())
            .map(|record| record.handle())
            .collect();
        RequestDiscovery { active, accepted }
    }

    pub(crate) fn cancel_all(&self) {
        self.cancel_all_with_reason(CancelReason::Shutdown);
    }

    pub(crate) fn cancel_all_with_reason(&self, reason: CancelReason) {
        let handles: Vec<_> = self
            .inner
            .records
            .lock()
            .expect("registry mutex poisoned")
            .values()
            .map(|record| record.handle())
            .collect();
        for handle in handles {
            handle.cancel_with_reason(reason);
        }
    }

    #[cfg(feature = "sqlite-system")]
    pub(crate) fn cancel_outdated_timeline_requests(
        &self,
        observed: &crate::timeline::PersistentTimelineObservation,
    ) {
        let outdated: Vec<_> = self
            .inner
            .records
            .lock()
            .expect("registry mutex poisoned")
            .values()
            .filter_map(|record| {
                let admission = record.admission();
                let reason = if admission.selection.generation < observed.selection.generation {
                    CancelReason::SelectionChanged
                } else if record.exact_scope.is_none()
                    && admission.selection == observed.selection
                    && admission.context_epoch
                        < observed.epochs[&record.snapshot().metadata.character_id]
                {
                    CancelReason::ContextChanged
                } else {
                    return None;
                };
                Some((record.handle(), reason))
            })
            .collect();
        for (handle, reason) in outdated {
            handle.cancel_with_reason(reason);
        }
    }

    /// Explicit repair pass for records whose terminal Timeline append failed.
    /// Only a copied set of records is held while entering the Timeline owner.
    pub(crate) fn reconcile_pending_terminals(
        &self,
    ) -> Vec<(
        RequestId,
        Result<super::RegenerateTerminalReconciliation, String>,
    )> {
        let records: Vec<_> = self
            .inner
            .records
            .lock()
            .expect("registry mutex poisoned")
            .values()
            .cloned()
            .collect();
        records
            .into_iter()
            .filter_map(|record| {
                let request = record.snapshot().metadata.id;
                match record.reconcile_pending_terminal() {
                    Ok(None) => None,
                    Ok(Some(status)) => Some((request, Ok(status))),
                    Err(error) => Some((request, Err(error))),
                }
            })
            .collect()
    }

    pub(crate) fn close(&self) {
        self.inner
            .accepted
            .lock()
            .expect("discovery mutex poisoned")
            .take();
    }

    pub(crate) fn active_count(&self) -> usize {
        self.inner
            .records
            .lock()
            .expect("registry mutex poisoned")
            .values()
            .filter(|record| !record.snapshot().is_resolved())
            .count()
    }
}

#[cfg(test)]
fn test_configuration() -> AdmittedConfiguration {
    let settings = Arc::new(crate::settings::SettingsSnapshot {
        closed: false,
        revision: 0,
        values: crate::settings::AppSettings::initial_profile(),
        persisted_revision: None,
        persistence: crate::settings::PersistenceState::Pending,
    });
    let template = crate::generation::gemini::GeminiTemplate::google(
        "registry-fixture",
        "fixture-key",
        crate::generation::gemini::GenerationSettings::new(
            0.0,
            100,
            std::time::Duration::from_secs(5),
        )
        .unwrap(),
    )
    .unwrap();
    let preset = crate::generation::GenerationPreset::new(
        crate::generation::ProviderTemplate::Gemini(template),
    );
    AdmittedConfiguration {
        settings,
        preset,
        prompt: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_only_the_model_answer() {
        assert_eq!(
            format_answer(r#"{"x":[1]}"#.into(), false),
            "{\n  \"x\": [\n    1\n  ]\n}"
        );
        let source = r#"{"z":1e+07,"a":"a,b","z":[]}"#;
        assert_eq!(
            format_answer(source.into(), false),
            "{\n  \"z\": 1e+07,\n  \"a\": \"a,b\",\n  \"z\": []\n}"
        );
        assert_eq!(format_answer("plain answer".into(), true), "plain answer");
        assert_eq!(
            format_answer(r#"{"x":[1e+07,"a,b",{"k":true}]}"#.into(), true),
            "{\n  \"x\": [1e+07, \"a,b\", {\"k\": true}]\n}"
        );
    }

    use crate::{
        character::CharacterId,
        identity::EventId,
        request::{ReactRequest, RequestSource},
        timeline::selection::TimelineSelection,
    };

    #[test]
    fn terminal_error_is_visible_before_archival_and_is_not_duplicated_afterward() {
        let registry = RequestRegistry::new_with_diagnostics(4, DiagnosticsLimits::default());
        let id = RequestId::new();
        let record = RequestRecord::new(
            Box::new(ReactRequest::new(
                CharacterId::Crazy,
                EventId::new(),
                "fixture",
                RequestSource::Presenter,
            )),
            id,
            TimelineAdmission {
                selection: TimelineSelection {
                    branch_id: crate::timeline::domain::BranchId::new(),
                    generation: 1,
                },
                context_epoch: 0,
            },
            test_configuration(),
            std::sync::Weak::new(),
            None,
            None,
        );
        registry
            .inner
            .records
            .lock()
            .unwrap()
            .insert(id, record.clone());
        record.finish(RequestOutcome::InternalError(
            Arc::<str>::from("fixture failure").into(),
        ));
        let scope = DiagnosticScope::character(CharacterId::Crazy);
        let errors = registry.inner.diagnostic_errors(scope, 8);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].request_id, id.0);
        registry.inner.complete(&record);
        assert_eq!(registry.inner.diagnostic_errors(scope, 8).len(), 1);
        assert!(
            registry
                .inner
                .diagnostic_errors(DiagnosticScope::character(CharacterId::Kind), 8)
                .is_empty()
        );
    }

    #[test]
    fn accepted_request_diagnostics_survive_registry_restart_with_exact_identity() {
        exercise_accepted_diagnostics(false);
    }

    #[test]
    fn failed_archive_keeps_accepted_redacted_answer_available() {
        exercise_accepted_diagnostics(true);
    }

    fn exercise_accepted_diagnostics(simulate_failure: bool) {
        use crate::{
            character::{AcceptedResponse, CharacterState},
            generation::{PreparedRequest, ProviderKind, ProviderReply, ProviderUsage},
            timeline::ContextAnchor,
        };
        use std::time::{Duration, SystemTime};

        let root =
            std::env::temp_dir().join(format!("nm-request-context-{}", uuid::Uuid::new_v4()));
        if simulate_failure {
            std::fs::write(&root, b"not a directory").unwrap();
        }
        let registry = RequestRegistry::with_archive(
            4,
            DiagnosticsLimits::default(),
            Some(RequestArchive::open(root.clone(), || true, || None).unwrap()),
        );
        let request = RequestId::new();
        let branch = crate::timeline::domain::BranchId::new();
        let record = RequestRecord::new(
            Box::new(ReactRequest::new(
                CharacterId::Kind,
                EventId::new(),
                "fixture-secret",
                RequestSource::Presenter,
            )),
            request,
            TimelineAdmission {
                selection: TimelineSelection {
                    branch_id: branch,
                    generation: 1,
                },
                context_epoch: 0,
            },
            test_configuration(),
            Arc::downgrade(&registry.inner),
            None,
            None,
        );
        record.set_redaction_values(vec!["fixture-secret".to_owned()]);
        record.provider_requested(PreparedRequest {
            protocol: "google fixture-secret".into(),
            dialect: "gemini fixture-secret".into(),
            provider: ProviderKind::Gemini,
            model: "fixture".into(),
            endpoint: "https://example.test".into(),
            temperature: None,
            max_output_tokens: None,
            prompt: [
                crate::generation::PromptMessage {
                    role: crate::generation::PromptRole::System,
                    text: format!("{} fixture-secret", "s".repeat(20000)).into(),
                },
                crate::generation::PromptMessage {
                    role: crate::generation::PromptRole::User,
                    text: "question".into(),
                },
                crate::generation::PromptMessage {
                    role: crate::generation::PromptRole::System,
                    text: "later instruction".into(),
                },
            ]
            .into(),
            payload_json: format!("{} fixture-secret", "r".repeat(40000)).into(),
            captured_at: SystemTime::now(),
        });
        record.provider_replied(ProviderReply {
            status: Some(200),
            raw_body: format!("{} fixture-secret", "a".repeat(40000)).into(),
            answer_text: Some("reply fixture-secret".into()),
            complete: true,
            finish_reason: None,
            usage: Some(ProviderUsage {
                input_tokens: Some(123),
                output_tokens: Some(9),
                total_tokens: Some(132),
                cached_input_tokens: Some(20),
            }),
            elapsed: Duration::ZERO,
        });
        let event = EventId::new();
        record.finish(RequestOutcome::Success(AcceptedResponse {
            game_invite: None,
            player_access: None,
            text: "reply".into(),
            segments: Vec::new().into(),
            effects: Vec::new().into(),
            state_after: CharacterState {
                accepted_replies: 1,
                revision: 1,
                attitude: 60.0,
                boredom: 10.0,
                stress: 5.0,
            },
            event_id: event,
            context: ContextAnchor {
                branch_id: branch.0,
                through: 1,
            },
            audio: None,
        }));
        assert!(registry.answer(request, CharacterId::Crazy).is_none());
        if simulate_failure {
            let archive = registry.inner.diagnostic_archive.as_ref().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while archive.pending(request).is_some() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                registry.answer(request, CharacterId::Kind).as_deref(),
                Some("reply [REDACTED]")
            );
            assert!(registry.diagnostic_view(request).unwrap().complete);
            assert!(
                !serde_json::to_string(&registry.diagnostic_view(request).unwrap())
                    .unwrap()
                    .contains("fixture-secret")
            );
            assert_eq!(std::fs::read(&root).unwrap(), b"not a directory");
            std::fs::remove_file(root).unwrap();
            return;
        }
        let original = registry.diagnostic_view(request).unwrap();
        let retained = registry.trace(request).unwrap();
        assert!(
            retained
                .prompt
                .as_ref()
                .unwrap()
                .system_instruction
                .as_ref()
                .unwrap()
                .truncated
        );
        assert!(retained.provider_request.as_ref().unwrap().body.truncated);
        assert!(
            retained
                .provider_response
                .as_ref()
                .unwrap()
                .raw_body
                .truncated
        );
        let prompt = original.prompt.as_ref().unwrap();
        assert!(!prompt.system_instruction.as_ref().unwrap().truncated);
        assert!(
            prompt
                .system_instruction
                .as_ref()
                .unwrap()
                .text
                .ends_with("[REDACTED]")
        );
        assert_eq!(prompt.messages[1].role, "system");
        assert_eq!(prompt.messages[1].text.text, "later instruction");
        assert!(!original.provider_request.as_ref().unwrap().body.truncated);
        assert!(
            !original
                .provider_response
                .as_ref()
                .unwrap()
                .raw_body
                .truncated
        );
        let answer = original
            .provider_response
            .as_ref()
            .unwrap()
            .answer_text
            .as_ref()
            .unwrap();
        assert!(answer.text.starts_with("reply "));
        assert!(!answer.text.contains("fixture-secret"));
        assert_eq!(original.usage.estimated.per_message.len(), 3);
        drop(registry);
        let reopened = RequestRegistry::with_archive(
            4,
            DiagnosticsLimits::default(),
            Some(RequestArchive::open(root.clone(), || true, || None).unwrap()),
        );
        assert!(reopened.answer(request, CharacterId::Crazy).is_none());
        let archived = reopened.diagnostic_view(request).unwrap();
        assert_eq!(archived.request.id, request.0);
        assert!(archived.archive_copy.is_some());
        assert!(
            serde_json::to_value(&archived)
                .unwrap()
                .get("archive_copy")
                .is_none()
        );
        assert_eq!(
            reopened.answer(request, CharacterId::Kind).as_deref(),
            Some(answer.text.as_str())
        );
        let other = RequestId::new();
        std::fs::copy(
            root.join(format!("{request}.json")),
            root.join(format!("{other}.json")),
        )
        .unwrap();
        assert!(reopened.answer(other, CharacterId::Kind).is_none());
        assert!(reopened.diagnostic_view(other).is_none());
        let other_path = root.join(format!("{other}.json"));
        let invalid: [fn(&mut DiagnosticView); 4] = [
            |view| view.complete = false,
            |view| view.outcome = Some(DiagnosticOutcome::Cancelled),
            |view| view.provider_request = None,
            |view| view.schema_version += 1,
        ];
        for invalidate in invalid {
            let mut copy = original.clone();
            copy.request.id = other.0;
            invalidate(&mut copy);
            std::fs::write(&other_path, serde_json::to_vec(&copy).unwrap()).unwrap();
            assert!(reopened.answer(other, CharacterId::Kind).is_none());
            assert!(reopened.diagnostic_view(other).is_none());
        }
        assert!(
            RequestRegistry::new(4)
                .answer(request, CharacterId::Kind)
                .is_none()
        );
        assert!(archived.complete);
        assert!(
            matches!(archived.outcome, Some(DiagnosticOutcome::Success { event_id }) if event_id == event.0)
        );
        assert_eq!(
            archived.usage.actual.as_ref().unwrap().input_tokens,
            Some(123)
        );
        assert_eq!(
            archived.usage.actual.as_ref().unwrap().cached_input_tokens,
            Some(20)
        );
        assert_eq!(
            serde_json::to_value(&archived).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
        assert!(
            !std::fs::read_to_string(root.join(format!("{request}.json")))
                .unwrap()
                .contains("fixture-secret")
        );
        assert!(reopened.diagnostic_view(RequestId::new()).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn admitted_request_retains_settings_and_resolved_provider_preset() {
        use crate::{
            generation::{
                GenerationPreset, ProviderTemplate,
                gemini::{GeminiTemplate, GenerationSettings},
            },
            settings::{AppSettings, PersistenceState, SettingsSnapshot},
        };
        use std::time::Duration;
        let registry = RequestRegistry::new(8);
        let settings = Arc::new(SettingsSnapshot {
            closed: false,
            revision: 17,
            values: AppSettings::initial_profile(),
            persisted_revision: None,
            persistence: PersistenceState::Pending,
        });
        let template = GeminiTemplate::new(
            "http://127.0.0.1:56789/",
            "model-before",
            "test-key",
            GenerationSettings::new(0.5, 100, Duration::from_secs(5)).unwrap(),
        )
        .unwrap();
        let preset = GenerationPreset::new(ProviderTemplate::Gemini(template));
        let handle = registry.register_with_configuration(
            Box::new(ReactRequest::new(
                CharacterId::Crazy,
                EventId::new(),
                "snapshot",
                RequestSource::Presenter,
            )),
            RequestId::new(),
            TimelineAdmission {
                selection: TimelineSelection {
                    branch_id: crate::timeline::domain::BranchId::new(),
                    generation: 1,
                },
                context_epoch: 0,
            },
            settings.clone(),
            preset,
            None,
        );
        let mut changed = settings.values.clone();
        changed.voice.voice = "voice-after".into();
        let record = registry.get(handle.id()).unwrap();
        let admitted = record.admitted_settings();
        assert_eq!(admitted.revision, 17);
        assert_ne!(admitted.values.voice.voice, changed.voice.voice);
        assert_eq!(record.admitted_preset().template().model(), "model-before");
    }

    #[test]
    fn registry_limits_apply_to_records_created_by_the_registry() {
        let limits = DiagnosticsLimits {
            max_text_bytes: 8,
            ..DiagnosticsLimits::default()
        };
        let registry = RequestRegistry::new_with_diagnostics(4, limits);
        let command = ReactRequest::new(
            CharacterId::Crazy,
            EventId::new(),
            "x".repeat(100),
            RequestSource::Presenter,
        );
        let handle = registry.register(
            Box::new(command),
            RequestId::new(),
            TimelineAdmission {
                selection: TimelineSelection {
                    branch_id: crate::timeline::domain::BranchId::new(),
                    generation: 1,
                },
                context_epoch: 0,
            },
        );
        let trace = registry.trace(handle.id()).unwrap();
        assert!(trace.input.truncated);
        assert!(trace.guidance.len() <= 8);
    }
}

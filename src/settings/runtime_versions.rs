use super::*;
use crate::ai_contract::AiService;
use std::collections::BTreeMap;

pub(super) enum RuntimeEdit<'a> {
    Worker {
        package: &'a str,
        model: &'a str,
        engine: Option<&'a InstalledWorkerReference>,
    },
    Selection(AiService, Option<&'a SpeechModelReference>),
    VoiceSet,
    Conversion(&'a SpeechModelReference),
    Rvc {
        target: Option<&'a SpeechModelReference>,
        engine: &'a InstalledWorkerReference,
    },
    Knowledge(Option<&'a NativeKnowledgeSelection>),
}

#[derive(Default)]
pub(super) struct RuntimeVersions {
    workers: BTreeMap<String, BTreeMap<String, u64>>,
    tts: u64,
    asr: u64,
    voice_set: u64,
    rvc: u64,
}

impl RuntimeVersions {
    fn worker(&self, package: &str, model: &str) -> u64 {
        self.workers
            .get(package)
            .and_then(|entries| entries.get(model))
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn last_change(&self, edit: RuntimeEdit<'_>, state: &State) -> u64 {
        let installed = |model: &InstalledWorkerReference| {
            self.worker(&model.package_id, &model.model_id)
                .max(state.section_revision::<TensorRtSettings>())
        };
        let active = state.snapshot.values.speech.tts_model.as_ref();
        let conversion = |inactive: bool, engine: &InstalledWorkerReference| {
            let profile = if inactive {
                // Creating an inactive profile copies private voice settings from the live profile.
                state.section_revision::<SpeechSettings>()
            } else {
                self.tts.max(self.rvc)
            };
            profile.max(installed(engine))
        };
        let binding = |model: &SpeechModelReference| {
            model.worker_id().map_or(0, |package| {
                self.worker(package, &model.model_id)
                    .max(state.section_revision::<TensorRtSettings>())
            })
        };
        let last = match edit {
            RuntimeEdit::Worker {
                package,
                model,
                engine,
            } => {
                let mut last = self
                    .worker(package, model)
                    .max(state.section_revision::<TensorRtSettings>());
                if let Some(engine) = engine {
                    let inactive = active
                        .is_none_or(|m| m.worker_id() != Some(package) || m.model_id != model);
                    last = last.max(conversion(inactive, engine));
                }
                last
            }
            RuntimeEdit::Selection(service, target) => {
                let selected = match service {
                    AiService::Tts => self.tts,
                    AiService::Asr => self.asr,
                    _ => return state.snapshot.revision,
                };
                selected.max(target.map_or(0, binding))
            }
            RuntimeEdit::VoiceSet => self.tts.max(self.voice_set),
            RuntimeEdit::Conversion(target) => self.tts.max(binding(target)),
            RuntimeEdit::Rvc { target, engine } => {
                let inactive = target.is_some() && target != active;
                conversion(inactive, engine).max(target.or(active).map_or(0, binding))
            }
            RuntimeEdit::Knowledge(next) => {
                let mut last = state.section_revision::<NativeKnowledgeSettings>();
                if let Some(selection) = next {
                    last = last.max(installed(&selection.embedding));
                    if let Some(reranker) = &selection.reranker {
                        last = last.max(installed(&reranker.model));
                    }
                }
                last
            }
        };
        last.max(state.initial_revision)
    }

    fn mark(&mut self, package: &str, model: &str, revision: u64) {
        self.workers
            .entry(package.to_owned())
            .or_default()
            .insert(model.to_owned(), revision);
    }

    fn record_bindings<T: PartialEq>(
        &mut self,
        before: &BTreeMap<String, BTreeMap<String, T>>,
        after: &BTreeMap<String, BTreeMap<String, T>>,
        revision: u64,
    ) {
        // Keep the last revision even for deleted keys to detect removal and re-addition.
        for (package, models) in before {
            let next = after.get(package);
            for (model, value) in models {
                if next.and_then(|entries| entries.get(model)) != Some(value) {
                    self.mark(package, model, revision);
                }
            }
        }
        for (package, models) in after {
            let previous = before.get(package);
            for model in models.keys() {
                if previous.is_none_or(|entries| !entries.contains_key(model)) {
                    self.mark(package, model, revision);
                }
            }
        }
    }

    pub(super) fn record(&mut self, before: &AppSettings, after: &AppSettings, revision: u64) {
        if before.native_workers != after.native_workers {
            self.record_bindings(&before.native_workers.0, &after.native_workers.0, revision);
        }
        if before.worker_inference != after.worker_inference {
            self.record_bindings(
                &before.worker_inference.0,
                &after.worker_inference.0,
                revision,
            );
        }
        let (old, new) = (&before.speech, &after.speech);
        for service in [AiService::Tts, AiService::Asr] {
            let (previous, next) = (old.model_ref(service), new.model_ref(service));
            if previous != next {
                if service == AiService::Tts {
                    self.tts = revision;
                } else {
                    self.asr = revision;
                }
                for model in previous.into_iter().chain(next) {
                    if let Some(package) = model.worker_id() {
                        self.mark(package, &model.model_id, revision);
                    }
                }
            }
        }
        if old.voice_set != new.voice_set {
            self.voice_set = revision;
        }
        if old.rvc_model != new.rvc_model {
            self.rvc = revision;
        }
        if old.tts_conversion != new.tts_conversion {
            for (from, to) in [(old, new), (new, old)] {
                for (package, models) in &from.tts_conversion {
                    for model in models {
                        if !to
                            .tts_conversion
                            .get(package)
                            .is_some_and(|set| set.contains(model))
                        {
                            self.mark(package, model, revision);
                        }
                    }
                }
            }
        }
        let previous_knowledge = before.native_knowledge.0.as_ref();
        let next_knowledge = after.native_knowledge.0.as_ref();
        for (previous, next) in [
            (old.rvc_model.as_ref(), new.rvc_model.as_ref()),
            (
                previous_knowledge.map(|k| &k.embedding),
                next_knowledge.map(|k| &k.embedding),
            ),
            (
                previous_knowledge
                    .and_then(|k| k.reranker.as_ref())
                    .map(|r| &r.model),
                next_knowledge
                    .and_then(|k| k.reranker.as_ref())
                    .map(|r| &r.model),
            ),
        ] {
            if previous != next {
                for model in previous.into_iter().chain(next) {
                    self.mark(&model.package_id, &model.model_id, revision);
                }
            }
        }
    }
}

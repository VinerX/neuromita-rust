use super::*;

impl SettingsOwner {
    pub(crate) fn commit_worker_configuration(
        &self,
        expected: u64,
        package: &str,
        model: &str,
        execution: Option<WorkerExecutionPreference>,
        edits: Vec<WorkerInferenceEdit>,
        conversion: WorkerConversionCommit,
    ) -> Result<(), SettingsError> {
        let scope = RevisionScope::Runtime(RuntimeEdit::Worker {
            package,
            model,
            engine: conversion.rvc_selection.as_ref().map(|(engine, _)| engine),
        });
        self.try_change_owned(Some(expected), scope, false, |values| {
            for edit in edits {
                values
                    .worker_inference
                    .edit(package, model, edit)
                    .map_err(SettingsError::Validation)?;
            }
            if let Some(choice) = execution {
                values
                    .native_workers
                    .set(package.into(), model.into(), choice);
            }
            for edit in conversion.edits {
                if edit.model.model_id != model || edit.model.worker_id() != Some(package) {
                    return Err(SettingsError::Validation(
                        "Voice conversion belongs to another model".into(),
                    ));
                }
                values.speech.set_rvc_enabled(&edit.model, edit.enabled)?;
            }
            if let Some((reference, suggestion)) = &conversion.rvc_selection {
                if reference.package_id != "rvc-v2" {
                    return Err(SettingsError::Validation("Invalid RVC worker".into()));
                }
                if let Some(preference) = suggestion {
                    values.native_workers.set(
                        reference.package_id.clone(),
                        reference.model_id.clone(),
                        *preference,
                    );
                }
                let target = SpeechModelReference::rust(model, package);
                values
                    .speech
                    .select_conversion_for(Some(&target), reference.clone());
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(crate) fn commit_voice_set(
        &self,
        expected: u64,
        selection: Option<crate::ai_contract::VoiceSetReference>,
    ) -> Result<(), SettingsError> {
        self.try_change_owned(
            Some(expected),
            RevisionScope::Runtime(RuntimeEdit::VoiceSet),
            false,
            |values| {
                values.speech.voice_set = selection;
                Ok(())
            },
        )?;
        Ok(())
    }

    pub(crate) fn commit_tts_conversion(
        &self,
        expected: u64,
        model: &SpeechModelReference,
        enabled: bool,
    ) -> Result<(), SettingsError> {
        self.try_change_owned(
            Some(expected),
            RevisionScope::Runtime(RuntimeEdit::Conversion(model)),
            false,
            |values| values.speech.set_rvc_enabled(model, enabled),
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn commit_speech_selection(
        &self,
        service: crate::ai_contract::AiService,
        expected: Option<SpeechModelReference>,
        model: Option<SpeechModelReference>,
        suggestion: Option<(String, WorkerExecutionPreference)>,
    ) -> Result<(), SettingsError> {
        let before = self.snapshot_all()?;
        if before.values.speech.model_for(service) != expected {
            return Err(SettingsError::Validation("Speech selection changed".into()));
        }
        self.commit_speech_selection_since(before.revision, service, model, suggestion)
    }

    pub(crate) fn commit_speech_selection_since(
        &self,
        expected: u64,
        service: crate::ai_contract::AiService,
        model: Option<SpeechModelReference>,
        suggestion: Option<(String, WorkerExecutionPreference)>,
    ) -> Result<(), SettingsError> {
        let scope = RevisionScope::Runtime(RuntimeEdit::Selection(service, model.as_ref()));
        self.try_change_owned(Some(expected), scope, false, |values| {
            if let (Some(model), Some((package, preference))) = (&model, suggestion) {
                if model.worker_id() != Some(package.as_str()) {
                    return Err(SettingsError::Validation(
                        "Worker does not match the selected model".into(),
                    ));
                }
                if values
                    .native_workers
                    .for_package(&package)
                    .is_some_and(|models| models.contains_key(&model.model_id))
                {
                    return Err(SettingsError::Validation(
                        "Worker execution changed; select the model again".into(),
                    ));
                }
                values
                    .native_workers
                    .set(package, model.model_id.clone(), preference);
            }
            values.speech.select_model(service, model.clone())
        })?;
        Ok(())
    }

    pub(crate) fn commit_rvc_selection(
        &self,
        revision: u64,
        target: Option<&SpeechModelReference>,
        model: &InstalledWorkerReference,
        suggestion: Option<WorkerExecutionPreference>,
    ) -> Result<(), SettingsError> {
        let scope = RevisionScope::Runtime(RuntimeEdit::Rvc {
            target,
            engine: model,
        });
        self.try_change_owned(Some(revision), scope, false, |values| {
            if model.package_id != "rvc-v2" {
                return Err(SettingsError::Validation("Invalid RVC worker".into()));
            }
            if suggestion.is_none() && values.speech.conversion_for(target) == Some(model) {
                return Ok(());
            }
            if let Some(preference) = suggestion {
                if values
                    .native_workers
                    .for_package(&model.package_id)
                    .is_some_and(|models| models.contains_key(&model.model_id))
                {
                    return Err(SettingsError::Validation(
                        "RVC execution changed; retry".into(),
                    ));
                }
                values.native_workers.set(
                    model.package_id.clone(),
                    model.model_id.clone(),
                    preference,
                );
            }
            values.speech.select_conversion_for(target, model.clone());
            Ok(())
        })?;
        Ok(())
    }

    pub(crate) fn check_knowledge_selection(
        &self,
        revision: u64,
        next: Option<&NativeKnowledgeSelection>,
    ) -> Result<(), SettingsError> {
        let state = self.state.lock().expect("settings mutex poisoned");
        if state.closed {
            return Err(SettingsError::Stopped);
        }
        let scope = RevisionScope::Runtime(RuntimeEdit::Knowledge(next));
        state.check_revision(revision, state.last_change(scope))
    }

    pub(crate) fn commit_native_knowledge(
        &self,
        revision: u64,
        next: Option<&NativeKnowledgeSelection>,
    ) -> Result<(), SettingsError> {
        let scope = RevisionScope::Runtime(RuntimeEdit::Knowledge(next));
        self.try_change_owned(Some(revision), scope, true, |values| {
            values.native_knowledge.0 = next.cloned();
            Ok(())
        })?;
        Ok(())
    }
}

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
        let scope = RevisionScope::WorkerConfiguration {
            conversion: !conversion.edits.is_empty() || conversion.rvc_selection.is_some(),
        };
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
            if let Some((reference, suggestion)) = conversion.rvc_selection {
                if let Some(preference) = suggestion {
                    values.native_workers.set(
                        "rvc-v2".into(),
                        reference.model_id.clone(),
                        preference,
                    );
                }
                let target = SpeechModelReference::rust(model, package);
                values
                    .speech
                    .select_conversion_for(Some(&target), reference);
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(crate) fn commit_speech_selection(
        &self,
        service: crate::ai_contract::AiService,
        expected: Option<SpeechModelReference>,
        model: Option<SpeechModelReference>,
        suggestion: Option<(String, WorkerExecutionPreference)>,
    ) -> Result<(), SettingsError> {
        self.try_change(None, |values| {
            let current = values.speech.model_for(service);
            if current != expected && current != model {
                return Err(SettingsError::Validation(
                    "Speech selection changed during verification. Select the model again".into(),
                ));
            }
            if let (Some(model), Some((package, preference))) = (&model, suggestion) {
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
            values.speech.select_model(service, model)
        })?;
        Ok(())
    }

    pub(crate) fn commit_rvc_selection(
        &self,
        active: Option<&SpeechModelReference>,
        target: Option<&SpeechModelReference>,
        expected: Option<InstalledWorkerReference>,
        model: InstalledWorkerReference,
        suggestion: Option<WorkerExecutionPreference>,
    ) -> Result<(), SettingsError> {
        self.try_change(None, |values| {
            if values.speech.tts_model.as_ref() != active
                || values.speech.conversion_for(target) != expected.as_ref()
            {
                return Err(SettingsError::Validation(
                    "RVC selection changed; retry".into(),
                ));
            }
            if let Some(preference) = suggestion {
                if values
                    .native_workers
                    .for_package("rvc-v2")
                    .is_some_and(|models| models.contains_key(&model.model_id))
                {
                    return Err(SettingsError::Validation(
                        "RVC execution changed; retry".into(),
                    ));
                }
                values
                    .native_workers
                    .set("rvc-v2".into(), model.model_id.clone(), preference);
            }
            values.speech.select_conversion_for(target, model);
            Ok(())
        })?;
        Ok(())
    }

    pub(crate) fn commit_native_knowledge(
        &self,
        expected: Option<NativeKnowledgeSelection>,
        next: Option<NativeKnowledgeSelection>,
    ) -> Result<(), SettingsError> {
        self.try_change_owned(None, RevisionScope::All, true, |values| {
            if values.native_knowledge.0 != expected {
                return Err(SettingsError::Validation(
                    "Knowledge selection changed; refresh and retry".into(),
                ));
            }
            values.native_knowledge.0 = next;
            Ok(())
        })?;
        Ok(())
    }
}

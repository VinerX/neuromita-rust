use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsDomain {
    Preferences,
    Machine,
    Access,
}

macro_rules! domains {
    ($($domain:ident => [$($field:ident),+]),+ $(,)?) => {
        macro_rules! section_domain {
            $($(($field) => { $crate::settings::SettingsDomain::$domain };)+)+
        }
        pub(super) use section_domain;

        impl SettingsDomain {
            const ALL: &[Self] = &[$(Self::$domain),+];
            fn differs(self, a: &AppSettings, b: &AppSettings) -> bool {
                let AppSettings { $($($field: _,)+)+ } = a;
                match self { $(Self::$domain => false $(|| a.$field != b.$field)+,)+ }
            }
            fn copy(self, source: &AppSettings, target: &mut AppSettings) {
                match self { $(Self::$domain => { $(target.$field.clone_from(&source.$field);)+ })+ }
            }
        }
    };
}

// A settings section is indivisible on disk even when only some of its fields are portable.
domains! {
    Preferences => [interface, voice, onboarding, reminders, minigames, dialogue, memory, history_generation, retrieval_profiles],
    Machine => [speech, native_workers, worker_inference, native_knowledge, tensorrt, beats, document_generation],
    Access => [mcp, request_archive, local_control, game_link, tools, capture],
}

impl SettingsDomain {
    pub(super) fn spans_domains(before: &AppSettings, after: &AppSettings) -> bool {
        Self::ALL
            .iter()
            .filter(|d| d.differs(before, after))
            .nth(1)
            .is_some()
    }
}

impl SettingsOwner {
    /// A partial publication may have saved this entire domain despite a failure elsewhere.
    pub(crate) async fn flush_domain(&self, domain: SettingsDomain) -> Result<(), SettingsError> {
        match self.flush().await {
            Err(_) if matches!(self.persistence_for(domain)?, PersistenceState::Saved(_)) => Ok(()),
            result => result,
        }
    }

    pub(crate) async fn replace_and_flush<T: SettingsSection>(
        &self,
        revision: u64,
        value: T,
    ) -> Result<(), SettingsError> {
        self.replace(revision, value)?;
        self.flush_domain(T::DOMAIN).await
    }

    pub(crate) fn persistence_for(
        &self,
        domain: SettingsDomain,
    ) -> Result<PersistenceState, SettingsError> {
        let state = self.state.lock().expect("settings mutex poisoned");
        if state.closed {
            return Err(SettingsError::Stopped);
        }
        if let Some(saved) = &state.durable
            && !domain.differs(&saved.settings, &state.snapshot.values)
        {
            return Ok(PersistenceState::Saved(saved.revision));
        }
        Ok(state.snapshot.persistence.clone())
    }
}

struct Publication {
    durable: Option<Arc<StoredSettings>>,
    result: Result<(), SettingsError>,
}

fn publish(
    repository: &dyn SettingsRepository,
    stored: &StoredSettings,
) -> Result<(), SettingsError> {
    if let crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(reason) =
        repository.save_report(stored)?
    {
        tracing::warn!(%reason, "settings publication durability unconfirmed");
    }
    Ok(())
}

fn write_pending(
    repository: &dyn SettingsRepository,
    previous: Option<Arc<StoredSettings>>,
    target: StoredSettings,
    atomic: bool,
) -> Publication {
    let Some(base) = previous
        .as_ref()
        .filter(|old| !atomic && SettingsDomain::spans_domains(&old.settings, &target.settings))
    else {
        return match publish(repository, &target) {
            Ok(()) => Publication {
                durable: Some(Arc::new(target)),
                result: Ok(()),
            },
            Err(error) => Publication {
                durable: previous,
                result: Err(error),
            },
        };
    };
    let mut dirty = SettingsDomain::ALL
        .iter()
        .copied()
        .filter(|domain| domain.differs(&base.settings, &target.settings))
        .peekable();
    let mut saved = Arc::clone(base);
    let mut result = Ok(());
    while let Some(domain) = dirty.next() {
        let mut candidate = (*saved).clone();
        domain.copy(&target.settings, &mut candidate.settings);
        candidate.revision = if dirty.peek().is_none() && result.is_ok() {
            target.revision
        } else {
            saved.revision + 1
        };
        match candidate
            .settings
            .validate()
            .and_then(|_| publish(repository, &candidate))
        {
            Ok(()) => saved = Arc::new(candidate),
            Err(error) => {
                tracing::warn!(?domain, "settings domain publication failed");
                if result.is_ok() {
                    result = Err(error);
                }
            }
        }
    }
    Publication {
        durable: Some(saved),
        result,
    }
}

impl SettingsLifecycle {
    pub(super) async fn persist(&self) -> Result<(), SettingsError> {
        let _persist = self.persist_lock.lock().await;
        let (snapshot, generation, durable, atomic) = {
            let state = self.owner.state.lock().expect("settings mutex poisoned");
            if state.snapshot.persistence == PersistenceState::Saved(state.snapshot.revision) {
                return Ok(());
            }
            (
                Arc::clone(&state.snapshot),
                state.save_generation,
                state.durable.clone(),
                state.atomic_revision.is_some(),
            )
        };
        let repository = Arc::clone(&self.repository);
        let revision = snapshot.revision;
        let outcome = tokio::task::spawn_blocking(move || {
            write_pending(
                repository.as_ref(),
                durable,
                StoredSettings {
                    revision,
                    settings: snapshot.values.clone(),
                },
                atomic,
            )
        })
        .await;
        let mut state = self.owner.state.lock().expect("settings mutex poisoned");
        let result = match outcome {
            Ok(publication) => {
                state.durable = publication.durable;
                publication.result
            }
            Err(error) => Err(SettingsError::Storage(error.to_string())),
        };
        if result.is_err() && state.save_generation != generation {
            return result;
        }
        let mut next = (*state.snapshot).clone();
        match &result {
            Ok(()) => {
                if state.atomic_revision.is_some_and(|r| r <= revision) {
                    state.atomic_revision = None;
                }
                next.persisted_revision = Some(revision);
                next.persistence = if next.revision == revision {
                    PersistenceState::Saved(revision)
                } else {
                    PersistenceState::Pending
                };
            }
            Err(error) => {
                next.persistence = PersistenceState::Failed {
                    revision,
                    error: error.clone(),
                }
            }
        }
        state.snapshot = Arc::new(next);
        self.owner.updates.send_replace(Arc::clone(&state.snapshot));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default)]
    struct RefuseDevice {
        store: MemorySettingsRepository,
        fail: AtomicBool,
    }
    impl SettingsRepository for RefuseDevice {
        fn migrate(&self) -> Result<(), SettingsError> {
            self.store.migrate()
        }
        fn load(&self) -> Result<StoredSettings, SettingsError> {
            self.store.load()
        }
        fn save(&self, value: &StoredSettings) -> Result<(), SettingsError> {
            if self.fail.load(Ordering::SeqCst) && value.settings.speech.asr.device_id == "test-mic"
            {
                return Err(SettingsError::Storage("device write refused".into()));
            }
            self.store.save(value)
        }
    }

    #[tokio::test]
    async fn presenter_acknowledges_saved_preferences_while_device_and_full_flush_fail() {
        let repository = Arc::new(RefuseDevice::default());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repository.clone(),
        })
        .await
        .unwrap();
        lifecycle.persist().await.unwrap();
        let owner = lifecycle.owner();
        let presenter = crate::presentation::SettingsPresenter::for_test(owner.clone());
        repository.fail.store(true, Ordering::SeqCst);
        owner
            .edit::<SpeechSettings>(|s| s.asr.device_id = "test-mic".into())
            .unwrap();
        let (saved, publication) = tokio::join!(
            biased;
            presenter.interface.save_language(Language::English),
            lifecycle.persist()
        );
        assert!(publication.is_err());
        saved.unwrap();
        assert!(owner.flush_domain(SettingsDomain::Machine).await.is_err());
        assert!(owner.flush().await.is_err());
        assert_eq!(
            repository.load().unwrap().settings.interface.language,
            Language::English
        );
    }

    #[tokio::test]
    async fn profile_import_rejects_stale_hardware_and_retries_all_domains_together() {
        let repository = Arc::new(RefuseDevice::default());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repository.clone(),
        })
        .await
        .unwrap();
        lifecycle.persist().await.unwrap();
        let baseline = repository.load().unwrap();
        let owner = lifecycle.owner();
        let mut incoming = baseline.clone();
        incoming.settings.interface.language = Language::English;
        incoming.settings.speech.asr.pause_while_speaking =
            !baseline.settings.speech.asr.pause_while_speaking;
        let transfer = SettingsTransfer::new(incoming).unwrap();
        let edited = owner
            .edit::<SpeechSettings>(|s| s.asr.device_id = "test-mic".into())
            .unwrap();
        assert!(matches!(
            owner.import(baseline.revision, transfer.clone()),
            Err(SettingsError::Conflict { .. })
        ));
        assert_eq!(
            owner.snapshot_all().unwrap().values.interface,
            baseline.settings.interface
        );
        let applied = owner.import(edited.revision, transfer).unwrap();
        assert_eq!(applied.revision, edited.revision + 1);
        assert_eq!(applied.values.speech.asr.device_id, "test-mic");
        assert_eq!(applied.values.interface.language, Language::English);
        assert_ne!(
            applied.values.speech.asr.pause_while_speaking,
            baseline.settings.speech.asr.pause_while_speaking
        );
        repository.fail.store(true, Ordering::SeqCst);
        assert!(lifecycle.persist().await.is_err());
        assert_eq!(repository.load().unwrap(), baseline);
        assert!(
            owner
                .flush_domain(SettingsDomain::Preferences)
                .await
                .is_err()
        );
        repository.fail.store(false, Ordering::SeqCst);
        owner.request_save().unwrap();
        lifecycle.persist().await.unwrap();
        assert_eq!(repository.load().unwrap().settings, applied.values);
    }

    #[tokio::test]
    async fn independent_language_change_survives_device_failure_and_retry() {
        let repository = Arc::new(RefuseDevice::default());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repository.clone(),
        })
        .await
        .unwrap();
        lifecycle.persist().await.unwrap();
        repository.fail.store(true, Ordering::SeqCst);
        let owner = lifecycle.owner();
        owner
            .edit::<SpeechSettings>(|s| s.asr.device_id = "test-mic".into())
            .unwrap();
        owner
            .edit::<InterfaceSettings>(|s| s.language = Language::English)
            .unwrap();
        assert!(lifecycle.persist().await.is_err());
        assert!(matches!(
            owner.persistence_for(SettingsDomain::Machine).unwrap(),
            PersistenceState::Failed { .. }
        ));
        assert!(matches!(
            owner.persistence_for(SettingsDomain::Preferences).unwrap(),
            PersistenceState::Saved(_)
        ));
        let reopened = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::Stored,
            repository: repository.clone(),
        })
        .await
        .unwrap();
        let recovered = reopened.owner().snapshot_all().unwrap();
        assert_eq!(recovered.values.interface.language, Language::English);
        assert_ne!(recovered.values.speech.asr.device_id, "test-mic");
        repository.fail.store(false, Ordering::SeqCst);
        owner.request_save().unwrap();
        lifecycle.persist().await.unwrap();
        assert_eq!(
            repository.load().unwrap().settings,
            owner.snapshot_all().unwrap().values
        );
    }

    #[tokio::test]
    async fn single_command_changing_multiple_domains_cannot_partially_commit() {
        let repository = Arc::new(RefuseDevice::default());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repository.clone(),
        })
        .await
        .unwrap();
        lifecycle.persist().await.unwrap();
        let original = repository.load().unwrap();
        repository.fail.store(true, Ordering::SeqCst);
        lifecycle
            .owner()
            .change(None, |s| {
                s.speech.asr.device_id = "test-mic".into();
                s.interface.language = Language::English;
            })
            .unwrap();
        assert!(lifecycle.persist().await.is_err());
        assert_eq!(repository.load().unwrap(), original);
    }
}

use neuromita::settings::{AppSettings, TtsBackend};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceEpoch(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Enabled,
    Preload,
    LazyInit,
    Launcher,
}

impl Toggle {
    pub fn value(self, settings: &AppSettings) -> bool {
        match self {
            Self::Enabled => settings.speech.tts.enabled,
            Self::Preload => settings.speech.tts.local_auto_load,
            Self::LazyInit => settings.speech.tts.local_lazy_init,
            Self::Launcher => settings.voice.in_launcher,
        }
    }

    fn available(self, backend: TtsBackend) -> bool {
        match self {
            Self::Enabled => true,
            Self::Preload | Self::LazyInit => backend == TtsBackend::Local,
            Self::Launcher => backend != TtsBackend::Telegram,
        }
    }
}

#[derive(Default)]
pub struct VoiceControls {
    epoch: u64,
    volume_draft: Option<u8>,
}

impl VoiceControls {
    pub fn epoch(&self) -> VoiceEpoch {
        VoiceEpoch(self.epoch)
    }
    pub fn retire(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("voice epoch exhausted");
    }
    pub fn reset(&mut self) {
        self.retire();
        self.clear_volume();
    }
    pub fn volume_draft(&self) -> Option<u8> {
        self.volume_draft
    }
    pub fn clear_volume(&mut self) {
        self.volume_draft = None;
    }

    pub fn observe(&mut self, previous: Option<&AppSettings>, next: &AppSettings) -> bool {
        let changed = previous.is_none_or(|old| {
            old.speech.tts != next.speech.tts
                || old.speech.tts_model != next.speech.tts_model
                || old.speech.voice_set != next.speech.voice_set
                || old.voice != next.voice
        });
        if changed {
            self.reset();
        }
        changed
    }

    pub fn plan_toggle(
        &self,
        epoch: VoiceEpoch,
        settings: &AppSettings,
        field: Toggle,
        expected: bool,
    ) -> Option<bool> {
        (self.epoch() == epoch
            && field.available(settings.speech.tts.backend)
            && field.value(settings) == expected)
            .then_some(!expected)
    }

    pub fn plan_backend(
        &self,
        epoch: VoiceEpoch,
        settings: &AppSettings,
        backend: TtsBackend,
    ) -> Option<TtsBackend> {
        (self.epoch() == epoch && settings.speech.tts.backend != backend).then_some(backend)
    }

    pub fn volume(
        &mut self,
        epoch: VoiceEpoch,
        settings: &AppSettings,
        value: f32,
        done: bool,
    ) -> Option<u8> {
        if self.epoch() != epoch
            || settings.speech.tts.backend == TtsBackend::Telegram
            || !value.is_finite()
            || !(0.0..=100.0).contains(&value)
        {
            return None;
        }
        let value = value.round() as u8;
        if done {
            Some(value)
        } else {
            self.volume_draft = Some(value);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_aba_and_observed_toggle_changes_retire_callbacks() {
        let mut controls = VoiceControls::default();
        let mut local = AppSettings::initial_profile();
        local.speech.tts.backend = TtsBackend::Local;
        let first = controls.epoch();
        assert_eq!(
            controls.plan_toggle(
                first,
                &local,
                Toggle::Preload,
                local.speech.tts.local_auto_load
            ),
            Some(!local.speech.tts.local_auto_load)
        );
        let mut api = local.clone();
        api.speech.tts.backend = TtsBackend::Api;
        controls.observe(Some(&local), &api);
        assert_eq!(
            controls.plan_toggle(
                controls.epoch(),
                &api,
                Toggle::Preload,
                api.speech.tts.local_auto_load
            ),
            None
        );
        controls.observe(Some(&api), &local);
        assert_eq!(controls.plan_backend(first, &local, TtsBackend::Api), None);
        assert_eq!(
            controls.plan_toggle(first, &local, Toggle::Enabled, local.speech.tts.enabled),
            None
        );
        let current = controls.epoch();
        assert_eq!(
            controls.plan_toggle(current, &local, Toggle::Enabled, !local.speech.tts.enabled),
            None
        );
        assert_eq!(
            controls.plan_backend(current, &local, TtsBackend::Api),
            Some(TtsBackend::Api)
        );
    }

    #[test]
    fn volume_draft_is_local_and_unrelated_observations_preserve_it() {
        let mut controls = VoiceControls::default();
        let mut settings = AppSettings::initial_profile();
        settings.speech.tts.backend = TtsBackend::Local;
        let epoch = controls.epoch();
        assert_eq!(controls.volume(epoch, &settings, 43.4, false), None);
        assert_eq!(controls.volume_draft(), Some(43));
        let mut next = settings.clone();
        next.speech.asr.enabled = !next.speech.asr.enabled;
        assert!(!controls.observe(Some(&settings), &next));
        assert_eq!(controls.epoch(), epoch);
        assert_eq!(controls.volume_draft(), Some(43));
        assert_eq!(controls.volume(epoch, &next, 44.6, true), Some(45));
        controls.retire();
        assert_eq!(controls.volume(epoch, &next, 60.0, true), None);
        controls.reset();
        assert_eq!(controls.volume_draft(), None);
    }

    #[test]
    fn external_volume_and_hidden_output_retire_draft() {
        let mut controls = VoiceControls::default();
        let mut settings = AppSettings::initial_profile();
        settings.speech.tts.backend = TtsBackend::Api;
        let epoch = controls.epoch();
        controls.volume(epoch, &settings, 23.0, false);
        let mut next = settings.clone();
        next.voice.volume =
            neuromita::settings::Volume::new(if settings.voice.volume.get() == 24 {
                25
            } else {
                24
            })
            .unwrap();
        assert!(controls.observe(Some(&settings), &next));
        assert_eq!(controls.volume_draft(), None);
        assert_eq!(controls.volume(epoch, &next, 23.0, true), None);
        next.speech.tts.backend = TtsBackend::Telegram;
        let epoch = controls.epoch();
        assert_eq!(controls.volume(epoch, &next, 50.0, true), None);
        assert_eq!(
            controls.plan_toggle(epoch, &next, Toggle::Launcher, next.voice.in_launcher),
            None
        );
        assert_eq!(controls.volume(epoch, &settings, f32::NAN, true), None);
    }
}

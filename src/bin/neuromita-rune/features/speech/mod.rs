//! Speech presentation owner: local drafts, observed session and scoped review.
use crate::desktop::components::scoped_combobox::ScopedComboboxState;
use crate::desktop_common::contracts::ChatOrigin;
use neuromita::ai_runtime::AiService;
use neuromita::{
    audio::{
        controller::{
            SpeechSessionObservation, SpeechSessionPhase, SpeechSessionSnapshot, SpeechSessionStamp,
        },
        input_catalog::AudioInputDevice,
        monitor::MonitorSnapshot,
        transcript_bridge::RoutedPartial,
    },
    presentation::{ChatSelection, SpeechReview},
    settings::{AsrPreferences, AsrRecognitionMode},
};
use rune::TextEdit;
use rune_kit::ComboboxOption;
#[cfg(test)]
use rune_kit::ComboboxState;
use std::collections::BTreeMap;
pub(in crate::desktop) mod microphone;
mod monitor;
pub(in crate::desktop) mod view;
use monitor::MonitorUi;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Number {
    Delay,
    Chunk,
    Threshold,
    Silence,
    PreBuffer,
    MaxSpeech,
    MinSpeech,
}
impl Number {
    pub const ALL: [Self; 7] = [
        Self::Delay,
        Self::Chunk,
        Self::Threshold,
        Self::Silence,
        Self::PreBuffer,
        Self::MaxSpeech,
        Self::MinSpeech,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Delay => "delay",
            Self::Chunk => "chunk",
            Self::Threshold => "threshold",
            Self::Silence => "silence",
            Self::PreBuffer => "pre-buffer",
            Self::MaxSpeech => "max-speech",
            Self::MinSpeech => "min-speech",
        }
    }
    pub fn get(self, p: &AsrPreferences) -> u32 {
        match self {
            Self::Delay => p.send_delay_ms,
            Self::Chunk => p.chunk_size,
            Self::Threshold => u32::from(p.vad_threshold_milli),
            Self::Silence => p.silence_ms,
            Self::PreBuffer => p.pre_buffer_ms,
            Self::MaxSpeech => p.max_speech_ms,
            Self::MinSpeech => p.min_speech_ms,
        }
    }
    pub fn set(self, p: &mut AsrPreferences, value: u32) {
        match self {
            Self::Delay => p.send_delay_ms = value,
            Self::Chunk => p.chunk_size = value,
            Self::Threshold => p.vad_threshold_milli = value as u16,
            Self::Silence => p.silence_ms = value,
            Self::PreBuffer => p.pre_buffer_ms = value,
            Self::MaxSpeech => p.max_speech_ms = value,
            Self::MinSpeech => p.min_speech_ms = value,
        }
    }
    pub fn range(self) -> (u32, u32, u32) {
        match self {
            Self::Delay => (500, 30000, 500),
            Self::Chunk => (128, 4096, 128),
            Self::Threshold => (0, 1000, 50),
            Self::Silence => (50, 10000, 50),
            Self::PreBuffer => (0, 5000, 50),
            Self::MaxSpeech => (1000, 120000, 1000),
            Self::MinSpeech => (0, 3000, 50),
        }
    }
    pub fn format(self, value: u32) -> String {
        if self == Self::Chunk {
            value.to_string()
        } else {
            format!(
                "{:.*}",
                if matches!(self, Self::Delay | Self::MaxSpeech) {
                    1
                } else {
                    2
                },
                value as f64 / 1000.0
            )
        }
    }
    pub fn parse(self, value: &str) -> Option<u32> {
        let scale = if self == Self::Chunk { 0 } else { 3 };
        let n = super::super::numeric_policy::parse_decimal(value, scale, true, true)?;
        let (min, max, _) = self.range();
        (min..=max).contains(&n).then_some(n)
    }
}

pub struct ReviewEdit {
    origin: ChatOrigin,
    revision: u64,
    text: TextEdit,
    pending: bool,
}

#[derive(PartialEq, Eq)]
pub(in crate::desktop) struct AudioChoices {
    pub devices: Vec<ComboboxOption>,
    pub backends: Vec<ComboboxOption>,
    pub selected_name: Option<String>,
    pub inventory_empty: bool,
}

pub(in crate::desktop) fn device_key(backend: &str, id: &str) -> String {
    format!("{}:{backend}{id}", backend.len())
}

impl AudioChoices {
    pub(in crate::desktop) fn project(inventory: &[AudioInputDevice], p: &AsrPreferences) -> Self {
        let mut labels = BTreeMap::<String, usize>::new();
        let mut devices = Vec::new();
        let mut selected_name = None;
        for d in inventory
            .iter()
            .filter(|d| p.audio_backend.is_empty() || d.backend == p.audio_backend)
        {
            let base = if p.audio_backend.is_empty() {
                format!("{} ({})", d.name, d.backend)
            } else {
                d.name.clone()
            };
            let count = labels.entry(base.clone()).or_default();
            *count += 1;
            let name = if *count > 1 {
                format!("{base} #{}", *count)
            } else {
                base
            };
            if p.device_id == d.id && p.audio_backend == d.backend {
                selected_name = Some(name.clone());
            }
            devices.push(ComboboxOption::new(device_key(&d.backend, &d.id), name));
        }
        let mut backends = inventory
            .iter()
            .map(|d| d.backend.as_str())
            .collect::<Vec<_>>();
        backends.sort_unstable();
        backends.dedup();
        Self {
            devices,
            backends: backends
                .into_iter()
                .map(|b| ComboboxOption::new(b, b))
                .collect(),
            selected_name,
            inventory_empty: inventory.is_empty(),
        }
    }
}

pub struct SpeechFeature {
    devices: Vec<AudioInputDevice>,
    monitor: MonitorUi,
    session: SpeechSessionObservation,
    microphone: microphone::Microphone,
    device_combo: ScopedComboboxState,
    backend_combo: ScopedComboboxState,
    mode_combo: ScopedComboboxState,
    recognition_combo: ScopedComboboxState,
    partial: Option<RoutedPartial>,
    partial_text: rune::LiveText,
    review: Option<ReviewEdit>,
    language_combo: ScopedComboboxState,
    asr_model_combo: ScopedComboboxState,
    tts_model_combo: ScopedComboboxState,
    numbers: BTreeMap<Number, TextEdit>,
    observed: BTreeMap<Number, u32>,
}
impl Default for SpeechFeature {
    fn default() -> Self {
        let defaults = AsrPreferences::default();
        Self {
            devices: vec![],
            monitor: Default::default(),
            session: Default::default(),
            microphone: Default::default(),
            device_combo: Default::default(),
            backend_combo: Default::default(),
            mode_combo: Default::default(),
            recognition_combo: Default::default(),
            partial: None,
            partial_text: rune::LiveText::new(""),
            review: None,
            language_combo: Default::default(),
            asr_model_combo: Default::default(),
            tts_model_combo: Default::default(),
            numbers: Number::ALL
                .into_iter()
                .map(|n| (n, TextEdit::new(n.format(n.get(&defaults)))))
                .collect(),
            observed: Default::default(),
        }
    }
}
impl SpeechFeature {
    pub(in crate::desktop) fn observe_session(&mut self, next: SpeechSessionObservation) -> bool {
        if self.session == next {
            return false;
        }
        let identity_changed = next.generation != self.session.generation;
        if identity_changed || next.snapshot.phase != self.session.snapshot.phase {
            self.microphone.invalidate();
        }
        if identity_changed || next.snapshot.phase != SpeechSessionPhase::Listening {
            self.set_partial(None);
        }
        self.session = next;
        true
    }

    fn set_partial(&mut self, value: Option<RoutedPartial>) -> bool {
        if self.partial == value {
            return false;
        }
        self.partial_text
            .set_instant(value.as_ref().map_or("", |p| p.text.trim()));
        self.partial = value;
        true
    }
    pub fn microphone_active(&self) -> bool {
        self.session.snapshot.phase == SpeechSessionPhase::Listening
    }

    pub fn microphone_binding(&self, enabled: bool) -> Option<microphone::Binding> {
        self.microphone
            .binding(&self.session.snapshot.phase, enabled)
    }

    pub fn microphone_submitted(
        &mut self,
        binding: microphone::Binding,
        ticket: uuid::Uuid,
        enabled: bool,
    ) -> bool {
        self.microphone
            .submitted(binding, ticket, &self.session.snapshot.phase, enabled)
    }

    pub fn microphone_finished(&mut self, ticket: uuid::Uuid) -> bool {
        self.microphone.finish(ticket)
    }
    pub fn invalidate_microphone(&mut self) {
        self.microphone.invalidate();
    }

    pub fn close_popups(&mut self) {
        self.device_combo.retire();
        self.backend_combo.retire();
        self.mode_combo.retire();
        self.recognition_combo.retire();
        self.language_combo.retire();
        self.asr_model_combo.retire();
        self.tts_model_combo.retire();
    }
    fn changed(&self, n: Number) -> bool {
        self.observed
            .get(&n)
            .is_none_or(|value| self.numbers[&n].text != n.format(*value))
    }
    fn value(&self, n: Number) -> Option<u32> {
        if !self.changed(n) {
            self.observed.get(&n).copied()
        } else {
            n.parse(&self.numbers[&n].text)
        }
    }
    pub fn observe(&mut self, p: &AsrPreferences) {
        self.monitor.select(&p.audio_backend, &p.device_id);
        for n in Number::ALL {
            let value = n.get(p);
            if self.observed.insert(n, value) != Some(value) {
                self.numbers
                    .get_mut(&n)
                    .unwrap()
                    .replace_text(n.format(value));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewScope {
    origin: ChatOrigin,
    revision: u64,
    navigation: u64,
}

impl ReviewScope {
    pub fn origin(self) -> ChatOrigin {
        self.origin
    }
    pub fn revision(self) -> u64 {
        self.revision
    }
}

pub struct ReviewRequest {
    pub scope: ReviewScope,
    pub text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingToggle {
    Enabled,
    InstantSend,
    DelayedSend,
    MergeChat,
    PauseSpeaking,
    ConfirmStreamedText,
}

impl SettingToggle {
    pub fn value(self, preferences: &AsrPreferences) -> bool {
        match self {
            Self::Enabled => preferences.enabled,
            Self::InstantSend => preferences.instant_send,
            Self::DelayedSend => preferences.delayed_send,
            Self::MergeChat => preferences.merge_chat,
            Self::PauseSpeaking => preferences.pause_while_speaking,
            Self::ConfirmStreamedText => preferences.confirm_streamed_text,
        }
    }
}

#[derive(Clone, Copy)]
pub enum InputPicker {
    Device,
    Backend,
    Mode,
    Recognition,
    Language,
}

impl InputPicker {
    pub fn admits_model(
        self,
        rendered: Option<&neuromita::settings::SpeechModelReference>,
        current: Option<&neuromita::settings::SpeechModelReference>,
    ) -> bool {
        match self {
            Self::Language | Self::Recognition => rendered == current,
            Self::Device | Self::Backend | Self::Mode => true,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Device => "settings-asr-device",
            Self::Backend => "settings-asr-backend",
            Self::Mode => "settings-asr-mode",
            Self::Recognition => "settings-asr-recognition-mode",
            Self::Language => "settings-asr-language",
        }
    }
}

pub enum InputChoice {
    Device { backend: String, id: String },
    Backend(String),
    Mode(String),
    Recognition(AsrRecognitionMode),
    Language(String),
}

impl ReviewEdit {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn text(&self) -> &TextEdit {
        &self.text
    }
    pub fn pending(&self) -> bool {
        self.pending
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum NumberCommit {
    Unchanged,
    Invalid,
    Write(Vec<(Number, u32)>),
}

impl SpeechFeature {
    pub fn devices(&self) -> &[AudioInputDevice] {
        &self.devices
    }
    pub fn observe_devices(&mut self, next: Vec<AudioInputDevice>) -> bool {
        if self.devices == next {
            return false;
        }
        self.devices = next;
        true
    }

    pub fn session(&self) -> &SpeechSessionSnapshot {
        &self.session.snapshot
    }

    pub fn session_stamp(&self) -> SpeechSessionStamp {
        self.session.stamp()
    }

    pub fn manual_hold_available(&self) -> bool {
        self.session.manual_hold
    }
    pub fn monitor(&self) -> &MonitorUi {
        &self.monitor
    }
    pub fn observe_monitor(&mut self, next: MonitorSnapshot) -> bool {
        self.monitor.observe(next)
    }
    pub fn partial_text(&self) -> &rune::LiveText {
        &self.partial_text
    }
    pub fn review(&self) -> Option<&ReviewEdit> {
        self.review.as_ref()
    }
    pub fn number(&self, n: Number) -> &TextEdit {
        &self.numbers[&n]
    }
    pub fn number_mut(&mut self, n: Number) -> &mut TextEdit {
        self.numbers.get_mut(&n).expect("fixed numeric registry")
    }

    #[cfg(test)]
    pub fn picker(&self, kind: InputPicker) -> &ComboboxState {
        self.picker_binding(kind).state()
    }

    pub fn picker_binding(&self, kind: InputPicker) -> &ScopedComboboxState {
        match kind {
            InputPicker::Device => &self.device_combo,
            InputPicker::Backend => &self.backend_combo,
            InputPicker::Mode => &self.mode_combo,
            InputPicker::Recognition => &self.recognition_combo,
            InputPicker::Language => &self.language_combo,
        }
    }
    pub fn picker_mut(&mut self, kind: InputPicker) -> &mut ScopedComboboxState {
        match kind {
            InputPicker::Device => &mut self.device_combo,
            InputPicker::Backend => &mut self.backend_combo,
            InputPicker::Mode => &mut self.mode_combo,
            InputPicker::Recognition => &mut self.recognition_combo,
            InputPicker::Language => &mut self.language_combo,
        }
    }

    pub fn model_picker(&self, service: AiService) -> Option<&ScopedComboboxState> {
        match service {
            AiService::Asr => Some(&self.asr_model_combo),
            AiService::Tts => Some(&self.tts_model_combo),
            _ => None,
        }
    }

    pub fn model_picker_mut(&mut self, service: AiService) -> Option<&mut ScopedComboboxState> {
        match service {
            AiService::Asr => Some(&mut self.asr_model_combo),
            AiService::Tts => Some(&mut self.tts_model_combo),
            _ => None,
        }
    }

    pub fn retire_tts_model_picker(&mut self) {
        self.tts_model_combo.retire();
    }

    pub fn plan_input_choice(
        &self,
        kind: InputPicker,
        id: &str,
        preferences: &AsrPreferences,
        streaming_supported: Option<bool>,
    ) -> Option<InputChoice> {
        Some(match kind {
            InputPicker::Device => {
                let device = self.devices.iter().find(|d| {
                    (preferences.audio_backend.is_empty() || d.backend == preferences.audio_backend)
                        && device_key(&d.backend, &d.id) == id
                })?;
                InputChoice::Device {
                    backend: device.backend.clone(),
                    id: device.id.clone(),
                }
            }
            InputPicker::Backend if self.devices.iter().any(|d| d.backend == id) => {
                InputChoice::Backend(id.into())
            }
            InputPicker::Backend => return None,
            InputPicker::Mode => {
                neuromita::audio::controller::CaptureMode::configured(id)?;
                InputChoice::Mode(id.into())
            }
            InputPicker::Recognition => InputChoice::Recognition(match id {
                "batch" => AsrRecognitionMode::Batch,
                "streaming" if streaming_supported == Some(true) => AsrRecognitionMode::Streaming,
                _ => return None,
            }),
            InputPicker::Language => InputChoice::Language(id.into()),
        })
    }

    pub fn selection_changed(&mut self) {
        self.microphone.retire();
        self.set_partial(None);
        self.review = None;
    }

    pub fn live_partial(&self, origin: Option<ChatOrigin>) -> Option<&str> {
        let origin = origin?;
        if self.session.snapshot.phase != SpeechSessionPhase::Listening {
            return None;
        }
        let partial = self.partial.as_ref()?;
        (partial.character == origin.character
            && partial.selection_revision == origin.selection_revision)
            .then_some(partial.text.trim())
            .filter(|text| !text.is_empty())
    }

    pub fn observe_partial(
        &mut self,
        origin: Option<ChatOrigin>,
        value: Option<RoutedPartial>,
    ) -> bool {
        if value.is_some() && self.session.snapshot.phase != SpeechSessionPhase::Listening {
            return false;
        }
        if value.as_ref().is_some_and(|p| {
            origin
                != Some(ChatOrigin {
                    character: p.character,
                    selection_revision: p.selection_revision,
                })
        }) {
            return false;
        }
        self.set_partial(value)
    }

    pub fn observe_review(
        &mut self,
        selection: Option<ChatSelection>,
        value: Option<SpeechReview>,
    ) -> bool {
        if value
            .as_ref()
            .is_some_and(|r| selection != Some(r.selection))
        {
            return false;
        }
        if self.review.as_ref().map(|r| (r.origin, r.revision))
            == value
                .as_ref()
                .map(|r| (ChatOrigin::from(r.selection), r.revision))
        {
            return false;
        }
        self.review = value.map(|r| ReviewEdit {
            origin: r.selection.into(),
            revision: r.revision,
            text: TextEdit::new(r.text),
            pending: false,
        });
        true
    }

    pub fn review_scope(&self, origin: Option<ChatOrigin>, navigation: u64) -> Option<ReviewScope> {
        let origin = origin?;
        let review = self
            .review
            .as_ref()
            .filter(|r| !r.pending && r.origin == origin)?;
        Some(ReviewScope {
            origin,
            revision: review.revision,
            navigation,
        })
    }

    pub fn edit_review(
        &mut self,
        scope: Option<ReviewScope>,
        origin: Option<ChatOrigin>,
        navigation: u64,
    ) -> Option<&mut TextEdit> {
        if scope.is_none() || scope != self.review_scope(origin, navigation) {
            return None;
        }
        self.review.as_mut().map(|r| &mut r.text)
    }

    pub fn can_confirm_review(&self) -> bool {
        self.review
            .as_ref()
            .is_some_and(|r| !r.pending && !r.text.text.trim().is_empty())
    }

    pub fn plan_review(
        &self,
        scope: Option<ReviewScope>,
        origin: Option<ChatOrigin>,
        navigation: u64,
        confirm: bool,
    ) -> Option<ReviewRequest> {
        let scope = scope?;
        if Some(scope) != self.review_scope(origin, navigation)
            || (confirm && !self.can_confirm_review())
        {
            return None;
        }
        let review = self.review.as_ref()?;
        Some(ReviewRequest {
            scope,
            text: confirm.then(|| review.text.text.clone()),
        })
    }

    pub fn review_admitted(&mut self, scope: ReviewScope) {
        let review = self
            .review
            .as_mut()
            .filter(|r| r.origin == scope.origin && r.revision == scope.revision && !r.pending)
            .expect("synchronous admission must refer to the current review");
        review.pending = true;
    }

    pub fn review_resolved(
        &mut self,
        current: Option<ChatOrigin>,
        origin: ChatOrigin,
        revision: u64,
        result: Result<(), String>,
    ) -> Option<Result<(), String>> {
        if current != Some(origin) {
            return None;
        }
        let review = self
            .review
            .as_mut()
            .filter(|r| r.origin == origin && r.revision == revision && r.pending)?;
        match &result {
            Ok(()) => self.review = None,
            Err(_) => review.pending = false,
        }
        Some(result)
    }

    pub fn streaming_support(
        selected: &neuromita::settings::SpeechModelReference,
        status: &neuromita::ai_runtime::runtime_status::ServiceRuntimeStatus,
    ) -> Option<bool> {
        let active = status.active_model.as_ref()?;
        if status.phase != neuromita::ai_runtime::runtime_status::RuntimePhase::ModelReady
            || active.plugin_id != selected.model_id
            || active.asset_revision.as_deref() != selected.source_key()
        {
            return None;
        }
        status.asr_capabilities.map(|c| c.streaming.is_some())
    }

    pub fn number_enabled(n: Number, preferences: &AsrPreferences, model_ready: bool) -> bool {
        if n == Number::Delay {
            preferences.delayed_send
        } else {
            model_ready
        }
    }

    pub fn plan_number(&mut self, current: &AsrPreferences, n: Number, step: i32) -> NumberCommit {
        if step == 0 && !self.changed(n) {
            return NumberCommit::Unchanged;
        }
        let Some(value) = self.value(n) else {
            return NumberCommit::Invalid;
        };
        let (min, max, delta) = n.range();
        let value = (i64::from(value) + i64::from(delta) * i64::from(step))
            .clamp(i64::from(min), i64::from(max)) as u32;
        let current = n.get(current);
        if current == value {
            self.number_mut(n).replace_text(n.format(current));
            NumberCommit::Unchanged
        } else {
            // No optimistic value: only the authoritative settings observation settles a write.
            NumberCommit::Write(vec![(n, value)])
        }
    }

    pub fn plan_numbers(&self) -> NumberCommit {
        let mut values = Vec::new();
        for n in Number::ALL {
            if !self.changed(n) {
                continue;
            }
            let Some(value) = self.value(n) else {
                return NumberCommit::Invalid;
            };
            values.push((n, value));
        }
        if values.is_empty() {
            NumberCommit::Unchanged
        } else {
            NumberCommit::Write(values)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_contract_preserves_milliseconds_and_bounds() {
        assert_eq!(Number::Delay.parse("3,5"), Some(3500));
        assert_eq!(Number::Threshold.parse("0.55"), Some(550));
        assert_eq!(Number::Chunk.parse("512.5"), None);
        assert_eq!(Number::Silence.parse("NaN"), None);
        assert_eq!(Number::MaxSpeech.parse("121"), None);
        let mut p = AsrPreferences::default();
        Number::Silence.set(&mut p, 650);
        assert_eq!(p.silence_ms, 650);
    }
    #[test]
    fn untouched_display_rounding_does_not_change_persisted_value() {
        let p = AsrPreferences {
            min_speech_ms: 345,
            ..Default::default()
        };
        let mut ui = SpeechFeature::default();
        ui.observe(&p);
        assert!(!ui.changed(Number::MinSpeech));
        assert_eq!(ui.value(Number::MinSpeech), Some(345));
    }
    #[test]
    fn unrelated_snapshot_does_not_destroy_numeric_draft() {
        let mut p = AsrPreferences::default();
        let mut ui = SpeechFeature::default();
        ui.observe(&p);
        ui.numbers
            .get_mut(&Number::Delay)
            .unwrap()
            .replace_text("4.5");
        p.merge_chat = false;
        ui.observe(&p);
        assert_eq!(ui.numbers[&Number::Delay].text, "4.5");
        p.send_delay_ms = 4500;
        ui.observe(&p);
        assert_eq!(ui.numbers[&Number::Delay].text, "4.5");
    }

    #[test]
    fn rejected_step_is_not_a_new_draft_and_batch_validation_is_atomic() {
        let p = AsrPreferences {
            min_speech_ms: 345,
            ..Default::default()
        };
        let mut speech = SpeechFeature::default();
        speech.observe(&p);
        assert_eq!(
            speech.plan_number(&p, Number::MinSpeech, 1),
            NumberCommit::Write(vec![(Number::MinSpeech, 395)])
        );
        assert_eq!(speech.plan_numbers(), NumberCommit::Unchanged);
        speech.number_mut(Number::Delay).replace_text("3,500");
        speech
            .number_mut(Number::Threshold)
            .replace_text("0.550000001");
        assert_eq!(speech.plan_numbers(), NumberCommit::Invalid);
        assert_eq!(speech.number(Number::Delay).text, "3,500");
        speech.number_mut(Number::Threshold).replace_text("0.550");
        assert_eq!(
            speech.plan_numbers(),
            NumberCommit::Write(vec![(Number::Delay, 3500), (Number::Threshold, 550)])
        );
    }

    fn selection(revision: u64) -> ChatSelection {
        ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision,
        }
    }

    #[test]
    fn review_origin_mount_and_admission_are_independent_fences() {
        let mut speech = SpeechFeature::default();
        let current = selection(1);
        let origin = ChatOrigin::from(current);
        let review = SpeechReview {
            selection: current,
            revision: 23,
            text: "draft".into(),
        };
        assert!(!speech.observe_review(Some(selection(2)), Some(review.clone())));
        assert!(speech.observe_review(Some(current), Some(review)));
        let scope = speech.review_scope(Some(origin), 10);
        assert!(speech.review_scope(Some(selection(2).into()), 10).is_none());
        assert!(speech.edit_review(scope, Some(origin), 11).is_none());
        assert!(
            speech
                .plan_review(scope, Some(selection(2).into()), 10, true)
                .is_none()
        );
        speech
            .edit_review(scope, Some(origin), 10)
            .unwrap()
            .replace_text("edited");
        let request = speech.plan_review(scope, Some(origin), 10, true).unwrap();
        assert_eq!(request.text.as_deref(), Some("edited"));
        // Planning does not admit a command. An unsolicited receipt cannot erase the draft.
        assert!(
            speech
                .review_resolved(Some(origin), origin, 23, Ok(()))
                .is_none()
        );
        assert!(!speech.review().unwrap().pending());
        speech.review_admitted(request.scope);
        assert!(speech.edit_review(scope, Some(origin), 10).is_none());
        assert!(speech.plan_review(scope, Some(origin), 10, false).is_none());
        assert!(
            speech
                .review_resolved(Some(selection(2).into()), origin, 23, Ok(()))
                .is_none()
        );
        assert_eq!(
            speech.review_resolved(Some(origin), origin, 23, Err("rejected".into())),
            Some(Err("rejected".into()))
        );
        assert_eq!(speech.review().unwrap().text().text, "edited");
        assert!(speech.plan_review(scope, Some(origin), 10, true).is_some());
        speech.selection_changed();
        assert!(speech.review().is_none());
        assert!(speech.plan_review(scope, Some(origin), 10, true).is_none());
    }

    #[test]
    fn monitor_callbacks_expire_on_device_and_run_round_trips_only() {
        let mut speech = SpeechFeature::default();
        let mut p = AsrPreferences {
            audio_backend: "pulse".into(),
            device_id: "one".into(),
            ..Default::default()
        };
        speech.observe(&p);
        let initial = speech.monitor().generation();
        p.instant_send = !p.instant_send;
        speech.observe(&p);
        assert_eq!(speech.monitor().generation(), initial);
        for id in ["two", "one"] {
            p.device_id = id.into();
            speech.observe(&p);
        }
        let idle = speech.monitor().generation();
        assert_ne!(initial, idle);
        let mut snapshot = MonitorSnapshot {
            running: true,
            device: p.device_id,
            ..Default::default()
        };
        speech.observe_monitor(snapshot.clone());
        let running = speech.monitor().generation();
        snapshot.level = 45;
        speech.observe_monitor(snapshot.clone());
        assert_eq!(speech.monitor().generation(), running);
        speech.observe_monitor(MonitorSnapshot::default());
        assert_ne!(speech.monitor().generation(), idle);
        speech.observe_monitor(snapshot);
        assert_ne!(speech.monitor().generation(), running);
    }

    #[test]
    fn partials_are_scoped_to_the_current_session_and_reset_on_stop() {
        let mut speech = SpeechFeature::default();
        let current = selection(7);
        let origin = ChatOrigin::from(current);
        let partial = RoutedPartial {
            ticket: uuid::Uuid::new_v4(),
            character: current.character,
            selection_revision: current.revision,
            text: " text ".into(),
        };
        speech.observe_session(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(!speech.observe_partial(Some(selection(8).into()), Some(partial.clone())));
        assert_eq!(speech.live_partial(Some(origin)), None);
        assert!(speech.observe_partial(Some(origin), Some(partial.clone())));
        assert_eq!(speech.live_partial(Some(origin)), Some("text"));
        assert_eq!(speech.live_partial(Some(selection(8).into())), None);
        speech.observe_session(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot::default(),
            ..Default::default()
        });
        assert!(!speech.observe_partial(Some(origin), Some(partial)));
        assert_eq!(speech.live_partial(Some(origin)), None);
        speech.observe_session(neuromita::audio::controller::SpeechSessionObservation {
            snapshot: SpeechSessionSnapshot {
                phase: SpeechSessionPhase::Listening,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(speech.live_partial(Some(origin)), None);
    }

    #[test]
    fn model_bound_pickers_reject_previous_revision() {
        use neuromita::settings::SpeechModelReference;
        let first = SpeechModelReference::rust("fixture", "a".repeat(64));
        let next = SpeechModelReference::rust("fixture", "b".repeat(64));
        for picker in [InputPicker::Language, InputPicker::Recognition] {
            assert!(picker.admits_model(Some(&first), Some(&first)));
            assert!(!picker.admits_model(Some(&first), Some(&next)));
            assert!(!picker.admits_model(Some(&first), None));
        }
        assert!(InputPicker::Device.admits_model(Some(&first), Some(&next)));
    }

    #[test]
    fn picker_admits_only_current_devices_and_supported_streaming_mode() {
        let mut speech = SpeechFeature::default();
        let p = AsrPreferences {
            audio_backend: "A".into(),
            ..Default::default()
        };
        assert!(
            speech
                .plan_input_choice(InputPicker::Mode, "invalid", &p, None)
                .is_none()
        );
        speech.observe_devices(vec![
            AudioInputDevice {
                backend: "A".into(),
                id: "one".into(),
                name: "One".into(),
            },
            AudioInputDevice {
                backend: "B".into(),
                id: "one".into(),
                name: "Other".into(),
            },
        ]);
        assert!(
            matches!(speech.plan_input_choice(InputPicker::Device, &device_key("A", "one"), &p, None), Some(InputChoice::Device { backend, id }) if backend == "A" && id == "one")
        );
        assert!(
            speech
                .plan_input_choice(InputPicker::Device, &device_key("B", "one"), &p, None)
                .is_none()
        );
        assert!(
            speech
                .plan_input_choice(InputPicker::Backend, "missing", &p, None)
                .is_none()
        );
        assert!(
            speech
                .plan_input_choice(InputPicker::Recognition, "streaming", &p, None)
                .is_none()
        );
        assert!(
            speech
                .plan_input_choice(InputPicker::Recognition, "streaming", &p, Some(false))
                .is_none()
        );
        assert!(matches!(
            speech.plan_input_choice(InputPicker::Recognition, "streaming", &p, Some(true)),
            Some(InputChoice::Recognition(AsrRecognitionMode::Streaming))
        ));
    }
}

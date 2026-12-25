use super::super::settings_state::Tab;
use super::{Page, State};
use crate::desktop_common::contracts::AdministrationSnapshot;
use neuromita::settings::{PersistenceState, SettingsArea, SettingsSnapshot, TtsBackend};

pub(super) struct AdministrationChange {
    pub changed: bool,
    pub visible: bool,
}

// Compare displayed persistence, not the revision embedded in a Saved receipt.
fn persistence_visible_change(old: &PersistenceState, next: &PersistenceState) -> bool {
    match (old, next) {
        (PersistenceState::Saved(_), PersistenceState::Saved(_))
        | (PersistenceState::Pending, PersistenceState::Pending) => false,
        (PersistenceState::Failed { error: a, .. }, PersistenceState::Failed { error: b, .. }) => {
            a != b
        }
        _ => true,
    }
}

fn section_values_changed(tab: Tab, old: &SettingsSnapshot, next: &SettingsSnapshot) -> bool {
    use SettingsArea as Area;
    let (a, b) = (&old.values, &next.values);
    // These values also feed captured typed edit intents, not just displayed text.
    match tab {
        Tab::General => old.revision != next.revision,
        Tab::Mcp => a.mcp != b.mcp,
        Tab::Section(Area::Api | Area::Characters) => false,
        Tab::Section(Area::Asr) => {
            a.speech.asr != b.speech.asr || a.speech.asr_model != b.speech.asr_model
        }
        Tab::Section(Area::Voice) => {
            a.speech.tts != b.speech.tts
                || a.speech.tts_model != b.speech.tts_model
                || a.speech.voice_set != b.speech.voice_set
                || a.voice != b.voice
                || (b.speech.tts.backend == TtsBackend::Telegram
                    && a.interface.hide_private != b.interface.hide_private)
        }
        Tab::Section(Area::Games) => {
            a.game_link != b.game_link
                || a.minigames != b.minigames
                || a.beats != b.beats
                || a.voice.in_game != b.voice.in_game
        }
        Tab::Section(Area::Models) => {
            a.native_knowledge != b.native_knowledge
                || a.memory != b.memory
                || a.history_generation != b.history_generation
                || a.tools != b.tools
                || a.reminders != b.reminders
        }
        Tab::Section(Area::Images) => a.capture != b.capture,
        Tab::Section(Area::Language | Area::AiEngine | Area::Updates | Area::Datasets) => false,
    }
}

impl State {
    pub(super) fn observe_administration(
        &mut self,
        update: AdministrationSnapshot,
    ) -> AdministrationChange {
        let AdministrationSnapshot {
            settings: next,
            presets,
            prompt_sets,
        } = update;
        let characters_changed = self.characters_ui.observe(&presets, prompt_sets);
        let preset_changed = self.api_ui.observe(presets);
        let mut locale_changed = false;
        if !self.explicit_language && self.pending_language.is_none() {
            let locale = next.values.interface.language.locale();
            if self.catalog.contains_locale(&locale) {
                locale_changed = self.locale != locale;
                if locale_changed {
                    self.settings_ui.language_combo.retire();
                }
                self.locale = locale;
            }
        }
        let previous = self.settings.as_deref();
        let values_changed = previous.is_none_or(|s| s.revision != next.revision);
        let persistence_changed = previous.is_none_or(|s| {
            s.persisted_revision != next.persisted_revision
                || s.closed != next.closed
                || s.persistence != next.persistence
        });
        let changed = values_changed
            || persistence_changed
            || characters_changed
            || preset_changed
            || locale_changed;
        let old_tab = self.settings_ui.tab;
        let previous_mount = self.mount();
        let error_before = self.error.clone();
        let old_pending = self.settings_ui.pending.is_some();
        let old_volume_draft = self.voice_volume_draft();
        let shared_changed = previous.is_none_or(|old| {
            old.values.interface.visibility != next.values.interface.visibility
                || old.closed != next.closed
                || persistence_visible_change(&old.persistence, &next.persistence)
        });
        let guide_targets_changed = previous
            .is_none_or(|old| old.values.interface.visibility != next.values.interface.visibility);
        let content_changed = values_changed
            && previous.is_none_or(|old| section_values_changed(old_tab, old, &next));
        let sandbox_changed = previous.is_none_or(|old| {
            let (a, b) = (&old.values, &next.values);
            let base = a.interface.font_size != b.interface.font_size
                || a.interface.chat_presentation != b.interface.chat_presentation
                || a.interface.structured_display != b.interface.structured_display
                || a.speech.asr.enabled != b.speech.asr.enabled
                || a.speech.asr.confirm_streamed_text != b.speech.asr.confirm_streamed_text
                || a.speech.asr.merge_chat != b.speech.asr.merge_chat;
            use crate::desktop::sandbox_state::InspectorTab;
            let prompt_changed = preset_changed;
            let inspector = self.sandbox_ui.inspector_open()
                && match self.sandbox_ui.inspector_tab() {
                    InspectorTab::Debug => old.revision != next.revision || prompt_changed,
                    InspectorTab::Session => {
                        prompt_changed
                            || a.voice.in_launcher != b.voice.in_launcher
                            || a.speech.tts != b.speech.tts
                            || a.game_link != b.game_link
                            || a.history_generation != b.history_generation
                            || a.native_knowledge.0 != b.native_knowledge.0
                            || a.capture != b.capture
                    }
                    InspectorTab::State | InspectorTab::Actions => false,
                };
            base || (self.sandbox_ui.attach_menu_open() && a.capture != b.capture) || inspector
        });
        let show_system = next.values.interface.chat_presentation.show_system_messages;
        let system_visibility_changed = previous.is_none_or(|old| {
            old.values.interface.chat_presentation.show_system_messages != show_system
        });
        if values_changed || persistence_changed {
            let asr_changed = values_changed
                && previous.is_none_or(|s| s.values.speech.asr != next.values.speech.asr);
            let ptt_changed = asr_changed
                || previous.is_none_or(|s| {
                    s.closed != next.closed
                        || s.values.speech.asr_model != next.values.speech.asr_model
                });
            let microphone_changed = previous.is_none_or(|old| {
                old.closed != next.closed
                    || old.values.speech.asr.enabled != next.values.speech.asr.enabled
            });
            let tts_changed = values_changed
                && previous.is_none_or(|s| s.values.speech.tts != next.values.speech.tts);
            let tts_backend_changed = tts_changed
                && previous
                    .is_none_or(|s| s.values.speech.tts.backend != next.values.speech.tts.backend);
            self.settings_ui.observe(&next.values, next.revision);
            if old_pending && self.settings_ui.pending.is_none() {
                self.clear_voice_volume();
            }
            self.observe_voice_controls(&next.values);
            if values_changed {
                self.telegram_ui
                    .observe_privacy(next.values.interface.hide_private);
                self.observe_standard(&next.values);
                self.sandbox_ui.messages.set_structured_default(
                    next.values
                        .interface
                        .chat_presentation
                        .structured_expanded_by_default,
                );
            }
            self.numeric_ui
                .finish_if_idle(self.settings_ui.pending.is_some());
            if tts_changed {
                if tts_backend_changed {
                    self.speech.retire_tts_model_picker();
                    self.cloud_voice_ui.close_popups();
                }
                self.telegram_ui.observe(&next.values.speech.tts);
            }
            if microphone_changed {
                self.speech.invalidate_microphone();
            }
            if asr_changed {
                self.speech.observe(&next.values.speech.asr);
            }
            if system_visibility_changed {
                self.observe_system_message_visibility(show_system);
            }
            self.settings = Some(next);
            if let Some(snapshot) = self.chat.conversation().snapshot() {
                self.restore_history_filter(snapshot.hardcore);
            }
            self.reconcile_mount(previous_mount);
            if ptt_changed {
                self.ptt.retire();
            }
            self.reconcile_ptt();
            self.reconcile_speech_picker_scopes();
            self.reconcile_camera_picker_scope();
            self.reconcile_voice_picker_scope();
            self.reconcile_knowledge_pickers();
        }
        if guide_targets_changed || locale_changed {
            self.retire_guide_publication();
        }
        let visible = locale_changed
            || error_before != self.error
            || (changed
                && (self.onboarding.requires_consent
                    || self.onboarding.requires_guide
                    || match self.page {
                        Page::Sandbox => {
                            shared_changed
                                || sandbox_changed
                                || (self.sandbox_session_mounted()
                                    && old_pending != self.settings_ui.pending.is_some())
                        }
                        Page::Settings => {
                            shared_changed
                                || content_changed
                                || old_tab != self.settings_ui.tab
                                || old_pending != self.settings_ui.pending.is_some()
                                || (old_tab == Tab::Section(SettingsArea::Voice)
                                    && old_volume_draft != self.voice_volume_draft())
                                || match old_tab {
                                    Tab::Section(SettingsArea::Api) => preset_changed,
                                    Tab::Section(SettingsArea::Characters) => {
                                        preset_changed || characters_changed
                                    }
                                    _ => false,
                                }
                        }
                        _ => false,
                    }));
        AdministrationChange { changed, visible }
    }
}

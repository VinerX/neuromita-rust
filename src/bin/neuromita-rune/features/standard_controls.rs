//! Field-level settings intents, shared by Settings and Sandbox.
use neuromita::{
    presentation::StandardSettingsEdit,
    settings::{AppSettings, MinigameSettings, SettingsArea, StructuredDisplayMode},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinigameField {
    Enabled,
    Unity,
    Chess,
    SeaBattle,
}
impl MinigameField {
    pub fn checked(self, value: &MinigameSettings) -> bool {
        match self {
            Self::Enabled => value.enabled,
            Self::Unity => value.allow_with_unity,
            Self::Chess => value.chess,
            Self::SeaBattle => value.sea_battle,
        }
    }
    pub fn available(self, value: &MinigameSettings) -> bool {
        self == Self::Enabled || value.enabled
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameCameraField {
    Enabled,
    Continuous,
    OnDemand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlEdit {
    Minigame {
        field: MinigameField,
        observed: bool,
    },
    AutomaticDialogue {
        observed: bool,
    },
    FixedRetryDelay {
        observed: bool,
    },
    CurrentGap {
        observed: bool,
    },
    HistoryGaps {
        observed: bool,
    },
    ImageQuality {
        observed: bool,
    },
    QualityPercentage {
        observed: bool,
    },
    ImageDescription {
        observed: bool,
    },
    ImageDetail {
        observed: neuromita::settings::ImageDescriptionDetail,
        desired: neuromita::settings::ImageDescriptionDetail,
    },
    GameMaster {
        observed: bool,
    },
    Roleplay {
        observed: neuromita::settings::RoleplayMode,
        desired: neuromita::settings::RoleplayMode,
    },
    IgnoreRequests {
        observed: bool,
    },
    DesktopAllowed {
        observed: bool,
    },
    DesktopWatchAllowed {
        observed: bool,
    },
    GameLink {
        observed: bool,
    },
    Screen {
        observed: bool,
    },
    ScreenOnSend {
        observed: bool,
    },
    Webcam {
        observed: bool,
    },
    Asr {
        observed: bool,
    },
    GameVoice {
        observed: bool,
    },
    GameImages {
        observed: bool,
    },
    GameCamera {
        field: GameCameraField,
        observed: bool,
    },
    Visibility {
        area: SettingsArea,
        observed: bool,
    },
    ArchiveRetention {
        observed: neuromita::settings::RequestArchiveSettings,
        selected: neuromita::settings::ArchiveRetention,
    },
    RequestArchive {
        observed: bool,
    },
    HidePrivate {
        observed: bool,
    },
    ChatVoice {
        observed: bool,
    },
    ChatTimestamps {
        observed: bool,
    },
    ChatSystem {
        observed: bool,
    },
    StructuredExpanded {
        observed: bool,
    },
    Structured {
        observed: StructuredDisplayMode,
        desired: StructuredDisplayMode,
    },
}
pub enum Candidate {
    Standard(StandardSettingsEdit),
    VoiceInGame(bool),
    VoiceInChat(bool),
    AsrEnabled(bool),
    Visibility(SettingsArea, bool),
    HidePrivate(bool),
    Structured(StructuredDisplayMode),
}
impl ControlEdit {
    pub fn candidate(self, current: &AppSettings) -> Option<Candidate> {
        let edit = match self {
            Self::Minigame { field, observed } => {
                let mut next = current.minigames;
                if !field.available(&next) || field.checked(&next) != observed {
                    return None;
                }
                match field {
                    MinigameField::Enabled => next.enabled = !observed,
                    MinigameField::Unity => next.allow_with_unity = !observed,
                    MinigameField::Chess => next.chess = !observed,
                    MinigameField::SeaBattle => next.sea_battle = !observed,
                }
                StandardSettingsEdit::Minigames(next)
            }
            Self::Roleplay { observed, desired } => {
                let mut next = current.dialogue;
                if next.roleplay_mode != observed || observed == desired {
                    return None;
                }
                next.roleplay_mode = desired;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::FixedRetryDelay { observed }
            | Self::CurrentGap { observed }
            | Self::HistoryGaps { observed } => {
                let mut next = current.dialogue;
                let field = if matches!(self, Self::FixedRetryDelay { .. }) {
                    &mut next.retries.fixed_delay
                } else if matches!(self, Self::CurrentGap { .. }) {
                    &mut next.timing.current_gap
                } else {
                    &mut next.timing.history_markers
                };
                if *field != observed {
                    return None;
                }
                *field = !observed;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::ImageDetail { observed, desired } => {
                let mut next = current.dialogue;
                if next.image_description_detail != observed || observed == desired {
                    return None;
                }
                next.image_description_detail = desired;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::ImageQuality { observed } => {
                let mut next = current.dialogue;
                if next.image_quality.enabled != observed {
                    return None;
                }
                next.image_quality.enabled = !observed;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::QualityPercentage { observed } => {
                let mut next = current.dialogue;
                if !next.image_quality.enabled || next.image_quality.percentage != observed {
                    return None;
                }
                next.image_quality.percentage = !observed;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::ImageDescription { observed } => {
                let mut next = current.dialogue;
                if next.image_inline_description != observed {
                    return None;
                }
                next.image_inline_description = !observed;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::GameMaster { observed } => {
                let mut next = current.dialogue;
                if next.game_master_enabled != observed {
                    return None;
                }
                next.game_master_enabled = !observed;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::AutomaticDialogue { observed } => {
                let mut next = current.dialogue;
                if next.automatic != observed {
                    return None;
                }
                next.automatic = !observed;
                StandardSettingsEdit::Dialogue(next)
            }
            Self::IgnoreRequests { observed }
            | Self::GameLink { observed }
            | Self::DesktopAllowed { observed }
            | Self::DesktopWatchAllowed { observed } => {
                let mut next = current.game_link;
                let field = match self {
                    Self::IgnoreRequests { .. } => &mut next.ignore_requests,
                    Self::GameLink { .. } => &mut next.enabled,
                    Self::DesktopAllowed { .. } => &mut next.desktop_allowed,
                    Self::DesktopWatchAllowed { .. } => &mut next.desktop_watch_allowed,
                    _ => unreachable!(),
                };
                if *field != observed {
                    return None;
                }
                *field = !observed;
                StandardSettingsEdit::GameLink(next)
            }
            Self::Screen { observed } => {
                let mut next = current.capture.clone();
                if next.screen_allowed != observed {
                    return None;
                }
                next.screen_allowed = !observed;
                if !next.screen_allowed {
                    next.screen_on_send = false;
                }
                StandardSettingsEdit::Capture(next)
            }
            Self::ScreenOnSend { observed } => {
                let mut next = current.capture.clone();
                if !next.screen_allowed || next.screen_on_send != observed {
                    return None;
                }
                next.screen_on_send = !observed;
                StandardSettingsEdit::Capture(next)
            }
            Self::Webcam { observed } => {
                let mut next = current.capture.clone();
                if next.webcam_allowed != observed {
                    return None;
                }
                next.webcam_allowed = !observed;
                StandardSettingsEdit::Capture(next)
            }
            Self::Asr { observed } => {
                return (current.speech.asr.enabled == observed)
                    .then_some(Candidate::AsrEnabled(!observed));
            }
            Self::GameVoice { observed } => {
                return (current.voice.in_game == observed)
                    .then_some(Candidate::VoiceInGame(!observed));
            }
            Self::Visibility { area, observed } => {
                return (current.interface.visibility.is_visible(area) == observed)
                    .then_some(Candidate::Visibility(area, !observed));
            }
            Self::ArchiveRetention { observed, selected } => {
                if current.request_archive != observed || selected == observed.retention {
                    return None;
                }
                StandardSettingsEdit::RequestArchive(neuromita::settings::RequestArchiveSettings {
                    retention: selected,
                    ..observed
                })
            }
            Self::RequestArchive { observed } => {
                let mut next = current.request_archive;
                if next.enabled != observed {
                    return None;
                }
                next.enabled = !observed;
                StandardSettingsEdit::RequestArchive(next)
            }
            Self::HidePrivate { observed } => {
                return (current.interface.hide_private == observed)
                    .then_some(Candidate::HidePrivate(!observed));
            }
            Self::ChatVoice { observed } => {
                return (current.voice.in_launcher == observed)
                    .then_some(Candidate::VoiceInChat(!observed));
            }
            Self::Structured { observed, desired } => {
                return (current.interface.structured_display == observed && observed != desired)
                    .then_some(Candidate::Structured(desired));
            }
            Self::ChatTimestamps { observed } => {
                let mut next = current.interface.chat_presentation;
                if next.show_timestamps != observed {
                    return None;
                }
                next.show_timestamps = !observed;
                StandardSettingsEdit::ChatPresentation(next)
            }
            Self::StructuredExpanded { observed } => {
                let mut next = current.interface.chat_presentation;
                if next.structured_expanded_by_default != observed {
                    return None;
                }
                next.structured_expanded_by_default = !observed;
                StandardSettingsEdit::ChatPresentation(next)
            }
            Self::ChatSystem { observed } => {
                let mut next = current.interface.chat_presentation;
                if next.show_system_messages != observed {
                    return None;
                }
                next.show_system_messages = !observed;
                StandardSettingsEdit::ChatPresentation(next)
            }
            Self::GameImages { observed } => {
                let mut next = current.capture.clone();
                if next.game_images_allowed != observed {
                    return None;
                }
                next.game_images_allowed = !observed;
                StandardSettingsEdit::Capture(next)
            }
            Self::GameCamera { field, observed } => {
                let mut next = current.capture.clone();
                if !next.game_images_allowed
                    || (field != GameCameraField::Enabled && !next.game_camera.enabled)
                {
                    return None;
                }
                let value = match field {
                    GameCameraField::Enabled => &mut next.game_camera.enabled,
                    GameCameraField::Continuous => &mut next.game_camera.continuous,
                    GameCameraField::OnDemand => &mut next.game_camera.on_demand,
                };
                if *value != observed {
                    return None;
                }
                *value = !observed;
                StandardSettingsEdit::Capture(next)
            }
        };
        Some(Candidate::Standard(edit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_permissions_are_independent_and_reject_stale_edits() {
        let mut settings = AppSettings::initial_profile();
        let connect = ControlEdit::DesktopAllowed { observed: true };
        let watch = ControlEdit::DesktopWatchAllowed { observed: false };
        assert!(!settings.game_link.desktop_watch_allowed);
        for edit in [watch, connect] {
            let Some(Candidate::Standard(StandardSettingsEdit::GameLink(next))) =
                edit.candidate(&settings)
            else {
                panic!("missing local permission edit")
            };
            settings.game_link = next;
            assert!(edit.candidate(&settings).is_none());
        }
        assert!(!settings.game_link.desktop_allowed);
        assert!(settings.game_link.desktop_watch_allowed);
        assert_eq!(
            settings.capture.screen_allowed,
            AppSettings::initial_profile().capture.screen_allowed
        );
    }
}

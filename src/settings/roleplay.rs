use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleplayMode {
    #[default]
    Off,
    Subtle,
    Expressive,
    Full,
}

impl RoleplayMode {
    pub(crate) fn for_speaker(self, speaker: crate::identity::CharacterId) -> Self {
        if speaker == crate::identity::CharacterId::GameMaster {
            Self::Off
        } else {
            self
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Subtle => "subtle",
            Self::Expressive => "expressive",
            Self::Full => "full",
        }
    }

    /// Keep the accepted reply untouched. Only the synthesis input loses action beats.
    pub(crate) fn speech(self, text: Arc<str>) -> Arc<str> {
        if self == Self::Off {
            return text;
        }
        Self::without_actions(&text).map(Arc::from).unwrap_or(text)
    }

    pub(crate) fn without_actions(text: &str) -> Option<String> {
        let mut spoken = String::new();
        let mut start = 0;
        let mut stars = text.match_indices('*').peekable();
        while let Some((open, _)) = stars.next() {
            if text[..open].ends_with(['\\', '*']) {
                continue;
            }
            let Some(&(close, _)) = stars.peek() else {
                break;
            };
            let beat = &text[open + 1..close];
            if beat.is_empty()
                || beat.contains(['\r', '\n'])
                || beat.trim() != beat
                || text[close + 1..].starts_with('*')
            {
                continue;
            }
            spoken.push_str(&text[start..open]);
            spoken.push(' ');
            start = close + 1;
            stars.next();
        }
        if start == 0 {
            return None;
        }
        spoken.push_str(&text[start..]);
        Some(spoken.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{identity::CharacterId, settings::DialogueSettings};

    #[test]
    fn roleplay_settings_default_and_speaker_scope() {
        let old: DialogueSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.roleplay_mode, RoleplayMode::Off);
        for mode in [
            RoleplayMode::Off,
            RoleplayMode::Subtle,
            RoleplayMode::Expressive,
            RoleplayMode::Full,
        ] {
            let settings = DialogueSettings {
                roleplay_mode: mode,
                ..old
            };
            let value = serde_json::to_value(settings).unwrap();
            assert_eq!(value["roleplay_mode"], mode.key());
            assert_eq!(
                serde_json::from_value::<DialogueSettings>(value).unwrap(),
                settings
            );
            assert_eq!(mode.for_speaker(CharacterId::GameMaster), RoleplayMode::Off);
            assert_eq!(mode.for_speaker(CharacterId::Kind), mode);
        }
    }

    #[test]
    fn roleplay_speech_preserves_dialogue_and_non_actions() {
        for (text, expected) in [
            ("Привет. *Поправляет рукав.*", "Привет."),
            ("*Кивает.*", ""),
            ("**Важно**: 2 * 3", "**Важно**: 2 * 3"),
            ("*Кивок*Привет*Улыбка*!", "Привет !"),
            ("*текст\nтекст*", "*текст\nтекст*"),
            (
                r"\*буквально* * жест* *жест *",
                r"\*буквально* * жест* *жест *",
            ),
            ("*не завершено", "*не завершено"),
        ] {
            let original: Arc<str> = text.into();
            assert_eq!(&*RoleplayMode::Full.speech(original.clone()), expected);
            assert_eq!(&*RoleplayMode::Off.speech(original.clone()), text);
            assert_eq!(&*original, text);
        }
    }
}

//! Read-only links to ongoing work. Each source retains its own cancellation and receipts.
use super::{Page, State};
use crate::desktop::{
    features::{model_operations::Pending, native_update::Operation},
    settings_state::Tab,
};
use neuromita::settings::SettingsArea;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::desktop) enum Activity {
    Model,
    Update,
    Beats,
    StoppingBeats,
    Export,
    Profile,
}

impl Activity {
    fn tab(self) -> Option<Tab> {
        Some(match self {
            Self::Model => return None,
            Self::Update => Tab::Section(SettingsArea::Updates),
            Self::Beats | Self::StoppingBeats => Tab::Section(SettingsArea::Games),
            Self::Export => Tab::Section(SettingsArea::Datasets),
            Self::Profile => Tab::General,
        })
    }
}

impl State {
    pub(in crate::desktop) fn activities(&self) -> [Option<Activity>; 5] {
        let model = self.hub.download.active()
            || matches!(
                self.hub.pending_kind(),
                Some(
                    Pending::RecipePrepare
                        | Pending::RecipeDiscover
                        | Pending::RecipeInstall
                        | Pending::Remove
                        | Pending::Weights
                        | Pending::VoiceSet
                )
            );
        let update = matches!(
            self.update_ui.pending(),
            Some(Operation::Download(_) | Operation::Prepare(_))
        );
        [
            model.then_some(Activity::Model),
            update.then_some(Activity::Update),
            self.beat_ui
                .indexing()
                .then_some(if self.beat_ui.cancelling() {
                    Activity::StoppingBeats
                } else {
                    Activity::Beats
                }),
            self.dataset_ui.exporting().then_some(Activity::Export),
            self.profile_ui.busy().then_some(Activity::Profile),
        ]
    }

    pub(in crate::desktop) fn can_open_activity(&self, activity: Activity) -> bool {
        activity
            .tab()
            .is_none_or(|tab| tab.visible(self.settings.as_ref().map(|s| &s.values)))
    }

    pub(in crate::desktop) fn open_activity(&mut self, activity: Activity) -> bool {
        if self.mount().page() != Some(Page::Logs) || !self.activities().contains(&Some(activity)) {
            return false;
        }
        let Some(tab) = activity.tab() else {
            self.navigate(Page::AiHub);
            return true;
        };
        if !self.navigate_settings(tab) {
            return false;
        }
        match activity {
            Activity::Beats | Activity::StoppingBeats => {
                self.set_settings_section_open("game-beat", true);
                self.set_settings_section_open("beats-cache", true);
            }
            Activity::Update => self.set_settings_section_open("updates-native", true),
            Activity::Profile => self.set_settings_section_open("profile-transfer", true),
            Activity::Export | Activity::Model => {}
        }
        true
    }
}

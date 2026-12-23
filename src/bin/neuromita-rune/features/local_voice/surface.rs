use crate::desktop::components::scoped_combobox::ScopedComboboxState;

#[derive(Default)]
pub(in crate::desktop) struct VoiceSettingsSurface {
    picker: ScopedComboboxState,
}

impl VoiceSettingsSurface {
    pub fn picker(&self) -> &ScopedComboboxState {
        &self.picker
    }
    pub fn picker_mut(&mut self) -> &mut ScopedComboboxState {
        &mut self.picker
    }
    pub fn retire(&mut self) {
        self.picker.retire();
    }
}

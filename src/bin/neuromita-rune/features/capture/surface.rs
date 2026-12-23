use crate::desktop::components::{
    scoped_combobox::ScopedComboboxState,
    scoped_slot::{ScopedSlot, SlotEpoch},
};

/// One mounted camera settings surface; never owns capture observations.
#[derive(Default)]
pub(in crate::desktop) struct CameraSettingsSurface {
    picker: ScopedSlot<ScopedComboboxState>,
}

impl CameraSettingsSurface {
    pub fn epoch(&self) -> SlotEpoch {
        self.picker.epoch()
    }
    pub fn picker(&self) -> &ScopedComboboxState {
        self.picker.get()
    }
    pub fn picker_at(&mut self, epoch: SlotEpoch) -> Option<&mut ScopedComboboxState> {
        self.picker.get_at(epoch)
    }
    pub fn retire_picker(&mut self) {
        let epoch = self.picker.epoch();
        self.picker.get_at(epoch).expect("current surface").retire();
    }
    pub fn retire(&mut self) {
        self.picker.retire(ScopedComboboxState::retire);
    }
}

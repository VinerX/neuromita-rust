//! Local preset editing owners; domain persistence stays in PresetsPresenter.
pub(crate) mod connection;
pub(crate) mod operations;
pub(crate) mod parameters;
pub(crate) mod resilience;
pub(crate) mod routing;

#[derive(Default)]
pub(crate) struct Popup {
    open: bool,
    epoch: u64,
}
impl Popup {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
    pub(crate) fn toggle(&mut self) {
        self.open = !self.open;
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub(crate) fn close(&mut self) {
        if self.open {
            self.toggle();
        }
    }
    pub(crate) fn toggle_at(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.toggle();
        }
    }
    pub(crate) fn close_at(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.close();
        }
    }
    pub(crate) fn accept(&mut self, epoch: u64) -> bool {
        if self.epoch != epoch || !self.open {
            return false;
        }
        self.close();
        true
    }
}

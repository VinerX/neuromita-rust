//! Transport-side hold lease. Reserve mandatory release capacity before admitting a press.
use tokio::sync::mpsc::{OwnedPermit, Sender};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Keyboard,
    Pointer,
}

struct Active<C, B> {
    binding: B,
    epoch: u64,
    source: Source,
    permit: OwnedPermit<C>,
    release: C,
}
impl<C, B> Active<C, B> {
    fn release(self) {
        self.permit.send(self.release);
    }
}

pub(super) struct Hold<C, B> {
    active: Option<Active<C, B>>,
    epoch: u64,
}
impl<C, B> Default for Hold<C, B> {
    fn default() -> Self {
        Self {
            active: None,
            epoch: 0,
        }
    }
}
impl<C, B> Hold<C, B> {
    pub(super) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(super) fn retire(&mut self) {
        self.cancel();
        self.epoch = self.epoch.checked_add(1).expect("PTT binding exhausted");
    }

    pub(super) fn begin(
        &mut self,
        epoch: u64,
        source: Source,
        binding: B,
        sender: &Sender<C>,
        press: C,
        release: C,
    ) -> Result<bool, String> {
        if self.epoch != epoch || self.active.is_some() {
            return Ok(false);
        }
        // No command is sent until all slots have been acquired. On failure all permits drop.
        let release_permit = sender
            .clone()
            .try_reserve_owned()
            .map_err(|e| e.to_string())?;
        let press_permit = sender
            .clone()
            .try_reserve_owned()
            .map_err(|e| e.to_string())?;
        press_permit.send(press);
        self.active = Some(Active {
            epoch,
            source,
            binding,
            permit: release_permit,
            release,
        });
        Ok(true)
    }

    pub(super) fn finish(
        &mut self,
        epoch: u64,
        source: Option<Source>,
        admits: impl FnOnce(&B) -> bool,
    ) -> bool {
        if !self.active.as_ref().is_some_and(|active| {
            active.epoch == epoch
                && source.is_none_or(|s| s == active.source)
                && admits(&active.binding)
        }) {
            return false;
        }
        self.cancel()
    }

    pub(super) fn cancel(&mut self) -> bool {
        if let Some(active) = self.active.take() {
            active.release();
            true
        } else {
            false
        }
    }
}
impl<C, B> Drop for Hold<C, B> {
    fn drop(&mut self) {
        self.cancel();
    }
}

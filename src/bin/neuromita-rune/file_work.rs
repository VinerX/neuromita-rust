//! One result from Rune's native task pool, consumed only by the UI owner.
use super::state::State;
use rune::AppHandle;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct FileWork<T> {
    result: Receiver<Result<T, String>>,
}

impl<T: Send + 'static> FileWork<T> {
    pub fn spawn(
        name: &'static str,
        wake: Option<AppHandle<State>>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<Self, String> {
        let (send, result) = mpsc::sync_channel(1);
        rune::task::spawn(name, move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err("Filesystem task panicked".into()));
            if send.send(outcome).is_ok() {
                if let Some(handle) = wake {
                    handle.wake();
                }
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Self { result })
    }

    pub fn poll(&self) -> Option<Result<T, String>> {
        match self.result.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("Filesystem task ended without a result".into()))
            }
        }
    }
}

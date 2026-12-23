//! The actual Rune ANSI document projection, without the desktop shell or filesystem executor.
#![cfg(feature = "rune-ui")]
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/features/logs.rs"]
pub mod logs;
mod features {
    pub use crate::logs;
}
#[allow(dead_code)]
#[path = "../src/bin/neuromita-rune/log_document.rs"]
mod log_document;

//! The actual Dataset owner and its read contracts, without a renderer or command transport.
#![cfg(feature = "rune-ui")]
#[allow(dead_code)]
#[path = "../src/bin/desktop-common/contracts/dataset.rs"]
pub mod dataset_contract;
mod desktop_common {
    pub mod contracts {
        pub use crate::dataset_contract as dataset;
    }
}
#[allow(dead_code)]
mod desktop {
    include!("../src/bin/neuromita-rune/features/dataset.rs");
}

use crate::api::ChatApi as RootChat;

mod game_link {
    use crate::{api::MemoryTransferApi as Transfer, settings as config};

    fn send() {
        crate::RootChat::send();
        config::SettingsApi::snapshot();
    }

    mod desktop {
        use super::super::runtime::current as active_core;
        use neuromita::settings::*;

        fn respond() {
            neuromita::api::GraphMaintenanceApi::reindex_available();
            tokio::select! {
                _ = ready() => { crate::runtime::current(); }
            }
        }
    }
}

use crate::api::ChatApi;

mod game_link {
    use crate::{request::ChatApiState, settings::SettingsOwner};

    struct GameLinkServices {
        chat: ChatApiState,
        settings: SettingsOwner,
    }

    mod unity {
        use super::GameLinkServices;

        fn handle(api: &GameLinkServices) {
            api.chat.send();
            api.settings.snapshot_all();
            trace!("crate::runtime::current()");
        }

        #[cfg(test)]
        mod tests {
            use crate::{api::ChatApi, settings::SettingsApi};

            fn fixture() { crate::runtime::current(); }
        }
    }
}

mod other_adapter {
    fn outside() { crate::api::ChatApi::send(); }
}

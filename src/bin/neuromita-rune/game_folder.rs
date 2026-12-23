use std::{
    io,
    path::{Path, PathBuf},
};

use neuromita::{
    launcher::{ConfigStore, LauncherApi, LauncherConfig, LauncherError},
    localization::{LocalizedText, i18n},
    settings::SettingsArea,
};
use rune::{El, Tx, col, row};

use super::{
    settings_kit as sk, settings_state::Tab, shell_route::SectionLease, state::State, theme::DANGER,
};

const SECTION: &str = "game-folder";

pub(super) fn profile_store(root: &Path) -> ConfigStore {
    ConfigStore::new(root.join("launcher.json"))
}

pub(super) fn load_manual(store: &ConfigStore) -> Result<Option<LauncherConfig>, LauncherError> {
    match store.load() {
        Ok(config) => Ok(Some(config)),
        Err(error) if error.is_missing_config() => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Default)]
pub(super) struct GameFolder {
    config_path: Option<PathBuf>,
    manual: Option<PathBuf>,
    unreadable: bool,
    pending: bool,
    error: Option<LocalizedText>,
}

impl GameFolder {
    pub(super) fn new(profile_root: &Path) -> Self {
        let store = profile_store(profile_root);
        let mut folder = Self {
            config_path: Some(store.path().to_owned()),
            ..Self::default()
        };
        match load_manual(&store) {
            Ok(config) => folder.manual = config.map(|config| config.install_root),
            Err(error) => {
                tracing::warn!(%error, "could not read profile launcher config");
                folder.unreadable = true;
            }
        }
        folder
    }
}

fn save_selection(store: &ConfigStore, path: PathBuf) -> Result<PathBuf, LocalizedText> {
    let config = LauncherConfig::new(path);
    LauncherApi::install(&config).map_err(|error| {
        tracing::warn!(%error, "invalid game folder selection");
        i18n(
            "rune.game-folder.invalid",
            "Не удалось найти подходящий файл игры. Выберите доступную папку с одной установкой NeuroMita.",
        )
    })?;
    store.save(&config).map_err(|error| {
        tracing::warn!(%error, "could not save profile launcher config");
        i18n(
            "rune.game-folder.save-error",
            "Не удалось сохранить папку игры. Проверьте права на запись в профиль.",
        )
    })?;
    Ok(config.install_root)
}

fn reset_selection(store: &ConfigStore) -> io::Result<()> {
    match std::fs::remove_file(store.path()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn choose_label() -> LocalizedText {
    i18n("rune.game-folder.choose", "Выбрать папку игры")
}

fn unavailable() -> LocalizedText {
    i18n(
        "rune.game-folder.start-error",
        "Не удалось начать изменение папки игры. Повторите попытку.",
    )
}

impl State {
    fn choose_game_folder(&mut self, binding: SectionLease, tx: &mut Tx) {
        if self.game_folder.pending || !binding.open || !self.admits_section(binding) {
            return;
        }
        self.game_folder.pending = true;
        tx.open_folder(
            rune::FileDialogOptions {
                title: self.t(choose_label()),
                directory: self.game_folder.manual.clone(),
                ..Default::default()
            },
            move |state: &mut State, result, _| {
                state.game_folder.pending = false;
                if !state.admits_section(binding) {
                    return;
                }
                match result {
                    Ok(Some(path)) => state.change_game_folder(binding, Some(path)),
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(%error, "could not open game folder picker");
                        state.game_folder.error = Some(i18n(
                            "rune.game-folder.dialog-error",
                            "Не удалось открыть диалог выбора папки. Повторите попытку.",
                        ));
                    }
                }
            },
        );
    }

    fn change_game_folder(&mut self, binding: SectionLease, path: Option<PathBuf>) {
        if self.game_folder.pending || !binding.open || !self.admits_section(binding) {
            return;
        }
        let (Some(config_path), Some(handle)) =
            (self.game_folder.config_path.clone(), self.resource_handle())
        else {
            return;
        };
        self.game_folder.pending = true;
        self.game_folder.error = None;
        if let Err(error) = rune::task::spawn("game-folder-settings", move || {
            let store = ConfigStore::new(config_path);
            let result = match path {
                Some(path) => save_selection(&store, path).map(Some),
                None => reset_selection(&store).map(|()| None).map_err(|error| {
                    tracing::warn!(%error, path = %store.path().display(), "could not reset profile launcher config");
                    i18n("rune.game-folder.reset-error", "Не удалось сбросить папку игры. Проверьте права на запись в профиль.")
                }),
            };
            handle.update_if(move |state, _| {
                let folder = &mut state.game_folder;
                folder.pending = false;
                match result {
                    Ok(manual) => {
                        folder.manual = manual;
                        folder.unreadable = false;
                    }
                    Err(error) => folder.error = Some(error),
                }
                state.mount().settings() == Some(Tab::Section(SettingsArea::Games))
            });
        }) {
            tracing::warn!(%error, "could not queue game folder settings update");
            self.game_folder.pending = false;
            self.game_folder.error = Some(unavailable());
        }
    }
}

pub(super) fn view(s: &State) -> El {
    let folder = &s.game_folder;
    let binding = s.settings_section_read(SECTION, true).binding;
    let enabled = folder.config_path.is_some() && !folder.pending;
    let status = if let Some(path) = &folder.manual {
        path.display().to_string()
    } else if folder.unreadable {
        s.t(i18n(
            "rune.game-folder.read-error",
            "Не удалось прочитать сохранённую папку. Выберите её заново или сбросьте настройку.",
        ))
    } else {
        s.t(i18n("rune.game-folder.auto", "Автоматически"))
    };
    sk::collapsible(
        s,
        SECTION,
        s.t(i18n("rune.game-folder.title", "Папка игры")),
        None,
        '\u{f07b}',
        true,
        col()
            .w_full()
            .gap(8.0)
            .child(sk::hint(status))
            .child(sk::hint(s.t(i18n(
                "rune.game-folder.restart",
                "Изменения вступят в силу после перезапуска Rune. Путь из параметров запуска имеет приоритет.",
            ))))
            .child(
                row()
                    .gap(8.0)
                    .child(
                        sk::button_enabled("game-folder-choose", s.t(choose_label()), None, false, enabled, |v| v)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                if let Some(binding) = binding {
                                    s.choose_game_folder(binding, tx);
                                }
                            }).build(),
                    )
                    .child(
                        sk::button_enabled(
                            "game-folder-reset",
                            s.t(i18n("rune.game-folder.reset", "Сбросить в авто")),
                            None,
                            false,
                            enabled && (folder.manual.is_some() || folder.unreadable),
                            |v| v,
                        )
                        .on_press(move |s: &mut State, _: &mut Tx| {
                            if let Some(binding) = binding {
                                s.change_game_folder(binding, None);
                            }
                        }).build(),
                    ),
            )
            .child(sk::operation_feedback(
                "game-folder-feedback",
                folder.error.clone().map(|error| (s.t(error), DANGER)),
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::options::Options;

    struct Profile(PathBuf);

    impl Profile {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("rune-game-folder-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn options(&self, args: &[&str]) -> Result<Options, Box<dyn std::error::Error>> {
            Options::parse(
                ["--data-dir".to_owned(), self.0.to_str().unwrap().to_owned()]
                    .into_iter()
                    .chain(args.iter().map(|arg| (*arg).to_owned()))
                    .collect(),
            )
        }
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn game_folder_startup_respects_manual_selection_and_cli() {
        let profile = Profile::new();
        let store = profile_store(&profile.0);
        store.save(&LauncherConfig::new("manual")).unwrap();
        let explicit = profile.0.join("override.json");
        ConfigStore::new(&explicit)
            .save(&LauncherConfig::new("explicit"))
            .unwrap();

        for (args, expected) in [
            (vec![], "manual"),
            (vec!["--unity-dir", "cli"], "cli"),
            (
                vec!["--launcher-config", explicit.to_str().unwrap()],
                "explicit",
            ),
        ] {
            let options = profile.options(&args).unwrap();
            assert_eq!(options.launcher.unwrap().install_root, Path::new(expected));
            assert!(!options.auto_detect_game);
        }
        let missing = profile.0.join("missing.json");
        assert!(
            profile
                .options(&["--launcher-config", missing.to_str().unwrap()])
                .is_err()
        );
        assert!(
            profile
                .options(&[
                    "--unity-dir",
                    "cli",
                    "--launcher-config",
                    explicit.to_str().unwrap()
                ])
                .is_err()
        );
    }

    #[test]
    fn game_folder_validates_before_replacing_and_reset_is_idempotent() {
        let profile = Profile::new();
        let store = profile_store(&profile.0);
        let previous = LauncherConfig::new("previous");
        store.save(&previous).unwrap();
        let game = profile.0.join("game");
        std::fs::create_dir(&game).unwrap();
        assert!(save_selection(&store, game.clone()).is_err());
        assert_eq!(load_manual(&store).unwrap(), Some(previous));

        let executable = game.join("NeuroMita.exe");
        std::fs::write(&executable, b"MZ").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        save_selection(&store, game.clone()).unwrap();
        assert_eq!(
            load_manual(&store).unwrap(),
            Some(LauncherConfig::new(game))
        );
        reset_selection(&store).unwrap();
        reset_selection(&store).unwrap();
        assert!(load_manual(&store).unwrap().is_none());

        match std::env::var_os("NEUROMITA_BASE_DIR") {
            None => assert!(profile.options(&[]).unwrap().auto_detect_game),
            Some(base) if base.is_empty() => assert!(profile.options(&[]).is_err()),
            Some(base) => {
                let options = profile.options(&[]).unwrap();
                assert!(!options.auto_detect_game);
                assert_eq!(
                    options.launcher.unwrap().install_root,
                    PathBuf::from(base).join("NeuroMita-Unity")
                );
            }
        }
    }
}

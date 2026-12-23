use super::{game_folder, state::Page};
use crate::desktop_common::launcher_config::load_config;
use neuromita::{
    localization::{FallbackPolicy, LocaleId, Localizer},
    onboarding::StartupState,
    portable::PortableDataRoot,
    settings::{AppSettings, JsonSettingsRepository, SettingsRepository},
};
use std::{error::Error, path::PathBuf};

pub struct Options {
    pub preview: bool,
    pub onboarding: StartupState,
    pub data: Option<PortableDataRoot>,
    pub locale: LocaleId,
    pub catalog: Localizer,
    pub translations_dir: Option<PathBuf>,
    pub translations_error: Option<String>,
    pub initial_page: Page,
    pub launcher: Option<neuromita::launcher::LauncherConfig>,
    #[allow(dead_code)] // Consumed by the separate game auto-detection integration.
    pub auto_detect_game: bool,
    pub model: Option<String>,
    pub rune_args: Vec<String>,
    pub explicit_language: bool,
}

impl Options {
    pub fn parse(arguments: Vec<String>) -> Result<Self, Box<dyn Error>> {
        let mut args = arguments.into_iter();
        let (
            mut preview,
            mut locale,
            mut data,
            mut translations,
            mut unity,
            mut launcher,
            mut model,
        ) = (false, None, None, None, None, None, None);
        let mut initial_page = Page::Home;
        let mut rune_args = Vec::new();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--ui-preview" => preview = true,
                "--sandbox" => initial_page = Page::Sandbox,
                "--language" => {
                    locale = Some(LocaleId::new(
                        &args.next().ok_or("--language requires a locale")?,
                    )?)
                }
                "--data-dir" => {
                    data = Some(PathBuf::from(
                        args.next().ok_or("--data-dir requires a directory")?,
                    ))
                }
                "--translations-dir" => {
                    translations = Some(PathBuf::from(
                        args.next()
                            .ok_or("--translations-dir requires a directory")?,
                    ))
                }
                "--unity-dir" => {
                    unity = Some(PathBuf::from(
                        args.next().ok_or("--unity-dir requires a directory")?,
                    ))
                }
                "--launcher-config" => {
                    launcher = Some(PathBuf::from(
                        args.next().ok_or("--launcher-config requires a path")?,
                    ))
                }
                "--model" => model = Some(args.next().ok_or("--model requires an identifier")?),
                // Rune owns its tooling arguments, but only in the explicitly isolated mode.
                "--snap" | "--tree" | "--script" | "--size" | "--scale" | "--scene" | "--at"
                | "--video" | "--trace" | "--fps" | "--duration" | "--frames" | "--out"
                | "--theme" | "--window-script" => {
                    rune_args.push(arg.clone());
                    rune_args.push(
                        args.next()
                            .ok_or_else(|| format!("{arg} requires a value"))?,
                    );
                }
                "--settle" | "--list-scenes" | "--pointer" | "--native" => rune_args.push(arg),
                _ => return Err(format!("Unknown desktop argument: {arg}").into()),
            }
        }
        if !rune_args.is_empty() && !preview {
            return Err(
                "Rune tooling requires --ui-preview (no profile or workers are touched)".into(),
            );
        }
        let mut catalog = Localizer::bundled(FallbackPolicy::EnglishThenSource)?;
        if let Some(directory) = &translations {
            catalog.reload_directory(directory)?;
        }
        let explicit_language = locale.is_some();
        let (root, launcher, onboarding, auto_detect_game) = if preview {
            (
                None,
                None,
                StartupState {
                    requires_consent: false,
                    requires_guide: false,
                    guide_level: Default::default(),
                    guide_page: 0,
                },
                false,
            )
        } else {
            let root = PortableDataRoot::resolve(data.as_deref())?;
            root.ensure_writable()?;
            let file = root.path().join("settings.json");
            let settings = if file.try_exists()? {
                let settings = JsonSettingsRepository::new(file).load()?.settings;
                locale.get_or_insert_with(|| settings.interface.language.locale());
                settings
            } else {
                AppSettings::initial_profile()
            };
            let (config, auto_detect_game) = if unity.is_some() || launcher.is_some() {
                (load_config(unity.as_deref(), launcher.as_deref())?, false)
            } else if let Some(config) =
                game_folder::load_manual(&game_folder::profile_store(root.path()))?
            {
                (config, false)
            } else {
                (
                    load_config(None, None)?,
                    std::env::var_os("NEUROMITA_BASE_DIR").is_none(),
                )
            };
            (
                Some(root),
                Some(config),
                StartupState::from_settings(&settings),
                auto_detect_game,
            )
        };
        let use_default_translations = translations.is_none() && !preview;
        let mut translations_error = None;
        let translations_dir = match translations {
            Some(directory) => Some(directory),
            None => {
                let directory = root.as_ref().map(|root| root.path().join("translations"));
                if let Some(path) = &directory {
                    translations_error = match path.try_exists() {
                        Ok(true) => catalog
                            .reload_directory(path)
                            .err()
                            .map(|error| error.to_string()),
                        Ok(false) => None,
                        Err(error) => Some(format!("{}: {error}", path.display())),
                    };
                }
                directory
            }
        };
        let mut locale = locale.unwrap_or_else(LocaleId::russian);
        if !catalog.contains_locale(&locale) {
            if use_default_translations && !explicit_language {
                translations_error.get_or_insert_with(|| locale.to_string());
                locale = LocaleId::russian();
            } else {
                return Err(format!("Unknown locale: {locale}").into());
            }
        }
        Ok(Self {
            preview,
            data: root,
            onboarding,
            locale,
            catalog,
            translations_dir,
            translations_error,
            initial_page,
            launcher,
            auto_detect_game,
            model,
            rune_args,
            explicit_language,
        })
    }
}

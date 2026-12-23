use super::{LauncherApi, LauncherConfig};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

// Unity records its own location locally after a successful handshake.
// Neither the TCP peer nor any message supplies a path to the launcher.
pub(super) struct Registrations {
    directory: PathBuf,
    fallback: LauncherConfig,
    stamps: Option<[Option<SystemTime>; 2]>,
}

impl Registrations {
    pub fn local(fallback: LauncherConfig) -> Option<Self> {
        if !cfg!(windows) {
            return None;
        }
        let directory =
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("NeuroMita/Connections");
        Some(Self {
            directory,
            fallback,
            stamps: None,
        })
    }

    pub fn changed(&mut self) -> Option<(LauncherConfig, Option<PathBuf>)> {
        let files = ["player.txt", "editor.txt"].map(|name| self.directory.join(name));
        let stamps = files
            .each_ref()
            .map(|file| file.metadata().ok()?.modified().ok());
        if self.stamps == Some(stamps) {
            return None;
        }
        let player = read_root(&files[0]).and_then(player_config);
        let editor = read_root(&files[1]).filter(|root| {
            root.join("ProjectSettings/ProjectVersion.txt").is_file()
                && root.join("Assets").is_dir()
        });
        self.stamps = Some(stamps);
        let use_editor = player.is_none() || stamps[1] > stamps[0];
        let photos = editor
            .filter(|_| use_editor)
            .or_else(|| player.as_ref().map(|game| game.install_root.clone()));
        Some((player.unwrap_or_else(|| self.fallback.clone()), photos))
    }
}

fn read_root(file: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut path = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(32769)
        .read_to_string(&mut path)
        .ok()?;
    if path.len() > 32768 || path.chars().any(char::is_control) {
        return None;
    }
    let root = PathBuf::from(path);
    if !root.is_absolute() || root.parent().is_none() {
        return None;
    }
    #[cfg(windows)]
    if !matches!(root.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
    {
        return None;
    }
    Some(root)
}

fn player_config(root: PathBuf) -> Option<LauncherConfig> {
    if !root.join("UnityPlayer.dll").is_file() {
        return None;
    }
    super::discovery::KNOWN_EXECUTABLES.iter().find_map(|name| {
        let data = root.join(format!("{}_Data", name.strip_suffix(".exe")?));
        if !data.join("globalgamemanagers").is_file() {
            return None;
        }
        let config = LauncherConfig::new(&root).with_candidate(*name);
        LauncherApi::install(&config).ok()?;
        Some(config)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_only_updates_gallery_and_ignores_invalid_registrations() {
        let directory =
            std::env::temp_dir().join(format!("launcher-test-{}", uuid::Uuid::new_v4()));
        let project = directory.join("project");
        std::fs::create_dir_all(project.join("Assets")).unwrap();
        std::fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        std::fs::write(project.join("ProjectSettings/ProjectVersion.txt"), "test").unwrap();
        std::fs::write(directory.join("editor.txt"), project.to_str().unwrap()).unwrap();
        std::fs::write(directory.join("player.txt"), "../other").unwrap();
        let fallback = LauncherConfig::new(directory.join("default"));
        let mut registrations = Registrations {
            directory: directory.to_owned(),
            fallback: fallback.clone(),
            stamps: None,
        };
        assert_eq!(
            registrations.changed(),
            Some((fallback.clone(), Some(project)))
        );
        assert_eq!(registrations.changed(), None);
        std::fs::remove_file(directory.join("editor.txt")).unwrap();
        assert_eq!(registrations.changed(), Some((fallback, None)));
        std::fs::remove_dir_all(directory).unwrap();
    }
}

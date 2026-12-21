use std::{fs, io, path::Path};

use super::PromptCatalog;
use crate::identity::CharacterId;

include!(concat!(env!("OUT_DIR"), "/bundled-prompts.rs"));

pub(super) fn source(relative: &str) -> Result<std::sync::Arc<str>, super::PromptError> {
    let (_, bytes) = BUNDLED_PROMPTS
        .iter()
        .find(|(path, _)| Path::new(path) == Path::new(relative))
        .ok_or_else(|| super::PromptError::Dsl(format!("missing bundled prompt {relative}")))?;
    let source = std::str::from_utf8(bytes)
        .map_err(|_| super::PromptError::Dsl(format!("invalid bundled prompt {relative}")))?;
    Ok(std::sync::Arc::from(
        source.replace("\r\n", "\n").replace('\r', "\n").trim_end(),
    ))
}

impl PromptCatalog {
    pub fn open_portable(data_directory: &Path) -> io::Result<Self> {
        let root = data_directory.join("Prompts");
        match fs::metadata(&root) {
            Ok(directory) if directory.is_dir() => {
                seed_missing_characters(data_directory, &root)?;
                return Ok(Self {
                    portable: true,
                    ..Self::new(root)
                });
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!("prompt catalog path is not a directory: {}", root.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        install_bundle(
            data_directory,
            &root,
            BUNDLED_PROMPTS
                .iter()
                .map(|(name, bytes)| (Path::new(name), *bytes)),
        )?;
        seed_missing_characters(data_directory, &root)?;
        Ok(Self {
            portable: true,
            ..Self::new(root)
        })
    }
}

fn seed_missing_characters(data_directory: &Path, root: &Path) -> io::Result<()> {
    for character in CharacterId::ALL {
        let destination = root.join(character.as_str());
        match fs::symlink_metadata(&destination) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let bundled = BUNDLED_PROMPTS.iter().filter_map(|(name, bytes)| {
            Path::new(name)
                .strip_prefix(character.as_str())
                .ok()
                .map(|name| (name, *bytes))
        });
        install_bundle(data_directory, &destination, bundled)?;
    }
    Ok(())
}

fn install_bundle<'a>(
    data_directory: &Path,
    destination: &Path,
    files: impl Iterator<Item = (&'a Path, &'a [u8])>,
) -> io::Result<()> {
    let mut files = files.peekable();
    if files.peek().is_none() {
        return Ok(());
    }
    let staging = data_directory.join(format!(".prompts-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&staging)?;
    let result = (|| {
        for (name, bytes) in files {
            let file = staging.join(name);
            fs::create_dir_all(file.parent().expect("bundled prompt has a parent"))?;
            fs::write(file, bytes)?;
        }
        match fs::rename(&staging, destination) {
            Err(_) if destination.is_dir() => Ok(()),
            result => result,
        }
    })();
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_bundle_is_seeded_once_and_preserves_local_edits() {
        let profile =
            std::env::temp_dir().join(format!("neuromita-prompts-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&profile).unwrap();
        let catalog = PromptCatalog::open_portable(&profile).unwrap();
        assert_eq!(catalog.root(), profile.join("Prompts"));
        let relative = Path::new("Cappie/DefaultJson/react_template.txt");
        let reaction = catalog.root().join(relative);
        assert_eq!(
            fs::read(&reaction).unwrap(),
            include_bytes!("../../Prompts/Cappie/DefaultJson/react_template.txt")
        );
        fs::write(&reaction, "local prompt").unwrap();
        let novel_dir = catalog.root().join("TwoD");
        fs::remove_dir_all(&novel_dir).unwrap();
        let reopened = PromptCatalog::open_portable(&profile).unwrap();
        let novel = reopened
            .root()
            .join("TwoD/Default/Structural/novel_commands.txt");
        assert_eq!(
            fs::read(&novel).unwrap(),
            include_bytes!("../../Prompts/TwoD/Default/Structural/novel_commands.txt")
        );
        assert_eq!(reopened.list(CharacterId::TwoD).unwrap().len(), 1);
        fs::write(&novel, "custom novel prompt").unwrap();
        let reopened = PromptCatalog::open_portable(&profile).unwrap();
        assert_eq!(fs::read_to_string(&novel).unwrap(), "custom novel prompt");
        assert_eq!(
            fs::read_to_string(reopened.root().join(relative)).unwrap(),
            "local prompt"
        );
        assert_eq!(fs::read_dir(&profile).unwrap().count(), 1);
        fs::remove_dir_all(profile).unwrap();
    }
}

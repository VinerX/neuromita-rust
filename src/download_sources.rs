use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};

pub const WORKER_REPOSITORY: &str = "Atm4x/Vendor-for-burn";
pub const WORKER_RELEASE_TAG: &str = "native-workers-v1.0.0";
const FILE_NAME: &str = "download-sources.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadChannel {
    #[default]
    Test,
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GithubReleaseSource {
    pub repository: String,
    pub tag: String,
}

impl GithubReleaseSource {
    pub(crate) fn asset_url(&self, name: &str) -> String {
        format!(
            "https://github.com/{}/releases/download/{}/{name}",
            self.repository, self.tag
        )
    }

    fn validate(&self) -> bool {
        valid_repository(&self.repository) && crate::updater::valid_github_segment(&self.tag)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSources {
    pub application_repository: String,
    pub workers: GithubReleaseSource,
    pub voice_sets: GithubReleaseSource,
}

impl Default for ChannelSources {
    fn default() -> Self {
        Self {
            application_repository: crate::version::RELEASE_REPOSITORY.into(),
            workers: GithubReleaseSource {
                repository: WORKER_REPOSITORY.into(),
                tag: WORKER_RELEASE_TAG.into(),
            },
            voice_sets: GithubReleaseSource {
                repository: crate::version::RELEASE_REPOSITORY.into(),
                tag: "voicesets".into(),
            },
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadSources {
    pub active_channel: DownloadChannel,
    pub test: ChannelSources,
    pub release: ChannelSources,
    #[serde(default)]
    default_hashes: BTreeMap<String, String>,
}

impl DownloadSources {
    pub fn active(&self) -> &ChannelSources {
        match self.active_channel {
            DownloadChannel::Test => &self.test,
            DownloadChannel::Release => &self.release,
        }
    }

    pub fn open(root: &Path) -> io::Result<Self> {
        use crate::portable::file_publication;

        let path = root.join(FILE_NAME);
        let error = |message: &dyn std::fmt::Display| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {message}", path.display()),
            )
        };
        let _lock = file_publication::writer_lock(&path)?;
        let original = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(error(&e)),
        };
        let mut sources = match &original {
            Some(bytes) => serde_json::from_slice(bytes).map_err(|e| error(&e))?,
            None => Self::default(),
        };
        let changed = sources.refresh_defaults(&Self::default());
        for (channel, values) in [("test", &sources.test), ("release", &sources.release)] {
            if !valid_repository(&values.application_repository) {
                return Err(error(&format!("invalid {channel}.application_repository")));
            }
            if !values.workers.validate() {
                return Err(error(&format!(
                    "invalid {channel}.workers repository or tag"
                )));
            }
            if !values.voice_sets.validate() {
                return Err(error(&format!(
                    "invalid {channel}.voice_sets repository or tag"
                )));
            }
        }
        if original.is_none() || changed {
            let mut bytes = serde_json::to_vec_pretty(&sources).map_err(|e| error(&e))?;
            bytes.push(b'\n');
            file_publication::atomic_replace(&path, &bytes)?;
        }
        Ok(sources)
    }

    fn refresh_defaults(&mut self, defaults: &Self) -> bool {
        let mut changed = update(
            &mut self.default_hashes,
            "active_channel",
            &mut self.active_channel,
            &defaults.active_channel,
        );
        for (channel, current, default) in [
            ("test", &mut self.test, &defaults.test),
            ("release", &mut self.release, &defaults.release),
        ] {
            for (field, current, default) in [
                (
                    "application_repository",
                    &mut current.application_repository,
                    &default.application_repository,
                ),
                (
                    "workers.repository",
                    &mut current.workers.repository,
                    &default.workers.repository,
                ),
                (
                    "workers.tag",
                    &mut current.workers.tag,
                    &default.workers.tag,
                ),
                (
                    "voice_sets.repository",
                    &mut current.voice_sets.repository,
                    &default.voice_sets.repository,
                ),
                (
                    "voice_sets.tag",
                    &mut current.voice_sets.tag,
                    &default.voice_sets.tag,
                ),
            ] {
                changed |= update(
                    &mut self.default_hashes,
                    &format!("{channel}.{field}"),
                    current,
                    default,
                );
            }
        }
        changed
    }
}

fn valid_repository(value: &str) -> bool {
    value.split_once('/').is_some_and(|(owner, repo)| {
        crate::updater::valid_github_segment(owner) && crate::updater::valid_github_segment(repo)
    })
}

fn update<T: Serialize + Clone>(
    hashes: &mut BTreeMap<String, String>,
    field: &str,
    current: &mut T,
    default: &T,
) -> bool {
    let hash = |value: &T| {
        let bytes = serde_json::to_vec(value).expect("download source fields are strings");
        ring::digest::digest(&ring::digest::SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let next = hash(default);
    if let Some(previous) = hashes.get(field) {
        if *previous == next {
            return false;
        }
        if *previous == hash(current) {
            *current = default.clone();
        }
    }
    hashes.insert(field.into(), next);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_updates_preserve_edited_fields_in_each_channel() {
        let mut sources = DownloadSources::default();
        let mut defaults = DownloadSources::default();
        sources.refresh_defaults(&defaults);
        assert_eq!(sources.active_channel, DownloadChannel::Test);
        sources.active_channel = DownloadChannel::Release;
        sources.test.workers.repository = "user/workers".into();
        sources.release.voice_sets.tag = "user-voices".into();
        defaults.test.workers.tag = "workers-test".into();
        defaults.test.workers.repository = "new/test-workers".into();
        defaults.release.workers.tag = "workers-release".into();
        defaults.release.voice_sets.tag = "new-voices".into();
        defaults.release.voice_sets.repository = "new/voices".into();

        assert!(sources.refresh_defaults(&defaults));
        assert_eq!(sources.test.workers.repository, "user/workers");
        assert_eq!(sources.test.workers.tag, "workers-test");
        assert_eq!(sources.active().workers.tag, "workers-release");
        assert_eq!(sources.active().voice_sets.tag, "user-voices");
        assert_eq!(sources.active().voice_sets.repository, "new/voices");
        assert!(!sources.refresh_defaults(&defaults));
        assert_eq!(
            sources
                .active()
                .voice_sets
                .asset_url("voice-set-index.json"),
            "https://github.com/new/voices/releases/download/user-voices/voice-set-index.json",
        );
    }

    #[test]
    fn file_is_seeded_once_and_invalid_edits_are_preserved() {
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&directory).unwrap();
        let path = directory.join(FILE_NAME);
        let mut sources = DownloadSources::open(&directory).unwrap();
        assert_eq!(sources, DownloadSources::open(&directory).unwrap());
        sources.test.voice_sets.repository = "not/a/repository".into();
        let invalid = serde_json::to_vec(&sources).unwrap();
        fs::write(&path, &invalid).unwrap();
        assert!(DownloadSources::open(&directory).is_err());
        assert_eq!(fs::read(path).unwrap(), invalid);
        fs::remove_dir_all(directory).unwrap();
    }
}

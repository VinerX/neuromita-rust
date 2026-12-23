//! Portable data-only archives: exact manifest bytes followed by digest-named regular files.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    native_https::{
        DownloadStage, NativeHttpsError, NativeTransferPhase, NativeTransferProgress,
        ensure_not_cancelled,
    },
    native_package_install::{ManagedLock, NativePackageInstallResult, sync_dir},
    native_registry::{NativeFileRef, check_path, verify_file},
    voice_set::{
        AudioReference, AudioReferenceDraft, CharacterVoiceResources, MAX_REFERENCE,
        MAX_TRANSCRIPT, MAX_VOICE_WEIGHT, RvcVoice, VoiceSet, VoiceSetDraft, VoiceSetManifest,
        VoiceSetReference, bounded_read, digest,
    },
    voice_set_distribution::{check_existing_ancestors, publish_verified, validate_resource},
};

const MAX_MANIFEST: u64 = 256 * 1024;
const MAX_ARCHIVE: u64 = 64 * 1024 * 1024 * 1024;
type Result<T> = std::result::Result<T, NativeHttpsError>;

struct Manifest {
    bytes: Vec<u8>,
    identity: VoiceSetReference,
    files: BTreeMap<String, NativeFileRef>,
}

impl Manifest {
    fn parse(bytes: Vec<u8>) -> Result<Self> {
        let manifest: VoiceSetManifest = serde_json::from_slice(&bytes)?;
        manifest
            .validate()
            .map_err(|_| NativeHttpsError::Invalid("invalid VoiceSet manifest"))?;
        let identity = VoiceSetReference {
            id: manifest.id.clone(),
            revision: digest(&bytes),
        };
        let files = manifest.files();
        let mut sizes = BTreeMap::new();
        for file in files.values() {
            if sizes
                .insert(&file.sha256, file.size_bytes)
                .is_some_and(|old| old != file.size_bytes)
            {
                return Err(NativeHttpsError::Invalid("conflicting asset lengths"));
            }
        }
        Ok(Self {
            bytes,
            identity,
            files,
        })
    }

    fn read_entry<R: Read>(entry: &mut tar::Entry<'_, R>) -> Result<Self> {
        if !entry.header().entry_type().is_file()
            || entry.path_bytes().as_ref() != b"manifest.json"
            || !(1..=MAX_MANIFEST).contains(&entry.size())
        {
            return Err(NativeHttpsError::Invalid(
                "archive must start with bounded manifest.json",
            ));
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        if bytes.len() as u64 != entry.size() {
            return Err(NativeHttpsError::Integrity);
        }
        Self::parse(bytes)
    }

    fn directory(&self, root: &Path) -> PathBuf {
        root.join(&self.identity.id).join(&self.identity.revision)
    }
}

fn source(path: &Path) -> Result<File> {
    check_path(path, false)?;
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_ARCHIVE {
        return Err(NativeHttpsError::TooLarge);
    }
    Ok(file)
}

pub(super) fn inspect(path: &Path) -> Result<VoiceSetReference> {
    let mut archive = tar::Archive::new(source(path)?);
    let mut entries = archive.entries()?.raw(true);
    let mut first = entries
        .next()
        .ok_or(NativeHttpsError::Invalid("empty archive"))??;
    Ok(Manifest::read_entry(&mut first)?.identity)
}

fn copy_exact(
    mut source: impl Read,
    mut output: impl Write,
    size: u64,
    cancel: &CancellationToken,
) -> Result<String> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut left = size;
    let mut buffer = [0u8; 64 * 1024];
    while left > 0 {
        ensure_not_cancelled(cancel)?;
        let count = left.min(buffer.len() as u64) as usize;
        source.read_exact(&mut buffer[..count])?;
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
        left -= count as u64;
    }
    if source.read(&mut buffer[..1])? != 0 {
        return Err(NativeHttpsError::Integrity);
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn existing(directory: &Path, file: &NativeFileRef) -> Result<bool> {
    let path = directory.join(&file.path);
    check_existing_ancestors(path.parent().expect("file parent"))?;
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            verify_file(directory, file)?;
            validate_resource(&path)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn import(
    root: &Path,
    path: &Path,
    expected: &VoiceSetReference,
    cancel: &CancellationToken,
    progress: &mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<NativePackageInstallResult> {
    let _lock = ManagedLock::acquire(root)
        .map_err(|_| NativeHttpsError::Invalid("VoiceSet storage busy"))?;
    let mut archive = tar::Archive::new(source(path)?);
    let mut entries = archive.entries()?.raw(true);
    let mut first = entries
        .next()
        .ok_or(NativeHttpsError::Invalid("empty archive"))??;
    let manifest = Manifest::read_entry(&mut first)?;
    if &manifest.identity != expected {
        return Err(NativeHttpsError::Invalid(
            "archive changed after inspection",
        ));
    }
    let mut end = first.raw_file_position() + first.size().div_ceil(512) * 512;
    drop(first);
    let directory = manifest.directory(root);
    check_existing_ancestors(&directory)?;
    if directory.try_exists()? {
        VoiceSet::open_manifest(root, expected)
            .map_err(|_| NativeHttpsError::Invalid("installed manifest changed"))?;
    }
    let stage = DownloadStage::new(root, &expected.id)?;
    let mut by_digest: BTreeMap<&str, Vec<&NativeFileRef>> = BTreeMap::new();
    for file in manifest.files.values() {
        by_digest.entry(&file.sha256).or_default().push(file);
    }
    let mut seen = BTreeSet::new();
    let mut transferred = 0;
    for entry in entries {
        ensure_not_cancelled(cancel)?;
        let mut entry = entry?;
        let name = entry.path_bytes().into_owned();
        let hash = std::str::from_utf8(&name)
            .ok()
            .and_then(|s| s.strip_prefix("assets/"))
            .ok_or(NativeHttpsError::Invalid("unexpected archive entry"))?;
        let files = by_digest
            .get(hash)
            .ok_or(NativeHttpsError::Invalid("undeclared asset"))?;
        if !entry.header().entry_type().is_file()
            || !seen.insert(hash.to_owned())
            || entry.size() != files[0].size_bytes
            || entry.raw_header_position() != end
        {
            return Err(NativeHttpsError::Invalid(
                "nonregular, duplicate or invalid archive asset",
            ));
        }
        end = entry.raw_file_position() + entry.size().div_ceil(512) * 512;
        let payload = stage.runtime.join(hash);
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&payload)?;
        if copy_exact(&mut entry, &mut out, files[0].size_bytes, cancel)? != hash {
            return Err(NativeHttpsError::Integrity);
        }
        out.sync_all()?;
        drop(out);
        for file in files {
            let target = stage.package.join(&file.path);
            fs::create_dir_all(target.parent().expect("resource parent"))?;
            fs::hard_link(&payload, &target)?;
            verify_file(&stage.package, file)?;
            validate_resource(&target)?;
        }
        transferred += files[0].size_bytes;
        let _ = progress.send(NativeTransferProgress {
            phase: NativeTransferPhase::Downloading,
            transferred_bytes: transferred,
            planned_bytes: None,
        });
    }
    let mut raw = archive.into_inner();
    let tail = raw
        .metadata()?
        .len()
        .checked_sub(end)
        .ok_or(NativeHttpsError::Integrity)?;
    if !(1024..=64 * 1024).contains(&tail) || tail % 512 != 0 {
        return Err(NativeHttpsError::Invalid("invalid archive terminator"));
    }
    raw.seek(SeekFrom::Start(end))?;
    let mut trailing = vec![0; tail as usize];
    raw.read_exact(&mut trailing)?;
    if trailing.iter().any(|b| *b != 0) || seen.is_empty() {
        return Err(NativeHttpsError::Invalid("empty or trailing archive data"));
    }
    if seen.len() != by_digest.len() {
        return Err(NativeHttpsError::Invalid("incomplete VoiceSet archive"));
    }
    ensure_not_cancelled(cancel)?;
    let _ = progress.send(NativeTransferProgress {
        phase: NativeTransferPhase::Publishing,
        transferred_bytes: transferred,
        planned_bytes: Some(transferred),
    });
    publish_verified(root, expected, &manifest.bytes, &stage)
}

fn append(
    builder: &mut tar::Builder<File>,
    name: &str,
    size: u64,
    reader: impl Read,
) -> Result<()> {
    let mut header = tar::Header::new_ustar();
    header.set_path(name)?;
    header.set_size(size);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    builder.append(&header, reader)?;
    Ok(())
}

fn output_stage(destination: &Path) -> Result<DownloadStage> {
    let parent = destination
        .parent()
        .ok_or(NativeHttpsError::Invalid("invalid output path"))?;
    check_path(parent, true)?;
    if destination.extension().and_then(|ext| ext.to_str()) != Some("tar") {
        return Err(NativeHttpsError::Invalid(
            "VoiceSet output requires a .tar destination",
        ));
    }
    match fs::symlink_metadata(destination) {
        Ok(_) => return Err(NativeHttpsError::Invalid("output already exists")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    DownloadStage::new(parent, "voice-export")
}

struct CheckedInput<'a> {
    input: File,
    left: u64,
    hash: ring::digest::Context,
    stop: &'a CancellationToken,
}
impl Read for CheckedInput<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.is_cancelled() {
            return Err(io::Error::other("VoiceSet operation cancelled"));
        }
        let limit = self.left.min(buffer.len() as u64) as usize;
        let count = self.input.read(&mut buffer[..limit])?;
        if count == 0 && limit > 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        self.left -= count as u64;
        self.hash.update(&buffer[..count]);
        Ok(count)
    }
}

fn write_archive(
    stage: &DownloadStage,
    manifest: &Manifest,
    directory: &Path,
    destination: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let temporary = stage.root.join("archive.tar");
    let mut builder = tar::Builder::new(File::create(&temporary)?);
    append(
        &mut builder,
        "manifest.json",
        manifest.bytes.len() as u64,
        &manifest.bytes[..],
    )?;
    let mut seen = BTreeSet::new();
    for file in manifest.files.values() {
        ensure_not_cancelled(cancel)?;
        if !existing(directory, file)? {
            return Err(NativeHttpsError::Invalid(
                "incomplete VoiceSet cannot be exported",
            ));
        }
        if seen.insert(&file.sha256) {
            let mut input = CheckedInput {
                input: File::open(directory.join(&file.path))?,
                left: file.size_bytes,
                hash: ring::digest::Context::new(&ring::digest::SHA256),
                stop: cancel,
            };
            append(
                &mut builder,
                &format!("assets/{}", file.sha256),
                file.size_bytes,
                &mut input,
            )?;
            if input.left != 0
                || input.input.read(&mut [0])? != 0
                || input.hash.finish().as_ref()
                    != super::native_registry::parse_sha256(&file.sha256)?
            {
                return Err(NativeHttpsError::Integrity);
            }
        }
    }
    if seen.is_empty() {
        return Err(NativeHttpsError::Invalid("no installed assets to export"));
    }
    let output = builder.into_inner()?;
    if output.metadata()?.len() > MAX_ARCHIVE {
        return Err(NativeHttpsError::TooLarge);
    }
    output.sync_all()?;
    drop(output);
    ensure_not_cancelled(cancel)?;
    fs::hard_link(&temporary, destination)?;
    sync_dir(destination.parent().expect("output parent"))?;
    Ok(())
}

pub(super) fn export(
    root: &Path,
    identity: &VoiceSetReference,
    destination: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let _lock = ManagedLock::acquire(root)
        .map_err(|_| NativeHttpsError::Invalid("VoiceSet storage busy"))?;
    VoiceSet::open(root, identity)
        .map_err(|_| NativeHttpsError::Invalid("invalid installed VoiceSet"))?;
    let directory = root.join(&identity.id).join(&identity.revision);
    let bytes = bounded_read(&directory.join("manifest.json"), MAX_MANIFEST)
        .map_err(|_| NativeHttpsError::Invalid("invalid installed manifest"))?;
    if digest(&bytes) != identity.revision {
        return Err(NativeHttpsError::Integrity);
    }
    let manifest = Manifest::parse(bytes)?;
    let stage = output_stage(destination)?;
    write_archive(&stage, &manifest, &directory, destination, cancel)
}

fn stage_asset(
    directory: &Path,
    path: String,
    source: &Path,
    max: u64,
    stop: &CancellationToken,
) -> Result<NativeFileRef> {
    check_path(source, false)?;
    if source.extension() != Path::new(&path).extension() {
        return Err(NativeHttpsError::Invalid("wrong source resource extension"));
    }
    let input = File::open(source)?;
    let size_bytes = input.metadata()?.len();
    if !(1..=max).contains(&size_bytes) {
        return Err(NativeHttpsError::TooLarge);
    }
    let target = directory.join(&path);
    fs::create_dir_all(target.parent().expect("resource parent"))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)?;
    let sha256 = copy_exact(input, &mut output, size_bytes, stop)?;
    output.sync_all()?;
    drop(output);
    validate_resource(&target)?;
    Ok(NativeFileRef {
        path,
        size_bytes,
        sha256,
    })
}

struct DraftStage<'a> {
    directory: &'a Path,
    stop: &'a CancellationToken,
    assets: BTreeSet<PathBuf>,
    expected: Option<&'a crate::ai_runtime::legacy_models::LegacyModelsPlan>,
    progress: Option<&'a mpsc::UnboundedSender<NativeTransferProgress>>,
    transferred: u64,
}

impl DraftStage<'_> {
    fn asset(&mut self, path: String, source: &Path, max: u64) -> Result<NativeFileRef> {
        let file = stage_asset(self.directory, path, source, max, self.stop)?;
        if let Some(expected) = self.expected {
            let prior = expected
                .files
                .get(source)
                .ok_or(NativeHttpsError::Integrity)?;
            if file.size_bytes != prior.size_bytes || file.sha256 != prior.sha256 {
                return Err(NativeHttpsError::Integrity);
            }
        }
        self.transferred += file.size_bytes;
        self.assets.insert(source.to_owned());
        if let Some(progress) = self.progress {
            let _ = progress.send(NativeTransferProgress {
                phase: NativeTransferPhase::Downloading,
                transferred_bytes: self.transferred,
                planned_bytes: self.expected.map(|plan| plan.total_bytes),
            });
        }
        Ok(file)
    }

    fn reference(
        &mut self,
        prefix: &str,
        reference: AudioReferenceDraft,
    ) -> Result<AudioReference> {
        Ok(AudioReference {
            audio: self.asset(format!("{prefix}.wav"), &reference.audio, MAX_REFERENCE)?,
            transcript: self.asset(
                format!("{prefix}.txt"),
                &reference.transcript,
                MAX_TRANSCRIPT,
            )?,
        })
    }

    fn manifest(&mut self, draft: VoiceSetDraft) -> Result<Manifest> {
        let mut manifest = VoiceSetManifest {
            schema_version: 1,
            id: draft.id,
            version: draft.version,
            name: draft.name,
            locale: draft.locale,
            authors: draft.authors,
            license: draft.license,
            characters: draft
                .characters
                .iter()
                .map(|entry| CharacterVoiceResources {
                    character: entry.character,
                    short_reference: None,
                    long_reference: None,
                    rvc_v2: None,
                })
                .collect(),
        };
        manifest
            .validate()
            .map_err(|_| NativeHttpsError::Invalid("invalid VoiceSet draft metadata"))?;
        for (entry, resources) in draft.characters.into_iter().zip(&mut manifest.characters) {
            let prefix = format!("characters/{}", entry.character.as_str());
            resources.short_reference = entry
                .short_reference
                .map(|r| self.reference(&format!("{prefix}/short"), r))
                .transpose()?;
            resources.long_reference = entry
                .long_reference
                .map(|r| self.reference(&format!("{prefix}/long"), r))
                .transpose()?;
            if let Some(voice) = entry.rvc_v2 {
                resources.rvc_v2 = Some(RvcVoice {
                    checkpoint: self.asset(
                        format!("{prefix}/voice.pth"),
                        &voice.checkpoint,
                        MAX_VOICE_WEIGHT,
                    )?,
                    index: voice
                        .index
                        .map(|source| {
                            self.asset(format!("{prefix}/voice.index"), &source, MAX_VOICE_WEIGHT)
                        })
                        .transpose()?,
                });
            }
        }
        if self.assets.is_empty()
            || self.expected.is_some_and(|plan| {
                plan.files.len() != self.assets.len() || plan.total_bytes != self.transferred
            })
        {
            return Err(NativeHttpsError::Invalid(
                "No complete draft resources or migration plan changed",
            ));
        }
        Manifest::parse(serde_json::to_vec(&manifest)?)
    }
}

/// A draft is an explicit character-to-source mapping. Creation and editing both produce
/// a new portable revision and leave existing installed data untouched.
pub(super) fn create(
    draft: VoiceSetDraft,
    destination: &Path,
    stop: &CancellationToken,
) -> Result<VoiceSetReference> {
    let stage = output_stage(destination)?;
    let manifest = DraftStage {
        directory: &stage.package,
        stop,
        assets: BTreeSet::new(),
        expected: None,
        progress: None,
        transferred: 0,
    }
    .manifest(draft)?;
    write_archive(&stage, &manifest, &stage.package, destination, stop)?;
    Ok(manifest.identity)
}

/// Publish confirmed migration data directly, using the same staging and storage
/// admission as archive import, without writing a temporary portable archive.
pub(super) fn publish_migration(
    root: &Path,
    plan: crate::ai_runtime::legacy_models::LegacyModelsPlan,
    stop: &CancellationToken,
    progress: &mpsc::UnboundedSender<NativeTransferProgress>,
) -> Result<NativePackageInstallResult> {
    let _lock = ManagedLock::acquire(root)
        .map_err(|_| NativeHttpsError::Invalid("VoiceSet storage busy"))?;
    ensure_not_cancelled(stop)?;
    // Use a fixed safe staging component; the draft validates its own ID before publication.
    let stage = DownloadStage::new(root, "legacy-models")?;
    let manifest = DraftStage {
        directory: &stage.package,
        stop,
        assets: BTreeSet::new(),
        expected: Some(&plan),
        progress: Some(progress),
        transferred: 0,
    }
    .manifest(plan.draft.clone())?;
    let directory = manifest.directory(root);
    check_existing_ancestors(&directory)?;
    if directory.try_exists()? {
        VoiceSet::open_manifest(root, &manifest.identity)
            .map_err(|_| NativeHttpsError::Invalid("installed manifest changed"))?;
    }
    ensure_not_cancelled(stop)?;
    let _ = progress.send(NativeTransferProgress {
        phase: NativeTransferPhase::Publishing,
        transferred_bytes: plan.total_bytes,
        planned_bytes: Some(plan.total_bytes),
    });
    publish_verified(root, &manifest.identity, &manifest.bytes, &stage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ai_runtime::voice_set::{AudioReference, CharacterVoiceResources, ReferenceKind, RvcVoice},
        character::CharacterId,
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("voice-archive-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
        fn manifest(&self) -> (VoiceSetManifest, Vec<u8>) {
            let mut wav = vec![0; 44];
            wav[..4].copy_from_slice(b"RIFF");
            wav[8..12].copy_from_slice(b"WAVE");
            let m = VoiceSetManifest {
                schema_version: 1,
                id: "community-ru".into(),
                name: "Community".into(),
                version: "1".into(),
                locale: "ru".into(),
                authors: vec!["Test".into()],
                license: "fixture".into(),
                characters: vec![CharacterVoiceResources {
                    character: CharacterId::Crazy,
                    short_reference: Some(AudioReference {
                        audio: file("crazy/audio.wav", &wav),
                        transcript: file("crazy/audio.txt", b"hello"),
                    }),
                    long_reference: None,
                    rvc_v2: Some(RvcVoice {
                        checkpoint: file("crazy/voice.pth", b"fixture checkpoint"),
                        index: None,
                    }),
                }],
            };
            (m, wav)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn file(path: &str, bytes: &[u8]) -> NativeFileRef {
        NativeFileRef {
            path: path.into(),
            size_bytes: bytes.len() as u64,
            sha256: digest(bytes),
        }
    }
    fn archive(
        path: &Path,
        manifest: &VoiceSetManifest,
        assets: &[(&str, &[u8])],
    ) -> VoiceSetReference {
        let bytes = serde_json::to_vec(manifest).unwrap();
        let mut writer = tar::Builder::new(File::create(path).unwrap());
        append(&mut writer, "manifest.json", bytes.len() as u64, &bytes[..]).unwrap();
        for (name, data) in assets {
            append(&mut writer, name, data.len() as u64, *data).unwrap();
        }
        writer.finish().unwrap();
        VoiceSetReference {
            id: manifest.id.clone(),
            revision: digest(&bytes),
        }
    }
    fn load(
        root: &Path,
        path: &Path,
        expected: &VoiceSetReference,
    ) -> Result<NativePackageInstallResult> {
        import(
            root,
            path,
            expected,
            &CancellationToken::new(),
            &mpsc::unbounded_channel().0,
        )
    }

    #[test]
    fn legacy_models_publish_all_representations_and_reuse_revision() {
        use crate::ai_runtime::legacy_models::{LegacyModelsMigration, LegacyModelsRequest};
        let fixture = Fixture::new();
        let source = fixture.0.join("Models");
        let root = fixture.0.join("VoiceSets");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&root).unwrap();
        fs::write(source.join("GhostMita.pth"), b"legacy checkpoint").unwrap();
        let (_, wav) = fixture.manifest();
        fs::create_dir(source.join("CrazyMita_Cuts")).unwrap();
        for stem in ["CrazyMita", "CrazyMita_Cuts/CrazyMita_default"] {
            fs::write(source.join(format!("{stem}.wav")), &wav).unwrap();
            fs::write(source.join(format!("{stem}.txt")), "hello").unwrap();
        }
        fs::write(source.join("CrazyMita.pth"), b"crazy checkpoint").unwrap();
        fs::write(source.join("CrazyMita.index"), b"crazy index").unwrap();
        let request = LegacyModelsRequest {
            source: source.clone(),
            id: "legacy-ru".into(),
            name: "Legacy".into(),
            version: "1".into(),
            locale: "ru".into(),
            authors: vec!["Test".into()],
            license: "local".into(),
        };
        let stop = CancellationToken::new();
        let plan = LegacyModelsMigration::scan(request, &stop).unwrap();
        assert_eq!(
            (
                plan.short_reference_count,
                plan.long_reference_count,
                plan.rvc_voice_count
            ),
            (1, 1, 3)
        );
        let (progress, _receiver) = mpsc::unbounded_channel();
        let result = publish_migration(&root, plan.clone(), &stop, &progress).unwrap();
        let revision: String = result
            .manifest_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let directory = root.join("legacy-ru").join(revision);
        let manifest: VoiceSetManifest =
            serde_json::from_slice(&fs::read(directory.join("manifest.json")).unwrap()).unwrap();
        let paths: Vec<_> = manifest
            .characters
            .iter()
            .filter(|entry| matches!(entry.character, CharacterId::Ghost | CharacterId::Creepy))
            .map(|entry| &entry.rvc_v2.as_ref().unwrap().checkpoint.path)
            .collect();
        assert_eq!(paths.len(), 2);
        assert_ne!(paths[0], paths[1]);
        for path in paths {
            assert_eq!(
                fs::read(directory.join(path)).unwrap(),
                b"legacy checkpoint"
            );
        }
        let crazy = manifest
            .characters
            .iter()
            .find(|entry| entry.character == CharacterId::Crazy)
            .unwrap();
        assert!(
            crazy.short_reference.is_some()
                && crazy.long_reference.is_some()
                && crazy.rvc_v2.as_ref().unwrap().index.is_some()
        );
        for resource in manifest.files().values() {
            verify_file(&directory, resource).unwrap();
        }
        assert!(source.join("CrazyMita.wav").is_file());
        assert!(
            publish_migration(&root, plan.clone(), &stop, &progress)
                .unwrap()
                .reused_package
        );
        fs::write(source.join("GhostMita.pth"), b"changed").unwrap();
        assert!(publish_migration(&root, plan, &stop, &progress).is_err());
    }

    #[test]
    fn authoring_hashes_explicit_character_resources_and_keeps_paths_private() {
        use crate::ai_runtime::voice_set::CharacterVoiceDraft;
        let fixture = Fixture::new();
        let (_, wav) = fixture.manifest();
        let audio = fixture.0.join("voice.wav");
        let text = fixture.0.join("voice.txt");
        fs::write(&audio, &wav).unwrap();
        fs::write(&text, "hello").unwrap();
        let draft = VoiceSetDraft {
            id: "custom".into(),
            version: "1".into(),
            name: "Custom".into(),
            locale: "ru".into(),
            authors: vec!["Test".into()],
            license: "fixture".into(),
            characters: [CharacterId::Crazy, CharacterId::Kind]
                .into_iter()
                .map(|character| CharacterVoiceDraft {
                    character,
                    short_reference: Some(AudioReferenceDraft {
                        audio: audio.clone(),
                        transcript: text.clone(),
                    }),
                    long_reference: None,
                    rvc_v2: None,
                })
                .collect(),
        };
        let path = fixture.0.join("created.tar");
        let identity = create(draft.clone(), &path, &CancellationToken::new()).unwrap();
        let mut archive = tar::Archive::new(File::open(&path).unwrap());
        let mut entries = archive.entries().unwrap().raw(true);
        let mut first = entries.next().unwrap().unwrap();
        let mut bytes = Vec::new();
        first.read_to_end(&mut bytes).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(fixture.0.to_str().unwrap()));
        drop(first);
        assert_eq!(entries.count(), 2);
        let root = fixture.0.join("installed");
        fs::create_dir(&root).unwrap();
        load(&root, &path, &identity).unwrap();
        let set = VoiceSet::open(&root, &identity).unwrap();
        for character in [CharacterId::Crazy, CharacterId::Kind] {
            assert_eq!(
                set.reference(character, ReferenceKind::Short)
                    .unwrap()
                    .transcript,
                "hello"
            );
        }
        fs::write(&text, "new text").unwrap();
        let revised = fixture.0.join("revised.tar");
        let mut updated = draft;
        updated.version = "2".into();
        let revision = create(updated, &revised, &CancellationToken::new()).unwrap();
        assert_ne!(revision, identity);
        load(&root, &revised, &revision).unwrap();
        assert_eq!(
            VoiceSet::open(&root, &identity)
                .unwrap()
                .reference(CharacterId::Crazy, ReferenceKind::Short)
                .unwrap()
                .transcript,
            "hello"
        );
        assert_eq!(
            VoiceSet::open(&root, &revision)
                .unwrap()
                .reference(CharacterId::Crazy, ReferenceKind::Short)
                .unwrap()
                .transcript,
            "new text"
        );
    }

    #[test]
    fn partial_archive_is_rejected_and_complete_revision_roundtrips() {
        let fixture = Fixture::new();
        let root = fixture.0.join("installed");
        let other = fixture.0.join("other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other).unwrap();
        let (manifest, wav) = fixture.manifest();
        let character = &manifest.characters[0];
        let a = format!(
            "assets/{}",
            character.short_reference.as_ref().unwrap().audio.sha256
        );
        let t = format!(
            "assets/{}",
            character
                .short_reference
                .as_ref()
                .unwrap()
                .transcript
                .sha256
        );
        let r = format!(
            "assets/{}",
            character.rvc_v2.as_ref().unwrap().checkpoint.sha256
        );
        let partial = fixture.0.join("partial.tar");
        let identity = archive(&partial, &manifest, &[(&a, &wav), (&t, b"hello")]);
        assert!(load(&root, &partial, &identity).is_err());
        assert!(!root.join(&identity.id).join(&identity.revision).exists());
        let full = fixture.0.join("full.tar");
        assert_eq!(
            archive(
                &full,
                &manifest,
                &[(&a, &wav), (&t, b"hello"), (&r, b"fixture checkpoint")]
            ),
            identity
        );
        assert!(!load(&root, &full, &identity).unwrap().reused_package);
        assert!(load(&root, &full, &identity).unwrap().reused_package);
        let exported = fixture.0.join("export.tar");
        export(&root, &identity, &exported, &CancellationToken::new()).unwrap();
        load(&other, &exported, &identity).unwrap();
        let set = VoiceSet::open(&other, &identity).unwrap();
        set.rvc_voice(CharacterId::Crazy).unwrap().verify().unwrap();
        assert_eq!(
            set.reference(CharacterId::Crazy, ReferenceKind::Short)
                .unwrap()
                .transcript,
            "hello"
        );
    }

    #[test]
    fn invalid_duplicate_or_trailing_payload_never_publishes_manifest() {
        let fixture = Fixture::new();
        let (manifest, wav) = fixture.manifest();
        let root = fixture.0.join("installed");
        fs::create_dir(&root).unwrap();
        let path = fixture.0.join("bad.tar");
        let a = format!("assets/{}", digest(&wav));
        let identity = archive(&path, &manifest, &[(&a, &wav), (&a, &wav)]);
        assert!(load(&root, &path, &identity).is_err());
        archive(&path, &manifest, &[(&a, &vec![0; wav.len()])]);
        assert!(load(&root, &path, &identity).is_err());
        archive(
            &path,
            &manifest,
            &[(&a, &wav), ("plugin.exe", b"not a resource")],
        );
        assert!(load(&root, &path, &identity).is_err());
        archive(&path, &manifest, &[(&a, &wav)]);
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"trailing")
            .unwrap();
        assert!(load(&root, &path, &identity).is_err());
        assert!(!root.join(&identity.id).join(&identity.revision).exists());
    }

    #[test]
    fn cancelled_import_and_changed_manifest_do_not_publish() {
        let fixture = Fixture::new();
        let (mut manifest, wav) = fixture.manifest();
        let root = fixture.0.join("installed");
        fs::create_dir(&root).unwrap();
        let path = fixture.0.join("voice.tar");
        let a = format!("assets/{}", digest(&wav));
        let identity = archive(&path, &manifest, &[(&a, &wav)]);
        let stop = CancellationToken::new();
        stop.cancel();
        assert!(import(&root, &path, &identity, &stop, &mpsc::unbounded_channel().0).is_err());
        manifest.version = "2".into();
        archive(&path, &manifest, &[(&a, &wav)]);
        assert!(load(&root, &path, &identity).is_err());
        assert!(!root.join(&identity.id).exists());
    }
}

//! Offline compatibility check for one exported Python SessionArchive.
//! No application profile or live destination is opened.
use neuromita::{
    character::CharacterId,
    timeline::{
        domain::TimelineStore,
        storage::{
            assets::DESKTOP_ASSET_LIMIT,
            python_archive::{InspectedPythonArchive, MAX_ARCHIVE_BYTES, inspect_python_archive},
        },
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, error::Error, fs, io::Read, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Bindings = BTreeMap<String, CharacterId>;
const USAGE: &str = "check_python_history ARCHIVE.json [--verify-sqlite] [SOURCE=Character ...]";

fn options(args: impl Iterator<Item = String>) -> Result<(Bindings, bool)> {
    let mut bindings = Bindings::new();
    let mut verify = false;
    for arg in args {
        if arg == "--verify-sqlite" && !verify {
            verify = true;
            continue;
        }
        let (source, target) = arg.rsplit_once('=').ok_or(USAGE)?;
        let character = CharacterId::parse(target).ok_or("Unknown target character")?;
        if source.is_empty() || bindings.insert(source.to_owned(), character).is_some() {
            return Err("Missing or repeated source character".into());
        }
    }
    Ok((bindings, verify))
}

fn read_archive(path: &Path) -> Result<InspectedPythonArchive> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_ARCHIVE_BYTES as u64 {
        return Err("Expected a regular Python archive within the input size limit".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_ARCHIVE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(inspect_python_archive(&bytes)?)
}

fn check(source: &InspectedPythonArchive, observers: &Bindings, verify: bool) -> Result<Value> {
    let plan = source.bind_memory(&TimelineStore::new(), observers)?;
    let mut total = 0;
    for size in source.asset_sizes() {
        if size > DESKTOP_ASSET_LIMIT {
            return Err("Attachment exceeds the desktop timeline limit".into());
        }
        total += size;
    }
    let receipts = plan.prepare_canonical()?.receipt_count();
    if verify {
        verify_sqlite(source, observers)?;
    }
    Ok(json!({
        "branches":source.identities.branches.len(),
        "events":source.event_count(),
        "disclosures":source.disclosure_sites().len(),
        "observers":observers.len(),
        "receipts":receipts,
        "attachments":source.asset_sizes().len(),
        "attachment_bytes":total,
        "sqlite_replay_verified":verify
    }))
}

#[cfg(feature = "sqlite-system")]
fn verify_sqlite(source: &InspectedPythonArchive, observers: &Bindings) -> Result<()> {
    use neuromita::timeline::storage::{
        SqliteTimelineRepository, archive::export_sqlite, assets::TimelineAssetStore,
    };
    let root = env::temp_dir().join(format!("neuromita-verify-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root)?;
    let run = || -> Result<()> {
        let assets = TimelineAssetStore::new(root.join("TimelineAssets"), DESKTOP_ASSET_LIMIT)?;
        let roundtrip = || -> Result<_> {
            let mut repo = SqliteTimelineRepository::open(root.join("timeline.sqlite3"))?;
            let bound = source.bind_sqlite(&repo, observers)?;
            let id = bound.import_sqlite(&mut repo, &assets)?;
            Ok(export_sqlite(&repo, id, &assets)?)
        };
        let original = roundtrip()?;
        if original != roundtrip()? {
            return Err("Native archive changed on replay after reopening SQLite".into());
        }
        Ok(())
    };
    let result = run();
    fs::remove_dir_all(&root).map_err(|_| {
        format!(
            "Remove temporary verification directory: {}",
            root.display()
        )
    })?;
    result
}

#[cfg(not(feature = "sqlite-system"))]
fn verify_sqlite(_: &InspectedPythonArchive, _: &Bindings) -> Result<()> {
    Err("SQLite verification requires sqlite-system".into())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or(USAGE)?;
    #[cfg(feature = "sqlite-system")]
    if path == "--stage-test" {
        let package = args.next().ok_or(USAGE)?;
        let destination = args.next().ok_or(USAGE)?;
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return neuromita::timeline::storage::SqliteTimelineRepository::stage_python_test_session(
            Path::new(&package),
            Path::new(&destination),
        );
    }
    let options_utf8 = args
        .map(|arg| arg.into_string().map_err(|_| USAGE))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (bindings, verify) = options(options_utf8.into_iter())?;
    let source = read_archive(Path::new(&path))?;
    println!("{}", check(&source, &bindings, verify)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_only_contains_counts_and_requires_explicit_observer_mapping() {
        let bytes = include_bytes!("../tests/fixtures/python_session_archive_asset_20261107.json");
        let source = inspect_python_archive(bytes).unwrap();
        assert!(check(&source, &Bindings::new(), false).is_err());
        assert!(options(["A=Crazy".to_owned(), "A=Kind".to_owned()].into_iter()).is_err());
        let bindings = Bindings::from([("A".into(), CharacterId::Crazy)]);
        let result = check(&source, &bindings, false).unwrap();
        assert_eq!(result["attachments"], 1);
        assert!(result["attachment_bytes"].as_u64().unwrap() > 0);
        assert!(
            result
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.is_u64() || v.is_boolean())
        );
        #[cfg(feature = "sqlite-system")]
        assert_eq!(
            check(&source, &bindings, true).unwrap()["sqlite_replay_verified"],
            true
        );
    }
}

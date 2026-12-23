use std::{error::Error, ffi::OsString, io, path::PathBuf};

use neuromita::timeline::storage::archive::{
    PinnedExternalArchive, PinnedTimelineBackup, cleanup_profile_images, inspect_profile_images,
};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn fingerprint(value: OsString) -> Result<String, io::Error> {
    let value = value
        .into_string()
        .map_err(|_| invalid("fingerprint must be UTF-8"))?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid(
            "fingerprint must contain exactly 64 hexadecimal characters",
        ));
    }
    Ok(value.to_ascii_lowercase())
}

pub fn run(args: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let mut args = args.into_iter();
    let operation = args
        .next()
        .ok_or_else(|| invalid("expected inspect or apply"))?;
    if operation == "--help" {
        println!(
            "neuromita timeline-assets inspect --root ABSOLUTE_PROFILE --complete-roots [--archive PATH SHA256]... [--backup PATH FINGERPRINT]... [--report NEW_ABSOLUTE_JSON]\nneuromita timeline-assets apply --root ABSOLUTE_PROFILE --complete-roots [same pins] --confirm FINGERPRINT [--report NEW_ABSOLUTE_JSON]\n\nStop NeuroMita and all other writers/maintenance tools. Include every retained external archive and SQLite backup that relies on this asset store. Archive SHA256 is the raw file hash; backup fingerprint is from timeline-backup inspect. If the set is incomplete or an unsupported recovery root exists, do not apply. Only unreferenced JPEG/PNG/WebP/GIF identities are eligible; no live or automatic deletion. Inspect emits the exact candidate list and confirmation. Apply rechecks the entire plan and does not delete on a mismatch. A partial filesystem failure requires a new inspection."
        );
        return Ok(());
    }
    if operation != "inspect" && operation != "apply" {
        return Err(invalid("expected inspect or apply").into());
    }
    let mut root = None;
    let mut complete = false;
    let mut confirmation = None;
    let mut report = None;
    let mut archives = Vec::new();
    let mut backups = Vec::new();
    while let Some(arg) = args.next() {
        let next = |args: &mut std::vec::IntoIter<OsString>| {
            args.next().ok_or_else(|| invalid("missing argument value"))
        };
        if arg == "--root" && root.is_none() {
            root = Some(PathBuf::from(next(&mut args)?));
        } else if arg == "--complete-roots" && !complete {
            complete = true;
        } else if arg == "--archive" {
            let path = PathBuf::from(next(&mut args)?);
            let sha = fingerprint(next(&mut args)?)?;
            archives.push(PinnedExternalArchive::new(path, sha)?);
        } else if arg == "--backup" {
            let path = PathBuf::from(next(&mut args)?);
            let fingerprint = fingerprint(next(&mut args)?)?;
            backups.push(PinnedTimelineBackup { path, fingerprint });
        } else if arg == "--report" && report.is_none() {
            report = Some(PathBuf::from(next(&mut args)?));
        } else if arg == "--confirm" && confirmation.is_none() && operation == "apply" {
            confirmation = Some(fingerprint(next(&mut args)?)?);
        } else {
            return Err(invalid("unknown or duplicate timeline-assets argument").into());
        }
    }
    let root = root.ok_or_else(|| invalid("explicit --root ABSOLUTE_PROFILE required"))?;
    if !complete {
        return Err(invalid("--complete-roots requires the operator to account for every retained archive and backup").into());
    }
    if let Some(path) = &report {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(invalid("--report must name a new absolute file").into());
        }
        let parent = path
            .parent()
            .ok_or_else(|| invalid("report parent missing"))?
            .canonicalize()?;
        let profile = root.canonicalize()?;
        if parent.starts_with(profile.join("TimelineAssets")) {
            return Err(invalid("report cannot be written inside TimelineAssets").into());
        }
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => return Err(invalid("report destination already exists").into()),
        }
    }
    let emit = |value: String| -> Result<(), Box<dyn Error>> {
        println!("{value}");
        if let Some(path) = &report {
            match neuromita::export_publication::publish(path, value.as_bytes(), 64 * 1024 * 1024)? {
                neuromita::export_publication::ExportPublication::Durable => {}
                neuromita::export_publication::ExportPublication::PublishedDurabilityUnconfirmed(warning) => eprintln!("{warning}"),
            }
        }
        Ok(())
    };
    if operation == "inspect" {
        let plan = inspect_profile_images(&root, &archives, &backups)?;
        emit(serde_json::to_string_pretty(&plan)?)?;
    } else {
        let confirmation =
            confirmation.ok_or_else(|| invalid("apply requires --confirm from inspect"))?;
        let receipt = cleanup_profile_images(&root, &archives, &backups, &confirmation)?;
        if let Err(error) = emit(serde_json::to_string_pretty(&receipt)?) {
            return Err(io::Error::other(format!("cleanup already processed {} images ({} bytes); report publication failed: {error}; inspect again", receipt.removed, receipt.bytes)).into());
        }
        if let Some(error) = receipt.failure {
            return Err(io::Error::other(error).into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_cli_publishes_review_and_receipt_without_clobbering_files() {
        use neuromita::timeline::storage::{SqliteTimelineRepository, assets::TimelineAssetStore};
        let root = std::env::temp_dir().join(format!("nm-cleanup-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _fixture = Fixture(root.clone());
        SqliteTimelineRepository::open(root.join("timeline.sqlite3")).unwrap();
        let assets = TimelineAssetStore::new(root.join("TimelineAssets"), 8 * 1024 * 1024).unwrap();
        let image = assets
            .import("image/png", b"cli orphan".as_slice())
            .unwrap();
        let review = root.join("review.json");
        let receipt = root.join("receipt.json");
        let command = |op: &str, path: &std::path::Path, confirmation: Option<&str>| {
            let mut args = vec![
                OsString::from(op),
                "--root".into(),
                root.as_os_str().to_owned(),
                "--complete-roots".into(),
                "--report".into(),
                path.as_os_str().to_owned(),
            ];
            if let Some(value) = confirmation {
                args.extend(["--confirm".into(), value.into()]);
            }
            run(args)
        };
        command("inspect", &review, None).unwrap();
        let review_bytes = std::fs::read(&review).unwrap();
        let plan: serde_json::Value = serde_json::from_slice(&review_bytes).unwrap();
        let confirmation = plan["confirmation"].as_str().unwrap();
        assert_eq!(plan["images"].as_array().unwrap().len(), 1);
        assert!(command("apply", &review, Some(confirmation)).is_err());
        assert_eq!(std::fs::read(&review).unwrap(), review_bytes);
        assert!(assets.verify(&image).is_ok());
        assert!(
            command(
                "apply",
                &root.join("TimelineAssets/receipt.json"),
                Some(confirmation)
            )
            .is_err()
        );
        assert!(assets.verify(&image).is_ok());
        command("apply", &receipt, Some(confirmation)).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
        assert_eq!(value["removed"], 1);
        assert_eq!(value["bytes"], image.size);
        assert!(value["failure"].is_null());
        assert!(assets.verify(&image).is_err());
    }

    #[test]
    fn destructive_maintenance_requires_explicit_complete_roots_and_confirmation() {
        let args = |values: &[&str]| values.iter().map(OsString::from).collect();
        assert!(run(args(&["apply", "--root", "/nonexistent"])).is_err());
        assert!(
            run(args(&[
                "apply",
                "--root",
                "/nonexistent",
                "--complete-roots"
            ]))
            .is_err()
        );
        assert!(
            run(args(&[
                "inspect",
                "--root",
                "/nonexistent",
                "--complete-roots",
                "--confirm",
                "bad"
            ]))
            .is_err()
        );
        assert!(
            run(args(&[
                "inspect",
                "--root",
                "/nonexistent",
                "--complete-roots",
                "--backup",
                "backup",
                "bad"
            ]))
            .is_err()
        );
        assert!(run(args(&["--help"])).is_ok());
    }
}

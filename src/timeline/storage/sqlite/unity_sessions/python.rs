//! Offline only. A package never targets an existing database or live Core.
mod epochs;
use super::{
    BranchId, Snapshot, SqliteTimelineRepository, branch_info, checkpoint_records, id, invalid,
    select_branch_in_transaction,
};
use crate::timeline::{
    selection::TimelineSelectionRepository,
    storage::{
        assets::{DESKTOP_ASSET_LIMIT, TimelineAssetStore},
        python_archive::{MAX_ARCHIVE_BYTES, PythonIdentityPlan, inspect_python_archive},
    },
};
use crate::{identity::CharacterId, portable::sha256_hex};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, fs, io::Read, path::Path};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
struct Package {
    version: u32,
    archive_sha256: String,
    selection: Selection,
    checkpoints: Vec<World>,
    bindings: Vec<String>,
}
#[derive(Deserialize)]
struct Selection {
    session_id: String,
    branch_id: String,
    head: u64,
    mode: String,
    ended_event_id: Value,
    actors: Vec<Actor>,
    #[serde(default)]
    deaths: Vec<epochs::Death>,
}
#[derive(Deserialize)]
struct Actor {
    actor_id: String,
    template_id: String,
    epoch: u64,
}

impl Actor {
    fn owner_prefix(&self, session: &str) -> Result<String> {
        let scope =
            serde_json::to_vec(&json!({"instance_id": self.actor_id, "session_id": session}))?;
        Ok(format!("hc_actor_{}_", sha256_hex(&scope)))
    }
}

fn validated_actors(
    selection: &Selection,
    bindings: &BTreeMap<String, CharacterId>,
) -> Result<BTreeMap<String, CharacterId>> {
    let mut actors = BTreeMap::new();
    let mut owners = BTreeMap::new();
    for actor in &selection.actors {
        let template = CharacterId::parse(&actor.template_id).ok_or("Unknown actor template")?;
        if !super::memory::valid_actor(&actor.actor_id)
            || actors.insert(actor.actor_id.clone(), template).is_some()
        {
            return Err("Invalid or ambiguous actor".into());
        }
        owners.insert(
            format!("{}0", actor.owner_prefix(&selection.session_id)?),
            template,
        );
    }
    for (owner, template) in bindings {
        if owner.starts_with("hc_actor_") && owners.get(owner) != Some(template)
            || !owner.starts_with("hc_actor_") && actors.values().any(|id| id == template)
        {
            return Err("Actor history does not match the selected instance".into());
        }
    }
    Ok(actors)
}

#[derive(Deserialize)]
struct World {
    checkpoint_id: String,
    branch_id: String,
    sequence: u64,
    snapshot: Snapshot,
}

fn read(path: &Path) -> Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err("Expected a regular package file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_ARCHIVE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ARCHIVE_BYTES {
        return Err("Package file exceeds archive limit".into());
    }
    Ok(bytes)
}

// Borrow the identifiers directly from the input. Re-encoding a whole Unity
// world through Value can round floating point coordinates in unrelated domains.
#[derive(Deserialize)]
struct WorldEnvelope<'a> {
    #[serde(borrow)]
    save: WorldSave<'a>,
}
#[derive(Deserialize)]
struct WorldSave<'a> {
    #[serde(borrow)]
    manifest: WorldManifest<'a>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorldManifest<'a> {
    session_id: &'a str,
    timeline_session_id: &'a str,
    timeline_branch_id: &'a str,
}

fn bind_world(bytes: &[u8], branch: &str, plan: &PythonIdentityPlan) -> Result<Vec<u8>> {
    let mapped = plan
        .branches
        .iter()
        .find(|b| b.source == branch)
        .ok_or("Unknown snapshot branch")?;
    let manifest = serde_json::from_slice::<WorldEnvelope<'_>>(bytes)?
        .save
        .manifest;
    if manifest.timeline_session_id != plan.session.source || manifest.timeline_branch_id != branch
    {
        return Err("Snapshot belongs to another run".into());
    }
    let branch = id(mapped.candidate_uuid);
    let mut fields = [
        (manifest.session_id, format!("timeline_{branch}")),
        (
            manifest.timeline_session_id,
            id(plan.session.candidate_uuid),
        ),
        (manifest.timeline_branch_id, branch),
    ];
    fields.sort_by_key(|(field, _)| field.as_ptr());
    let mut output = Vec::with_capacity(bytes.len());
    let mut cursor = 0;
    for (field, replacement) in fields {
        let start = field.as_ptr() as usize - bytes.as_ptr() as usize;
        output.extend_from_slice(&bytes[cursor..start]);
        output.extend_from_slice(replacement.as_bytes());
        cursor = start + field.len();
    }
    output.extend_from_slice(&bytes[cursor..]);
    Ok(output)
}

fn attach_worlds(
    package: &Path,
    output: &Path,
    archive: &mut Value,
    worlds: Vec<World>,
    plan: &PythonIdentityPlan,
) -> Result<()> {
    let source = package.join("snapshots");
    if !fs::symlink_metadata(&source)?.is_dir() {
        return Err("Invalid world directory".into());
    }
    let target = output.join("snapshots");
    fs::create_dir(&target)?;
    let mut pending = BTreeMap::new();
    for world in worlds {
        if pending.insert(world.checkpoint_id.clone(), world).is_some() {
            return Err("Duplicate checkpoint".into());
        }
    }
    let mut projected = BTreeMap::new();
    for event in archive["events"].as_array_mut().ok_or("Missing events")? {
        let payload = &event["payload"];
        if payload.get("snapshot_owner").is_some() || payload.get("python_snapshot").is_some() {
            return Err("Reserved snapshot field".into());
        }
        let Some(mut world) = pending.remove(event["event_id"].as_str().ok_or("Missing event id")?)
        else {
            continue;
        };
        if event["kind"] != "Checkpoint"
            || event["sequence"] != world.sequence
            || event["branch_id"] != world.branch_id
        {
            return Err("World does not match checkpoint".into());
        }
        world.snapshot.validate()?;
        let name = format!("{}.json", id(world.snapshot.snapshot_id));
        let bytes = read(&source.join(&name))?;
        let state: Value = serde_json::from_slice(&bytes)?;
        if sha256_hex(&bytes) != world.snapshot.sha256
            || state["version"] != 1
            || state["scene"] != world.snapshot.scene
        {
            return Err("World verification failed".into());
        }
        let bytes = bind_world(&bytes, &world.branch_id, plan)?;
        world.snapshot.sha256 = sha256_hex(&bytes);
        let path = target.join(name);
        if path.exists() {
            if fs::read(path)? != bytes {
                return Err("Conflicting world".into());
            }
        } else {
            fs::write(path, bytes)?;
        }
        let payload = &mut event["payload"];
        if !payload["snapshot"].is_object() || !payload["label"].is_string() {
            return Err("Invalid Python checkpoint".into());
        }
        payload["python_snapshot"] = payload["snapshot"].take();
        payload["snapshot"] = world.snapshot.wire();
        payload["snapshot_owner"] = json!("unity");
        projected.insert(world.checkpoint_id, payload.clone());
    }
    for op in archive["operations"]
        .as_array_mut()
        .ok_or("Missing operations")?
    {
        for event in op["intent"]["events"]
            .as_array_mut()
            .ok_or("Missing intent events")?
        {
            if let Some(payload) = event["event_id"]
                .as_str()
                .and_then(|key| projected.get(key))
            {
                event["payload"] = payload.clone();
            }
        }
    }
    if !pending.is_empty() {
        return Err("Unknown checkpoint".into());
    }
    Ok(())
}

fn install(package: &Path, output: &Path) -> Result<()> {
    let meta: Package = serde_json::from_slice(&read(&package.join("session.json"))?)?;
    let selection = meta.selection;
    let hardcore = match selection.mode.as_str() {
        "hardcore" => true,
        "sandbox" => false,
        _ => return Err("Unknown mode".into()),
    };
    if meta.version != 1
        || !selection.ended_event_id.is_null()
        || (!hardcore && !selection.actors.is_empty())
    {
        return Err("Unsupported session lifecycle".into());
    }
    let bytes = read(&package.join("archive.json"))?;
    if sha256_hex(&bytes) != meta.archive_sha256 {
        return Err("Archive checksum mismatch".into());
    }
    // Validate original receipts before projecting both checkpoint events and their receipts.
    let plan = inspect_python_archive(&bytes)?.identities;
    let mut archive: Value = serde_json::from_slice(&bytes)?;
    let count = meta.checkpoints.len();
    attach_worlds(package, output, &mut archive, meta.checkpoints, &plan)?;
    let mut bindings = BTreeMap::new();
    for pair in meta.bindings {
        let (key, value) = pair.rsplit_once('=').ok_or("Invalid binding")?;
        if bindings
            .insert(
                key.to_owned(),
                CharacterId::parse(value).ok_or("Unknown character")?,
            )
            .is_some()
        {
            return Err("Repeated binding".into());
        }
    }
    let resets = epochs::project(&selection, &mut archive, &plan, &mut bindings)?;
    let source = inspect_python_archive(&serde_json::to_vec(&archive)?)?;
    if source.external_session_id() != selection.session_id {
        return Err("Wrong session".into());
    }
    let actors = validated_actors(&selection, &bindings)?;
    // Bind in the same deterministic order as instances::bind below.
    let mut primaries = std::collections::BTreeSet::new();
    let mut private = std::collections::BTreeSet::new();
    let mut owners = BTreeMap::new();
    for a in &selection.actors {
        owners.insert(
            a.actor_id.as_str(),
            format!("{}0", a.owner_prefix(&selection.session_id)?),
        );
    }
    for (actor, template) in &actors {
        if !primaries.insert(*template) {
            private.insert(owners[actor.as_str()].clone());
        }
    }
    let (source, journals) = source.separate_instances(&private, selection.head)?;
    let mut expected_head = selection.head;
    let mut prepared = BTreeMap::new();
    for (owner, journal) in journals {
        let template = bindings.remove(&owner).ok_or("Missing private binding")?;
        expected_head = expected_head
            .checked_sub(journal.event_count() as u64)
            .ok_or("Invalid private head")?;
        let canonical = journal
            .bind_memory(
                &super::TimelineStore::new(),
                &BTreeMap::from([(owner.clone(), template)]),
            )?
            .prepare_canonical()?;
        prepared.insert(owner, canonical.into_private_receipts()?);
    }
    let branch = BranchId(
        source
            .identities
            .branches
            .iter()
            .find(|b| b.source == selection.branch_id)
            .ok_or("Unknown branch")?
            .candidate_uuid,
    );
    let path = output.join("timeline.sqlite3");
    let assets = TimelineAssetStore::new(output.join("TimelineAssets"), DESKTOP_ASSET_LIMIT)?;
    let mut repo = SqliteTimelineRepository::open(&path)?;
    // A standalone Hardcore export has no transition from a previous Sandbox.
    // Create its independent writable history before selecting the protected run.
    let previous = if hardcore {
        let (_, sandbox) = repo.open_or_create_session()?;
        Some(repo.select_branch(sandbox, None)?)
    } else {
        None
    };
    let session = source
        .bind_sqlite(&repo, &bindings)?
        .import_sqlite(&mut repo, &assets)?;
    let chosen = repo.with_write(|db, _| {
        let info = branch_info(db, branch)?;
        if info.session_id != session || info.head_sequence != expected_head {
            return Err(invalid("stale Python selection"));
        }
        if hardcore {
            db.write(
                "INSERT INTO timeline_unity_hardcore_runs(session_id,branch_id) VALUES(?,?)",
                &[&session.0.to_string(), &branch.0.to_string()],
            )?;
            for (actor, template) in &actors {
                let (binding, _) = super::instances::bind(db, session, actor, *template)?;
                if let Some(receipts) = prepared.remove(&owners[actor.as_str()]) {
                    super::instances::restore_private(db, branch, binding, receipts)?;
                }
            }
            if !prepared.is_empty() {
                return Err(invalid("unclaimed private journal"));
            }
            for reset in &resets {
                reset.install(db, session, branch)?;
            }
            super::memory::validate(db, session, branch)?;
        }
        select_branch_in_transaction(db, branch, previous)
    })?;
    drop(repo);
    let reopened = SqliteTimelineRepository::open(&path)?;
    if reopened.selection()? != Some(chosen) || reopened.hardcore_selected(chosen)? != hardcore {
        return Err("Selection did not survive reopen".into());
    }
    let sandbox = reopened
        .sandbox_repository()?
        .selection()?
        .ok_or("Missing Sandbox selection")?;
    if sandbox.branch_id != previous.unwrap_or(chosen).branch_id
        || sandbox.generation != chosen.generation
    {
        return Err("Incorrect Sandbox selection".into());
    }
    let db = reopened.connection()?;
    let mut found = 0;
    for b in &source.identities.branches {
        let records = checkpoint_records(&db, BranchId(b.candidate_uuid))?;
        if b.source == selection.branch_id && records.is_empty() {
            return Err("Selected branch has no Unity checkpoint".into());
        }
        found += records.len();
    }
    if found != count {
        return Err("Checkpoint count mismatch".into());
    }
    Ok(())
}

impl SqliteTimelineRepository {
    /// Build a separate test directory and expose it only after reopening and validating it.
    pub fn stage_python_test_session(package: &Path, destination: &Path) -> Result<()> {
        if destination.try_exists()? {
            return Err("Destination already exists".into());
        }
        let temp = destination.with_file_name(format!(".migration-{}", Uuid::new_v4()));
        fs::create_dir(&temp)?;
        let result = install(package, &temp).and_then(|()| Ok(fs::rename(&temp, destination)?));
        if result.is_err() {
            fs::remove_dir_all(&temp)?;
        }
        result
    }
}

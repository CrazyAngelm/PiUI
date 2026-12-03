//! Provider-owned files inside a dedicated local transfer profile. A native
//! login belongs to that profile and never travels in a checkpoint.
use super::native::{
    antigravity_sidecars, checkpoint_antigravity_wal, has_exact_prefix, private_directory,
    sync_directories, verify_artifact_hash,
};
use super::prepare::regular_path;
use super::*;
use piui_contracts::native_work::HistoryFormat;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedGeneration {
    pub work: [u8; 32],
    pub generation: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Existing {
    owner: ManagedGeneration,
    incoming: String,
    file_name: String,
    /// Recorded only after the host observes the provider process stop.
    retired: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "kebab-case", deny_unknown_fields)]
enum Slot {
    Active {
        record: Existing,
    },
    Publishing {
        record: Existing,
        prior: Option<String>,
    },
}

pub fn managed_native_profile(
    root: &Path,
    provider: HistoryFormat,
) -> Result<PathBuf, CheckpointError> {
    let leaf = match provider {
        HistoryFormat::CodexRolloutV1 => "codex",
        HistoryFormat::AntigravityConversationV1 => "antigravity",
        HistoryFormat::ClaudeTranscriptV1 => return Err(CheckpointError::Invalid),
    };
    let root = fs::canonicalize(root)?;
    let parent = private_directory(&root.join("native-transfer-profiles"))?;
    private_directory(&parent.join(leaf))
}

fn slot_paths(
    profile: &Path,
    producer: &Producer,
    id: &str,
) -> Result<(PathBuf, PathBuf), CheckpointError> {
    let file = producer
        .checkpoint_filename(id)
        .ok_or(CheckpointError::Invalid)?;
    let profile = regular_path(profile, true)?;
    let state = private_directory(&profile.join(".piui-work"))?;
    let folder = match producer.format {
        HistoryFormat::CodexRolloutV1 => {
            let date = file
                .strip_prefix("rollout-")
                .ok_or(CheckpointError::Invalid)?;
            let sessions = private_directory(&profile.join("sessions"))?;
            let year = private_directory(&sessions.join(&date[..4]))?;
            let month = private_directory(&year.join(&date[5..7]))?;
            private_directory(&month.join(&date[8..10]))?
        }
        HistoryFormat::AntigravityConversationV1 => {
            private_directory(&profile.join("conversations"))?
        }
        HistoryFormat::ClaudeTranscriptV1 => return Err(CheckpointError::Invalid),
    };
    Ok((folder.join(file), state.join(format!("{id}.json"))))
}

fn file_hash(path: &Path, provider: HistoryFormat) -> Result<Option<String>, CheckpointError> {
    let sidecars = if provider == HistoryFormat::AntigravityConversationV1 {
        let sidecars = antigravity_sidecars(path)?;
        if sidecars[0].as_ref().is_some_and(|wal| wal.len() > 0) {
            return Err(CheckpointError::Invalid);
        }
        sidecars
    } else {
        [None, None]
    };
    let path = match regular_path(path, false) {
        Ok(path) => path,
        Err(CheckpointError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            if sidecars.into_iter().any(|file| file.is_some()) {
                return Err(CheckpointError::Invalid);
            }
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    Ok(Some(describe_file(&path, &mut io::sink())?.0.sha256))
}

fn read_slot(path: &Path) -> Result<Option<Slot>, CheckpointError> {
    match regular_path(path, false) {
        Ok(path) => Ok(Some(serde_json::from_reader(File::open(path)?)?)),
        Err(CheckpointError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn persist(path: &Path, value: &Slot, fresh: bool) -> Result<(), CheckpointError> {
    let parent = path.parent().ok_or(CheckpointError::Invalid)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, value)?;
    file.as_file().sync_all()?;
    if fresh {
        file.persist_noclobber(path).map_err(|error| error.error)?;
    } else {
        file.persist(path).map_err(|error| error.error)?;
    }
    sync_directories([parent])
}

enum Publish {
    Existing,
    Pending { prior: Option<String> },
    New { prior: Option<String>, fresh: bool },
}

fn plan(
    old: Option<Slot>,
    requested: &Existing,
    target: Option<String>,
) -> Result<Publish, CheckpointError> {
    match old {
        None if target.is_none() => Ok(Publish::New {
            prior: None,
            fresh: true,
        }),
        Some(Slot::Active { record })
            if record.owner == requested.owner
                && record.incoming == requested.incoming
                && record.file_name == requested.file_name
                && target.is_some() =>
        {
            Ok(Publish::Existing)
        }
        Some(Slot::Active { record })
            if record.owner.work == requested.owner.work
                && record.owner.generation < requested.owner.generation
                && record.file_name == requested.file_name
                && target.is_some()
                && record.retired == target =>
        {
            Ok(Publish::New {
                prior: target,
                fresh: false,
            })
        }
        Some(Slot::Publishing { record, prior })
            if record.owner == requested.owner
                && record.incoming == requested.incoming
                && record.file_name == requested.file_name
                && (target.as_ref() == Some(&requested.incoming) || target == prior) =>
        {
            Ok(Publish::Pending { prior })
        }
        _ => Err(CheckpointError::Invalid),
    }
}

/// Verifies destination collisions without replacing anything. The caller
/// holds the host's native operation gate and checks signed lineage.
pub fn check_managed_native_transfer(
    prepared: &PreparedCheckpoint,
    profile: &Path,
    owner: ManagedGeneration,
) -> Result<PathBuf, CheckpointError> {
    managed_transfer(prepared, profile, owner, false)
}

/// Performs the already-admitted import after durable acceptance. Native
/// contents of a prior released generation are backed up before replacement.
pub fn install_managed_native_transfer(
    prepared: &PreparedCheckpoint,
    profile: &Path,
    owner: ManagedGeneration,
) -> Result<PathBuf, CheckpointError> {
    managed_transfer(prepared, profile, owner, true)
}

fn managed_transfer(
    prepared: &PreparedCheckpoint,
    profile: &Path,
    owner: ManagedGeneration,
    install: bool,
) -> Result<PathBuf, CheckpointError> {
    let producer = prepared.native.as_ref().ok_or(CheckpointError::Invalid)?;
    let (target, state) = slot_paths(profile, producer, &prepared.native_id)?;
    let incoming = verify_artifact_hash(prepared)?;
    let file_name = producer
        .checkpoint_filename(&prepared.native_id)
        .ok_or(CheckpointError::Invalid)?;
    let requested = Existing {
        owner,
        incoming,
        file_name,
        retired: None,
    };
    let old = read_slot(&state)?;
    let target_hash = if matches!(&old, Some(Slot::Active { record })
        if record.owner == requested.owner
            && record.incoming == requested.incoming
            && record.file_name == requested.file_name)
    {
        regular_path(&target, false)?;
        if producer.format == HistoryFormat::AntigravityConversationV1 {
            antigravity_sidecars(&target)?;
        }
        Some(requested.incoming.clone())
    } else {
        file_hash(&target, producer.format)?
    };
    let decision = plan(old, &requested, target_hash.clone())?;
    let expects_retired = matches!(&decision,
        Publish::Pending { prior: Some(prior) } | Publish::New { prior: Some(prior), .. }
            if target_hash.as_ref() == Some(prior));
    if expects_retired
        && producer.format == HistoryFormat::CodexRolloutV1
        && !has_exact_prefix(File::open(&target)?, File::open(&prepared.native_path)?)?
    {
        return Err(CheckpointError::Invalid);
    }
    if !install || matches!(decision, Publish::Existing) {
        return Ok(target);
    }
    let prior = match decision {
        Publish::Pending { prior } => prior,
        Publish::New { prior, fresh } => {
            persist(
                &state,
                &Slot::Publishing {
                    record: Existing {
                        owner,
                        incoming: requested.incoming.clone(),
                        file_name: requested.file_name.clone(),
                        retired: None,
                    },
                    prior: prior.clone(),
                },
                fresh,
            )?;
            prior
        }
        Publish::Existing => return Ok(target),
    };
    let parent = target.parent().ok_or(CheckpointError::Invalid)?;
    if target_hash.as_ref() != Some(&requested.incoming) {
        let mut next = tempfile::NamedTempFile::new_in(parent)?;
        if describe_file(&prepared.native_path, &mut next)?.0.sha256 != requested.incoming {
            return Err(CheckpointError::Invalid);
        }
        next.as_file().sync_all()?;
        if let Some(prior) = prior {
            let handover_stage = prepared
                .project_path
                .parent()
                .ok_or(CheckpointError::Invalid)?;
            let backup = handover_stage.join("previous-native-checkpoint");
            let mut previous = tempfile::NamedTempFile::new_in(handover_stage)?;
            if describe_file(&target, &mut previous)?.0.sha256 != prior {
                return Err(CheckpointError::Invalid);
            }
            previous.as_file().sync_all()?;
            match previous.persist_noclobber(&backup) {
                Ok(_) => sync_directories([handover_stage])?,
                Err(error)
                    if error.error.kind() == io::ErrorKind::AlreadyExists
                        && file_hash(&backup, producer.format)?.as_deref()
                            == Some(prior.as_str()) => {}
                Err(error) => return Err(error.error.into()),
            }
            if file_hash(&target, producer.format)?.as_deref() != Some(prior.as_str()) {
                return Err(CheckpointError::Invalid);
            }
            if producer.format == HistoryFormat::AntigravityConversationV1 {
                let [wal, shm] = antigravity_sidecars(&target)?;
                if wal.as_ref().is_some_and(|file| file.len() != 0) {
                    return Err(CheckpointError::Invalid);
                }
                for (extension, sidecar) in [("db-wal", wal), ("db-shm", shm)] {
                    if sidecar.is_some() {
                        fs::remove_file(target.with_extension(extension))?;
                    }
                }
            }
            next.persist(&target).map_err(|error| error.error)?;
        } else {
            if producer.format == HistoryFormat::AntigravityConversationV1
                && antigravity_sidecars(&target)?
                    .into_iter()
                    .any(|file| file.is_some())
            {
                return Err(CheckpointError::Invalid);
            }
            next.persist_noclobber(&target)
                .map_err(|error| error.error)?;
        }
        sync_directories([parent])?;
    }
    persist(&state, &Slot::Active { record: requested }, false)?;
    regular_path(&target, false)
}

/// Captures the retired provider bytes after quiescence, while the current
/// authenticated owner still holds the execution gate.
pub fn retire_managed_native_history(
    profile: &Path,
    producer: &Producer,
    id: &str,
    history: &Path,
    owner: ManagedGeneration,
) -> Result<(), CheckpointError> {
    let (target, state) = slot_paths(profile, producer, id)?;
    if regular_path(&target, false)? != regular_path(history, false)? {
        return Err(CheckpointError::Invalid);
    }
    let Some(Slot::Active { mut record }) = read_slot(&state)? else {
        return Err(CheckpointError::Invalid);
    };
    if record.owner != owner
        || producer.checkpoint_filename(id).as_deref() != Some(record.file_name.as_str())
    {
        return Err(CheckpointError::Invalid);
    }
    if producer.format == HistoryFormat::AntigravityConversationV1 {
        checkpoint_antigravity_wal(&target)?;
    }
    record.retired = Some(file_hash(&target, producer.format)?.ok_or(CheckpointError::Invalid)?);
    persist(&state, &Slot::Active { record }, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, config::DbConfig};

    fn stage(root: &Path, source: &Path, producer: &Producer, id: &str) -> PreparedCheckpoint {
        let transfer = uuid::Uuid::new_v4().hyphenated().to_string();
        let stage = root.join("work").join(&transfer).join("native-test");
        let project = stage.join("project");
        let sessions = stage.join("sessions");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir(&sessions).unwrap();
        let native_path = sessions.join(format!("{id}.db"));
        fs::copy(source, &native_path).unwrap();
        let object = describe_file(&native_path, &mut io::sink()).unwrap().0;
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": 4,
            "nativeId": id,
            "native": producer,
            "permissionMode": "native",
            "checkpoint": &object,
            "files": [],
            "attachments": [],
            "git": {
                "head": "0".repeat(40), "branch": null, "indexSha256": "0".repeat(64),
                "bundle": &object, "indexPatch": null
            }
        }))
        .unwrap();
        let inbox = root.join("inbox").join(transfer);
        fs::create_dir_all(&inbox).unwrap();
        fs::write(inbox.join("manifest.json"), &manifest).unwrap();
        PreparedCheckpoint {
            native_id: id.to_owned(),
            native_path,
            project_path: project,
            attachments: vec![],
            manifest_sha256: Sha256::digest(&manifest).into(),
            permission_mode: PermissionMode::Native,
            fusion: None,
            native: Some(producer.clone()),
        }
    }

    #[test]
    fn antigravity_retires_nonempty_wal_and_replaces_with_a_later_signed_generation() {
        let scratch = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(scratch.path()).unwrap();
        let id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let source = root.join(format!("{id}.db"));
        let initial = Connection::open(&source).unwrap();
        initial
            .execute_batch(
                "CREATE TABLE trajectory_meta(cascade_id TEXT);
             CREATE TABLE steps(idx INTEGER, has_subtrajectory INTEGER, content TEXT);
             INSERT INTO steps VALUES(1, 0, 'laptop');",
            )
            .unwrap();
        initial
            .execute("INSERT INTO trajectory_meta VALUES(?1)", [id])
            .unwrap();
        drop(initial);
        let producer = Producer {
            format: HistoryFormat::AntigravityConversationV1,
            version: "1.5.22".into(),
            rollout_file_name: None,
        };
        let profile = managed_native_profile(&root, producer.format).unwrap();
        let owner = ManagedGeneration {
            work: [9; 32],
            generation: 1,
        };
        let target =
            install_managed_native_transfer(&stage(&root, &source, &producer, id), &profile, owner)
                .unwrap();
        let headless = Connection::open(&target).unwrap();
        headless
            .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .unwrap();
        headless
            .execute_batch("PRAGMA journal_mode=WAL; INSERT INTO steps VALUES(2, 0, 'headless');")
            .unwrap();
        drop(headless);
        assert!(fs::metadata(target.with_extension("db-wal")).unwrap().len() > 0);
        retire_managed_native_history(&profile, &producer, id, &target, owner).unwrap();
        let outbound = private_directory(&root.join("outbound")).unwrap();
        let snapshot = snapshot_antigravity_database(&target, id, &outbound).unwrap();
        let laptop = Connection::open(&snapshot).unwrap();
        laptop
            .execute("INSERT INTO steps VALUES(3, 0, 'returned')", [])
            .unwrap();
        drop(laptop);
        let returned = stage(&root, &snapshot, &producer, id);
        fs::write(target.with_extension("db-wal"), []).unwrap();
        fs::write(target.with_extension("db-shm"), b"stale index").unwrap();
        let return_owner = ManagedGeneration {
            generation: 3,
            ..owner
        };
        assert_eq!(
            check_managed_native_transfer(&returned, &profile, return_owner).unwrap(),
            target
        );
        assert_eq!(
            install_managed_native_transfer(&returned, &profile, return_owner).unwrap(),
            target
        );
        assert!(!target.with_extension("db-wal").exists());
        assert!(!target.with_extension("db-shm").exists());
        let content = |path: &Path| {
            Connection::open(path).unwrap().query_row(
                "SELECT group_concat(content, ',') FROM (SELECT content FROM steps ORDER BY idx)",
                [], |row| row.get::<_, String>(0)
            ).unwrap()
        };
        assert_eq!(content(&target), "laptop,headless,returned");
        let prior = returned
            .project_path
            .parent()
            .unwrap()
            .join("previous-native-checkpoint");
        assert_eq!(content(&prior), "laptop,headless");
    }
}

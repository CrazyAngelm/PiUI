//! Provider-owned files inside a dedicated local transfer profile. A native
//! login belongs to that profile and never travels in a checkpoint.
use super::native::{has_exact_prefix, private_directory, sync_directories, verify_artifact_hash};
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
    let path = match regular_path(path, false) {
        Ok(path) => path,
        Err(CheckpointError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if provider == HistoryFormat::AntigravityConversationV1 {
        let wal = path.with_extension("db-wal");
        match fs::symlink_metadata(wal) {
            Ok(meta) if !meta.is_file() || reparse(&meta) || meta.len() != 0 => {
                return Err(CheckpointError::Invalid);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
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
) -> Result<(), CheckpointError> {
    managed_transfer(prepared, profile, owner, false).map(|_| ())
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
            next.persist(&target).map_err(|error| error.error)?;
        } else {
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
    record.retired = Some(file_hash(&target, producer.format)?.ok_or(CheckpointError::Invalid)?);
    persist(&state, &Slot::Active { record }, false)
}

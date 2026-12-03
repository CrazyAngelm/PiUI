use super::*;

#[derive(Deserialize)]
struct Object {
    sha256: String,
    size: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Git {
    bundle: Object,
    index_patch: Option<Object>,
}

/// Distinguishes an absent key from an explicit `null`.
fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct Manifest {
    version: u8,
    #[serde(default, deserialize_with = "present", rename = "permissionMode")]
    permission_mode: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "present")]
    fusion: Option<serde_json::Value>,
    checkpoint: Object,
    files: Vec<Object>,
    attachments: Vec<Object>,
    git: Option<Git>,
}

/// Makes a nullable key required: an absent key is not the same as `null`.
fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictObject {
    sha256: String,
    size: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictFile {
    path: String,
    sha256: String,
    size: u64,
    #[allow(dead_code)]
    executable: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictAttachment {
    id: String,
    path: String,
    sha256: String,
    size: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StrictGit {
    #[allow(dead_code)]
    head: String,
    #[allow(dead_code)]
    #[serde(deserialize_with = "nullable")]
    branch: Option<String>,
    bundle: StrictObject,
    #[serde(deserialize_with = "nullable")]
    index_patch: Option<StrictObject>,
    #[allow(dead_code)]
    index_sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StrictSidekick {
    session_id: String,
    native_id: String,
    checkpoint: StrictObject,
    permission_mode: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictFusion {
    protocol: u8,
    journal: StrictObject,
    #[serde(deserialize_with = "nullable")]
    sidekick: Option<StrictSidekick>,
}

/// Version 3 is parsed with no tolerance: an unknown or repeated key, a wrong
/// type or a path outside the portable file namespace refuses the manifest
/// before any object is requested.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StrictManifest {
    version: u8,
    permission_mode: String,
    native_id: String,
    checkpoint: StrictObject,
    files: Vec<StrictFile>,
    attachments: Vec<StrictAttachment>,
    git: Option<StrictGit>,
    fusion: Option<StrictFusion>,
    native: Option<piui_contracts::native_work::Producer>,
}

/// What a checked manifest declares: its version and every object it names.
pub(super) struct Checkpoint {
    pub(super) version: u8,
    pub(super) objects: BTreeMap<String, u64>,
    pub(super) native: Option<NativeRoute>,
}

/// The legacy entry: versions 1 and 2 only. A version 3 manifest names a
/// Fusion pair and is refused unless the caller opted in with `inspect`.
#[cfg(test)]
pub(super) fn object_list(
    manifest: &[u8],
    expected: &[u8; 32],
) -> Result<BTreeMap<String, u64>, WorkWireError> {
    inspect(manifest, expected, false, false).map(|checkpoint| checkpoint.objects)
}

pub(super) fn inspect(
    manifest: &[u8],
    expected: &[u8; 32],
    accept_fusion: bool,
    accept_native: bool,
) -> Result<Checkpoint, WorkWireError> {
    if <[u8; 32]>::from(Sha256::digest(manifest)) != *expected {
        return Err(WorkWireError::Protocol);
    }
    let mut objects = BTreeMap::new();
    let mut add = |sha256: &str, size: u64| {
        if sha256.len() != Sha256::output_size() * 2
            || !sha256
                .bytes()
                .all(|ch| matches!(ch, b'0'..=b'9' | b'a'..=b'f'))
            || size > 9_007_199_254_740_991 // Number.MAX_SAFE_INTEGER in the native verifier.
            || objects
                .insert(sha256.to_owned(), size)
                .is_some_and(|old| old != size)
        {
            return Err(WorkWireError::Protocol);
        }
        Ok(())
    };
    let header: serde_json::Value =
        serde_json::from_slice(manifest).map_err(|_| WorkWireError::Protocol)?;
    let version = header.get("version").and_then(serde_json::Value::as_u64);
    if matches!(version, Some(3 | 4)) {
        if (version == Some(3) && (!accept_fusion || header.get("native").is_some()))
            || (version == Some(4) && (!accept_native || header.get("fusion").is_some()))
        {
            return Err(WorkWireError::Protocol);
        }
        let parsed: StrictManifest =
            serde_json::from_slice(manifest).map_err(|_| WorkWireError::Protocol)?;
        let native = check_strict(&parsed)?;
        add(&parsed.checkpoint.sha256, parsed.checkpoint.size)?;
        for file in &parsed.files {
            add(&file.sha256, file.size)?;
        }
        for attachment in &parsed.attachments {
            add(&attachment.sha256, attachment.size)?;
        }
        if let Some(git) = &parsed.git {
            add(&git.bundle.sha256, git.bundle.size)?;
            if let Some(patch) = &git.index_patch {
                add(&patch.sha256, patch.size)?;
            }
        }
        if let Some(fusion) = &parsed.fusion {
            add(&fusion.journal.sha256, fusion.journal.size)?;
            if let Some(sidekick) = &fusion.sidekick {
                add(&sidekick.checkpoint.sha256, sidekick.checkpoint.size)?;
            }
        }
        return Ok(Checkpoint {
            version: parsed.version,
            objects,
            native,
        });
    }
    let parsed: Manifest = serde_json::from_slice(manifest).map_err(|_| WorkWireError::Protocol)?;
    // Mirrors piui_runtime::work_checkpoint: version 1 (read-only) carries no
    // mode; version 2 carries exactly one valid mode. Anything else is refused
    // before a single object is requested. Neither names a Fusion pair.
    match (parsed.version, &parsed.permission_mode, &parsed.fusion) {
        (1, None, None) => {}
        (2, Some(serde_json::Value::String(mode)), None) if valid_mode(mode) => {}
        _ => return Err(WorkWireError::Protocol),
    }
    let all = std::iter::once(parsed.checkpoint)
        .chain(parsed.files)
        .chain(parsed.attachments)
        .chain(
            parsed
                .git
                .into_iter()
                .flat_map(|git| std::iter::once(git.bundle).chain(git.index_patch)),
        );
    for Object { sha256, size } in all {
        add(&sha256, size)?;
    }
    Ok(Checkpoint {
        version: parsed.version,
        objects,
        native: None,
    })
}

fn valid_mode(mode: &str) -> bool {
    matches!(mode, "read-only" | "native" | "full-access")
}

fn valid_opaque(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn check_strict(manifest: &StrictManifest) -> Result<Option<NativeRoute>, WorkWireError> {
    let native = match (manifest.version, &manifest.fusion, &manifest.native) {
        (3, Some(fusion), None)
            if valid_mode(&manifest.permission_mode)
                && fusion.protocol == 1
                && fusion.sidekick.as_ref().is_none_or(|sidekick| {
                    valid_opaque(&sidekick.session_id)
                        && valid_opaque(&sidekick.native_id)
                        && sidekick.native_id != manifest.native_id
                        && valid_mode(&sidekick.permission_mode)
                }) =>
        {
            None
        }
        (native_work::MANIFEST_VERSION, None, Some(producer))
            if producer.supports_layout()
                && producer.checkpoint_filename(&manifest.native_id).is_some() =>
        {
            let permission = native_work::Permission::parse(&manifest.permission_mode)
                .ok_or(WorkWireError::Protocol)?;
            Some(NativeRoute::from_manifest(producer, permission))
        }
        _ => return Err(WorkWireError::Protocol),
    };
    let mut ids = BTreeSet::new();
    if !valid_opaque(&manifest.native_id)
        || !paths_valid(manifest.files.iter().map(|file| file.path.as_str()))
        || !paths_valid(
            manifest
                .attachments
                .iter()
                .map(|attachment| attachment.path.as_str()),
        )
        || manifest
            .attachments
            .iter()
            .any(|attachment| attachment.id.is_empty() || !ids.insert(attachment.id.as_str()))
    {
        return Err(WorkWireError::Protocol);
    }
    Ok(native)
}

/// Portable, relative and free of case-insensitive file/directory conflicts.
fn paths_valid<'a>(paths: impl Iterator<Item = &'a str>) -> bool {
    let mut seen: BTreeMap<String, (&str, bool)> = BTreeMap::new();
    for path in paths {
        if !portable_path(path) {
            return false;
        }
        let (mut parent, mut file) = (path, true);
        loop {
            if let Some((earlier, earlier_file)) =
                seen.insert(parent.to_lowercase(), (parent, file))
                && (file || earlier_file || earlier != parent)
            {
                return false;
            }
            let Some((next, _)) = parent.rsplit_once('/') else {
                break;
            };
            (parent, file) = (next, false);
        }
    }
    true
}

fn portable_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|component| {
            let head = component
                .split(['.', ' '])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let reserved = matches!(
                head.as_str(),
                "con" | "conin$" | "conout$" | "prn" | "aux" | "nul"
            ) || ["com", "lpt"].iter().any(|prefix| {
                head.strip_prefix(prefix).is_some_and(|number| {
                    matches!(
                        number,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
            !component.is_empty()
                && component != "."
                && component != ".."
                && !component.eq_ignore_ascii_case(".git")
                && !reserved
                && !head.strip_prefix("git~").is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                })
                && !component.ends_with(['.', ' '])
                && !component
                    .chars()
                    .any(|ch| ch.is_control() || "\\:<>\"|?*".contains(ch))
        })
}

pub(super) async fn receive(
    channel: &mut WorkChannel<'_>,
    offer: &Handover,
    manifest_bytes: &[u8],
    expected_objects: &BTreeMap<String, u64>,
    private_root: &Path,
) -> Result<PathBuf, WorkWireError> {
    let root = fs::canonicalize(private_root).await?;
    let inbox = direct_directory(&root, "inbox").await?;
    let staging = direct_directory(&inbox, &offer.id.text()).await?;
    let objects = direct_directory(&staging, "objects").await?;
    let mut needed = Vec::new();
    for (hash, size) in expected_objects {
        if !stored_file(&objects.join(hash), hash, *size).await? {
            needed.push(hash.clone());
        }
    }
    let message = Message::Needs {
        objects: Vec::new(),
        last: false,
    };
    let overhead = serde_json::to_vec(&message)
        .map_err(|_| WorkWireError::Protocol)?
        .len();
    // SHA-256 hex digests are ASCII and add only two quotes and a comma.
    let per_document = (MAX_API_BODY - overhead) / (2 * Sha256::output_size() + 3);
    let mut batches = needed.chunks(per_document).peekable();
    while let Some(batch) = batches.next() {
        channel
            .send(Message::Needs {
                objects: batch.to_vec(),
                last: batches.peek().is_none(),
            })
            .await?;
    }
    if needed.is_empty() {
        channel
            .send(Message::Needs {
                objects: Vec::new(),
                last: true,
            })
            .await?;
    }
    for hash in needed {
        receive_object(channel, &objects, &hash, expected_objects[&hash]).await?;
    }
    let digest = hex_digest(offer.manifest_sha256);
    let manifest = staging.join("manifest.json");
    if !stored_file(&manifest, &digest, manifest_bytes.len() as u64).await? {
        let (mut file, temporary) = new_temporary(&staging)?;
        file.write_all(manifest_bytes).await?;
        publish(file, temporary, &manifest).await?;
    }
    sync_directory(&objects).await?;
    sync_directory(&staging).await?;
    sync_directory(&inbox).await?;
    sync_directory(&root).await?;
    Ok(staging)
}

async fn receive_object(
    channel: &mut WorkChannel<'_>,
    directory: &Path,
    expected: &str,
    size: u64,
) -> Result<(), WorkWireError> {
    let (mut file, temporary) = new_temporary(directory)?;
    let mut hash = Sha256::new();
    let mut remaining = size;
    while remaining > 0 {
        let Message::Chunk { sha256, data } = channel.receive().await? else {
            return Err(WorkWireError::Protocol);
        };
        let bytes = BASE64.decode(data).map_err(|_| WorkWireError::Protocol)?;
        if sha256 != expected || bytes.is_empty() || bytes.len() as u64 > remaining {
            return Err(WorkWireError::Protocol);
        }
        hash.update(&bytes);
        file.write_all(&bytes).await?;
        remaining -= bytes.len() as u64;
    }
    if format!("{:x}", hash.finalize()) != expected {
        return Err(WorkWireError::Protocol);
    }
    publish(file, temporary, &directory.join(expected)).await?;
    Ok(())
}

async fn direct_directory(root: &Path, name: &str) -> Result<PathBuf, WorkWireError> {
    let path = root.join(name);
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    match builder.create(&path).await {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    if !fs::symlink_metadata(&path).await?.is_dir() || fs::canonicalize(&path).await? != path {
        return Err(WorkWireError::Protocol);
    }
    Ok(path)
}

pub(super) async fn stored_file(path: &Path, hash: &str, size: u64) -> Result<bool, WorkWireError> {
    match fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_file() && metadata.len() == size => {}
        Ok(_) => return Err(WorkWireError::Protocol),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    let mut file = File::open(path).await?;
    let mut state = Sha256::new();
    let mut remaining = size;
    // Rust's default read buffer size. Network chunks use the protocol limit.
    let mut buffer = [0u8; 8 * 1024];
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count]).await?;
        state.update(&buffer[..count]);
        remaining -= count as u64;
    }
    if file.read(&mut buffer[..1]).await? != 0 || format!("{:x}", state.finalize()) != hash {
        return Err(WorkWireError::Protocol);
    }
    Ok(true)
}

fn new_temporary(directory: &Path) -> Result<(File, tempfile::TempPath), io::Error> {
    let (file, path) = tempfile::NamedTempFile::new_in(directory)?.into_parts();
    Ok((File::from_std(file), path))
}

async fn publish(mut file: File, temporary: tempfile::TempPath, path: &Path) -> io::Result<()> {
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    temporary
        .persist_noclobber(path)
        .map_err(|error| error.error)
}

async fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path).await?.sync_all().await?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn hex_digest(digest: [u8; 32]) -> String {
    digest
        .into_iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

use super::mode::FusionHeader;
use super::*;
use crate::git::WORKTREE_ADD_TIMEOUT;
use crate::git::runner::run_contained;
use serde::Deserialize;
use uuid::{Uuid, Version};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    transfer_id: String,
    manifest_sha256: String,
    native_id: String,
    native_path: PathBuf,
    project_path: PathBuf,
    attachments: Vec<ReceiptAttachment>,
    /// Absent only in receipts written by a package that predates version 2.
    #[serde(default)]
    permission_mode: Option<String>,
    /// Present only in the receipt of a version 3 manifest.
    #[serde(default)]
    fusion: Option<ReceiptFusion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptFusion {
    journal_path: PathBuf,
    sidekick: Option<ReceiptSidekick>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptSidekick {
    session_id: String,
    native_id: String,
    native_path: PathBuf,
    permission_mode: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptAttachment {
    id: String,
    path: PathBuf,
}

pub(super) async fn run(
    node: &Path,
    cli: &Path,
    private_root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
) -> Result<PreparedCheckpoint, CheckpointError> {
    let id = Uuid::parse_str(transfer_id).map_err(|_| CheckpointError::Invalid)?;
    if id.hyphenated().to_string() != transfer_id
        || id.get_version() != Some(Version::Random)
        || id.get_variant() != uuid::Variant::RFC4122
    {
        return Err(CheckpointError::Invalid);
    }
    let expected = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let root = fs::canonicalize(private_root)?;
    // The mode comes from the manifest the signed digest names, read before
    // anything runs. The package receipt may only confirm it.
    let manifest = regular_path(
        &root.join("inbox").join(transfer_id).join("manifest.json"),
        false,
    )?;
    let bytes = fs::read(&manifest)?;
    let header = parse_header_checked(&bytes, &digest)?;
    if header.native.is_some() {
        return Err(CheckpointError::Invalid);
    }
    let environment =
        crate::script_runner::script_environment(&crate::search_path::host_environment());
    let output = run_contained(
        &plain_path(node),
        GitRequest {
            cwd: &root,
            args: vec![
                plain_path(cli).into_os_string(),
                "transfer".into(),
                "prepare".into(),
                "--root".into(),
                plain_path(&root).into_os_string(),
                "--id".into(),
                transfer_id.into(),
                "--manifest-sha256".into(),
                expected.clone().into(),
            ],
            stdin: &[],
            stdout_limit: STATUS_OUTPUT_LIMIT,
            timeout: WORKTREE_ADD_TIMEOUT,
            access: GitAccess::Read,
        },
        &environment,
    )
    .await
    .map_err(|_| CheckpointError::Preparation)?;
    if !output.success() {
        return Err(CheckpointError::Preparation);
    }
    verify_receipt(&root, transfer_id, digest, header, &output.stdout)
}

/// Confirms what the package printed against the signed manifest header and
/// the private root. Nothing the package says is trusted by itself.
pub(super) fn verify_receipt(
    root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
    header: super::mode::ManifestHeader,
    stdout: &[u8],
) -> Result<PreparedCheckpoint, CheckpointError> {
    let expected = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let (version, permission_mode) = (header.version, header.permission_mode);
    let receipt: Receipt = serde_json::from_slice(stdout)?;
    if receipt.transfer_id != transfer_id
        || receipt.manifest_sha256 != expected
        || !valid_opaque(&receipt.native_id)
        || match receipt.permission_mode.as_deref() {
            Some(text) => PermissionMode::parse(text) != Some(permission_mode),
            None => version != LEGACY_MANIFEST_VERSION,
        }
        // A pair receipt exists exactly when the signed manifest is version 3,
        // and then the lead session is the one the manifest names.
        || (version == FUSION_MANIFEST_VERSION) != receipt.fusion.is_some()
        || header
            .native_id
            .as_deref()
            .is_some_and(|signed| signed != receipt.native_id)
    {
        return Err(CheckpointError::Invalid);
    }
    let project_path = regular_path(&receipt.project_path, true)?;
    let native_path = regular_path(&receipt.native_path, false)?;
    let handover = root.join("work").join(transfer_id);
    let stage = project_path.parent().ok_or(CheckpointError::Invalid)?;
    if stage.parent() != Some(handover.as_path())
        || !stage
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("stage-"))
        || stage.join("project") != project_path
        || native_path.parent() != Some(stage.join("sessions").as_path())
        || native_path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
    {
        return Err(CheckpointError::Invalid);
    }
    let attachments_root = stage.join("attachments");
    let mut attachments = Vec::with_capacity(receipt.attachments.len());
    let mut ids = std::collections::BTreeSet::new();
    for attachment in receipt.attachments {
        let path = regular_path(&attachment.path, false)?;
        if !path.starts_with(&attachments_root)
            || !valid_opaque(&attachment.id)
            || !ids.insert(attachment.id.clone())
        {
            return Err(CheckpointError::Invalid);
        }
        attachments.push(PreparedAttachment {
            id: attachment.id,
            path,
        });
    }
    let fusion = match (header.fusion, receipt.fusion) {
        (Some(signed), Some(receipt)) => Some(prepared_fusion(stage, &signed, receipt)?),
        (None, None) => None,
        _ => return Err(CheckpointError::Invalid),
    };
    Ok(PreparedCheckpoint {
        native_id: receipt.native_id,
        native_path,
        project_path,
        attachments,
        manifest_sha256: digest,
        permission_mode,
        fusion,
        native: None,
    })
}

/// Confirms the package receipt against the signed pair section. Every path
/// must be a regular file at its fixed place under this attempt's `fusion`
/// directory, and the journal is hashed again against the signed descriptor.
fn prepared_fusion(
    stage: &Path,
    signed: &FusionHeader,
    receipt: ReceiptFusion,
) -> Result<PreparedFusion, CheckpointError> {
    let directory = stage.join("fusion");
    let journal = regular_path(&receipt.journal_path, false)?;
    if journal != directory.join("journal.jsonl") {
        return Err(CheckpointError::Invalid);
    }
    let (object, _) = describe_file(&journal, &mut io::sink())?;
    if object.sha256 != signed.journal.sha256 || object.size != signed.journal.size {
        return Err(CheckpointError::Invalid);
    }
    let sidekick = match (&signed.sidekick, receipt.sidekick) {
        (Some(signed), Some(receipt)) => {
            let native_path = regular_path(&receipt.native_path, false)?;
            let mode = PermissionMode::parse(&signed.permission_mode);
            if receipt.session_id != signed.session_id
                || receipt.native_id != signed.native_id
                || !valid_opaque(&receipt.session_id)
                || !valid_opaque(&receipt.native_id)
                || mode.is_none()
                || PermissionMode::parse(&receipt.permission_mode) != mode
                || native_path.parent() != Some(directory.join("sidekick-sessions").as_path())
                || native_path
                    .extension()
                    .is_none_or(|extension| extension != "jsonl")
            {
                return Err(CheckpointError::Invalid);
            }
            Some(PreparedFusionSidekick {
                session_id: receipt.session_id,
                native_id: receipt.native_id,
                native_path,
                permission_mode: mode.ok_or(CheckpointError::Invalid)?,
            })
        }
        (None, None) => None,
        _ => return Err(CheckpointError::Invalid),
    };
    Ok(PreparedFusion { journal, sidekick })
}

pub(super) fn parse_header_checked(
    manifest: &[u8],
    digest: &[u8; 32],
) -> Result<super::mode::ManifestHeader, CheckpointError> {
    if <[u8; 32]>::from(sha2::Sha256::digest(manifest)) != *digest {
        return Err(CheckpointError::Invalid);
    }
    super::mode::parse_manifest(manifest)
}

pub(super) fn regular_path(path: &Path, directory: bool) -> Result<PathBuf, CheckpointError> {
    if !path.is_absolute() {
        return Err(CheckpointError::Invalid);
    }
    let metadata = fs::symlink_metadata(path)?;
    let canonical = fs::canonicalize(path)?;
    if reparse(&metadata)
        || (if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        })
        || plain_path(&canonical) != plain_path(path)
    {
        return Err(CheckpointError::Invalid);
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use sha2::Sha256;

    const ID: &str = "60587afb-852b-4c0e-a374-bf9d6b9977ea";
    const JOURNAL: &[u8] = b"{\"type\":\"pair\"}\n";

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        stage: PathBuf,
        digest: [u8; 32],
        header: Value,
        receipt: Value,
    }

    fn object(bytes: &[u8]) -> Value {
        json!({"sha256": format!("{:x}", Sha256::digest(bytes)), "size": bytes.len()})
    }

    /// A prepared attempt as the package leaves it, plus the signed manifest.
    fn fixture(version: u8, sidekick: bool) -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        // `run` canonicalizes the private root; on Windows that is the verbatim form.
        let root = fs::canonicalize(temp.path()).unwrap();
        let stage = root.join("work").join(ID).join("stage-1");
        for directory in [
            "project",
            "sessions",
            "attachments",
            "fusion/sidekick-sessions",
        ] {
            fs::create_dir_all(stage.join(directory)).unwrap();
        }
        fs::write(stage.join("sessions/lead.jsonl"), b"lead\n").unwrap();
        fs::write(stage.join("fusion/journal.jsonl"), JOURNAL).unwrap();
        fs::write(stage.join("fusion/sidekick-sessions/side.jsonl"), b"side\n").unwrap();
        let mut header = json!({"version": version, "nativeId": "lead-1"});
        let mut receipt = json!({
            "transferId": ID, "nativeId": "lead-1", "attachments": [],
            "nativePath": stage.join("sessions/lead.jsonl"), "projectPath": stage.join("project"),
        });
        if version >= 2 {
            header["permissionMode"] = json!("native");
            receipt["permissionMode"] = json!("native");
        }
        if version == 3 {
            header["fusion"] = json!({
                "protocol": 1, "journal": object(JOURNAL),
                "sidekick": sidekick.then(|| json!({
                    "sessionId": "side-session", "nativeId": "side-1", "permissionMode": "read-only",
                    "checkpoint": object(b"side\n"),
                })),
            });
            receipt["fusion"] = json!({
                "journalPath": stage.join("fusion/journal.jsonl"),
                "sidekick": sidekick.then(|| json!({
                    "sessionId": "side-session", "nativeId": "side-1", "permissionMode": "read-only",
                    "nativePath": stage.join("fusion/sidekick-sessions/side.jsonl"),
                })),
            });
        }
        let bytes = header.to_string();
        let digest: [u8; 32] = Sha256::digest(bytes.as_bytes()).into();
        receipt["manifestSha256"] = json!(
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        Fixture {
            _temp: temp,
            root,
            stage,
            digest,
            header,
            receipt,
        }
    }

    fn verify(fixture: &Fixture, receipt: &Value) -> Result<PreparedCheckpoint, CheckpointError> {
        let bytes = fixture.header.to_string();
        let header = parse_header_checked(bytes.as_bytes(), &fixture.digest)?;
        verify_receipt(
            &fixture.root,
            ID,
            fixture.digest,
            header,
            receipt.to_string().as_bytes(),
        )
    }

    #[test]
    fn a_signed_pair_receipt_yields_both_native_histories_and_the_exact_journal() {
        for sidekick in [true, false] {
            let fixture = fixture(3, sidekick);
            let prepared = verify(&fixture, &fixture.receipt).unwrap();
            let fusion = prepared.fusion.expect("version 3 carries a pair");
            assert_eq!(prepared.permission_mode, PermissionMode::Native);
            assert_eq!(
                prepared.native_path,
                fixture.stage.join("sessions/lead.jsonl")
            );
            assert_eq!(fs::read(&fusion.journal).unwrap(), JOURNAL);
            match fusion.sidekick {
                Some(side) => {
                    assert!(sidekick);
                    assert_eq!(side.session_id, "side-session");
                    assert_eq!(side.native_id, "side-1");
                    assert_eq!(side.permission_mode, PermissionMode::ReadOnly);
                    assert_eq!(
                        side.native_path,
                        fixture.stage.join("fusion/sidekick-sessions/side.jsonl")
                    );
                    assert_ne!(side.native_path, prepared.native_path);
                }
                None => assert!(!sidekick),
            }
        }
    }

    #[test]
    fn legacy_receipts_keep_working_and_carry_no_pair() {
        for version in [1, 2] {
            let fixture = fixture(version, false);
            let prepared = verify(&fixture, &fixture.receipt).unwrap();
            assert!(prepared.fusion.is_none());
            assert_eq!(
                prepared.permission_mode,
                if version == 1 {
                    PermissionMode::ReadOnly
                } else {
                    PermissionMode::Native
                }
            );
            // A pair in a legacy receipt is not what the signed manifest named.
            let mut smuggled = fixture.receipt.clone();
            smuggled["fusion"] = json!({
                "journalPath": fixture.stage.join("fusion/journal.jsonl"), "sidekick": null
            });
            assert!(verify(&fixture, &smuggled).is_err());
        }
    }

    #[test]
    fn a_pair_receipt_that_disagrees_with_the_signed_manifest_is_refused() {
        let base = fixture(3, true);
        let stage = base.stage.clone();
        let lead_dir = stage.join("sessions/side.jsonl");
        fs::write(&lead_dir, b"side\n").unwrap();
        let misplaced = stage.join("project/journal.jsonl");
        fs::write(&misplaced, JOURNAL).unwrap();
        type Change = Box<dyn Fn(&mut Value)>;
        let cases: Vec<(&str, Change)> = vec![
            (
                "pair removed",
                Box::new(|r| {
                    r.as_object_mut().unwrap().remove("fusion");
                }),
            ),
            ("pair nulled", Box::new(|r| r["fusion"] = Value::Null)),
            (
                "sidekick dropped",
                Box::new(|r| r["fusion"]["sidekick"] = Value::Null),
            ),
            (
                "session id",
                Box::new(|r| r["fusion"]["sidekick"]["sessionId"] = json!("other")),
            ),
            (
                "native id",
                Box::new(|r| r["fusion"]["sidekick"]["nativeId"] = json!("lead-1")),
            ),
            (
                "sidekick mode",
                Box::new(|r| r["fusion"]["sidekick"]["permissionMode"] = json!("full-access")),
            ),
            ("lead id", Box::new(|r| r["nativeId"] = json!("side-1"))),
            (
                "unknown pair field",
                Box::new(|r| r["fusion"]["extra"] = json!(1)),
            ),
            (
                "unknown sidekick field",
                Box::new(|r| r["fusion"]["sidekick"]["extra"] = json!(1)),
            ),
            (
                "sidekick in the lead directory",
                Box::new(move |r| r["fusion"]["sidekick"]["nativePath"] = json!(lead_dir)),
            ),
            (
                "journal outside the pair directory",
                Box::new(move |r| r["fusion"]["journalPath"] = json!(misplaced)),
            ),
            (
                "relative journal",
                Box::new(|r| r["fusion"]["journalPath"] = json!("fusion/journal.jsonl")),
            ),
            (
                "journal is a directory",
                Box::new(move |r| r["fusion"]["journalPath"] = json!(stage.join("fusion"))),
            ),
        ];
        for (name, change) in cases {
            let mut receipt = base.receipt.clone();
            change(&mut receipt);
            assert!(verify(&base, &receipt).is_err(), "{name}");
        }
    }

    #[test]
    fn a_journal_that_does_not_match_the_signed_hash_is_refused() {
        let fixture = fixture(3, true);
        fs::write(
            fixture.stage.join("fusion/journal.jsonl"),
            b"{\"type\":\"forged\"}\n",
        )
        .unwrap();
        assert!(matches!(
            verify(&fixture, &fixture.receipt),
            Err(CheckpointError::Invalid)
        ));
        let fixture = self::fixture(3, true);
        let mut longer = JOURNAL.to_vec();
        longer.push(b'\n');
        fs::write(fixture.stage.join("fusion/journal.jsonl"), longer).unwrap();
        assert!(verify(&fixture, &fixture.receipt).is_err());
    }

    #[test]
    fn a_manifest_that_does_not_match_the_signed_digest_is_never_parsed() {
        let fixture = fixture(3, true);
        let mut forged = fixture.header.clone();
        forged["fusion"]["sidekick"] = Value::Null;
        assert!(parse_header_checked(forged.to_string().as_bytes(), &fixture.digest).is_err());
    }
}

use super::*;
use crate::testing::{EXECUTION_HOST_ID, FakeNano};
use piui_remote_host::identity::IdentityKey;
use piui_remote_host::ids::HostId;
use piui_remote_host::tls::PeerKeyPolicy;
use serde_json::json;

use crate::execution_hosts::ChannelPurpose;

// A -> B -> A over the actual dev server (opt-in: needs Node, see the module).
mod dev_relay;
// The pair (version 3) transport and its capability proof.
mod fusion;

#[tokio::test]
async fn moves_verified_objects_and_ownership_between_pinned_peers() {
    handover(true, None).await;
}

#[tokio::test]
async fn lost_activation_acknowledgement_leaves_the_source_fenced() {
    handover(false, None).await;
}

#[tokio::test]
#[ignore = "set PIUI_TEST_NANO_CLI to the installed package's cli.js"]
async fn real_nano_harness_prepares_git_received_over_the_relay() {
    let cli = PathBuf::from(std::env::var_os("PIUI_TEST_NANO_CLI").unwrap());
    assert!(cli.is_absolute() && cli.is_file());
    handover(true, Some(cli)).await;
}

async fn handover(confirm_activation: bool, cli: Option<PathBuf>) {
    // Two actual TCP SSE + POST paths. FakeNano routes only TLS ciphertext.
    let source_server = FakeNano::start().await;
    let target_server = FakeNano::start().await;
    source_server.connect_execution_hosts(&target_server);
    let (source_account, _) = source_server.signed_in().await;
    let (target_account, _) = target_server.signed_in().await;
    let source_relay = ExecutionHostRelay::new(&source_account, false).unwrap();
    let target_relay = ExecutionHostRelay::new(&target_account, false).unwrap();
    let mut source_events = source_relay.stream().await.unwrap();
    let mut target_events = target_relay.stream().await.unwrap();
    assert!(matches!(
        source_events.next().await,
        Ok(RelayEvent::Ready { .. })
    ));
    assert!(matches!(
        target_events.next().await,
        Ok(RelayEvent::Ready { .. })
    ));
    let source_key = IdentityKey::generate().unwrap();
    let target_key = IdentityKey::generate().unwrap();
    let grant = GrantId::generate().unwrap();
    let host = HostId::parse(EXECUTION_HOST_ID).unwrap();
    let source_root = tempfile::tempdir().unwrap();
    let target_root = tempfile::tempdir().unwrap();
    let source_path = source_root.path();
    let target_path = target_root.path();
    let mut source_owner =
        OwnershipStore::open(&source_path.join("owner.sqlite"), &source_key).unwrap();
    let mut target_owner =
        OwnershipStore::open(&target_path.join("owner.sqlite"), &target_key).unwrap();
    let work = source_owner.create_work().unwrap();
    let contents = b"fixture: unpushed work and conversation"
        .repeat(MAX_API_BODY / b"fixture: unpushed work and conversation".len());
    let hash = format!("{:x}", Sha256::digest(&contents));
    let manifest = if cli.is_some() {
        real_source(source_path, &contents).await
    } else {
        synthetic_source(source_path, &contents, &hash, confirm_activation).await
    };
    let digest = Sha256::digest(&manifest).into();
    let offer = source_owner
        .offer(&work, target_key.spki(), digest)
        .unwrap();
    assert!(!source_owner.can_execute(&work).unwrap());
    assert!(!target_owner.can_execute(&work).unwrap());

    let source = async {
        let id = source_relay
            .open_channel(
                &host,
                ChannelPurpose::Grant {
                    grant_id: grant.clone(),
                },
            )
            .await
            .unwrap();
        let mut channel = HostChannel::controller(
            id,
            &source_key,
            PeerKeyPolicy::Pinned(target_key.spki().clone()),
        )
        .unwrap();
        channel
            .wait_for_handshake(&source_relay, &mut source_events, &mut |_| {})
            .await
            .unwrap();
        let mut on_other_event = |_| {};
        let mut channel = WorkChannel::new(
            channel,
            &source_relay,
            &mut source_events,
            grant.clone(),
            &mut on_other_event,
        )
        .unwrap();
        let ready = channel
            .stage_on_peer(&mut source_owner, &offer, source_path)
            .await
            .unwrap();
        channel
            .release_after_stop(&mut source_owner, &offer, &ready)
            .await
    };
    let target = async {
        let RelayEvent::ChannelOpen {
            channel_id,
            purpose: ChannelPurpose::Grant { grant_id },
            ..
        } = target_events.next().await.unwrap()
        else {
            panic!("transfer channel")
        };
        assert_eq!(grant_id, grant);
        let mut channel = HostChannel::target(
            channel_id,
            &target_key,
            PeerKeyPolicy::Pinned(source_key.spki().clone()),
        )
        .unwrap();
        channel
            .wait_for_handshake(&target_relay, &mut target_events, &mut |_| {})
            .await
            .unwrap();
        let mut on_other_event = |_| {};
        let mut channel = WorkChannel::new(
            channel,
            &target_relay,
            &mut target_events,
            grant_id,
            &mut on_other_event,
        )
        .unwrap();
        let IncomingWork::Offer(incoming) = channel.receive_offer(&mut target_owner).await.unwrap()
        else {
            panic!("offer")
        };
        assert_eq!(incoming.handover(), &offer);
        assert!(!target_path.join("inbox").exists());
        let stage = channel
            .receive_checkpoint(&incoming, target_path)
            .await
            .unwrap();
        assert_eq!(
            fs::read(stage.join("objects").join(&hash)).await.unwrap(),
            contents
        );
        assert_eq!(
            fs::read(stage.join("manifest.json")).await.unwrap(),
            manifest
        );
        assert!(!target_owner.can_execute(&work).unwrap());
        if let Some(cli) = &cli {
            verify_native_prepare(cli, target_path, &offer, &contents).await;
        }
        assert_eq!(
            channel
                .accept_from_peer(&mut target_owner, &incoming, digest)
                .await
                .unwrap(),
            Activation::Accepted
        );
        assert!(target_owner.owns_received(&offer).unwrap());
        if confirm_activation {
            channel
                .acknowledge_active(&mut target_owner, &incoming)
                .await
                .unwrap();
        } else {
            channel.close().await.unwrap();
        }
    };
    let (source_result, ()) = tokio::time::timeout(crate::net::API_TIMEOUT, async {
        tokio::join!(source, target)
    })
    .await
    .unwrap();
    assert_eq!(source_result.is_ok(), confirm_activation);
    drop(source_owner);
    drop(target_owner);
    let mut source_owner =
        OwnershipStore::open(&source_path.join("owner.sqlite"), &source_key).unwrap();
    let mut target_owner =
        OwnershipStore::open(&target_path.join("owner.sqlite"), &target_key).unwrap();
    assert!(!source_owner.can_execute(&work).unwrap());
    assert!(source_owner.cancel_outgoing(&offer).is_err());
    assert!(target_owner.can_execute(&work).unwrap());
    let recovered = OwnershipStore::recover_generation_at(
        &source_path.join("owner.sqlite"),
        source_key.spki(),
        &work,
        offer.generation,
    )
    .unwrap()
    .expect("recover this exact sent offer");
    assert_eq!(recovered.activated, confirm_activation);
    if !confirm_activation {
        // The receiver has restarted after accepting a release whose Active
        // was lost. Only the byte-for-byte accepted offer can resume it.
        assert!(target_owner.owns_received(&offer).unwrap());
        let mut other = offer.clone();
        other.manifest_sha256 = [3; 32];
        assert!(!target_owner.owns_received(&other).unwrap());
        let ready = target_owner
            .prepare(&offer, source_key.spki(), digest, &[])
            .unwrap();
        let release = source_owner.release_after_stop(&offer, &ready).unwrap();
        assert_eq!(
            target_owner.accept(&release, source_key.spki()).unwrap(),
            Activation::AlreadyAccepted
        );
        source_owner
            .acknowledge_activation(&offer, target_key.spki())
            .unwrap();
    }
}

async fn synthetic_source(root: &Path, contents: &[u8], sha256: &str, many_files: bool) -> Vec<u8> {
    let mut files = Vec::new();
    if many_files {
        let descriptor = |index: usize| {
            json!({
                "path": format!("verified-fixture/path-{index:08}.txt"), "sha256": sha256, "size": contents.len()
            })
        };
        // Exceed the per-document cap with distinct paths sharing a digest.
        let count = MAX_API_BODY / descriptor(0).to_string().len() + 1;
        files.extend((0..count).map(descriptor));
    }
    let manifest = serde_json::to_vec(&json!({
        "version": 1,
        "checkpoint": { "size": contents.len(), "sha256": sha256 },
        "files": files,
        "attachments": [{ "id": "fixture", "path": "report.bin", "size": contents.len(), "sha256": sha256 }]
    })).unwrap();
    if many_files {
        assert!(manifest.len() > MAX_API_BODY);
    }
    fs::create_dir(root.join("objects")).await.unwrap();
    fs::write(root.join("objects").join(sha256), contents)
        .await
        .unwrap();
    fs::write(root.join("manifest.json"), &manifest)
        .await
        .unwrap();
    manifest
}

fn git(path: &Path, args: &[&str]) -> Vec<u8> {
    let result = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args([
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "user.name=Nano Fixture",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

async fn real_source(root: &Path, contents: &[u8]) -> Vec<u8> {
    use piui_runtime::git::GitRunner;
    use piui_runtime::work_checkpoint::{AttachmentSource, capture_git_work};

    let original = tempfile::tempdir().unwrap();
    let cwd = original.path().join("project");
    let hooks = original.path().join("hooks");
    fs::create_dir(&cwd).await.unwrap();
    fs::create_dir(&hooks).await.unwrap();
    git(&cwd, &["init", "-b", "private-branch"]);
    fs::write(cwd.join("file.txt"), b"committed").await.unwrap();
    git(&cwd, &["add", "file.txt"]);
    git(&cwd, &["commit", "-m", "Unpublished initial commit"]);
    fs::write(cwd.join("file.txt"), b"index").await.unwrap();
    git(&cwd, &["add", "file.txt"]);
    fs::write(cwd.join("file.txt"), b"worktree").await.unwrap();
    let history = original.path().join("session.jsonl");
    let native_id = "01992858-7a9b-7b51-8262-430a9956ea75";
    let timestamp = "2026-01-01T00:00:00.000Z";
    fs::write(&history, format!("{}\n{}\n", json!({
        "type": "session", "version": 3, "id": native_id, "timestamp": timestamp, "cwd": cwd,
    }), json!({
        "type": "message", "id": "deaf1000", "parentId": null, "timestamp": timestamp,
        "message": {"role": "user", "timestamp": 1767225600000u64, "content": [{"type": "text", "text": "Continue this work."}]}
    }))).await.unwrap();
    let report = original.path().join("report.bin");
    fs::write(&report, contents).await.unwrap();
    let attachments = [AttachmentSource {
        id: "fixture",
        path: "report.bin",
        source: &report,
    }];
    capture_git_work(
        &GitRunner::resolve(hooks).unwrap(),
        &cwd,
        native_id,
        &history,
        &attachments,
        root,
    )
    .await
    .unwrap();
    original.close().unwrap();
    assert!(!cwd.exists(), "the original host workspace is unavailable");
    fs::read(root.join("manifest.json")).await.unwrap()
}

async fn verify_native_prepare(cli: &Path, root: &Path, offer: &Handover, contents: &[u8]) {
    if let Some(cache) = std::env::var_os("PIUI_TEST_NANO_BUNDLE_CACHE") {
        let prepared = piui_runtime::work_checkpoint::prepare_bundled_checkpoint(
            &PathBuf::from(cache),
            root,
            &offer.id.text(),
            offer.manifest_sha256,
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read(prepared.project_path.join("file.txt"))
                .await
                .unwrap(),
            b"worktree"
        );
        assert_eq!(
            git(&prepared.project_path, &["show", ":file.txt"]),
            b"index"
        );
        assert!(
            fs::read_to_string(&prepared.native_path)
                .await
                .unwrap()
                .contains("Continue this work.")
        );
        assert_eq!(
            fs::read(&prepared.attachments[0].path).await.unwrap(),
            contents
        );
        return;
    }
    let program = tokio::process::Command::new("node")
        .arg(cli)
        .args(["transfer", "prepare", "--root"])
        .arg(root)
        .args(["--id", &offer.id.text(), "--manifest-sha256"])
        .arg(
            offer
                .manifest_sha256
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
        )
        .output()
        .await
        .unwrap();
    assert!(
        program.status.success(),
        "{}",
        String::from_utf8_lossy(&program.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&program.stdout).unwrap();
    let project = PathBuf::from(receipt["projectPath"].as_str().unwrap());
    assert_eq!(
        fs::read(project.join("file.txt")).await.unwrap(),
        b"worktree"
    );
    assert_eq!(git(&project, &["show", ":file.txt"]), b"index");
    assert_eq!(
        git(&project, &["symbolic-ref", "HEAD"]),
        b"refs/heads/private-branch\n"
    );
    let native = fs::read_to_string(receipt["nativePath"].as_str().unwrap())
        .await
        .unwrap();
    assert!(native.contains("Continue this work."));
    assert_eq!(
        fs::read(receipt["attachments"][0]["path"].as_str().unwrap())
            .await
            .unwrap(),
        contents
    );
}

#[test]
fn hashes_bind_manifest_and_disallow_names_as_object_digests() {
    let missing = json!({
        "version": 1,
        "checkpoint": { "sha256": "../file", "size": 0 },
        "files": [],
        "attachments": []
    })
    .to_string();
    let digest = Sha256::digest(&missing).into();
    assert!(inbox::object_list(missing.as_bytes(), &digest).is_err());
    let hash = format!("{:x}", Sha256::digest(b"x"));
    let conflict = missing.replace("../file", &hash);
    assert!(inbox::object_list(conflict.as_bytes(), &digest).is_err());
    let unbound = json!({
        "version": 1,
        "checkpoint": { "sha256": hash, "size": 1 },
        "files": [{ "sha256": hash, "size": 2 }],
        "attachments": []
    })
    .to_string();
    assert!(inbox::object_list(unbound.as_bytes(), &Sha256::digest(&unbound).into()).is_err());
}

#[test]
fn manifest_version_and_permission_mode_gate_the_object_list() {
    let hash = format!("{:x}", Sha256::digest(b"x"));
    let list = |fields: serde_json::Value| {
        let mut manifest = json!({
            "checkpoint": { "sha256": hash, "size": 1 }, "files": [], "attachments": []
        });
        manifest
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let text = manifest.to_string();
        inbox::object_list(text.as_bytes(), &Sha256::digest(&text).into())
    };
    // Legacy version 1 is read-only and has no mode key.
    assert!(list(json!({ "version": 1 })).is_ok());
    for mode in ["read-only", "native", "full-access"] {
        assert!(
            list(json!({ "version": 2, "permissionMode": mode })).is_ok(),
            "{mode}"
        );
    }
    for refused in [
        json!({ "version": 0 }),
        json!({ "version": 3, "permissionMode": "native" }),
        json!({ "version": 2 }),
        json!({ "version": 2, "permissionMode": null }),
        json!({ "version": 2, "permissionMode": "Native" }),
        json!({ "version": 2, "permissionMode": "workspace-write" }),
        json!({ "version": 2, "permissionMode": ["native"] }),
        json!({ "version": 1, "permissionMode": "native" }),
        json!({ "version": 1, "permissionMode": "read-only" }),
        json!({ "version": 1, "permissionMode": null }),
    ] {
        assert!(list(refused.clone()).is_err(), "{refused}");
    }
    // The signed digest binds the mode: a manifest edited to another mode is refused.
    let native = json!({
        "version": 2, "permissionMode": "native",
        "checkpoint": { "sha256": hash, "size": 1 }, "files": [], "attachments": []
    })
    .to_string();
    let digest = Sha256::digest(&native).into();
    assert!(inbox::object_list(native.as_bytes(), &digest).is_ok());
    let upgraded = native.replace("native", "full-access");
    assert!(inbox::object_list(upgraded.as_bytes(), &digest).is_err());
}

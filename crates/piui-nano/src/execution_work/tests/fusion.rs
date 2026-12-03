//! Version 3 (Nano Fusion pair) transport: the capability proof of one channel,
//! the strict manifest, and the unchanged legacy paths.

use super::*;
use piui_remote_host::work_transfer::WorkId;
use tempfile::TempDir;

const LEAD_ID: &str = "01992858-7a9b-7b51-8262-430a9956ea75";
const SIDEKICK_ID: &str = "01992858-7a9b-7b51-8262-430a9956ea76";
const JOURNAL: &[u8] = b"{\"type\":\"pair\",\"seq\":1}\n{\"type\":\"turn\",\"seq\":2}\n";

struct Rig {
    work: WorkId,
    source_key: IdentityKey,
    target_key: IdentityKey,
    grant: GrantId,
    source_dir: TempDir,
    target_dir: TempDir,
}

impl Rig {
    fn source(&self) -> &Path {
        self.source_dir.path()
    }

    fn target(&self) -> &Path {
        self.target_dir.path()
    }
}

/// Two pinned peers over the fake relay. The closures run concurrently on one
/// channel each and must retire it themselves if the other side is waiting.
async fn run_pair<S, T, SR, TR>(source: S, target: T) -> (SR, TR, Rig)
where
    S: AsyncFnOnce(WorkChannel<'_>, &mut OwnershipStore<'_>, &Rig) -> SR,
    T: AsyncFnOnce(WorkChannel<'_>, &mut OwnershipStore<'_>, &Rig) -> TR,
{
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
    let host = HostId::parse(EXECUTION_HOST_ID).unwrap();
    let source_key = IdentityKey::generate().unwrap();
    let target_key = IdentityKey::generate().unwrap();
    let source_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let source_owner =
        OwnershipStore::open(&source_dir.path().join("owner.sqlite"), &source_key).unwrap();
    let target_owner =
        OwnershipStore::open(&target_dir.path().join("owner.sqlite"), &target_key).unwrap();
    let work = source_owner.create_work().unwrap();
    drop((source_owner, target_owner));
    let rig = Rig {
        work,
        source_key,
        target_key,
        grant: GrantId::generate().unwrap(),
        source_dir,
        target_dir,
    };
    let mut source_owner =
        OwnershipStore::open(&rig.source().join("owner.sqlite"), &rig.source_key).unwrap();
    let mut target_owner =
        OwnershipStore::open(&rig.target().join("owner.sqlite"), &rig.target_key).unwrap();

    let source_side = async {
        let id = source_relay
            .open_channel(
                &host,
                ChannelPurpose::Grant {
                    grant_id: rig.grant.clone(),
                },
            )
            .await
            .unwrap();
        let mut channel = HostChannel::controller(
            id,
            &rig.source_key,
            PeerKeyPolicy::Pinned(rig.target_key.spki().clone()),
        )
        .unwrap();
        channel
            .wait_for_handshake(&source_relay, &mut source_events, &mut |_| {})
            .await
            .unwrap();
        let mut on_other_event = |_| {};
        let channel = WorkChannel::new(
            channel,
            &source_relay,
            &mut source_events,
            rig.grant.clone(),
            &mut on_other_event,
        )
        .unwrap();
        source(channel, &mut source_owner, &rig).await
    };
    let target_side = async {
        let RelayEvent::ChannelOpen {
            channel_id,
            purpose: ChannelPurpose::Grant { grant_id },
            ..
        } = target_events.next().await.unwrap()
        else {
            panic!("transfer channel")
        };
        let mut channel = HostChannel::target(
            channel_id,
            &rig.target_key,
            PeerKeyPolicy::Pinned(rig.source_key.spki().clone()),
        )
        .unwrap();
        channel
            .wait_for_handshake(&target_relay, &mut target_events, &mut |_| {})
            .await
            .unwrap();
        let mut on_other_event = |_| {};
        let channel = WorkChannel::new(
            channel,
            &target_relay,
            &mut target_events,
            grant_id,
            &mut on_other_event,
        )
        .unwrap();
        target(channel, &mut target_owner, &rig).await
    };
    // The real package prepares Git and two sessions, which is slow on a cold machine.
    let (source_result, target_result) = tokio::time::timeout(crate::net::API_TIMEOUT * 6, async {
        tokio::join!(source_side, target_side)
    })
    .await
    .unwrap();
    drop((source_owner, target_owner));
    (source_result, target_result, rig)
}

async fn put(root: &Path, bytes: &[u8]) -> serde_json::Value {
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    fs::create_dir_all(root.join("objects")).await.unwrap();
    fs::write(root.join("objects").join(&sha256), bytes)
        .await
        .unwrap();
    json!({ "sha256": sha256, "size": bytes.len() })
}

fn history(id: &str, text: &str) -> Vec<u8> {
    format!(
        "{{\"type\":\"session\",\"version\":3,\"id\":\"{id}\"}}\n\
         {{\"type\":\"session_info\",\"id\":\"a\",\"parentId\":null,\"name\":\"{text}\"}}\n"
    )
    .into_bytes()
}

struct Sealed {
    manifest: Vec<u8>,
    lead: Vec<u8>,
    sidekick: Vec<u8>,
}

/// A staged checkpoint without Git. `version` 3 carries the pair.
async fn synthetic(root: &Path, version: u8, sidekick: bool) -> Sealed {
    let lead = history(LEAD_ID, "lead");
    let side = history(SIDEKICK_ID, "sidekick");
    let mut manifest = json!({
        "version": version,
        "nativeId": LEAD_ID,
        "checkpoint": put(root, &lead).await,
        "files": [],
        "attachments": [],
    });
    if version >= 2 {
        manifest["permissionMode"] = json!("native");
    }
    if version == 3 {
        manifest["fusion"] = json!({
            "protocol": 1,
            "journal": put(root, JOURNAL).await,
            "sidekick": if sidekick { json!({
                "sessionId": "sidekick-session-1", "nativeId": SIDEKICK_ID,
                "checkpoint": put(root, &side).await, "permissionMode": "read-only",
            }) } else { json!(null) },
        });
    }
    let manifest = serde_json::to_vec(&manifest).unwrap();
    fs::write(root.join("manifest.json"), &manifest)
        .await
        .unwrap();
    Sealed {
        manifest,
        lead,
        sidekick: side,
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[tokio::test]
async fn native_capability_refusal_leaves_the_source_owned() {
    let route = NativeRoute {
        format: native_work::HistoryFormat::CodexRolloutV1,
        permission_mode: native_work::Permission::WorkspaceWrite,
    };
    let (sent, received, _) = run_pair(
        async |mut channel, owner, rig| {
            let result = channel.probe_native(route).await;
            assert!(owner.can_execute(&rig.work).unwrap());
            result
        },
        async |mut channel, owner, _| {
            channel
                .receive_offer_with_native(owner, false, |offered| async move {
                    assert_eq!(offered, route);
                    false
                })
                .await
        },
    )
    .await;
    assert!(matches!(sent, Err(WorkWireError::UnsupportedPeer)));
    assert!(matches!(received, Err(WorkWireError::UnsupportedPeer)));
}

#[tokio::test]
async fn a_native_route_binds_the_signed_manifest_and_moves_exact_objects() {
    let route = NativeRoute {
        format: native_work::HistoryFormat::ClaudeTranscriptV1,
        permission_mode: native_work::Permission::ReadOnly,
    };
    let transcript = format!("{{\"sessionId\":\"{LEAD_ID}\",\"type\":\"user\"}}\n");
    let (sent, received, _) = run_pair(
        async |mut channel, owner, rig| {
            channel.probe_native(route).await.unwrap();
            let manifest = serde_json::to_vec(&json!({
                "version": 4,
                "permissionMode": "read-only",
                "nativeId": LEAD_ID,
                "checkpoint": put(rig.source(), transcript.as_bytes()).await,
                "files": [],
                "attachments": [],
                "native": { "format": "claude-transcript-v1", "version": "2.1.332" },
            }))
            .unwrap();
            fs::write(rig.source().join("manifest.json"), &manifest)
                .await
                .unwrap();
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&manifest))
                .unwrap();
            let ready = channel
                .stage_on_peer(owner, &offer, rig.source())
                .await
                .unwrap();
            channel
                .release_after_stop(owner, &offer, &ready)
                .await
                .unwrap();
            owner.can_execute(&rig.work).unwrap()
        },
        async |mut channel, owner, rig| {
            let IncomingWork::Offer(incoming) = channel
                .receive_offer_with_native(owner, false, |offered| async move { offered == route })
                .await
                .unwrap()
            else {
                panic!("native offer");
            };
            let offer = incoming.handover();
            let stage = channel
                .receive_checkpoint(&incoming, rig.target())
                .await
                .unwrap();
            assert_eq!(
                verify_native_checkpoint(&stage, &offer.manifest_sha256)
                    .await
                    .unwrap(),
                route
            );
            let bytes = fs::read(
                stage
                    .join("objects")
                    .join(format!("{:x}", Sha256::digest(transcript.as_bytes()))),
            )
            .await
            .unwrap();
            assert_eq!(bytes, transcript.as_bytes());
            channel
                .accept_from_peer(owner, &incoming, offer.manifest_sha256)
                .await
                .unwrap();
            channel.acknowledge_active(owner, &incoming).await.unwrap();
            owner.can_execute(&rig.work).unwrap()
        },
    )
    .await;
    assert!(!sent);
    assert!(received);
}

#[test]
fn native_manifest_requires_its_exact_layout_and_an_opted_in_receiver() {
    let manifest = json!({
        "version": 4,
        "permissionMode": "workspace-write",
        "nativeId": LEAD_ID,
        "checkpoint": { "sha256": "0".repeat(64), "size": 9 },
        "files": [],
        "attachments": [],
        "native": {
            "format": "codex-rollout-v1",
            "version": "0.169.0",
            "rolloutFileName": format!("rollout-2026-01-01T12-34-56-{LEAD_ID}.jsonl"),
        },
    });
    let check = |value: &serde_json::Value, accept| {
        let bytes = serde_json::to_vec(value).unwrap();
        inbox::inspect(&bytes, &digest(&bytes), false, accept)
    };
    assert!(check(&manifest, false).is_err());
    let checked = check(&manifest, true).unwrap();
    assert_eq!(checked.version, 4);
    assert_eq!(
        checked.native.unwrap().permission_mode,
        native_work::Permission::WorkspaceWrite
    );
    let mut unverified = manifest.clone();
    unverified["native"]["version"] = json!("0.174.0");
    assert!(check(&unverified, true).is_err());
    unverified = manifest;
    unverified["fusion"] = serde_json::Value::Null;
    assert!(check(&unverified, true).is_err());
}

/// The real native capture of a paused pair, as Desktop and the CLI call it.
async fn captured_pair(root: &Path) -> Sealed {
    use piui_runtime::git::GitRunner;
    use piui_runtime::work_checkpoint::{
        FusionCapture, FusionSidekickCapture, PermissionMode, capture_git_fusion_work,
    };

    let original = tempfile::tempdir().unwrap();
    let cwd = original.path().join("project");
    let hooks = original.path().join("hooks");
    fs::create_dir(&cwd).await.unwrap();
    fs::create_dir(&hooks).await.unwrap();
    git(&cwd, &["init", "-b", "private-branch"]);
    fs::write(cwd.join("file.txt"), b"committed").await.unwrap();
    git(&cwd, &["add", "file.txt"]);
    git(&cwd, &["commit", "-m", "Unpublished initial commit"]);
    fs::write(cwd.join("file.txt"), b"worktree").await.unwrap();
    let lead = history(LEAD_ID, "lead");
    let side = history(SIDEKICK_ID, "sidekick");
    let lead_path = original.path().join("lead.jsonl");
    let side_path = original.path().join("sidekick.jsonl");
    fs::write(&lead_path, &lead).await.unwrap();
    fs::write(&side_path, &side).await.unwrap();
    capture_git_fusion_work(
        &GitRunner::resolve(hooks).unwrap(),
        &cwd,
        LEAD_ID,
        &lead_path,
        &[],
        root,
        PermissionMode::Native,
        &FusionCapture {
            journal: JOURNAL,
            sidekick: Some(FusionSidekickCapture {
                session_id: "sidekick-session-1",
                native_id: SIDEKICK_ID,
                history: &side_path,
                permission_mode: PermissionMode::ReadOnly,
            }),
        },
    )
    .await
    .unwrap();
    Sealed {
        manifest: fs::read(root.join("manifest.json")).await.unwrap(),
        lead,
        sidekick: side,
    }
}

#[tokio::test]
async fn a_probed_pair_moves_the_journal_and_both_histories_under_one_handover() {
    let (sent, received, rig) = run_pair(
        async |mut channel, owner, rig| {
            // The proof comes first, while the source is still running.
            let proof = channel.probe_capabilities().await.unwrap();
            assert_eq!(proof.checkpoint_versions(), [1, 2, 3]);
            assert!(proof.supports_fusion());
            // One probe per channel: a second one is refused locally.
            assert!(matches!(
                channel.probe_capabilities().await,
                Err(WorkWireError::Protocol)
            ));
            let sealed = captured_pair(rig.source()).await;
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                .unwrap();
            let ready = channel
                .stage_on_peer(owner, &offer, rig.source())
                .await
                .unwrap();
            channel
                .release_after_stop(owner, &offer, &ready)
                .await
                .unwrap();
            (offer, sealed)
        },
        async |mut channel, owner, rig| {
            let IncomingWork::Offer(incoming) = channel
                .receive_offer_with_fusion(owner, true)
                .await
                .unwrap()
            else {
                panic!("offer")
            };
            assert!(incoming.accepts_fusion());
            let stage = channel
                .receive_checkpoint(&incoming, rig.target())
                .await
                .unwrap();
            assert!(!owner.can_execute(&rig.work).unwrap());
            let activation = channel
                .accept_from_peer(owner, &incoming, incoming.handover().manifest_sha256)
                .await
                .unwrap();
            assert_eq!(activation, Activation::Accepted);
            channel.acknowledge_active(owner, &incoming).await.unwrap();
            stage
        },
    )
    .await;
    let (offer, sealed) = sent;
    let manifest: serde_json::Value = serde_json::from_slice(&sealed.manifest).unwrap();
    assert_eq!(manifest["version"], 3);
    let stored = |object: &serde_json::Value| {
        let stage = received.clone();
        let sha256 = object["sha256"].as_str().unwrap().to_owned();
        async move { fs::read(stage.join("objects").join(sha256)).await.unwrap() }
    };
    // Exactly the bytes the source hashed, and only one manifest and handover.
    assert_eq!(
        fs::read(received.join("manifest.json")).await.unwrap(),
        sealed.manifest
    );
    assert_eq!(stored(&manifest["fusion"]["journal"]).await, JOURNAL);
    assert_eq!(stored(&manifest["checkpoint"]).await, sealed.lead);
    assert_eq!(
        stored(&manifest["fusion"]["sidekick"]["checkpoint"]).await,
        sealed.sidekick
    );
    let target_owner =
        OwnershipStore::open(&rig.target().join("owner.sqlite"), &rig.target_key).unwrap();
    assert!(target_owner.can_execute(&rig.work).unwrap());
    assert!(target_owner.owns_received(&offer).unwrap());
}

#[tokio::test]
async fn a_peer_without_fusion_answers_honestly_and_the_source_never_offers() {
    let (proof, receive, rig) = run_pair(
        async |mut channel, owner, rig| {
            let proof = channel.probe_capabilities().await.unwrap();
            assert_eq!(proof.checkpoint_versions(), [1, 2]);
            assert!(!proof.supports_fusion());
            // The pair path stops here, before any seal: the source keeps running.
            assert!(owner.can_execute(&rig.work).unwrap());
            channel.close().await.unwrap();
            proof
        },
        async |mut channel, owner, _| {
            let received = channel.receive_offer(owner).await;
            received.is_err()
        },
    )
    .await;
    assert!(!proof.supports_fusion());
    assert!(
        receive,
        "the receiver gets no offer after refusing the pair"
    );
    assert!(!rig.target().join("inbox").exists());
    let owner = OwnershipStore::open(&rig.source().join("owner.sqlite"), &rig.source_key).unwrap();
    assert!(owner.can_execute(&rig.work).unwrap());
}

#[tokio::test]
async fn a_peer_that_predates_the_probe_closes_and_the_source_rejects_before_freezing() {
    /// What the previous build decoded: no capability messages exist for it.
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
    #[allow(dead_code)]
    enum OldMessage {
        Offer { offer: Handover },
        Cancelled { cancellation: Cancelled },
    }

    for native in [
        None,
        Some(NativeRoute {
            format: native_work::HistoryFormat::AntigravityConversationV1,
            permission_mode: native_work::Permission::Native,
        }),
    ] {
        let (outcome, closed, rig) = run_pair(
            async |mut channel, owner, rig| {
                let outcome = match native {
                    Some(route) => channel.probe_native(route).await,
                    None => channel.probe_capabilities().await.map(|_| ()),
                };
                assert!(owner.can_execute(&rig.work).unwrap());
                outcome
            },
            async |mut channel, _, _| {
                let message = channel.receive().await.unwrap();
                let bytes = serde_json::to_vec(&message).unwrap();
                // The old decoder fails, so the old receiver closes its channel.
                assert!(serde_json::from_slice::<OldMessage>(&bytes).is_err());
                channel.close().await.unwrap();
                true
            },
        )
        .await;
        assert!(closed);
        assert!(matches!(outcome, Err(WorkWireError::UnsupportedPeer)));
        let owner =
            OwnershipStore::open(&rig.source().join("owner.sqlite"), &rig.source_key).unwrap();
        assert!(owner.can_execute(&rig.work).unwrap());
    }
}

#[tokio::test]
async fn a_proof_for_another_channel_or_a_malformed_list_is_not_accepted() {
    for case in 0..5 {
        let (outcome, (), _) = run_pair(
            async |mut channel, owner, rig| {
                let probe = channel.probe_capabilities().await;
                // Whatever was claimed, nothing proves fusion on this channel.
                let sealed = synthetic(rig.source(), 3, true).await;
                let offer = owner
                    .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                    .unwrap();
                let staged = channel.stage_on_peer(owner, &offer, rig.source()).await;
                assert!(matches!(staged, Err(WorkWireError::UnsupportedPeer)));
                owner.cancel_outgoing(&offer).unwrap();
                channel.close().await.unwrap();
                probe.map(|_| ())
            },
            async |mut channel, _, _| {
                let Message::CapabilityRequest { channel: id } = channel.receive().await.unwrap()
                else {
                    panic!("probe")
                };
                let reply = match case {
                    0 => Message::Capabilities {
                        channel: "another-channel".into(),
                        versions: vec![1, 2, 3],
                    },
                    1 => Message::Capabilities {
                        channel: id,
                        versions: vec![3],
                    },
                    2 => Message::Capabilities {
                        channel: id,
                        versions: vec![3, 2, 1],
                    },
                    3 => Message::Capabilities {
                        channel: id,
                        versions: Vec::new(),
                    },
                    _ => Message::Capabilities {
                        channel: id,
                        versions: vec![1, 2, 2, 3],
                    },
                };
                channel.send(reply).await.unwrap();
                let _ = channel.receive().await;
            },
        )
        .await;
        assert!(matches!(outcome, Err(WorkWireError::Protocol)), "{case}");
    }
}

#[tokio::test]
async fn a_pair_without_a_proof_on_this_channel_is_refused_before_the_offer() {
    let (staged, received, rig) = run_pair(
        async |mut channel, owner, rig| {
            let sealed = synthetic(rig.source(), 3, true).await;
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                .unwrap();
            let staged = channel.stage_on_peer(owner, &offer, rig.source()).await;
            // Nothing went out, so the offer is still cancellable without the peer.
            owner.cancel_outgoing(&offer).unwrap();
            channel.close().await.unwrap();
            staged.map(|_| ())
        },
        async |mut channel, owner, _| {
            channel
                .receive_offer_with_fusion(owner, true)
                .await
                .is_err()
        },
    )
    .await;
    assert!(matches!(staged, Err(WorkWireError::UnsupportedPeer)));
    assert!(received, "the receiver never saw an offer");
    assert!(!rig.target().join("inbox").exists());
}

#[tokio::test]
async fn a_receiver_without_fusion_refuses_a_pair_manifest_before_any_object_is_requested() {
    let (offer, refused, rig) = run_pair(
        async |mut channel, owner, rig| {
            // A source that skips the probe and speaks the wire by hand.
            let sealed = synthetic(rig.source(), 3, true).await;
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                .unwrap();
            assert_eq!(offer.generation, 0);
            channel
                .send(Message::Offer {
                    offer: offer.clone(),
                })
                .await
                .unwrap();
            assert!(matches!(
                channel.receive().await,
                Ok(Message::Admitted { id }) if id == offer.id
            ));
            channel
                .send(Message::Manifest {
                    data: BASE64.encode(&sealed.manifest),
                    last: true,
                })
                .await
                .unwrap();
            // No `needs` arrives: the receiver retires the channel.
            let reply = channel.receive().await;
            assert!(reply.is_err(), "no object request for a refused pair");
            offer
        },
        async |mut channel, owner, rig| {
            let IncomingWork::Offer(incoming) = channel.receive_offer(owner).await.unwrap() else {
                panic!("offer")
            };
            assert!(!incoming.accepts_fusion());
            let result = channel.receive_checkpoint(&incoming, rig.target()).await;
            channel.close().await.unwrap();
            result.is_err()
        },
    )
    .await;
    assert!(refused);
    assert!(!rig.target().join("inbox").join(offer.id.text()).exists());
}

#[tokio::test]
async fn legacy_versions_cross_with_and_without_a_probe_and_with_either_receiver_entry() {
    for (version, probe, accept_fusion) in [
        (1, false, false),
        (2, false, true),
        (2, true, true),
        (1, true, false),
    ] {
        let (received, stage, rig) = run_pair(
            async |mut channel, owner, rig| {
                if probe {
                    let proof = channel.probe_capabilities().await.unwrap();
                    assert_eq!(proof.supports_fusion(), accept_fusion);
                }
                let sealed = synthetic(rig.source(), version, false).await;
                let offer = owner
                    .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                    .unwrap();
                let ready = channel
                    .stage_on_peer(owner, &offer, rig.source())
                    .await
                    .unwrap();
                channel
                    .release_after_stop(owner, &offer, &ready)
                    .await
                    .unwrap();
                sealed
            },
            async |mut channel, owner, rig| {
                let IncomingWork::Offer(incoming) = channel
                    .receive_offer_with_fusion(owner, accept_fusion)
                    .await
                    .unwrap()
                else {
                    panic!("offer")
                };
                let stage = channel
                    .receive_checkpoint(&incoming, rig.target())
                    .await
                    .unwrap();
                channel
                    .accept_from_peer(owner, &incoming, incoming.handover().manifest_sha256)
                    .await
                    .unwrap();
                channel.acknowledge_active(owner, &incoming).await.unwrap();
                stage
            },
        )
        .await;
        assert_eq!(
            fs::read(stage.join("manifest.json")).await.unwrap(),
            received.manifest
        );
        let owner =
            OwnershipStore::open(&rig.target().join("owner.sqlite"), &rig.target_key).unwrap();
        assert!(owner.can_execute(&rig.work).unwrap());
    }
}

#[tokio::test]
async fn legacy_admission_checks_entitlement_without_a_probe_and_rechecks_after_fusion_probe() {
    for fusion in [false, true] {
        let (source_still_owns, rejected, rig) = run_pair(
            async |mut channel, owner, rig| {
                if fusion {
                    assert!(
                        channel
                            .probe_capabilities()
                            .await
                            .unwrap()
                            .supports_fusion()
                    );
                }
                let sealed = synthetic(rig.source(), if fusion { 3 } else { 1 }, fusion).await;
                let offer = owner
                    .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                    .unwrap();
                assert!(
                    channel
                        .stage_on_peer(owner, &offer, rig.source())
                        .await
                        .is_err()
                );
                // Match the production sender's recovery for a refused offer.
                owner.cancel_outgoing(&offer).unwrap();
                owner.can_execute(&rig.work).unwrap()
            },
            async |mut channel, owner, _| {
                let admitted = std::cell::Cell::new(fusion);
                let result = channel
                    .receive_offer_with_admission(
                        owner,
                        fusion,
                        || admitted.replace(false),
                        |_| async { false },
                    )
                    .await;
                channel.close().await.unwrap();
                matches!(result, Err(WorkWireError::UnsupportedPeer))
            },
        )
        .await;
        assert!(source_still_owns && rejected);
        assert!(!rig.target().join("inbox").exists());
    }
}

#[tokio::test]
async fn revocation_during_local_preparation_never_sends_signed_ready() {
    let (source_still_owns, rejected, _) = run_pair(
        async |mut channel, owner, rig| {
            let sealed = synthetic(rig.source(), 1, false).await;
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                .unwrap();
            assert!(
                channel
                    .stage_on_peer(owner, &offer, rig.source())
                    .await
                    .is_err()
            );
            // Match the production sender's recovery for a refused offer.
            owner.cancel_outgoing(&offer).unwrap();
            owner.can_execute(&rig.work).unwrap()
        },
        async |mut channel, owner, rig| {
            let IncomingWork::Offer(incoming) = channel.receive_offer(owner).await.unwrap() else {
                panic!("expected legacy offer");
            };
            channel
                .receive_checkpoint(&incoming, rig.target())
                .await
                .unwrap();
            let authorized = std::cell::Cell::new(true);
            let result = channel
                .accept_from_peer_with_admission(
                    owner,
                    &incoming,
                    incoming.handover().manifest_sha256,
                    || authorized.replace(false),
                )
                .await;
            channel.close().await.unwrap();
            matches!(result, Err(WorkWireError::UnsupportedPeer))
        },
    )
    .await;
    assert!(source_still_owns && rejected);
}

#[tokio::test]
async fn the_legacy_receiver_entry_still_reads_an_unprobed_offer_first() {
    // `receive_offer` is the fail-closed wrapper over the explicit entry.
    let (cancelled, (), _) = run_pair(
        async |mut channel, owner, rig| {
            let sealed = synthetic(rig.source(), 1, false).await;
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                .unwrap();
            let cancellation = owner.cancel_outgoing(&offer).unwrap();
            channel.deliver_cancel(owner, cancellation).await.is_ok()
        },
        async |mut channel, owner, _| match channel.receive_offer(owner).await.unwrap() {
            IncomingWork::Cancel(cancellation) => {
                channel
                    .acknowledge_cancel(owner, &cancellation)
                    .await
                    .unwrap();
            }
            IncomingWork::Offer(_) => panic!("cancellation"),
        },
    )
    .await;
    assert!(cancelled);
}

fn list(value: serde_json::Value, accept: bool) -> Result<inbox::Checkpoint, WorkWireError> {
    let text = value.to_string();
    inbox::inspect(text.as_bytes(), &digest(text.as_bytes()), accept, false)
}

fn pair_manifest() -> serde_json::Value {
    let object = |bytes: &[u8]| json!({ "sha256": format!("{:x}", Sha256::digest(bytes)), "size": bytes.len() });
    json!({
        "version": 3, "permissionMode": "native", "nativeId": LEAD_ID,
        "checkpoint": object(b"lead"),
        "files": [{ "path": "src/a.txt", "executable": true, "sha256": object(b"a")["sha256"], "size": 1 }],
        "attachments": [{ "id": "one", "path": "files/one.bin", "sha256": object(b"b")["sha256"], "size": 1 }],
        "git": {
            "head": "a".repeat(40), "branch": null, "bundle": object(b"bundle"),
            "indexPatch": null, "indexSha256": "b".repeat(64),
        },
        "fusion": {
            "protocol": 1, "journal": object(JOURNAL),
            "sidekick": {
                "sessionId": "side-session", "nativeId": SIDEKICK_ID,
                "checkpoint": object(b"side"), "permissionMode": "read-only",
            },
        },
    })
}

#[test]
fn a_pair_manifest_lists_every_object_only_for_a_receiver_that_accepts_it() {
    let manifest = pair_manifest();
    let accepted = list(manifest.clone(), true).unwrap();
    assert_eq!(accepted.version, 3);
    // lead, file, attachment, bundle, journal and sidekick history.
    assert_eq!(accepted.objects.len(), 6);
    assert!(
        accepted
            .objects
            .contains_key(&format!("{:x}", Sha256::digest(JOURNAL)))
    );
    assert!(
        accepted
            .objects
            .contains_key(&format!("{:x}", Sha256::digest(b"side")))
    );
    // The legacy entry and a non-fusion receiver fail closed on the same bytes.
    assert!(list(manifest.clone(), false).is_err());
    let text = manifest.to_string();
    assert!(inbox::object_list(text.as_bytes(), &digest(text.as_bytes())).is_err());
    let mut none = manifest;
    none["fusion"]["sidekick"] = json!(null);
    assert_eq!(list(none, true).unwrap().objects.len(), 5);
}

#[test]
fn a_pair_manifest_refuses_unknown_missing_repeated_and_unsafe_fields() {
    type Change = Box<dyn Fn(&mut serde_json::Value)>;
    let mut cases: Vec<(&str, Change)> = vec![
        ("pair field", Box::new(|m| m["fusion"]["extra"] = json!(1))),
        (
            "sidekick field",
            Box::new(|m| m["fusion"]["sidekick"]["extra"] = json!(1)),
        ),
        (
            "journal field",
            Box::new(|m| m["fusion"]["journal"]["path"] = json!("j")),
        ),
        ("top-level field", Box::new(|m| m["extra"] = json!(1))),
        ("file field", Box::new(|m| m["files"][0]["mode"] = json!(1))),
        ("protocol", Box::new(|m| m["fusion"]["protocol"] = json!(2))),
        (
            "no pair",
            Box::new(|m| {
                m.as_object_mut().unwrap().remove("fusion");
            }),
        ),
        ("pair null", Box::new(|m| m["fusion"] = json!(null))),
        (
            "sidekick absent",
            Box::new(|m| {
                m["fusion"].as_object_mut().unwrap().remove("sidekick");
            }),
        ),
        (
            "journal absent",
            Box::new(|m| {
                m["fusion"].as_object_mut().unwrap().remove("journal");
            }),
        ),
        (
            "no mode",
            Box::new(|m| {
                m.as_object_mut().unwrap().remove("permissionMode");
            }),
        ),
        (
            "bad mode",
            Box::new(|m| m["permissionMode"] = json!("Native")),
        ),
        (
            "bad sidekick mode",
            Box::new(|m| m["fusion"]["sidekick"]["permissionMode"] = json!("root")),
        ),
        (
            "same native id",
            Box::new(|m| m["fusion"]["sidekick"]["nativeId"] = json!(LEAD_ID)),
        ),
        (
            "bad session id",
            Box::new(|m| m["fusion"]["sidekick"]["sessionId"] = json!("a/b")),
        ),
        ("bad native id", Box::new(|m| m["nativeId"] = json!("-x"))),
        (
            "bad journal hash",
            Box::new(|m| m["fusion"]["journal"]["sha256"] = json!("../x")),
        ),
        (
            "huge journal",
            Box::new(|m| m["fusion"]["journal"]["size"] = json!(9_007_199_254_740_992u64)),
        ),
        (
            "hash with another size",
            Box::new(|m| {
                m["fusion"]["journal"] = m["checkpoint"].clone();
                m["fusion"]["journal"]["size"] = json!(99);
            }),
        ),
        (
            "traversal",
            Box::new(|m| m["files"][0]["path"] = json!("../x")),
        ),
        (
            "device name",
            Box::new(|m| m["files"][0]["path"] = json!("con.txt")),
        ),
        (
            "case conflict",
            Box::new(|m| {
                let file = m["files"][0].clone();
                m["files"] = json!([file.clone(), { "path": "SRC/A.txt", "sha256": file["sha256"], "size": 1 }]);
            }),
        ),
        (
            "repeated attachment id",
            Box::new(|m| {
                let attachment = m["attachments"][0].clone();
                let mut other = attachment.clone();
                other["path"] = json!("files/two.bin");
                m["attachments"] = json!([attachment, other]);
            }),
        ),
        ("git field", Box::new(|m| m["git"]["extra"] = json!(1))),
        (
            "git patch absent",
            Box::new(|m| {
                m["git"].as_object_mut().unwrap().remove("indexPatch");
            }),
        ),
    ];
    cases.push(("version 4", Box::new(|m| m["version"] = json!(4))));
    for (name, change) in cases {
        let mut manifest = pair_manifest();
        change(&mut manifest);
        assert!(list(manifest, true).is_err(), "{name}");
    }
    // Repeated keys are not folded into the last one.
    let text = pair_manifest()
        .to_string()
        .replace("\"protocol\":1", "\"protocol\":1,\"protocol\":1");
    assert!(inbox::inspect(text.as_bytes(), &digest(text.as_bytes()), true, false).is_err());
    // The signed digest binds every byte, including the sidekick's mode.
    let text = pair_manifest().to_string();
    let forged = text.replace(
        "\"permissionMode\":\"read-only\"",
        "\"permissionMode\":\"full-access\"",
    );
    assert_ne!(forged, text);
    assert!(inbox::inspect(forged.as_bytes(), &digest(text.as_bytes()), true, false).is_err());
}

#[test]
fn versions_one_and_two_never_name_a_pair() {
    for version in [1, 2] {
        let mut manifest = pair_manifest();
        manifest["version"] = json!(version);
        if version == 1 {
            manifest.as_object_mut().unwrap().remove("permissionMode");
        }
        assert!(list(manifest.clone(), true).is_err(), "{version}");
        assert!(list(manifest, false).is_err(), "{version}");
        let mut plain = pair_manifest();
        plain["version"] = json!(version);
        plain.as_object_mut().unwrap().remove("fusion");
        if version == 1 {
            plain.as_object_mut().unwrap().remove("permissionMode");
        }
        // The legacy shape is unchanged by the explicit entry.
        assert!(list(plain.clone(), true).is_ok(), "{version}");
        assert!(list(plain, false).is_ok(), "{version}");
    }
}

#[tokio::test]
async fn a_sealed_pair_can_be_replayed_only_through_the_explicit_verifier() {
    let root = tempfile::tempdir().unwrap();
    let sealed = synthetic(root.path(), 3, true).await;
    let digest = digest(&sealed.manifest);
    verify_checkpoint_with_fusion(root.path(), &digest)
        .await
        .unwrap();
    assert!(verify_checkpoint(root.path(), &digest).await.is_err());
    // A missing sidekick object makes the replay unavailable.
    let manifest: serde_json::Value = serde_json::from_slice(&sealed.manifest).unwrap();
    let object = manifest["fusion"]["sidekick"]["checkpoint"]["sha256"]
        .as_str()
        .unwrap();
    fs::remove_file(root.path().join("objects").join(object))
        .await
        .unwrap();
    assert!(
        verify_checkpoint_with_fusion(root.path(), &digest)
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "set PIUI_TEST_NODE and PIUI_TEST_NANO_CLI to the verified Node and package cli.js"]
async fn the_real_nano_harness_restores_a_pair_received_over_the_relay() {
    use piui_runtime::work_checkpoint::{PermissionMode, prepare_installed_checkpoint};

    let node = PathBuf::from(std::env::var_os("PIUI_TEST_NODE").unwrap());
    let cli = PathBuf::from(std::env::var_os("PIUI_TEST_NANO_CLI").unwrap());
    // Keep the rig: its directories hold the prepared files.
    let (_, prepared, _rig) = run_pair(
        async |mut channel, owner, rig| {
            assert!(
                channel
                    .probe_capabilities()
                    .await
                    .unwrap()
                    .supports_fusion()
            );
            let sealed = captured_pair(rig.source()).await;
            let offer = owner
                .offer(&rig.work, rig.target_key.spki(), digest(&sealed.manifest))
                .unwrap();
            let ready = channel
                .stage_on_peer(owner, &offer, rig.source())
                .await
                .unwrap();
            channel
                .release_after_stop(owner, &offer, &ready)
                .await
                .unwrap();
        },
        async |mut channel, owner, rig| {
            let IncomingWork::Offer(incoming) = channel
                .receive_offer_with_fusion(owner, true)
                .await
                .unwrap()
            else {
                panic!("offer")
            };
            channel
                .receive_checkpoint(&incoming, rig.target())
                .await
                .unwrap();
            let offer = incoming.handover();
            // Prepare only restores files; neither native session is launched.
            let prepared = prepare_installed_checkpoint(
                &node,
                &cli,
                rig.target(),
                &offer.id.text(),
                offer.manifest_sha256,
            )
            .await
            .unwrap();
            channel
                .accept_from_peer(owner, &incoming, offer.manifest_sha256)
                .await
                .unwrap();
            channel.acknowledge_active(owner, &incoming).await.unwrap();
            prepared
        },
    )
    .await;
    assert_eq!(prepared.permission_mode, PermissionMode::Native);
    assert_eq!(prepared.native_id, LEAD_ID);
    let fusion = prepared.fusion.expect("version 3 carries the pair");
    assert_eq!(fs::read(&fusion.journal).await.unwrap(), JOURNAL);
    let sidekick = fusion.sidekick.expect("the sidekick history");
    assert_eq!(sidekick.native_id, SIDEKICK_ID);
    assert_eq!(sidekick.session_id, "sidekick-session-1");
    assert_eq!(sidekick.permission_mode, PermissionMode::ReadOnly);
    assert_ne!(sidekick.native_path, prepared.native_path);
    for (path, text) in [
        (&prepared.native_path, "lead"),
        (&sidekick.native_path, "sidekick"),
    ] {
        let body = fs::read_to_string(path).await.unwrap();
        assert!(body.contains(&format!("\"name\":\"{text}\"")), "{text}");
    }
    assert_eq!(
        fs::read(prepared.project_path.join("file.txt"))
            .await
            .unwrap(),
        b"worktree"
    );
}

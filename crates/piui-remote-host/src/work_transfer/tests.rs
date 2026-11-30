use super::*;

const MANIFEST: [u8; 32] = [7; 32];

#[test]
fn authenticated_activation_receipt_survives_restart_for_only_its_sent_generation() {
    let directory = tempfile::tempdir().expect("fixture");
    let source_path = directory.path().join("source");
    let source_key = IdentityKey::generate().expect("source key");
    let peer = IdentityKey::generate().expect("target key");
    let wrong = IdentityKey::generate().expect("other key");
    let mut source = OwnershipStore::open(&source_path, &source_key).expect("source");
    let mut target = OwnershipStore::open(&directory.path().join("target"), &peer).expect("target");
    let work = source.create_work().expect("work");
    let offer = source.offer(&work, peer.spki(), MANIFEST).expect("offer");
    let destination = RetryDestination {
        host: HostId::parse("hst_AAAAAAAAAAAAAAAAAAAAAA").expect("host"),
        grant: GrantId::generate().expect("grant"),
    };
    source
        .remember_destination(&offer, peer.spki(), &destination)
        .expect("remember authenticated route");
    assert!(matches!(
        source.acknowledge_activation(&offer, peer.spki()),
        Err(TransferError::State)
    ));
    let recover = |generation| {
        OwnershipStore::recover_generation_at(&source_path, source_key.spki(), &work, generation)
            .expect("read-only recovery")
    };
    let offered = OutgoingRecovery {
        released: false,
        activated: false,
        destination: Some(destination),
    };
    assert_eq!(recover(0), Some(offered.clone()));
    let ready = target
        .prepare(&offer, source_key.spki(), MANIFEST, &[])
        .expect("ready");
    let release = source.release_after_stop(&offer, &ready).expect("release");
    target
        .accept(&release, source_key.spki())
        .expect("accepted without an ack");
    let waiting = OutgoingRecovery {
        released: true,
        ..offered
    };
    assert_eq!(recover(0), Some(waiting.clone()));
    assert!(matches!(
        source.acknowledge_activation(&offer, wrong.spki()),
        Err(TransferError::Proof)
    ));
    let mut stale = offer.clone();
    stale.generation += 1;
    assert!(matches!(
        source.acknowledge_activation(&stale, peer.spki()),
        Err(TransferError::State)
    ));
    source
        .acknowledge_activation(&offer, peer.spki())
        .expect("activated");
    source
        .acknowledge_activation(&offer, peer.spki())
        .expect("duplicate ack");
    drop(source);
    let moved = OutgoingRecovery {
        activated: true,
        ..waiting
    };
    assert_eq!(recover(0), Some(moved.clone()));
    assert_eq!(recover(1), None);
    assert!(matches!(
        OwnershipStore::recover_generation_at(&source_path, wrong.spki(), &work, 0),
        Err(TransferError::WrongIdentity)
    ));

    // A returning handover changes the journal's current owner. The old
    // receipt may survive on disk but cannot advertise a later generation.
    let mut source = OwnershipStore::open(&source_path, &source_key).expect("restart source");
    let returned = target
        .offer(&work, source_key.spki(), [8; 32])
        .expect("return offer");
    let history = target.ownership_history(&returned).expect("lineage");
    let ready = source
        .prepare(&returned, peer.spki(), [8; 32], &history)
        .expect("ready to return");
    assert_eq!(recover(0), Some(moved.clone()));
    source
        .connection
        .execute(
            "UPDATE outgoing_receipt SET destination='invalid json' WHERE id = ?1",
            [offer.id.text()],
        )
        .expect("simulate a malformed optional retry hint");
    assert_eq!(
        recover(0),
        Some(OutgoingRecovery {
            destination: None,
            ..moved
        })
    );
    let release = target
        .release_after_stop(&returned, &ready)
        .expect("release back");
    source.accept(&release, peer.spki()).expect("returned");
    assert_eq!(recover(0), None);
    assert_eq!(recover(2), None);
    assert!(matches!(
        source.acknowledge_activation(&offer, peer.spki()),
        Err(TransferError::State)
    ));
}

#[test]
fn a_legacy_sent_offer_is_waiting_without_migrating_on_read() {
    let directory = tempfile::tempdir().expect("fixture");
    let path = directory.path().join("source");
    let source_key = IdentityKey::generate().expect("source key");
    let peer = IdentityKey::generate().expect("target key");
    let mut source = OwnershipStore::open(&path, &source_key).expect("source");
    let mut target = OwnershipStore::open(&directory.path().join("target"), &peer).expect("target");
    let work = source.create_work().expect("work");
    let offer = source.offer(&work, peer.spki(), MANIFEST).expect("offer");
    let ready = target
        .prepare(&offer, source_key.spki(), MANIFEST, &[])
        .expect("ready");
    source.release_after_stop(&offer, &ready).expect("release");
    source
        .connection
        .execute_batch("DROP TABLE outgoing_receipt")
        .expect("legacy schema");
    drop(source);
    assert_eq!(
        OwnershipStore::recover_generation_at(&path, source_key.spki(), &work, 0)
            .expect("legacy recovery"),
        Some(OutgoingRecovery {
            released: true,
            activated: false,
            destination: None
        })
    );
    let connection =
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("inspect");
    assert!(
        connection
            .prepare("SELECT active FROM outgoing_receipt")
            .is_err()
    );
}

#[test]
fn lost_ack_and_restarts_keep_one_owner_and_the_same_operation() {
    let directory = tempfile::tempdir().expect("fixture");
    let source_key = IdentityKey::generate().expect("key");
    let target_key = IdentityKey::generate().expect("key");
    let source_path = directory.path().join("source.sqlite");
    let target_path = directory.path().join("target.sqlite");
    let mut source = OwnershipStore::open(&source_path, &source_key).expect("source");
    let mut target = OwnershipStore::open(&target_path, &target_key).expect("target");
    let work = &source.create_work().expect("new work");
    let offer = source
        .offer(work, target_key.spki(), MANIFEST)
        .expect("offer");
    drop(source);
    let mut source = OwnershipStore::open(&source_path, &source_key).expect("source restarts");
    assert_eq!(source.outgoing(work).expect("load"), Some(offer.clone()));
    assert_eq!(
        source
            .offer(work, target_key.spki(), MANIFEST)
            .expect("retry"),
        offer
    );
    let ready = target
        .prepare(&offer, source_key.spki(), MANIFEST, &[])
        .expect("ready");
    assert!(
        !source
            .can_execute(work)
            .expect("sealed source cannot launch")
    );
    assert!(!target.can_execute(work).expect("target is only prepared"));

    let release = source.release_after_stop(&offer, &ready).expect("release");
    drop(source);
    drop(target);
    let mut source = OwnershipStore::open(&source_path, &source_key).expect("source restarts");
    let mut target = OwnershipStore::open(&target_path, &target_key).expect("target restarts");
    assert!(!source.can_execute(work).expect("source fenced"));
    assert!(
        !target
            .can_execute(work)
            .expect("target did not see release yet")
    );
    assert_eq!(
        source.release_after_stop(&offer, &ready).expect("replay"),
        release
    );
    assert_eq!(
        target
            .accept(&release, source_key.spki())
            .expect("activate"),
        Activation::Accepted
    );
    drop(target);

    let mut target = OwnershipStore::open(&target_path, &target_key).expect("after lost ack");
    assert!(!source.can_execute(work).expect("source remains fenced"));
    assert!(target.can_execute(work).expect("target owns it"));
    assert_eq!(
        target.accept(&release, source_key.spki()).expect("replay"),
        Activation::AlreadyAccepted
    );
    assert!(matches!(
        OwnershipStore::open(&source_path, &target_key),
        Err(TransferError::WrongIdentity)
    ));
}

#[test]
fn mismatched_pin_manifest_or_proof_cannot_fence_or_activate() {
    let directory = tempfile::tempdir().expect("fixture");
    let source_key = IdentityKey::generate().expect("key");
    let target_key = IdentityKey::generate().expect("key");
    let other_key = IdentityKey::generate().expect("key");
    let mut source =
        OwnershipStore::open(&directory.path().join("source"), &source_key).expect("source");
    let mut target =
        OwnershipStore::open(&directory.path().join("target"), &target_key).expect("target");
    let work = &source.create_work().expect("work");
    let offer = source
        .offer(work, target_key.spki(), MANIFEST)
        .expect("offer");
    assert!(matches!(
        source.offer(work, other_key.spki(), MANIFEST),
        Err(TransferError::State)
    ));
    assert!(matches!(
        target.prepare(&offer, other_key.spki(), MANIFEST, &[]),
        Err(TransferError::Proof)
    ));
    assert!(matches!(
        target.prepare(&offer, source_key.spki(), [0; 32], &[]),
        Err(TransferError::Proof)
    ));
    let ready = target
        .prepare(&offer, source_key.spki(), MANIFEST, &[])
        .expect("ready");
    let mut forged = ready.clone();
    forged.signature = sign(&other_key, b"ready", &offer).expect("wrong key signs");
    assert!(matches!(
        source.release_after_stop(&offer, &forged),
        Err(TransferError::Proof)
    ));
    assert_eq!(
        source.outgoing(work).expect("not released"),
        Some(offer.clone())
    );
    assert!(!target.can_execute(work).expect("not accepted"));

    let release = source.release_after_stop(&offer, &ready).expect("release");
    let mut forged = release.clone();
    forged.handover.manifest_sha256 = [0; 32];
    assert!(matches!(
        target.accept(&forged, source_key.spki()),
        Err(TransferError::Proof)
    ));
    assert!(matches!(
        target.accept(&release, other_key.spki()),
        Err(TransferError::Proof)
    ));
    assert!(!target.can_execute(work).expect("not accepted"));
    assert_eq!(
        target
            .accept(&release, source_key.spki())
            .expect("activate"),
        Activation::Accepted
    );
}

#[test]
fn reverse_handover_uses_a_new_generation_and_cannot_reactivate_an_old_release() {
    let directory = tempfile::tempdir().expect("fixture");
    let first_key = IdentityKey::generate().expect("key");
    let second_key = IdentityKey::generate().expect("key");
    let mut first =
        OwnershipStore::open(&directory.path().join("first"), &first_key).expect("first");
    let mut second =
        OwnershipStore::open(&directory.path().join("second"), &second_key).expect("second");
    let work = &first.create_work().expect("work");
    let forward = first
        .offer(work, second_key.spki(), MANIFEST)
        .expect("forward");
    let ready = second
        .prepare(&forward, first_key.spki(), MANIFEST, &[])
        .expect("ready");
    let old_release = first.release_after_stop(&forward, &ready).expect("release");
    second
        .accept(&old_release, first_key.spki())
        .expect("activate");

    let reverse = second
        .offer(work, first_key.spki(), MANIFEST)
        .expect("reverse");
    assert_eq!(reverse.generation, forward.generation + 1);
    let stale = Handover {
        generation: forward.generation,
        ..reverse.clone()
    };
    assert!(matches!(
        first.prepare(&stale, second_key.spki(), MANIFEST, &[]),
        Err(TransferError::Proof)
    ));
    let history = second
        .ownership_history(&reverse)
        .expect("ownership history");
    let ready = first
        .prepare(&reverse, second_key.spki(), MANIFEST, &history)
        .expect("ready");
    let release = second
        .release_after_stop(&reverse, &ready)
        .expect("release");
    first.accept(&release, second_key.spki()).expect("activate");
    assert!(matches!(
        second.accept(&old_release, first_key.spki()),
        Err(TransferError::State)
    ));
    assert!(first.can_execute(work).expect("first owns work again"));
    assert!(!second.can_execute(work).expect("second remains fenced"));
}

#[test]
fn cancellation_restores_the_previous_fence_and_refuses_old_messages() {
    let directory = tempfile::tempdir().expect("fixture");
    let first_key = IdentityKey::generate().expect("key");
    let second_key = IdentityKey::generate().expect("key");
    let mut first =
        OwnershipStore::open(&directory.path().join("first"), &first_key).expect("first");
    let mut second =
        OwnershipStore::open(&directory.path().join("second"), &second_key).expect("second");
    let work = &first.create_work().expect("work");
    let forward = first
        .offer(work, second_key.spki(), MANIFEST)
        .expect("forward");
    let ready = second
        .prepare(&forward, first_key.spki(), MANIFEST, &[])
        .expect("ready");
    let old_release = first.release_after_stop(&forward, &ready).expect("release");
    assert!(matches!(
        first.cancel_outgoing(&forward),
        Err(TransferError::State)
    ));
    second
        .accept(&old_release, first_key.spki())
        .expect("activate");

    let reverse = second
        .offer(work, first_key.spki(), MANIFEST)
        .expect("reverse");
    let history = second
        .ownership_history(&reverse)
        .expect("ownership history");
    let ready = first
        .prepare(&reverse, second_key.spki(), MANIFEST, &history)
        .expect("ready");
    let cancellation = second.cancel_outgoing(&reverse).expect("cancel");
    assert_eq!(
        second.cancel_outgoing(&reverse).expect("retry"),
        cancellation
    );
    assert!(matches!(
        second.release_after_stop(&reverse, &ready),
        Err(TransferError::State)
    ));
    assert!(second.can_execute(work).expect("source never released"));
    drop(first);
    drop(second);
    let mut first =
        OwnershipStore::open(&directory.path().join("first"), &first_key).expect("restart first");
    let mut second = OwnershipStore::open(&directory.path().join("second"), &second_key)
        .expect("restart second");
    let [cancellation] = second
        .pending_cancellations()
        .expect("outbox after restart")
        .try_into()
        .expect("one cancellation");
    first
        .cancel_prepared(&cancellation, second_key.spki())
        .expect("discard");
    first
        .cancel_prepared(&cancellation, second_key.spki())
        .expect("repeat");
    second
        .acknowledge_cancellation(cancellation.handover(), first_key.spki())
        .expect("acknowledge");
    second
        .acknowledge_cancellation(cancellation.handover(), first_key.spki())
        .expect("retry ack");
    assert!(second.pending_cancellations().expect("outbox").is_empty());
    assert!(!first.can_execute(work).expect("target remains fenced"));
    assert!(matches!(
        first.prepare(&reverse, second_key.spki(), MANIFEST, &history),
        Err(TransferError::State)
    ));

    let retry = second
        .offer(work, first_key.spki(), MANIFEST)
        .expect("new offer");
    assert_ne!(retry.id, reverse.id);
    let history = second.ownership_history(&retry).expect("ownership history");
    let ready = first
        .prepare(&retry, second_key.spki(), MANIFEST, &history)
        .expect("ready again");
    let release = second.release_after_stop(&retry, &ready).expect("release");
    first.accept(&release, second_key.spki()).expect("activate");
    assert!(first.can_execute(work).expect("now first owns it"));
    assert!(!second.can_execute(work).expect("second is fenced"));
}

#[test]
fn a_return_through_another_device_requires_the_complete_signed_history() {
    let directory = tempfile::tempdir().expect("fixture");
    let first_key = IdentityKey::generate().expect("key");
    let second_key = IdentityKey::generate().expect("key");
    let third_key = IdentityKey::generate().expect("key");
    let mut first =
        OwnershipStore::open(&directory.path().join("first"), &first_key).expect("first");
    let mut second =
        OwnershipStore::open(&directory.path().join("second"), &second_key).expect("second");
    let mut third =
        OwnershipStore::open(&directory.path().join("third"), &third_key).expect("third");
    let work = &first.create_work().expect("work");
    let offer = first
        .offer(work, second_key.spki(), MANIFEST)
        .expect("offer");
    let ready = second
        .prepare(&offer, first_key.spki(), MANIFEST, &[])
        .expect("ready");
    let release = first.release_after_stop(&offer, &ready).expect("release");
    second
        .accept(&release, first_key.spki())
        .expect("second takes over");

    let offer = second
        .offer(work, third_key.spki(), MANIFEST)
        .expect("offer");
    let history = second.ownership_history(&offer).expect("history");
    let ready = third
        .prepare(&offer, second_key.spki(), MANIFEST, &history)
        .expect("ready");
    let release = second.release_after_stop(&offer, &ready).expect("release");
    third
        .accept(&release, second_key.spki())
        .expect("third takes over");

    let offer = third
        .offer(work, first_key.spki(), MANIFEST)
        .expect("return");
    let history = third.ownership_history(&offer).expect("history");
    let mut forged = history.clone();
    forged[0].handover.manifest_sha256 = [0; 32];
    assert!(matches!(
        first.prepare(&offer, third_key.spki(), MANIFEST, &forged),
        Err(TransferError::Proof)
    ));
    assert!(matches!(
        first.prepare(&offer, third_key.spki(), MANIFEST, &history[1..]),
        Err(TransferError::Proof)
    ));
    let ready = first
        .prepare(&offer, third_key.spki(), MANIFEST, &history)
        .expect("ready");
    let release = third.release_after_stop(&offer, &ready).expect("release");
    first
        .accept(&release, third_key.spki())
        .expect("first takes over");
    assert!(first.can_execute(work).expect("first owns work"));
    assert!(!second.can_execute(work).expect("second stays fenced"));
    assert!(!third.can_execute(work).expect("third stays fenced"));
}

#[test]
fn signed_generation_is_a_canonical_decimal_string() {
    let offer = Handover {
        id: CommandId::generate(),
        work_id: WorkId {
            origin: IdentityKey::generate().expect("key").spki().clone(),
            nonce: CommandId::generate(),
        },
        generation: 9_007_199_254_740_993, // Number.MAX_SAFE_INTEGER + 2
        source: IdentityKey::generate().expect("key").spki().clone(),
        target: IdentityKey::generate().expect("key").spki().clone(),
        manifest_sha256: MANIFEST,
    };
    let serialized = serde_json::to_value(&offer).expect("wire");
    assert_eq!(serialized["generation"], "9007199254740993");
    assert_eq!(
        serde_json::from_value::<Handover>(serialized.clone()).expect("round trip"),
        offer
    );
    let mut noncanonical = serialized;
    noncanonical["generation"] = "09007199254740993".into();
    assert!(serde_json::from_value::<Handover>(noncanonical).is_err());
}

#[test]
fn a_paired_device_cannot_start_a_new_chain_for_someone_elses_work() {
    let directory = tempfile::tempdir().expect("fixture");
    let origin = IdentityKey::generate().expect("origin");
    let other = IdentityKey::generate().expect("other paired sender");
    let target_key = IdentityKey::generate().expect("target");
    let source = OwnershipStore::open(&directory.path().join("source"), &origin).expect("source");
    let mut target =
        OwnershipStore::open(&directory.path().join("target"), &target_key).expect("target");
    let work = source.create_work().expect("work");
    let stolen_offer = Handover {
        id: CommandId::generate(),
        work_id: work.clone(),
        generation: 0,
        source: other.spki().clone(),
        target: target_key.spki().clone(),
        manifest_sha256: MANIFEST,
    };
    assert!(matches!(
        target.prepare(&stolen_offer, other.spki(), MANIFEST, &[]),
        Err(TransferError::Proof)
    ));
    assert!(!target.can_execute(&work).expect("unknown work"));
    assert!(
        source
            .can_execute(&work)
            .expect("origin is still the owner")
    );
}

#[test]
fn owns_received_at_reads_only_the_exact_accepted_offer_for_the_exact_device() {
    let directory = tempfile::tempdir().expect("fixture");
    let source_key = IdentityKey::generate().expect("key");
    let target_key = IdentityKey::generate().expect("key");
    let other_key = IdentityKey::generate().expect("key");
    let source_path = directory.path().join("source.sqlite");
    let target_path = directory.path().join("target.sqlite");
    let mut source = OwnershipStore::open(&source_path, &source_key).expect("source");
    let mut target = OwnershipStore::open(&target_path, &target_key).expect("target");
    let work = source.create_work().expect("work");
    let offer = source
        .offer(&work, target_key.spki(), MANIFEST)
        .expect("offer");
    let ready = target
        .prepare(&offer, source_key.spki(), MANIFEST, &[])
        .expect("ready");
    let at = |identity: &IdentityKey, offer: &Handover| {
        OwnershipStore::owns_received_at(&target_path, identity.spki(), offer)
    };
    assert!(!at(&target_key, &offer).expect("only prepared"));
    let release = source.release_after_stop(&offer, &ready).expect("release");
    target.accept(&release, source_key.spki()).expect("accept");
    drop(target);

    assert!(at(&target_key, &offer).expect("accepted"));
    let mut changed = offer.clone();
    changed.manifest_sha256 = [8; 32];
    assert!(!at(&target_key, &changed).expect("another manifest"));
    let mut later = offer.clone();
    later.id = CommandId::generate();
    assert!(!at(&target_key, &later).expect("another offer id"));
    assert!(matches!(
        at(&other_key, &offer),
        Err(TransferError::WrongIdentity)
    ));
    let missing = directory.path().join("absent.sqlite");
    assert!(OwnershipStore::owns_received_at(&missing, target_key.spki(), &offer).is_err());
    assert!(!missing.exists(), "a read never creates a store");
}

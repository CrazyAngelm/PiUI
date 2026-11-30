//! Moving a pair between devices: the freeze, the settled export, the
//! rebased adoption and the release fence, against the fake workspace.

use super::*;
use crate::fusion::broker::{Imported, TransferFreeze};
use crate::fusion::transfer::{
    MAX_TRANSFER_BYTES, Rebase, SettledDocument, TransferRefusal, derive_session_id, received_mode,
};
use tokio::sync::oneshot;

fn nano_pair(lead: PermissionMode, sidekick: PermissionMode) -> FusionPair {
    pair(
        role(HarnessKind::Nano, lead),
        role(HarnessKind::Nano, sidekick),
    )
}

/// A source whose first brief finished and whose report reached the lead.
async fn settled_source(pair: FusionPair) -> (Fixture, String) {
    let fixture = fixture_with(pair);
    let broker = fixture.broker.clone();
    let task = tokio::spawn(async move {
        broker
            .handle(LEAD, &identity("call-1", "h1"), brief(true, 120))
            .await
    });
    let host = Arc::clone(&fixture.host);
    until(|| !host.launches.lock().unwrap().is_empty() && !host.sent.lock().unwrap().is_empty())
        .await;
    let sidekick = fixture.host.sidekick_id();
    fixture
        .host
        .complete(&sidekick, Some("STATUS: done"), TurnOutcome::Succeeded);
    let (answer, claimed) = task.await.unwrap();
    assert_eq!(answer["ok"], true, "{answer}");
    if let Some(round) = claimed {
        fixture.broker.delivery_sent(LEAD, &round).await;
    }
    (fixture, sidekick)
}

fn channel() -> (oneshot::Sender<()>, oneshot::Receiver<()>) {
    oneshot::channel()
}

async fn settled(freeze: &TransferFreeze) {
    let (_keep, mut cancel) = channel();
    assert!(freeze.wait_settled(&mut cancel).await.unwrap());
}

fn destination() -> (Arc<FakeHost>, Arc<MemoryFusionStore>, FusionBroker) {
    let host = Arc::new(FakeHost::default());
    let store = Arc::new(MemoryFusionStore::default());
    let broker = FusionBroker::new(Arc::new(Arc::clone(&host)), store.clone(), true);
    (host, store, broker)
}

const NEW_LEAD: &str = "11111111-1111-4111-8111-111111111111";
const NEW_SIDEKICK: &str = "22222222-2222-4222-8222-222222222222";

fn rebase_for(settled: &SettledDocument) -> Rebase {
    let (lead_mode, sidekick_mode) = settled.local_modes().unwrap();
    Rebase {
        lead_session_id: NEW_LEAD.into(),
        sidekick_session_id: settled.sidekick_session_id().map(|_| NEW_SIDEKICK.into()),
        workspace_id: "workspace-2".into(),
        lead_mode,
        sidekick_mode,
    }
}

#[tokio::test(start_paused = true)]
async fn a_settled_pair_moves_with_every_catalog_id_rebased_and_stays_paused() {
    let (fixture, sidekick) = settled_source(nano_pair(
        PermissionMode::FullAccess,
        PermissionMode::Native,
    ))
    .await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    settled(&freeze).await;
    let export = freeze.checkpoint().await.unwrap();
    freeze.verify_unchanged().await.unwrap();
    assert_eq!(
        export.sidekick_session_id.as_deref(),
        Some(sidekick.as_str())
    );

    let parsed = SettledDocument::parse(&export.journal).unwrap();
    let rebase = rebase_for(&parsed);
    let carried = parsed.rebase(&rebase).unwrap();
    assert_eq!(carried.lead_session_id, NEW_LEAD);
    assert_eq!(carried.workspace_id, "workspace-2");
    assert_eq!(carried.sessions[0].session_id, NEW_SIDEKICK);
    assert_eq!(carried.briefs[0].sidekick_session_id, NEW_SIDEKICK);
    // The answer reference points at the sidekick's native history: kept.
    assert_eq!(
        carried.briefs[0].rounds[0].answer_block_id.as_deref(),
        Some("block-1")
    );
    assert!(carried.briefs[0].rounds[0].baseline_known);
    // Authority never grows: full access arrives as the local native mode.
    assert_eq!(carried.pair.lead.permission_mode, PermissionMode::Native);
    assert_eq!(
        carried.pair.sidekick.permission_mode,
        PermissionMode::Native
    );
    assert!(carried.paused);

    let (host, store, target) = destination();
    assert_eq!(
        target.import_transferred(carried.clone()).await.unwrap(),
        Imported::Adopted
    );
    // Both roles are known before either session can run.
    assert!(matches!(
        target.membership(NEW_SIDEKICK),
        Some((FusionRoleName::Sidekick, lead, HarnessKind::Nano, _)) if lead == NEW_LEAD
    ));
    assert!(matches!(
        target.membership(NEW_LEAD),
        Some((FusionRoleName::Lead, ..))
    ));
    assert!(
        store
            .load_all()
            .iter()
            .any(|stored| stored.lead_session_id == NEW_LEAD && stored.paused)
    );
    // The same pair again changes nothing; a different one under the same
    // ids is refused.
    assert_eq!(
        target.import_transferred(carried.clone()).await.unwrap(),
        Imported::AlreadyAdopted
    );
    let mut other = carried;
    other.workspace_id = "workspace-3".into();
    assert_eq!(
        target.import_transferred(other).await.unwrap_err(),
        TransferRefusal::Conflict
    );
    // Nothing is sent until the person resumes, whatever is queued.
    target.resume_deliveries().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(host.sent.lock().unwrap().is_empty());
    assert!(target.state(NEW_LEAD).await.unwrap().paused);
    freeze.release("work-1", 1).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_frozen_pair_admits_no_round_and_nothing_resumes_it() {
    let (fixture, _) =
        settled_source(nano_pair(PermissionMode::Native, PermissionMode::Native)).await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    let before = fixture.host.sent.lock().unwrap().len();
    let (refused, _) = fixture
        .broker
        .handle(LEAD, &identity("call-2", "h2"), brief(false, 0))
        .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["code"], "pair-stopping");
    // The person's resume and a confirmed message are pending callbacks: both
    // are ignored while the pair is frozen.
    fixture.broker.resume_pair(LEAD).await.unwrap();
    let epoch = fixture.broker.person_message_epoch(LEAD).unwrap();
    fixture.broker.person_message_admitted(LEAD, epoch).await;
    assert!(fixture.broker.state(LEAD).await.unwrap().paused);
    assert_eq!(
        fixture.broker.reset_sidekick(LEAD).await,
        Err(SidekickErrorCode::PairStopping)
    );
    assert_eq!(
        fixture.broker.deliver_again(LEAD, "r1").await,
        Err(SidekickErrorCode::PairStopping)
    );
    assert!(!fixture.broker.deletable(LEAD).await);
    assert_eq!(fixture.host.sent.lock().unwrap().len(), before);
    // A second freeze of the same pair is refused while one is held.
    assert_eq!(
        fixture.broker.freeze_for_transfer(LEAD).await.err(),
        Some(TransferRefusal::Busy)
    );
    freeze.cancel().await.unwrap();
    // Cancelling gives the pair back exactly as it was: not stopped.
    assert!(!fixture.broker.state(LEAD).await.unwrap().paused);
    let (admitted, _) = fixture
        .broker
        .handle(LEAD, &identity("call-3", "h3"), brief(false, 0))
        .await;
    assert_eq!(admitted["ok"], true, "{admitted}");
}

#[tokio::test(start_paused = true)]
async fn a_stop_by_the_person_during_the_freeze_survives_a_cancelled_move() {
    let (fixture, _) =
        settled_source(nano_pair(PermissionMode::Native, PermissionMode::Native)).await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    assert!(fixture.broker.pause_pair(LEAD).await.unwrap());
    freeze.cancel().await.unwrap();
    assert!(fixture.broker.state(LEAD).await.unwrap().paused);

    // A pair the person had already stopped stays stopped after a cancel.
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    freeze.cancel().await.unwrap();
    assert!(fixture.broker.state(LEAD).await.unwrap().paused);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_move_whose_freeze_was_given_up_leaves_the_pair_paused() {
    let (fixture, _) =
        settled_source(nano_pair(PermissionMode::Native, PermissionMode::Native)).await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    settled(&freeze).await;
    freeze.checkpoint().await.unwrap();
    // The outcome was unknown, so the handle was given up with the pair sealed.
    freeze.hold();
    assert_eq!(
        fixture.broker.freeze_for_transfer(LEAD).await.err(),
        Some(TransferRefusal::Busy)
    );

    // The cancellation then committed durably: the fence clears, but nothing
    // runs by itself. A person resumes the pair.
    fixture
        .broker
        .recover_cancelled_transfer(LEAD)
        .await
        .unwrap();
    assert!(fixture.broker.state(LEAD).await.unwrap().paused);
    fixture.broker.resume_pair(LEAD).await.unwrap();
    assert!(!fixture.broker.state(LEAD).await.unwrap().paused);
    assert_eq!(
        fixture.broker.recover_cancelled_transfer("nope").await,
        Err(TransferRefusal::NotFusionLead)
    );

    // A released pair is never recovered: the destination owns it for good.
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    settled(&freeze).await;
    freeze.checkpoint().await.unwrap();
    freeze.release("work-1", 1).await.unwrap();
    assert_eq!(
        fixture.broker.recover_cancelled_transfer(LEAD).await,
        Err(TransferRefusal::Fenced)
    );
    assert!(fixture.broker.state(LEAD).await.unwrap().paused);
}

#[tokio::test(start_paused = true)]
async fn waiting_for_an_open_round_never_aborts_it_and_cancel_keeps_the_pair_local() {
    let fixture = fixture_with(nano_pair(PermissionMode::Native, PermissionMode::Native));
    let (started, _) = fixture
        .broker
        .handle(LEAD, &identity("call-1", "h1"), brief(false, 0))
        .await;
    assert_eq!(started["ok"], true, "{started}");
    let host = Arc::clone(&fixture.host);
    until(|| !host.launches.lock().unwrap().is_empty() && !host.sent.lock().unwrap().is_empty())
        .await;
    let sidekick = fixture.host.sidekick_id();

    let freeze = Arc::new(fixture.broker.freeze_for_transfer(LEAD).await.unwrap());
    let (stop, mut cancel) = channel();
    let waiter = {
        let freeze = Arc::clone(&freeze);
        tokio::spawn(async move { freeze.wait_settled(&mut cancel).await })
    };
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(!waiter.is_finished(), "an open round is waited for");
    assert!(fixture.host.interrupts.lock().unwrap().is_empty());
    // The strict checkpoint refuses it.
    assert_eq!(
        freeze.checkpoint().await.err(),
        Some(TransferRefusal::NotSettled)
    );
    stop.send(()).unwrap();
    assert!(!waiter.await.unwrap().unwrap(), "cancelled, not settled");
    assert!(fixture.host.interrupts.lock().unwrap().is_empty());

    // The round finishes by itself; the pair settles with a queued report.
    fixture
        .host
        .complete(&sidekick, Some("STATUS: done"), TurnOutcome::Succeeded);
    let (_keep, mut cancel) = channel();
    assert!(freeze.wait_settled(&mut cancel).await.unwrap());
    let export = freeze.checkpoint().await.unwrap();
    let parsed = SettledDocument::parse(&export.journal).unwrap();
    let carried = parsed.clone().rebase(&rebase_for(&parsed)).unwrap();
    let round = &carried.briefs[0].rounds[0];
    assert!(
        round
            .delivery
            .as_ref()
            .is_some_and(|delivery| delivery.state == DeliveryState::Queued)
    );
    Arc::into_inner(freeze).unwrap().cancel().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_released_pair_is_fenced_for_good_even_after_a_restart() {
    let (fixture, _) =
        settled_source(nano_pair(PermissionMode::Native, PermissionMode::Native)).await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    settled(&freeze).await;
    assert_eq!(
        fixture.broker.mark_transferred("nope", "w", 1).await,
        Err(TransferRefusal::NotFusionLead)
    );
    freeze.checkpoint().await.unwrap();
    // Sealed: only reads are answered.
    let (refused, _) = fixture
        .broker
        .handle(LEAD, &identity("call-9", "h9"), op(json!({"op": "reset"})))
        .await;
    assert_eq!(refused["ok"], false, "{refused}");
    let (status, _) = fixture
        .broker
        .handle(
            LEAD,
            &identity("call-10", "h10"),
            op(json!({"op": "status"})),
        )
        .await;
    assert_eq!(status["ok"], true, "{status}");
    freeze.release("work-1", 1).await.unwrap();

    assert_eq!(
        fixture.broker.freeze_for_transfer(LEAD).await.err(),
        Some(TransferRefusal::Fenced)
    );
    fixture.broker.resume_pair(LEAD).await.unwrap();
    assert!(fixture.broker.state(LEAD).await.unwrap().paused);
    // The same release again is a no-op; another one is refused.
    fixture
        .broker
        .mark_transferred(LEAD, "work-1", 1)
        .await
        .unwrap();
    assert_eq!(
        fixture.broker.mark_transferred(LEAD, "work-2", 1).await,
        Err(TransferRefusal::Conflict)
    );

    // A restart keeps the fence: the journal records the release.
    let restarted = FusionBroker::new(
        Arc::new(Arc::clone(&fixture.host)),
        fixture.store.clone(),
        true,
    );
    let (refused, _) = restarted
        .handle(LEAD, &identity("call-11", "h11"), brief(false, 0))
        .await;
    assert_eq!(refused["ok"], false, "{refused}");
    restarted.resume_pair(LEAD).await.unwrap();
    restarted.resume_deliveries().await;
    assert!(restarted.state(LEAD).await.unwrap().paused);
    assert_eq!(
        restarted.freeze_for_transfer(LEAD).await.err(),
        Some(TransferRefusal::Fenced)
    );
    // The stale chat of a released pair may be deleted by the person.
    assert!(restarted.deletable(LEAD).await);
}

#[tokio::test(start_paused = true)]
async fn dropping_a_freeze_cancels_the_move() {
    let (fixture, _) =
        settled_source(nano_pair(PermissionMode::Native, PermissionMode::Native)).await;
    {
        let _freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
        assert!(fixture.broker.state(LEAD).await.unwrap().paused);
    }
    // The restore runs in a task the drop spawned.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!fixture.broker.state(LEAD).await.unwrap().paused);
}

#[tokio::test(start_paused = true)]
async fn a_pair_that_cannot_move_is_refused_before_anything_is_frozen() {
    // A Claude Code lead is not a Nano pair.
    let fixture = fixture();
    assert_eq!(
        fixture.broker.freeze_for_transfer(LEAD).await.err(),
        Some(TransferRefusal::Unsupported)
    );
    assert_eq!(
        fixture.broker.transfer_eligibility("ordinary").await.err(),
        Some(TransferRefusal::NotFusionLead)
    );
    assert!(!fixture.broker.state(LEAD).await.unwrap().paused);
    // A sidekick of another harness is refused as well.
    let mixed = fixture_with(pair(
        role(HarnessKind::Nano, PermissionMode::FullAccess),
        role(HarnessKind::ClaudeCode, PermissionMode::FullAccess),
    ));
    assert_eq!(
        mixed.broker.freeze_for_transfer(LEAD).await.err(),
        Some(TransferRefusal::Unsupported)
    );
    // A lead that never briefed a sidekick still moves (no sidekick session).
    let fresh = fixture_with(nano_pair(PermissionMode::Native, PermissionMode::Native));
    let info = fresh.broker.transfer_eligibility(LEAD).await.unwrap();
    assert_eq!(info.sidekick_session_id, None);
}

#[tokio::test(start_paused = true)]
async fn an_uncertain_round_needs_the_person_and_is_never_waited_for() {
    let fixture = fixture_with(nano_pair(PermissionMode::Native, PermissionMode::Native));
    fixture.host.unknown_send.store(true, Ordering::Release);
    let _ = fixture
        .broker
        .handle(LEAD, &identity("call-1", "h1"), brief(false, 0))
        .await;
    until(|| !fixture.host.sent.lock().unwrap().is_empty()).await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    let (_keep, mut cancel) = channel();
    assert_eq!(
        freeze.wait_settled(&mut cancel).await.err(),
        Some(TransferRefusal::NotSettled)
    );
    assert_eq!(
        freeze.checkpoint().await.err(),
        Some(TransferRefusal::NotSettled)
    );
}

#[tokio::test(start_paused = true)]
async fn a_received_journal_must_be_exactly_the_exported_settled_pair() {
    let (fixture, _) = settled_source(nano_pair(
        PermissionMode::FullAccess,
        PermissionMode::ReadOnly,
    ))
    .await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    settled(&freeze).await;
    let export = freeze.checkpoint().await.unwrap();
    let parsed = SettledDocument::parse(&export.journal).unwrap();
    // A read-only sidekick of a full-access lead stays read-only and lawful.
    assert_eq!(
        parsed.local_modes().unwrap(),
        (PermissionMode::Native, PermissionMode::ReadOnly)
    );
    // The caller cannot widen the modes the rules derive.
    let mut widened = rebase_for(&parsed);
    widened.sidekick_mode = PermissionMode::Native;
    assert_eq!(
        parsed.clone().rebase(&widened).err(),
        Some(TransferRefusal::Ceiling)
    );
    // A sidekick id is required exactly when there is a sidekick session.
    let mut missing = rebase_for(&parsed);
    missing.sidekick_session_id = None;
    assert_eq!(
        parsed.clone().rebase(&missing).err(),
        Some(TransferRefusal::Invalid)
    );
    // A rebase never maps two sessions onto one id or onto the lead.
    let mut clash = rebase_for(&parsed);
    clash.sidekick_session_id = Some(clash.lead_session_id.clone());
    assert_eq!(
        parsed.clone().rebase(&clash).err(),
        Some(TransferRefusal::Invalid)
    );

    let mut value: Value = serde_json::from_slice(&export.journal).unwrap();
    for (key, new) in [
        ("/format", json!("something-else")),
        ("/version", json!(2)),
        ("/document/protocol", json!(9)),
        ("/document/pair/lead/harness", json!("claude-code")),
        ("/document/briefs/0/rounds/0/state", json!("running")),
        ("/document/briefs/0/sidekickSessionId", json!("unknown")),
        (
            "/document/pair/sidekick/permissionMode",
            json!("workspace-write"),
        ),
        (
            "/document/transferred",
            json!({"work": "w", "generation": 1, "releasedAt": "t"}),
        ),
    ] {
        let mut changed = value.clone();
        match changed.pointer_mut(key) {
            Some(slot) => *slot = new,
            // A field the exporter leaves out when unset.
            None => {
                let (parent, name) = key.rsplit_once('/').unwrap();
                changed.pointer_mut(parent).unwrap()[name] = new;
            }
        }
        let bytes = serde_json::to_vec(&changed).unwrap();
        assert!(SettledDocument::parse(&bytes).is_err(), "{key}");
    }
    value["extra"] = json!(1);
    assert!(SettledDocument::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    assert!(SettledDocument::parse(&vec![b' '; MAX_TRANSFER_BYTES + 1]).is_err());
    assert!(SettledDocument::parse(b"not json").is_err());
}

#[tokio::test(start_paused = true)]
async fn a_destination_may_narrow_the_received_modes_to_read_only_and_never_widen_them() {
    let (fixture, _) =
        settled_source(nano_pair(PermissionMode::Native, PermissionMode::Native)).await;
    let freeze = fixture.broker.freeze_for_transfer(LEAD).await.unwrap();
    settled(&freeze).await;
    let export = freeze.checkpoint().await.unwrap();
    let parsed = SettledDocument::parse(&export.journal).unwrap();
    assert_eq!(
        parsed.local_modes().unwrap(),
        (PermissionMode::Native, PermissionMode::Native)
    );
    let with = |lead_mode, sidekick_mode| Rebase {
        lead_mode,
        sidekick_mode,
        ..rebase_for(&parsed)
    };
    let (read_only, native) = (PermissionMode::ReadOnly, PermissionMode::Native);

    // Both roles read-only: allowed, bound to the local ids and still paused.
    let carried = parsed.clone().rebase(&with(read_only, read_only)).unwrap();
    assert_eq!(carried.pair.lead.permission_mode, read_only);
    assert_eq!(carried.pair.sidekick.permission_mode, read_only);
    assert_eq!(carried.lead_session_id, NEW_LEAD);
    assert_eq!(carried.sessions[0].session_id, NEW_SIDEKICK);
    assert_eq!(carried.briefs[0].sidekick_session_id, NEW_SIDEKICK);
    assert_eq!(
        carried.briefs[0].rounds[0].answer_block_id.as_deref(),
        Some("block-1")
    );
    assert!(carried.paused);
    // Only the sidekick narrowed: the lead keeps the local mode.
    let carried = parsed.clone().rebase(&with(native, read_only)).unwrap();
    assert_eq!(carried.pair.lead.permission_mode, native);
    assert_eq!(carried.pair.sidekick.permission_mode, read_only);
    let (_host, _store, desktop) = destination();
    assert_eq!(
        desktop.import_transferred(carried).await.unwrap(),
        Imported::Adopted
    );
    // A read-only lead cannot keep a native sidekick: the ceiling holds.
    assert_eq!(
        parsed.clone().rebase(&with(read_only, native)).err(),
        Some(TransferRefusal::Ceiling)
    );
    // Nothing beyond the local mode: not the source's full access, not a mode
    // that is never moved.
    for beyond in [PermissionMode::FullAccess, PermissionMode::WorkspaceWrite] {
        assert_eq!(
            parsed.clone().rebase(&with(beyond, native)).err(),
            Some(TransferRefusal::Ceiling)
        );
        assert_eq!(
            parsed.clone().rebase(&with(native, beyond)).err(),
            Some(TransferRefusal::Ceiling)
        );
    }

    // The narrowed pair is adopted read-only and paused.
    let carried = parsed.clone().rebase(&with(read_only, read_only)).unwrap();
    let (_host, _store, target) = destination();
    assert_eq!(
        target.import_transferred(carried).await.unwrap(),
        Imported::Adopted
    );
    let state = target.state(NEW_LEAD).await.unwrap();
    assert!(state.paused);
    assert_eq!(state.pair.lead.permission_mode, read_only);
    assert_eq!(state.pair.sidekick.permission_mode, read_only);
}

#[test]
fn derived_ids_are_stable_distinct_uuids_and_modes_never_grow() {
    let a = derive_session_id("parent", "sidekick");
    assert_eq!(a, derive_session_id("parent", "sidekick"));
    assert_ne!(a, derive_session_id("parent", "other"));
    assert_ne!(a, derive_session_id("other", "sidekick"));
    assert!(uuid::Uuid::parse_str(&a).is_ok());
    assert_eq!(
        received_mode(PermissionMode::ReadOnly),
        Some(PermissionMode::ReadOnly)
    );
    assert_eq!(
        received_mode(PermissionMode::Native),
        Some(PermissionMode::Native)
    );
    assert_eq!(
        received_mode(PermissionMode::FullAccess),
        Some(PermissionMode::Native)
    );
    assert_eq!(received_mode(PermissionMode::WorkspaceWrite), None);
}

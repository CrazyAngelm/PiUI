//! Which accepted work this installation reopens on its own, and how a replayed
//! acceptance is finished. Nothing here sends a prompt or replays a tool call:
//! the native session only reopens at the history it already has.

use std::fs;
use std::path::Path;

use piui_remote_host::identity::Spki;
use piui_remote_host::ids::{AccountId, CommandId};
use piui_remote_host::work_transfer::{Activation, Handover, OwnershipStore, WorkId};

use crate::admission::Admission;

/// What to do with a freshly decided activation of an exact incoming offer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Open the native session, then acknowledge Active.
    Start,
    /// The exact generation already has a live native session.
    Live,
    Refuse,
}

/// `owned` is the durable ownership of this exact offer after the decision,
/// `existing` that a live session already owned it before the exchange, and
/// `live` that a live native session exists now.
pub(crate) fn plan(activation: Activation, owned: bool, existing: bool, live: bool) -> Plan {
    match activation {
        Activation::Accepted if owned && !existing => Plan::Start,
        // A replay after a lost Active acknowledgement, or after the process
        // died between the durable acceptance and the native launch.
        Activation::AlreadyAccepted if owned && live => Plan::Live,
        Activation::AlreadyAccepted if owned => Plan::Start,
        _ => Plan::Refuse,
    }
}

/// The exact admission this owner already recorded for this exact offer.
pub(crate) fn previously_admitted(
    root: &Path,
    account: &AccountId,
    workspace: &str,
    offer: &Handover,
    ownership: &OwnershipStore<'_>,
) -> bool {
    Admission::load(root, offer.id).is_ok_and(|record| {
        record.handover == *offer && record.account == *account && record.workspace == workspace
    }) && ownership.owns_received(offer).unwrap_or(false)
}

/// The admission records of this account and workspace that name this device
/// as the target, in transfer ID order. Ownership is checked by the callers.
fn admissions(root: &Path, account: &AccountId, workspace: &str, own: &Spki) -> Vec<Admission> {
    let Ok(entries) = fs::read_dir(root.join("work")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(id) = CommandId::parse(name) else {
            continue;
        };
        if id.to_string() != name {
            continue;
        }
        let Ok(record) = Admission::load(root, id) else {
            continue;
        };
        if record.account == *account
            && record.workspace == workspace
            && record.handover.target == *own
        {
            found.push(record);
        }
    }
    found.sort_by_key(|record| record.handover.id.to_string());
    found
}

/// The first record of each work, so one work is never listed twice.
fn one_per_work(records: Vec<Admission>) -> Vec<CommandId> {
    let mut chosen: Vec<(CommandId, WorkId)> = Vec::new();
    for record in records {
        if chosen
            .iter()
            .all(|(_, seen)| seen != &record.handover.work_id)
        {
            chosen.push((record.handover.id, record.handover.work_id));
        }
    }
    chosen.into_iter().map(|(id, _)| id).collect()
}

/// Transfer IDs of admission records that are still exactly this device's
/// current, durably accepted work for this account and workspace. A record for
/// work that was only prepared, handed away, cancelled, superseded by a later
/// generation or admitted under another account or workspace is never listed.
/// At most one transfer is listed for any one work.
pub(crate) fn recoverable(
    root: &Path,
    account: &AccountId,
    workspace: &str,
    own: &Spki,
    ownership: &OwnershipStore<'_>,
) -> Vec<CommandId> {
    let owned = admissions(root, account, workspace, own)
        .into_iter()
        .filter(|record| ownership.owns_received(&record.handover).unwrap_or(false))
        .collect();
    one_per_work(owned)
}

/// Transfer IDs whose return was fenced with an exact offer to the sender
/// and then neither confirmed Active nor cancelled, for instance because the
/// process died in between. The work runs nowhere until the owner decides:
/// continue or reconcile with `return`, or keep it here with `cancel-return`
/// (which refuses once the release committed). A confirmed or cancelled
/// offer is not pending any more.
pub(crate) fn pending_returns(
    root: &Path,
    db: &Path,
    (account, workspace): (&AccountId, &str),
    own: &Spki,
    ownership: &OwnershipStore<'_>,
) -> Vec<CommandId> {
    let pending = admissions(root, account, workspace, own)
        .into_iter()
        .filter(|record| {
            let handover = &record.handover;
            if ownership.owns_received(handover).unwrap_or(true) {
                return false;
            }
            let Ok(Some(offer)) = ownership.outgoing(&handover.work_id) else {
                return false;
            };
            offer.source == *own
                && offer.target == handover.source
                && OwnershipStore::recover_generation_at(db, own, &offer.work_id, offer.generation)
                    .ok()
                    .flatten()
                    .is_some_and(|recovery| !recovery.activated)
        })
        .collect();
    one_per_work(pending)
}

#[cfg(test)]
mod tests {
    use piui_remote_host::identity::IdentityKey;
    use piui_remote_host::work_transfer::TransferError;

    use super::*;
    use crate::permission::Permission;

    fn account() -> AccountId {
        AccountId::parse("headless-test").unwrap()
    }

    /// Source offers, target stages, source releases, target accepts.
    fn move_work(
        (source, source_key): (&mut OwnershipStore<'_>, &IdentityKey),
        (target, target_key): (&mut OwnershipStore<'_>, &IdentityKey),
        work: &WorkId,
        digest: [u8; 32],
    ) -> Handover {
        let offer = source.offer(work, target_key.spki(), digest).unwrap();
        let history = source.ownership_history(&offer).unwrap();
        let ready = target
            .prepare(&offer, source_key.spki(), digest, &history)
            .unwrap();
        let released = source.release_after_stop(&offer, &ready).unwrap();
        assert_eq!(
            target.accept(&released, source_key.spki()).unwrap(),
            Activation::Accepted
        );
        offer
    }

    fn admit(root: &Path, offer: &Handover, account: AccountId, workspace: &str) {
        fs::create_dir_all(root.join("work").join(offer.id.to_string())).unwrap();
        Admission {
            handover: offer.clone(),
            account,
            workspace: workspace.to_owned(),
            permission: Permission::default(),
        }
        .write(root)
        .unwrap();
    }

    #[test]
    fn automatic_restore_lists_only_exact_accepted_work_owned_here() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source_key = IdentityKey::generate().unwrap();
        let target_key = IdentityKey::generate().unwrap();
        let mut source = OwnershipStore::open(&root.join("source.sqlite3"), &source_key).unwrap();
        let mut target = OwnershipStore::open(&root.join("target.sqlite3"), &target_key).unwrap();

        // The one record that must come back.
        let work = source.create_work().unwrap();
        let owned = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &work,
            [1; 32],
        );
        admit(&root, &owned, account(), "workspace");

        // Only prepared: the source never released it.
        let staged_work = source.create_work().unwrap();
        let staged = source
            .offer(&staged_work, target_key.spki(), [2; 32])
            .unwrap();
        target
            .prepare(&staged, source_key.spki(), [2; 32], &[])
            .unwrap();
        admit(&root, &staged, account(), "workspace");

        // Accepted, but admitted under another workspace and another account.
        let other_workspace = source.create_work().unwrap();
        let wrong_workspace = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &other_workspace,
            [3; 32],
        );
        admit(&root, &wrong_workspace, account(), "another-workspace");
        let other_account = source.create_work().unwrap();
        let wrong_account = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &other_account,
            [4; 32],
        );
        admit(
            &root,
            &wrong_account,
            AccountId::parse("another-account").unwrap(),
            "workspace",
        );

        // Accepted here, then offered onward: this device no longer owns it.
        let returned_work = source.create_work().unwrap();
        let returned = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &returned_work,
            [5; 32],
        );
        admit(&root, &returned, account(), "workspace");
        target
            .offer(&returned_work, source_key.spki(), [6; 32])
            .unwrap();

        // Debris that is not a transfer directory.
        fs::create_dir_all(root.join("work").join("not-a-transfer")).unwrap();
        fs::write(root.join("work").join("stray-file"), b"x").unwrap();

        let found = recoverable(&root, &account(), "workspace", target_key.spki(), &target);
        assert_eq!(found, vec![owned.id]);
        // A device that is not the target never recovers a foreign record.
        assert!(recoverable(&root, &account(), "workspace", source_key.spki(), &target).is_empty());
        assert!(previously_admitted(
            &root,
            &account(),
            "workspace",
            &owned,
            &target
        ));
        assert!(!previously_admitted(
            &root,
            &account(),
            "workspace",
            &staged,
            &target
        ));
        assert!(!previously_admitted(
            &root,
            &account(),
            "another-workspace",
            &owned,
            &target
        ));
    }

    #[test]
    fn automatic_restore_lists_one_transfer_per_work_after_a_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source_key = IdentityKey::generate().unwrap();
        let target_key = IdentityKey::generate().unwrap();
        let mut source = OwnershipStore::open(&root.join("source.sqlite3"), &source_key).unwrap();
        let mut target = OwnershipStore::open(&root.join("target.sqlite3"), &target_key).unwrap();
        let work = source.create_work().unwrap();
        let first = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &work,
            [7; 32],
        );
        admit(&root, &first, account(), "workspace");
        // Back to the source and out again to the target.
        move_work(
            (&mut target, &target_key),
            (&mut source, &source_key),
            &work,
            [8; 32],
        );
        let second = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &work,
            [9; 32],
        );
        admit(&root, &second, account(), "workspace");
        assert_ne!(first.id, second.id);
        let found = recoverable(&root, &account(), "workspace", target_key.spki(), &target);
        assert_eq!(found, vec![second.id]);
    }

    #[test]
    fn a_return_that_never_reached_active_is_listed_until_it_is_settled() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source_key = IdentityKey::generate().unwrap();
        let target_key = IdentityKey::generate().unwrap();
        let mut source = OwnershipStore::open(&root.join("source.sqlite3"), &source_key).unwrap();
        let db = root.join("target.sqlite3");
        let mut target = OwnershipStore::open(&db, &target_key).unwrap();
        let work = source.create_work().unwrap();
        let owned = move_work(
            (&mut source, &source_key),
            (&mut target, &target_key),
            &work,
            [1; 32],
        );
        admit(&root, &owned, account(), "workspace");
        let pending = |store: &OwnershipStore<'_>| {
            pending_returns(
                &root,
                &db,
                (&account(), "workspace"),
                target_key.spki(),
                store,
            )
        };
        let running = |store: &OwnershipStore<'_>| {
            recoverable(&root, &account(), "workspace", target_key.spki(), store)
        };
        assert!(pending(&target).is_empty());
        assert_eq!(running(&target), vec![owned.id]);

        // Fenced: it runs nowhere, and the owner must decide.
        let back = target.offer(&work, source_key.spki(), [2; 32]).unwrap();
        assert_eq!(pending(&target), vec![owned.id]);
        assert!(running(&target).is_empty());

        // Cancelled: this device owns it again and nothing is pending.
        target.cancel_outgoing(&back).unwrap();
        assert!(pending(&target).is_empty());
        assert_eq!(running(&target), vec![owned.id]);

        // Released but never confirmed Active: still pending, never running.
        let back = target.offer(&work, source_key.spki(), [3; 32]).unwrap();
        let history = target.ownership_history(&back).unwrap();
        let ready = source
            .prepare(&back, target_key.spki(), [3; 32], &history)
            .unwrap();
        target.release_after_stop(&back, &ready).unwrap();
        assert_eq!(pending(&target), vec![owned.id]);
        assert!(running(&target).is_empty());
        // A cancellation can no longer undo the committed release. `cancel-return`
        // relies on exactly this answer to report status without starting anything.
        assert!(matches!(
            target.cancel_outgoing(&back),
            Err(TransferError::State)
        ));

        // Confirmed Active by the destination: settled.
        target
            .acknowledge_activation(&back, source_key.spki())
            .unwrap();
        assert!(pending(&target).is_empty());
        assert!(running(&target).is_empty());
    }

    #[test]
    fn a_replayed_acceptance_without_a_live_launch_is_finished() {
        // The regression: this used to be refused, so the source never saw Active.
        assert_eq!(
            plan(Activation::AlreadyAccepted, true, false, false),
            Plan::Start
        );
        assert_eq!(
            plan(Activation::AlreadyAccepted, true, true, true),
            Plan::Live
        );
        assert_eq!(
            plan(Activation::AlreadyAccepted, true, false, true),
            Plan::Live
        );
        assert_eq!(plan(Activation::Accepted, true, false, false), Plan::Start);
        // A session that was live before the exchange cannot be a new acceptance.
        assert_eq!(plan(Activation::Accepted, true, true, true), Plan::Refuse);
        // Without durable ownership nothing starts, whatever the decision said.
        assert_eq!(
            plan(Activation::AlreadyAccepted, false, false, false),
            Plan::Refuse
        );
        assert_eq!(
            plan(Activation::AlreadyAccepted, false, false, true),
            Plan::Refuse
        );
        assert_eq!(
            plan(Activation::Accepted, false, false, false),
            Plan::Refuse
        );
    }
}

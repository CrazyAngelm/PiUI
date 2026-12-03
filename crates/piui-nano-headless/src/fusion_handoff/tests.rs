//! Process-free tests of the received-pair role: the durable owner, the
//! admission before acceptance, the journal adoption through the shared
//! broker, and the console surface. Nothing here starts a Nano process or
//! reaches a network.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use piui_nano::wire::{NanoModeInputV1, NanoModeTierV1};
use piui_nano::{NanoModeIdV1, NanoModeV1};
use piui_remote_host::identity::IdentityKey;
use piui_remote_host::ids::CommandId;
use piui_remote_host::work_transfer::{Activation, Handover, OwnershipStore, WorkId};
use piui_runtime::fusion::broker::TransferFreeze;
use piui_runtime::fusion::model::{
    FUSION_PROTOCOL, FusionDocument, FusionOptions, FusionPair, FusionRole, FusionSidekickSession,
    FusionStats,
};
use piui_runtime::fusion::transfer::{self, Settle, TransferRefusal};
use piui_runtime::fusion::{FusionBroker, MemoryFusionStore, OfflineHost};
use piui_runtime::work_checkpoint::{
    PermissionMode as Signed, PreparedCheckpoint, PreparedFusion, PreparedFusionSidekick,
};
use piui_runtime::workspace_runtime::{HarnessKind, PermissionMode, WorkspaceModel};

use super::admit::rebase;
use super::*;

// ----- owner ---------------------------------------------------------------

pub(crate) struct Moved {
    _temp: tempfile::TempDir,
    pub(crate) db: PathBuf,
    pub(crate) source: &'static IdentityKey,
    pub(crate) work: WorkId,
    pub(crate) offer: Handover,
}

/// The source offers, the target stages, the source releases, the target
/// accepts: the exact sequence a received transfer has.
pub(crate) fn moved() -> (Moved, OwnershipStore<'static>) {
    // The store borrows its key; leak it for the life of one test process.
    let source_key: &'static IdentityKey = Box::leak(Box::new(IdentityKey::generate().unwrap()));
    let target_key: &'static IdentityKey = Box::leak(Box::new(IdentityKey::generate().unwrap()));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut source = OwnershipStore::open(&root.join("source.sqlite3"), source_key).unwrap();
    let db = root.join("target.sqlite3");
    let mut target = OwnershipStore::open(&db, target_key).unwrap();
    let work = source.create_work().unwrap();
    let digest = [1; 32];
    let offer = source.offer(&work, target_key.spki(), digest).unwrap();
    let history = source.ownership_history(&offer).unwrap();
    let ready = target
        .prepare(&offer, source_key.spki(), digest, &history)
        .unwrap();
    let released = source.release_after_stop(&offer, &ready).unwrap();
    assert_eq!(
        target.accept(&released, source_key.spki()).unwrap(),
        Activation::Accepted
    );
    (
        Moved {
            _temp: temp,
            db,
            source: source_key,
            work,
            offer,
        },
        target,
    )
}

#[test]
fn the_owner_holds_only_the_exact_accepted_generation() {
    let (moved, mut target) = moved();
    let owner = Owner::new(moved.db.clone(), moved.offer.clone());
    assert!(owner.holds(), "the accepted transfer is owned here");

    // Not the exact offer: another transfer of the same work never owns.
    let mut other = moved.offer.clone();
    other.manifest_sha256 = [9; 32];
    assert!(!Owner::new(moved.db.clone(), other).holds());
    let mut later = moved.offer.clone();
    later.generation += 1;
    assert!(!Owner::new(moved.db.clone(), later).holds());
    // A store that does not exist owns nothing.
    assert!(
        !Owner::new(
            moved.db.with_file_name("missing.sqlite3"),
            moved.offer.clone()
        )
        .holds()
    );

    // A return fences execution at once, before any release.
    let back = target
        .offer(&moved.work, moved.source.spki(), [2; 32])
        .unwrap();
    assert!(!owner.holds(), "an outgoing offer fences every operation");
    // Cancelled: the same accepted generation owns again.
    target.cancel_outgoing(&back).unwrap();
    assert!(owner.holds());
}

// ----- admission -----------------------------------------------------------

fn offered(id: NanoModeIdV1, available: bool) -> NanoModeV1 {
    NanoModeV1 {
        id,
        name: format!("{} mode", id.as_str()),
        tier: NanoModeTierV1::Mixed,
        available,
        locked_reason: None,
        cost_hint: None,
        context_window: None,
        max_output_tokens: None,
        input: vec![NanoModeInputV1::Text],
        reasoning: false,
    }
}

pub(crate) fn modes() -> Vec<NanoModeV1> {
    vec![
        offered(NanoModeIdV1::Auto, true),
        offered(NanoModeIdV1::Smart, false),
    ]
}

fn role(mode: PermissionMode, model: &str) -> FusionRole {
    FusionRole {
        harness: HarnessKind::Nano,
        model: Some(WorkspaceModel {
            id: model.into(),
            provider: Some("nano".into()),
            name: "Desktop name".into(),
            thinking_levels: None,
        }),
        thinking_level: None,
        service_tier: None,
        permission_mode: mode,
    }
}

pub(crate) fn document(mode: PermissionMode, sidekick: Option<&str>) -> FusionDocument {
    FusionDocument {
        protocol: FUSION_PROTOCOL,
        lead_session_id: "desktop-lead".into(),
        workspace_id: "desktop-workspace".into(),
        pair: FusionPair {
            lead: role(mode, "auto"),
            sidekick: role(mode, "auto"),
            options: FusionOptions::default(),
        },
        sessions: sidekick
            .map(|id| FusionSidekickSession {
                session_id: id.into(),
                harness: HarnessKind::Nano,
                retired: false,
                retired_reason: None,
                created_at: "2026-11-29T00:00:00Z".into(),
            })
            .into_iter()
            .collect(),
        briefs: Vec::new(),
        stats: FusionStats::default(),
        revision: 4,
        next_brief: 0,
        next_round: 0,
        calls: Vec::new(),
        folded_briefs: 0,
        call_tombstones: Vec::new(),
        round_hosts: Vec::new(),
        paused: true,
        transferred: None,
    }
}

pub(crate) struct Staged {
    _temp: tempfile::TempDir,
    pub(crate) prepared: PreparedCheckpoint,
}

pub(crate) fn staged(document: &FusionDocument, sidekick: Option<(&str, Signed)>) -> Staged {
    let temp = tempfile::tempdir().unwrap();
    let stage = temp.path().canonicalize().unwrap();
    let journal = stage.join("journal.jsonl");
    let export = transfer::export_document(document, document.revision).unwrap();
    fs::write(&journal, export.journal).unwrap();
    Staged {
        prepared: PreparedCheckpoint {
            native_id: "lead-native".into(),
            native_path: stage.join("lead.jsonl"),
            project_path: stage.join("project"),
            attachments: Vec::new(),
            manifest_sha256: [0; 32],
            permission_mode: Signed::ReadOnly,
            fusion: Some(PreparedFusion {
                journal,
                sidekick: sidekick.map(|(session, mode)| PreparedFusionSidekick {
                    session_id: session.into(),
                    native_id: "sidekick-native".into(),
                    native_path: stage.join("sidekick.jsonl"),
                    permission_mode: mode,
                }),
            }),
            native: None,
        },
        _temp: temp,
    }
}

#[test]
fn a_settled_read_only_pair_is_admitted_with_the_workspaces_own_model_names() {
    let doc = document(PermissionMode::ReadOnly, Some("desktop-sidekick"));
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    let admitted = admit(&pair.prepared, &modes()).expect("admitted");
    assert_eq!(admitted.lead_model.id, "auto");
    assert_eq!(admitted.lead_model.name, "auto mode");
    assert_eq!(admitted.sidekick_model.provider.as_deref(), Some("nano"));
    // A pair that never sent a brief has no sidekick session, and none is
    // signed either.
    let bare = document(PermissionMode::ReadOnly, None);
    let pair = staged(&bare, None);
    assert!(admit(&pair.prepared, &modes()).is_ok());
}

/// A journal whose roles carry the given modes, with the manifest signing
/// exactly those modes (a sidekick is signed only when it has a session).
fn signed_pair(lead: PermissionMode, sidekick: PermissionMode, session: bool) -> Staged {
    let mut doc = document(lead, session.then_some("desktop-sidekick"));
    doc.pair.sidekick.permission_mode = sidekick;
    let to_signed = |mode| match mode {
        PermissionMode::Native => Signed::Native,
        PermissionMode::FullAccess => Signed::FullAccess,
        _ => Signed::ReadOnly,
    };
    let mut pair = staged(
        &doc,
        session.then(|| ("desktop-sidekick", to_signed(sidekick))),
    );
    pair.prepared.permission_mode = to_signed(lead);
    pair
}

#[test]
fn a_native_pair_is_admitted_and_rebased_read_only_with_its_signed_modes_bound() {
    // Desktop's default lead can be native or full access. This host has no
    // approval terminal, so it admits the pair and runs both roles read-only.
    for (lead, sidekick, session) in [
        (PermissionMode::Native, PermissionMode::Native, true),
        (PermissionMode::FullAccess, PermissionMode::FullAccess, true),
        (PermissionMode::FullAccess, PermissionMode::ReadOnly, true),
        (PermissionMode::Native, PermissionMode::Native, false),
        (PermissionMode::ReadOnly, PermissionMode::ReadOnly, true),
    ] {
        let pair = signed_pair(lead, sidekick, session);
        let admitted = admit(&pair.prepared, &modes()).expect("admitted");
        assert_eq!(admitted.lead_model.id, "auto");
        assert_eq!(admitted.sidekick_model.id, "auto");
        let plan = rebase(
            CommandId::generate(),
            "nano-local-workspace".into(),
            &admitted,
        )
        .expect("rebase");
        assert_eq!(plan.lead_mode, PermissionMode::ReadOnly);
        assert_eq!(plan.sidekick_mode, PermissionMode::ReadOnly);
        assert_eq!(plan.sidekick_session_id.is_some(), session);
        let adopted = admitted.rebased(&plan).expect("local ids");
        // Visibly read-only in both roles, still bound to the same models.
        assert_eq!(adopted.pair.lead.permission_mode, PermissionMode::ReadOnly);
        assert_eq!(
            adopted.pair.sidekick.permission_mode,
            PermissionMode::ReadOnly
        );
        assert_eq!(
            adopted.pair.lead.model.as_ref().map(|m| m.id.as_str()),
            Some("auto")
        );
        assert_eq!(adopted.lead_session_id, plan.lead_session_id);
        assert_eq!(
            adopted.sessions.first().map(|s| s.session_id.clone()),
            plan.sidekick_session_id
        );
        assert!(adopted.paused);
    }
}

#[test]
fn signed_permissions_that_differ_from_the_settled_journal_are_refused() {
    // The manifest signs a lead mode other than the journal's, either way.
    for (journal, signed) in [
        (PermissionMode::ReadOnly, Signed::Native),
        (PermissionMode::ReadOnly, Signed::FullAccess),
        (PermissionMode::Native, Signed::ReadOnly),
        (PermissionMode::Native, Signed::FullAccess),
        (PermissionMode::FullAccess, Signed::Native),
    ] {
        let mut pair = signed_pair(journal, journal, true);
        pair.prepared.permission_mode = signed;
        assert_eq!(admit(&pair.prepared, &modes()).err(), Some(Refusal::Mode));
    }
    // The same for the signed sidekick, with an agreeing lead.
    for (journal, signed) in [
        (PermissionMode::ReadOnly, Signed::Native),
        (PermissionMode::Native, Signed::ReadOnly),
        (PermissionMode::Native, Signed::FullAccess),
    ] {
        let mut pair = signed_pair(journal, journal, true);
        if let Some(side) = pair
            .prepared
            .fusion
            .as_mut()
            .and_then(|f| f.sidekick.as_mut())
        {
            side.permission_mode = signed;
        }
        assert_eq!(admit(&pair.prepared, &modes()).err(), Some(Refusal::Mode));
    }
    // A pair outside the shared rules is refused by them, never narrowed:
    // a mode that is never moved, and another harness.
    for (pointer, value) in [
        ("/document/pair/sidekick/permissionMode", "workspace-write"),
        ("/document/pair/lead/permissionMode", "workspace-write"),
        ("/document/pair/sidekick/harness", "claude-code"),
    ] {
        let pair = signed_pair(PermissionMode::Native, PermissionMode::Native, true);
        let journal = pair.prepared.fusion.as_ref().unwrap().journal.clone();
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        *json.pointer_mut(pointer).unwrap() = value.into();
        fs::write(&journal, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(
            matches!(
                admit(&pair.prepared, &modes()).err(),
                Some(Refusal::Journal(_))
            ),
            "{pointer}"
        );
    }
}

#[test]
fn the_journal_and_the_signed_manifest_must_name_the_same_sidekick() {
    let doc = document(PermissionMode::ReadOnly, Some("desktop-sidekick"));
    for sidekick in [None, Some(("another-session", Signed::ReadOnly))] {
        let pair = staged(&doc, sidekick);
        assert_eq!(
            admit(&pair.prepared, &modes()).err(),
            Some(Refusal::Binding)
        );
    }
    let bare = document(PermissionMode::ReadOnly, None);
    let pair = staged(&bare, Some(("desktop-sidekick", Signed::ReadOnly)));
    assert_eq!(
        admit(&pair.prepared, &modes()).err(),
        Some(Refusal::Binding)
    );
    // Two roles never share one native history.
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    let mut same = pair.prepared;
    if let Some(fusion) = same.fusion.as_mut().and_then(|f| f.sidekick.as_mut()) {
        fusion.native_id = same.native_id.clone();
    }
    assert_eq!(admit(&same, &modes()).err(), Some(Refusal::Binding));
}

#[test]
fn a_model_the_workspace_does_not_offer_and_a_foreign_role_are_refused() {
    let mut doc = document(PermissionMode::ReadOnly, Some("desktop-sidekick"));
    doc.pair.sidekick = role(PermissionMode::ReadOnly, "smart");
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    // `smart` exists but is locked in this workspace.
    assert_eq!(admit(&pair.prepared, &modes()).err(), Some(Refusal::Model));
    doc.pair.sidekick = role(PermissionMode::ReadOnly, "fast");
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    assert_eq!(admit(&pair.prepared, &modes()).err(), Some(Refusal::Model));

    let mut doc = document(PermissionMode::ReadOnly, Some("desktop-sidekick"));
    doc.pair.lead.thinking_level = Some("high".into());
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    // A role this host cannot run is not a settled pair at all.
    assert!(admit(&pair.prepared, &modes()).is_err());
}

#[test]
fn only_a_valid_pair_checkpoint_is_admitted() {
    let doc = document(PermissionMode::ReadOnly, None);
    let mut pair = staged(&doc, None);
    pair.prepared.fusion = None;
    assert_eq!(
        admit(&pair.prepared, &modes()).err(),
        Some(Refusal::NotAPair)
    );

    let pair = staged(&doc, None);
    let journal = pair.prepared.fusion.as_ref().unwrap().journal.clone();
    for garbage in [&b"not json"[..], b"{}", b""] {
        fs::write(&journal, garbage).unwrap();
        assert_eq!(
            admit(&pair.prepared, &modes()).err(),
            Some(Refusal::Journal(TransferRefusal::Invalid))
        );
    }
    // A journal that is a link or missing is never read.
    fs::remove_file(&journal).unwrap();
    assert!(admit(&pair.prepared, &modes()).is_err());
}

// ----- local ids and adoption ---------------------------------------------

#[test]
fn local_ids_are_stable_distinct_and_path_safe() {
    let transfer = CommandId::generate();
    let (lead, sidekick) = local_ids(transfer, true);
    assert_eq!((lead.clone(), sidekick.clone()), local_ids(transfer, true));
    let sidekick = sidekick.expect("a sidekick id");
    assert_ne!(lead, sidekick);
    assert_ne!(lead, local_ids(CommandId::generate(), true).0);
    assert!(local_ids(transfer, false).1.is_none());
    for id in [&lead, &sidekick] {
        assert!(piui_runtime::fusion::ops::validate_id(id).is_ok());
    }
}

/// The broker over the journal alone: it holds the adopted pair but starts
/// nothing, so the order "journal first, runtime later" is observable.
fn offline_broker(store: Arc<dyn piui_runtime::fusion::FusionStore>) -> FusionBroker {
    FusionBroker::new(Arc::new(OfflineHost), store, false)
}

#[tokio::test]
async fn the_journal_is_adopted_paused_before_any_session_and_a_replay_changes_nothing() {
    let doc = document(PermissionMode::ReadOnly, Some("desktop-sidekick"));
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    let admitted = admit(&pair.prepared, &modes()).expect("admitted");
    let transfer = CommandId::generate();
    let plan = rebase(transfer, "nano-local-workspace".into(), &admitted).expect("rebase");
    let (lead, sidekick) = (
        plan.lead_session_id.clone(),
        plan.sidekick_session_id.clone(),
    );
    let adopted = admitted.document.rebase(&plan).expect("local ids");

    let store = Arc::new(MemoryFusionStore::default());
    let broker = offline_broker(store.clone());
    assert!(broker.membership(&lead).is_none(), "nothing is known yet");
    assert_eq!(
        broker.import_transferred(adopted.clone()).await,
        Ok(piui_runtime::fusion::broker::Imported::Adopted)
    );
    // Both roles are known to the session hooks, and the pair is paused with
    // the local workspace and the local read-only modes.
    assert!(broker.membership(&lead).is_some());
    assert!(broker.membership(&sidekick.clone().unwrap()).is_some());
    let state = broker.state(&lead).await.expect("state");
    assert!(state.paused, "a received pair never starts running");
    assert_eq!(state.workspace_id, "nano-local-workspace");
    assert_eq!(state.pair.lead.permission_mode, PermissionMode::ReadOnly);
    assert_eq!(
        state.pair.sidekick.permission_mode,
        PermissionMode::ReadOnly
    );

    // The acknowledgement was lost, or the process restarted: the same pair
    // again adopts nothing, and a different pair under these ids is refused.
    assert_eq!(
        broker.import_transferred(adopted.clone()).await,
        Ok(piui_runtime::fusion::broker::Imported::AlreadyAdopted)
    );
    let mut different = adopted;
    different.workspace_id = "somewhere-else".into();
    assert_eq!(
        broker.import_transferred(different).await,
        Err(TransferRefusal::Conflict)
    );
    // A fresh broker over the same journal (a restart) recognises the pair.
    let restarted = offline_broker(store);
    assert!(restarted.membership(&lead).is_some());
    assert!(
        restarted
            .state(&lead)
            .await
            .is_some_and(|state| state.paused)
    );
}

#[tokio::test]
async fn a_return_freezes_then_exports_the_exact_journal_and_a_release_fences_the_pair() {
    let doc = document(PermissionMode::ReadOnly, Some("desktop-sidekick"));
    let pair = staged(&doc, Some(("desktop-sidekick", Signed::ReadOnly)));
    let admitted = admit(&pair.prepared, &modes()).expect("admitted");
    let transfer = CommandId::generate();
    let plan = rebase(transfer, "nano-local-workspace".into(), &admitted).unwrap();
    let lead = plan.lead_session_id.clone();
    let adopted = admitted.document.rebase(&plan).unwrap();
    let broker = offline_broker(Arc::new(MemoryFusionStore::default()));
    broker.import_transferred(adopted).await.unwrap();

    let info = broker.transfer_eligibility(&lead).await.expect("eligible");
    assert_eq!(info.lead_mode, PermissionMode::ReadOnly);
    assert_eq!(info.sidekick_session_id, plan.sidekick_session_id);

    let freeze: TransferFreeze = broker.freeze_for_transfer(&lead).await.expect("freeze");
    let (_keep, mut cancel) = tokio::sync::oneshot::channel::<()>();
    assert!(freeze.wait_settled(&mut cancel).await.unwrap());
    let export = freeze.checkpoint().await.expect("checkpoint");
    assert_eq!(export.lead_session_id, lead);
    // The exported journal is what the destination's shared rules accept.
    assert!(transfer::SettledDocument::parse(&export.journal).is_ok());
    freeze.verify_unchanged().await.expect("unchanged");
    // After the committed release only the fence remains, and it is the same
    // fence however often or from wherever it is recorded.
    let work = work_text(&sample_work()).unwrap();
    broker.mark_transferred(&lead, &work, 7).await.unwrap();
    broker.mark_transferred(&lead, &work, 7).await.unwrap();
    assert_eq!(
        broker.mark_transferred(&lead, &work, 8).await,
        Err(TransferRefusal::Conflict)
    );
    assert_eq!(
        broker.freeze_for_transfer(&lead).await.err(),
        Some(TransferRefusal::Fenced)
    );
    assert_eq!(
        transfer::settle_state(&doc),
        Settle::Settled,
        "the fixture itself is a settled journal"
    );
}

fn sample_work() -> WorkId {
    let (moved, _target) = moved();
    moved.work
}

// ----- console -------------------------------------------------------------

#[test]
fn a_pair_console_line_names_exactly_one_transfer_and_one_local_command() {
    let id = CommandId::generate();
    assert_eq!(parse(&format!("fusion {id} state")), Some((id, "state")));
    assert_eq!(
        parse(&format!("  fusion {id}   prompt Check the diff.  ")),
        Some((id, "prompt Check the diff."))
    );
    for bad in [
        "fusion".to_owned(),
        "fusion state".to_owned(),
        format!("fusion {id}"),
        format!("fusion {id}   "),
        "fusion not-a-uuid state".to_owned(),
        format!("fusion {id} state\u{1b}[31m"),
        format!("Fusion {id} state"),
        format!("prompt {id} hello"),
    ] {
        assert_eq!(parse(&bad), None, "{bad:?}");
    }
}

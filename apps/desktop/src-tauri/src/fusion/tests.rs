//! The Tauri adapter of the portable Fusion core. The broker, the rules and
//! the shared operations are tested where they live
//! (`crates/piui-runtime/src/fusion/tests.rs`, no native processes); here
//! only what the adapter adds is pinned: the session hooks, and that the
//! error and storage shapes it converts match Desktop's own.

use super::FusionSessions;
use crate::board::store::workspace_directory_name as board_directory_name;
use crate::workspace_api::{FusionSessionHooks, TurnState, WorkspaceError};
use piui_runtime::fusion::model::{FusionOptions, FusionPair, FusionRole, FusionSidekickSession};
use piui_runtime::fusion::store::{FusionStore, MemoryFusionStore, workspace_directory_name};
use piui_runtime::fusion::{FusionBroker, FusionError, OfflineHost};
use piui_runtime::workspace_runtime::{HarnessKind, HostTool, PermissionMode, SessionStatus};
use std::sync::Arc;

fn nano_role() -> FusionRole {
    FusionRole {
        harness: HarnessKind::Nano,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: PermissionMode::Native,
    }
}

#[test]
fn nano_fusion_tool_is_granted_only_to_the_registered_lead() {
    let store = Arc::new(MemoryFusionStore::default());
    let pair = FusionPair {
        lead: nano_role(),
        sidekick: nano_role(),
        options: FusionOptions::default(),
    };
    FusionBroker::new(Arc::new(OfflineHost), store.clone(), true)
        .register_lead("lead-1", "workspace-1", pair)
        .expect("registered lead");
    // A restart: the journal also names the pair's sidekick session.
    let mut document = store.load_all().into_iter().next().expect("document");
    document.sessions.push(FusionSidekickSession {
        session_id: "sidekick-1".into(),
        harness: HarnessKind::Nano,
        retired: false,
        retired_reason: None,
        created_at: "2026-01-01T00:00:00Z".into(),
    });
    store.save(&document).expect("saved");
    let hooks = FusionSessions {
        broker: FusionBroker::new(Arc::new(OfflineHost), store, true),
    };

    let lead = hooks.setup("lead-1").expect("registered Nano lead");
    assert_eq!(lead.host_tools, vec![HostTool::Sidekick]);
    assert_eq!(lead.native_subagents, None);
    assert!(!lead.sidekick);
    assert!(hooks.setup("ordinary-nano-chat").is_none());

    let sidekick = hooks.setup("sidekick-1").expect("registered Nano sidekick");
    assert!(sidekick.sidekick);
    assert!(sidekick.host_tools.is_empty());
    assert!(hooks.is_sidekick("sidekick-1"));
    assert!(!hooks.is_sidekick("lead-1"));
}

/// The adapter converts the portable error to Desktop's workspace error and
/// back; the codes and messages callers see must not drift.
#[test]
fn fusion_errors_convert_to_the_identical_workspace_errors() {
    let pairs: [(FusionError, WorkspaceError); 7] = [
        (FusionError::invalid(), WorkspaceError::invalid()),
        (FusionError::safe_mode(), WorkspaceError::safe_mode()),
        (FusionError::not_found(), WorkspaceError::not_found()),
        (FusionError::conflict(), WorkspaceError::conflict()),
        (FusionError::io(), WorkspaceError::io()),
        (
            FusionError::not_supported(),
            WorkspaceError::not_supported(),
        ),
        (
            FusionError::subscription_required(),
            WorkspaceError::subscription_required(),
        ),
    ];
    for (portable, native) in pairs {
        let converted = WorkspaceError::from(portable.clone());
        assert_eq!(converted.code, native.code);
        assert_eq!(converted.message, native.message);
        assert_eq!(converted.recoverable, native.recoverable);
        assert_eq!(FusionError::from(native), portable);
    }
}

/// A Fusion document is found by the folder name the board store derives, so
/// the portable store must name folders exactly as the Desktop one does.
#[test]
fn the_portable_store_names_chat_folders_like_the_board_store() {
    for id in [
        "lead-1",
        "Lead_A-9",
        "x-lead",
        "a b",
        "проект",
        "../escape",
        &"x".repeat(128),
    ] {
        assert_eq!(
            workspace_directory_name(id).ok(),
            board_directory_name(id).ok(),
            "{id}"
        );
    }
    for id in ["", &"x".repeat(129)] {
        assert!(workspace_directory_name(id).is_err());
        assert!(board_directory_name(id).is_err());
    }
}

/// The workspace host publishes the turn state the portable broker reads:
/// one type, not a converted copy.
#[test]
fn the_workspace_turn_state_is_the_portable_one() {
    let state: piui_runtime::fusion::TurnState = TurnState {
        generation: 3,
        status: SessionStatus::Idle,
        outcome: None,
    };
    assert_eq!(state.generation, 3);
}

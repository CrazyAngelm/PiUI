//! What this host checks about a received pair *before* it accepts the
//! release. A refusal here leaves the work with its sender: the source has
//! only fenced, nothing was durably released, and the sender cancels.
//!
//! Everything is derived from the staged checkpoint the signed manifest
//! names (journal bytes, both signed modes, the sidekick's identity) and from
//! the workspace's current entitlements. Nothing comes from a form field.

use std::fs;

use piui_nano::NanoModeV1;
use piui_remote_host::ids::CommandId;
use piui_runtime::fusion::model::FusionRole;
use piui_runtime::fusion::transfer::{
    MAX_TRANSFER_BYTES, Rebase, SettledDocument, TransferRefusal, derive_session_id,
};
use piui_runtime::work_checkpoint::{PermissionMode as Signed, PreparedCheckpoint};
use piui_runtime::workspace_runtime::{HarnessKind, PermissionMode, WorkspaceModel};

/// Why a received pair is refused. Every reason is a fixed sentence for the
/// owner: it carries no path, prompt or journal text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The checkpoint carries no pair.
    NotAPair,
    /// The journal is unreadable, over the size limit, or not exactly what a
    /// settled source exports (the shared rules name the cause).
    Journal(TransferRefusal),
    /// The signed manifest names a lead or sidekick permission that is not
    /// the one the settled journal records for that role.
    Mode,
    /// The journal and the signed manifest disagree about the sidekick.
    Binding,
    /// A role this host cannot run: another harness, a thinking level or a
    /// service tier, or native subagents for the lead.
    Role,
    /// A model the workspace does not offer now.
    Model,
}

impl Refusal {
    pub(crate) const fn reason(&self) -> &'static str {
        match self {
            Self::NotAPair => "the checkpoint carries no Fusion pair",
            Self::Journal(TransferRefusal::NotSettled) => {
                "the pair was not settled: a round, report or approval was still open"
            }
            Self::Journal(_) => "the Fusion journal is not a valid, settled pair",
            Self::Mode => "the signed Fusion permissions do not match the settled journal",
            Self::Binding => "the Fusion journal does not match the signed sidekick history",
            Self::Role => "this host runs only Nano roles without extra options",
            Self::Model => "a model of this pair is not offered in this workspace",
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

/// A pair this host can run, ready to be bound to local ids.
pub(crate) struct Admitted {
    pub(super) document: SettledDocument,
    pub(super) lead_model: WorkspaceModel,
    pub(super) sidekick_model: WorkspaceModel,
}

impl Admitted {
    /// The journal bound to this device's ids and modes: paused, settled and
    /// ready for `import_transferred`.
    #[cfg(test)]
    pub(crate) fn rebased(
        self,
        plan: &Rebase,
    ) -> Result<piui_runtime::fusion::model::FusionDocument, Refusal> {
        self.document.rebase(plan).map_err(Refusal::Journal)
    }
}

fn offered(role: &FusionRole, modes: &[NanoModeV1]) -> Result<WorkspaceModel, Refusal> {
    if role.harness != HarnessKind::Nano
        || role.thinking_level.is_some()
        || role.service_tier.is_some()
    {
        return Err(Refusal::Role);
    }
    let wanted = role.model.as_ref().ok_or(Refusal::Model)?;
    modes
        .iter()
        .find(|mode| mode.available && mode.id.as_str() == wanted.id)
        .map(|mode| WorkspaceModel {
            id: mode.id.as_str().into(),
            provider: Some("nano".into()),
            name: mode.name.clone(),
            thinking_levels: None,
        })
        .ok_or(Refusal::Model)
}

/// Whether a signed permission is the journal's mode for the same role.
const fn signed_matches(signed: Signed, journal: PermissionMode) -> bool {
    matches!(
        (signed, journal),
        (Signed::ReadOnly, PermissionMode::ReadOnly)
            | (Signed::Native, PermissionMode::Native)
            | (Signed::FullAccess, PermissionMode::FullAccess)
    )
}

/// Checks the staged pair. Writes nothing and starts nothing.
pub(crate) fn admit(
    prepared: &PreparedCheckpoint,
    modes: &[NanoModeV1],
) -> Result<Admitted, Refusal> {
    let fusion = prepared.fusion.as_ref().ok_or(Refusal::NotAPair)?;
    fs::symlink_metadata(&fusion.journal)
        .ok()
        .filter(|meta| meta.is_file() && meta.len() <= MAX_TRANSFER_BYTES as u64)
        .ok_or(Refusal::Journal(TransferRefusal::Invalid))?;
    let bytes =
        fs::read(&fusion.journal).map_err(|_| Refusal::Journal(TransferRefusal::Invalid))?;
    let document = SettledDocument::parse(&bytes).map_err(Refusal::Journal)?;
    // The signed lead and sidekick permissions must be exactly what the
    // settled journal records for the two roles. The journal's modes are
    // checked by the shared rules (a supported pair within the sidekick
    // ceiling); `rebase` below then narrows both roles to read-only, because
    // this host has no terminal to answer the approvals of `native`.
    document.local_modes().map_err(Refusal::Journal)?;
    if !signed_matches(
        prepared.permission_mode,
        document.pair().lead.permission_mode,
    ) || fusion.sidekick.as_ref().is_some_and(|signed| {
        !signed_matches(
            signed.permission_mode,
            document.pair().sidekick.permission_mode,
        )
    }) {
        return Err(Refusal::Mode);
    }
    if document.pair().options.lead_native_subagents {
        return Err(Refusal::Role);
    }
    match (document.sidekick_session_id(), fusion.sidekick.as_ref()) {
        (Some(current), Some(signed))
            if signed.session_id == current && signed.native_id != prepared.native_id => {}
        (None, None) => {}
        _ => return Err(Refusal::Binding),
    }
    let (lead_model, sidekick_model) = (
        offered(&document.pair().lead, modes)?,
        offered(&document.pair().sidekick, modes)?,
    );
    Ok(Admitted {
        document,
        lead_model,
        sidekick_model,
    })
}

/// The local ids of one transfer. Derived, never random, so a replay or a
/// restart binds the same rows to the same private directories.
pub(crate) fn local_ids(transfer: CommandId, has_sidekick: bool) -> (String, Option<String>) {
    let text = transfer.to_string();
    (
        derive_session_id(&text, "fusion-lead"),
        has_sidekick.then(|| derive_session_id(&text, "fusion-sidekick")),
    )
}

/// The rebase that binds a settled journal to this device. Both roles are
/// narrowed to read-only, whatever the source ran with: the shared rebase
/// rules accept this narrowing and never anything wider.
pub(crate) fn rebase(
    transfer: CommandId,
    workspace_id: String,
    admitted: &Admitted,
) -> Result<Rebase, Refusal> {
    admitted.document.local_modes().map_err(Refusal::Journal)?;
    let (lead_session_id, sidekick_session_id) =
        local_ids(transfer, admitted.document.sidekick_session_id().is_some());
    Ok(Rebase {
        lead_session_id,
        sidekick_session_id,
        workspace_id,
        lead_mode: PermissionMode::ReadOnly,
        sidekick_mode: PermissionMode::ReadOnly,
    })
}

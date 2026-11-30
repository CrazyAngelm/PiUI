//! Moving one Fusion pair between devices (ADR-043, ADR-080): the portable,
//! process-free half. A source exports the settled journal of a frozen pair
//! ([`broker::TransferFreeze`](super::broker::TransferFreeze)); a destination
//! validates it, rebases its catalog ids onto the ids it chose, and adopts it
//! with [`FusionBroker::import_transferred`](super::broker::FusionBroker). A
//! headless host calls the same functions, so there is one set of rules.
//!
//! What moves is exactly one Nano lead and its current Nano sidekick, in one
//! folder, with the journal that says what the sidekick did. What never moves
//! is authority: the modes are re-derived on the receiving device with
//! [`received_mode`], a destination may only narrow them further to
//! read-only (a host with no way to answer approvals does), and the pair must
//! still satisfy the sidekick ceiling there. Native session ids and history references stay as they are; only
//! the catalog ids of this device's rows are rebased.
//!
//! Nothing in this module starts a process, reads a credential or sends a
//! prompt. The destination starts both sessions paused: no model prompt is
//! sent until the person resumes the pair.

use super::capability::admit;
use super::model::{FUSION_PROTOCOL, FusionDocument, FusionPair, RoundState};
use crate::workspace_runtime::{HarnessKind, PermissionMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// The `format` of the journal object a transfer carries.
pub const TRANSFER_FORMAT: &str = "piui-fusion-transfer";
pub const TRANSFER_VERSION: u8 = 1;
/// A journal larger than this is refused on both sides: the document is
/// bounded by `MAX_LIVE_BRIEFS` and the call records, so this is generous.
pub const MAX_TRANSFER_BYTES: usize = 8 * 1024 * 1024;
const MAX_ID_BYTES: usize = 128;

/// Why a pair cannot be moved, or a journal cannot be adopted. The codes are
/// stable (kebab-case) and carry no path, prompt or credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferRefusal {
    /// The id is not a Fusion lead of this broker.
    NotFusionLead,
    /// Not exactly a Nano lead with a Nano sidekick the destination can run.
    Unsupported,
    /// A reset, reconcile or another move holds the pair.
    Busy,
    /// An open, stopping or uncertain round, an approval, a delivery that is
    /// sending or uncertain, or a call still waiting.
    NotSettled,
    /// The journal moved after it was exported.
    Changed,
    /// The pair is already released (or the freeze is not the current one).
    Fenced,
    /// A document that is malformed, over the size limit or not truthful.
    Invalid,
    /// The pair's authority would grow or leave the sidekick ceiling.
    Ceiling,
    /// The journal could not be written durably.
    Persist,
    /// A pair with these ids already exists and differs.
    Conflict,
}

impl TransferRefusal {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotFusionLead => "not-fusion-lead",
            Self::Unsupported => "unsupported-pair",
            Self::Busy => "busy",
            Self::NotSettled => "not-settled",
            Self::Changed => "changed",
            Self::Fenced => "fenced",
            Self::Invalid => "invalid-journal",
            Self::Ceiling => "permission-ceiling",
            Self::Persist => "journal-write-failed",
            Self::Conflict => "conflict",
        }
    }
}

impl std::fmt::Display for TransferRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.code())
    }
}

impl std::error::Error for TransferRefusal {}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    format: String,
    version: u8,
    document: FusionDocument,
}

/// What a frozen, settled source hands to the checkpoint capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FusionExport {
    /// The exact journal bytes: hashed by the signed manifest, never
    /// interpreted by the capture.
    pub journal: Vec<u8>,
    /// The journal revision the export was taken at. A source rechecks it
    /// after capturing Git, so an interleaved change cancels the move.
    pub revision: u64,
    pub lead_session_id: String,
    /// The catalog id of the current sidekick session (`None`: no brief was
    /// ever sent, so the pair has no sidekick session yet).
    pub sidekick_session_id: Option<String>,
    pub lead_mode: PermissionMode,
    pub sidekick_mode: PermissionMode,
}

/// A journal that passed every check a destination can make on its own: its
/// shape, that nothing in it is open or uncertain, and that the pair is a
/// lawful Nano pair. It is not yet bound to any local id.
#[derive(Clone, Debug, PartialEq)]
pub struct SettledDocument {
    document: FusionDocument,
}

/// The ids and modes this device chose for the pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rebase {
    pub lead_session_id: String,
    /// Required exactly when the journal has a current sidekick session.
    pub sidekick_session_id: Option<String>,
    pub workspace_id: String,
    /// The modes this device grants (they become the pair's): for each role
    /// either the [`received_mode`] of the journal or read-only. Never more.
    pub lead_mode: PermissionMode,
    pub sidekick_mode: PermissionMode,
}

/// The most this device grants a received session: read-only stays
/// read-only and both native and full access become the local native mode.
/// `workspace-write` is never moved.
#[must_use]
pub const fn received_mode(mode: PermissionMode) -> Option<PermissionMode> {
    match mode {
        PermissionMode::ReadOnly => Some(PermissionMode::ReadOnly),
        PermissionMode::Native | PermissionMode::FullAccess => Some(PermissionMode::Native),
        PermissionMode::WorkspaceWrite => None,
    }
}

const fn rank(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::ReadOnly => 0,
        _ => 1,
    }
}

/// The same-or-less rule on the receiving device, after modes are mapped.
fn within_ceiling(lead: PermissionMode, sidekick: PermissionMode) -> bool {
    matches!(
        (lead, sidekick),
        (
            PermissionMode::ReadOnly | PermissionMode::Native,
            PermissionMode::ReadOnly | PermissionMode::Native
        )
    ) && rank(sidekick) <= rank(lead)
}

/// A new UUID derived from `parent` and a label: the same inputs always give
/// the same id, so a recovery that runs twice binds the same row. The id is
/// not secret and not random.
#[must_use]
pub fn derive_session_id(parent: &str, label: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"piui-fusion-transfer-id\0");
    hash.update(parent.as_bytes());
    hash.update([0]);
    hash.update(label.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// Whether the document describes a pair that may move at all, whatever its
/// current activity. Shared by the source (before it freezes) and the
/// destination (before it accepts).
pub fn check_transferable(document: &FusionDocument) -> Result<(), TransferRefusal> {
    if document.transferred.is_some() {
        return Err(TransferRefusal::Fenced);
    }
    let pair = &document.pair;
    if pair.lead.harness != HarnessKind::Nano || pair.sidekick.harness != HarnessKind::Nano {
        return Err(TransferRefusal::Unsupported);
    }
    let current: Vec<_> = document
        .sessions
        .iter()
        .filter(|session| !session.retired)
        .collect();
    if current.len() > 1
        || current
            .iter()
            .any(|session| session.harness != HarnessKind::Nano)
    {
        return Err(TransferRefusal::Unsupported);
    }
    let (Some(lead), Some(sidekick)) = (
        received_mode(pair.lead.permission_mode),
        received_mode(pair.sidekick.permission_mode),
    ) else {
        return Err(TransferRefusal::Unsupported);
    };
    // The pair was admitted with these modes; it must still be, and the
    // sidekick must not have been narrowed since.
    match admit(pair, true) {
        Ok(admitted) if admitted.sidekick_mode == pair.sidekick.permission_mode => {}
        _ => return Err(TransferRefusal::Ceiling),
    }
    if !within_ceiling(lead, sidekick) {
        return Err(TransferRefusal::Ceiling);
    }
    Ok(())
}

/// How far a document is from being exportable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Settle {
    /// Nothing is open, sending or uncertain.
    Settled,
    /// A round or delivery in flight will finish by itself.
    Wait,
    /// Needs the person: an uncertain round or delivery, or an approval.
    Refuse,
}

/// The activity of the journal. A queued, settled delivery is allowed: it is
/// carried and stays queued until the person resumes the pair.
#[must_use]
pub fn settle_state(document: &FusionDocument) -> Settle {
    use super::model::DeliveryState;
    let mut wait = false;
    for round in document.briefs.iter().flat_map(|brief| &brief.rounds) {
        match round.state {
            RoundState::Uncertain | RoundState::WaitingApproval => return Settle::Refuse,
            RoundState::Queued | RoundState::Running | RoundState::Stopping => wait = true,
            RoundState::Finished => {}
        }
        match round.delivery.as_ref().map(|delivery| delivery.state) {
            Some(DeliveryState::Uncertain) => return Settle::Refuse,
            Some(DeliveryState::Sending) => wait = true,
            _ => {}
        }
    }
    if wait { Settle::Wait } else { Settle::Settled }
}

/// The checks that make a document "truthful" enough to adopt: protocol,
/// unique ids, every brief naming a known session, nothing open.
fn check_consistent(document: &FusionDocument) -> Result<(), TransferRefusal> {
    let id_ok = |id: &str| !id.is_empty() && id.len() <= MAX_ID_BYTES;
    if document.protocol != FUSION_PROTOCOL
        || !id_ok(&document.lead_session_id)
        || !id_ok(&document.workspace_id)
    {
        return Err(TransferRefusal::Invalid);
    }
    let mut sessions = BTreeSet::new();
    for session in &document.sessions {
        if !id_ok(&session.session_id) || !sessions.insert(session.session_id.as_str()) {
            return Err(TransferRefusal::Invalid);
        }
    }
    if sessions.contains(document.lead_session_id.as_str()) {
        return Err(TransferRefusal::Invalid);
    }
    let mut briefs = BTreeSet::new();
    let mut rounds = BTreeSet::new();
    for brief in &document.briefs {
        if !briefs.insert(brief.brief_id.as_str())
            || !sessions.contains(brief.sidekick_session_id.as_str())
        {
            return Err(TransferRefusal::Invalid);
        }
        for round in &brief.rounds {
            if !rounds.insert(round.round_id.as_str()) {
                return Err(TransferRefusal::Invalid);
            }
        }
    }
    match settle_state(document) {
        Settle::Settled => Ok(()),
        _ => Err(TransferRefusal::NotSettled),
    }
}

/// Serializes `document` as the journal a transfer carries: the pair paused,
/// the release fence cleared, host-private round facts in their journal form.
pub fn export_document(
    document: &FusionDocument,
    revision: u64,
) -> Result<FusionExport, TransferRefusal> {
    check_transferable(document)?;
    check_consistent(document)?;
    let mut carried = document.for_journal();
    carried.paused = true;
    carried.transferred = None;
    carried.revision = revision;
    let journal = serde_json::to_vec(&Envelope {
        format: TRANSFER_FORMAT.to_owned(),
        version: TRANSFER_VERSION,
        document: carried,
    })
    .map_err(|_| TransferRefusal::Invalid)?;
    if journal.len() > MAX_TRANSFER_BYTES {
        return Err(TransferRefusal::Invalid);
    }
    Ok(FusionExport {
        journal,
        revision,
        lead_session_id: document.lead_session_id.clone(),
        sidekick_session_id: document
            .sessions
            .iter()
            .rev()
            .find(|session| !session.retired)
            .map(|session| session.session_id.clone()),
        lead_mode: document.pair.lead.permission_mode,
        sidekick_mode: document.pair.sidekick.permission_mode,
    })
}

impl SettledDocument {
    /// Parses and validates a received journal. Anything that is not exactly
    /// the format [`export_document`] writes is refused.
    pub fn parse(bytes: &[u8]) -> Result<Self, TransferRefusal> {
        if bytes.len() > MAX_TRANSFER_BYTES {
            return Err(TransferRefusal::Invalid);
        }
        let envelope: Envelope =
            serde_json::from_slice(bytes).map_err(|_| TransferRefusal::Invalid)?;
        if envelope.format != TRANSFER_FORMAT || envelope.version != TRANSFER_VERSION {
            return Err(TransferRefusal::Invalid);
        }
        let mut document = envelope.document;
        document.restore_round_hosts();
        // A received journal never arrives released or running.
        if document.transferred.is_some() {
            return Err(TransferRefusal::Invalid);
        }
        check_transferable(&document)?;
        check_consistent(&document)?;
        Ok(Self { document })
    }

    #[must_use]
    pub const fn pair(&self) -> &FusionPair {
        &self.document.pair
    }

    #[must_use]
    pub fn lead_session_id(&self) -> &str {
        &self.document.lead_session_id
    }

    #[must_use]
    pub fn sidekick_session_id(&self) -> Option<&str> {
        self.document
            .sessions
            .iter()
            .rev()
            .find(|session| !session.retired)
            .map(|session| session.session_id.as_str())
    }

    /// The most this device grants each role: a destination may narrow either
    /// to read-only in its [`Rebase`], never go beyond these.
    pub fn local_modes(&self) -> Result<(PermissionMode, PermissionMode), TransferRefusal> {
        let lead = received_mode(self.document.pair.lead.permission_mode)
            .ok_or(TransferRefusal::Unsupported)?;
        let sidekick = received_mode(self.document.pair.sidekick.permission_mode)
            .ok_or(TransferRefusal::Unsupported)?;
        if within_ceiling(lead, sidekick) {
            Ok((lead, sidekick))
        } else {
            Err(TransferRefusal::Ceiling)
        }
    }

    /// Binds the journal to the local rows: every catalog id (lead, current
    /// sidekick, retired sidekicks) and the workspace become this device's;
    /// native ids and answer/history references are untouched. The result is
    /// paused and settled. Each mode in `rebase` must be what
    /// [`Self::local_modes`] computes for that role or read-only, and the
    /// narrowed pair must still satisfy the sidekick ceiling, so a caller can
    /// never widen the pair.
    pub fn rebase(self, rebase: &Rebase) -> Result<FusionDocument, TransferRefusal> {
        let (local_lead, local_sidekick) = self.local_modes()?;
        let narrowed = |local: PermissionMode, requested: PermissionMode| {
            if requested == local || requested == PermissionMode::ReadOnly {
                Ok(requested)
            } else {
                Err(TransferRefusal::Ceiling)
            }
        };
        let lead_mode = narrowed(local_lead, rebase.lead_mode)?;
        let sidekick_mode = narrowed(local_sidekick, rebase.sidekick_mode)?;
        if !within_ceiling(lead_mode, sidekick_mode) {
            return Err(TransferRefusal::Ceiling);
        }
        let current = self.sidekick_session_id().map(str::to_owned);
        if current.is_some() != rebase.sidekick_session_id.is_some() {
            return Err(TransferRefusal::Invalid);
        }
        let id_ok = |id: &str| !id.is_empty() && id.len() <= MAX_ID_BYTES;
        if !id_ok(&rebase.lead_session_id) || !id_ok(&rebase.workspace_id) {
            return Err(TransferRefusal::Invalid);
        }
        let mut document = self.document;
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        for session in &document.sessions {
            let target = if Some(&session.session_id) == current.as_ref() {
                rebase.sidekick_session_id.clone().unwrap_or_default()
            } else {
                derive_session_id(
                    &rebase.lead_session_id,
                    &format!("retired:{}", session.session_id),
                )
            };
            map.insert(session.session_id.clone(), target);
        }
        let targets: BTreeSet<_> = map.values().collect();
        if targets.len() != map.len() || targets.contains(&rebase.lead_session_id) {
            return Err(TransferRefusal::Invalid);
        }
        document.lead_session_id.clone_from(&rebase.lead_session_id);
        document.workspace_id.clone_from(&rebase.workspace_id);
        for session in &mut document.sessions {
            if let Some(target) = map.get(&session.session_id) {
                session.session_id.clone_from(target);
            }
        }
        for brief in &mut document.briefs {
            let target = map
                .get(&brief.sidekick_session_id)
                .ok_or(TransferRefusal::Invalid)?;
            brief.sidekick_session_id.clone_from(target);
        }
        document.pair.lead.permission_mode = lead_mode;
        document.pair.sidekick.permission_mode = sidekick_mode;
        document.paused = true;
        document.transferred = None;
        document.round_hosts.clear();
        Ok(document)
    }
}

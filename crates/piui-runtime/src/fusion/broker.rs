//! The sidekick broker (ADR-043). It owns every sidekick turn: a round is one
//! admitted turn of the persistent sidekick session, collected into a report
//! that reaches the lead exactly once, either as a `sidekick` tool result or
//! as an automatic follow-up when the lead is idle. Stopping, resetting and
//! a restart pass through states that never let a second writer start while
//! the end of a round is unproven.
//!
//! The workspace is behind [`FusionHost`] so the whole flow runs in tests
//! without native processes.

use super::error::FusionError;
use super::logic::{
    FOLLOW_UP_NUDGE, IDLE_NUDGE, brief_prompt, build_report, check_brief, command_facts,
    diff_pages, file_facts, message_prompt, policy_text, preview, progress_text, report_envelope,
    report_page, shell_blocks_supported, truncate_utf8,
};
use super::model::{
    BriefFields, BriefOutcome, BriefState, CORRECTION_HINT_ROUNDS, CallRecord,
    DEFAULT_WAIT_SECONDS, DeliveryState, DeliveryVia, FUSION_PROTOCOL, FactApprovals, FactCommand,
    FactCommands, FactSource, FusionBrief, FusionDelivery, FusionDocument, FusionOptions,
    FusionPair, FusionRole, FusionRoleName, FusionRound, FusionSidekickSession, FusionStateV1,
    FusionStats, MAX_LIVE_BRIEFS, MAX_WAIT_SECONDS, RoundKind, RoundOutcome, RoundState,
    SidekickChange, SidekickChangeBlock, SidekickChangeKind, SidekickErrorCode, SidekickOperation,
    SidekickProgress, SidekickState, sidekick_change_error,
};
use super::review::{ReviewArea, ReviewContentV1, ReviewFileV1};
use super::store::FusionStore;
use crate::workspace_runtime::{
    HarnessKind, PromptMode, SessionStatus, SidekickCallIdentity, TurnOutcome, WorkspaceModel,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

mod transfer;
pub use transfer::{Imported, TransferFreeze, TransferInfo};

pub type HostFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// One observation of a session's turn: the generation counts turns, the
/// status says whether one runs, the outcome is how the last one ended. A
/// host publishes it through a `watch` channel; the broker only reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TurnState {
    pub generation: u64,
    pub status: SessionStatus,
    pub outcome: Option<TurnOutcome>,
}

/// Why a host action did not happen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostFailure {
    Unavailable,
    SignInRequired,
    /// A prompt was written but the harness never confirmed it (a timeout
    /// or a lost acknowledgement): it may be running (ADR-076). Only `send`
    /// reports it; nothing that may run is ever counted as refused.
    AcceptanceUnknown,
}

/// One sidekick session start; the policy (instructions, no board, no
/// plugin MCP, no native subagents) comes from the session hooks.
#[derive(Clone, Debug)]
pub struct SidekickLaunch {
    pub session_id: String,
    pub workspace_id: String,
    pub lead_session_id: String,
    pub role: super::model::FusionRole,
}

/// What the sidekick is doing right now (live state, never history).
#[derive(Clone, Debug, Default)]
pub struct SessionActivity {
    pub approval_ids: Vec<String>,
    pub latest: Option<String>,
}

/// The workspace as the broker sees it. Every future owns its arguments.
pub trait FusionHost: Send + Sync + 'static {
    fn launch_sidekick(&self, launch: SidekickLaunch) -> HostFuture<Result<(), HostFailure>>;
    /// Opens a session that is not live through the ordinary open path,
    /// which applies the frozen sidekick policy again.
    fn ensure_live(&self, session_id: String) -> HostFuture<Result<(), HostFailure>>;
    fn sidekick_model(&self, session_id: &str) -> Option<WorkspaceModel>;
    fn validate_sidekick_role(
        &self,
        workspace_id: String,
        role: FusionRole,
    ) -> HostFuture<Result<FusionRole, FusionError>>;
    fn set_sidekick_model(
        &self,
        session_id: String,
        role: FusionRole,
    ) -> HostFuture<Result<FusionRole, FusionError>>;
    fn discard_sidekick_draft(&self, session_id: String) -> HostFuture<()>;
    fn turns(&self, session_id: &str) -> Result<watch::Receiver<TurnState>, HostFailure>;
    fn send(
        &self,
        session_id: String,
        text: String,
        mode: PromptMode,
    ) -> HostFuture<Result<(), HostFailure>>;
    fn interrupt(&self, session_id: String) -> HostFuture<Result<(), HostFailure>>;
    fn close(&self, session_id: String) -> HostFuture<()>;
    /// The id and text of the session's last assistant answer.
    fn last_answer(
        &self,
        session_id: String,
    ) -> HostFuture<Result<Option<(String, String)>, HostFailure>>;
    /// The text of one assistant block of a live session (`None`: the
    /// session has no such block).
    fn answer(
        &self,
        session_id: String,
        block_id: String,
    ) -> HostFuture<Result<Option<String>, HostFailure>>;
    /// The text of the session's newest assistant answer whose SHA-256 is
    /// `hash` (`None`: no such answer). Block ids may change when a history
    /// is reloaded; the text hash does not. The default looks at the last
    /// answer only; a host that can scan its history overrides it.
    fn answer_with_hash(
        &self,
        session_id: String,
        hash: String,
    ) -> HostFuture<Result<Option<String>, HostFailure>> {
        let last = self.last_answer(session_id);
        Box::pin(async move {
            Ok(last
                .await?
                .map(|(_, text)| text)
                .filter(|text| crate::git::sha256_hex(text.as_bytes()) == hash))
        })
    }
    fn activity(&self, session_id: String) -> HostFuture<SessionActivity>;
    /// Whether any block of the session's native history contains `needle`
    /// (the lead's history, to check whether a report reached it). A host
    /// that cannot read the history says so; it never answers `false`.
    fn history_contains(
        &self,
        _session_id: String,
        _needle: String,
    ) -> HostFuture<Result<bool, HostFailure>> {
        Box::pin(async { Err(HostFailure::Unavailable) })
    }
    /// Working-tree changes of the chat's folder (`None`: not a repository).
    fn changes(&self, lead_session_id: String) -> HostFuture<Option<(Vec<ReviewFileV1>, bool)>>;
    /// The shell commands the sidekick ran in a round, from its own
    /// transcript: status only, in execution order (`None`: unknown). The
    /// round is bounded by its own prompt header (`brief_id`, `round_id`); a
    /// transcript without that header leaves the fact unknown. A host that
    /// cannot read the transcript keeps the default and the fact stays unknown.
    fn round_commands(
        &self,
        _session_id: String,
        _brief_id: String,
        _round_id: String,
    ) -> HostFuture<Option<Vec<FactCommand>>> {
        Box::pin(async { None })
    }
    fn file_view(
        &self,
        lead_session_id: String,
        path: String,
        area: ReviewArea,
    ) -> HostFuture<Result<(ReviewContentV1, String), HostFailure>>;
}

pub type Notifier = Arc<dyn Fn(&str, u64) + Send + Sync>;

/// Time a stop waits for the native turn to end before the round is
/// `uncertain` (and no second writer may start).
const STOP_PROOF: Duration = Duration::from_secs(30);
/// Time a round's finish gives the host to read the sidekick's commands. It
/// stays well below [`STOP_PROOF`]: the receipt must not eat the stop budget.
const COMMANDS_READ_LIMIT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(1);
const MAX_CACHED_ANSWERS: usize = 256;
const MAX_CALL_RECORDS: usize = 4000;
const DELIVERY_ATTEMPTS: u32 = 3;
const DIFF_PAGE_BYTES: usize = 16 * 1024;

/// One answered call: its operation hash, the answer, and the round whose
/// report the answer handed over.
struct CachedAnswer {
    op_hash: String,
    answer: Value,
    claimed: Option<String>,
}

/// Answers by call key and their insertion order.
type AnswerCache = (HashMap<String, CachedAnswer>, VecDeque<String>);

struct LeadSlot {
    lead_session_id: String,
    options: FusionOptions,
    document: tokio::sync::Mutex<FusionDocument>,
    revision: watch::Sender<u64>,
    /// Tool calls currently waiting for a round's report.
    waiting: Mutex<HashMap<String, usize>>,
    /// Retry answers by call key (memory only).
    answers: Mutex<AnswerCache>,
    activity: Mutex<HashMap<String, String>>,
    /// Send admission of a round's prompt: a stop takes it after marking the
    /// round `stopping`, so either the prompt was already accepted (and the
    /// stop interrupts it) or the start sees the stop and never sends.
    send_gate: tokio::sync::Mutex<()>,
    /// The lead chat was deleted: deliveries and waiters end, and no write
    /// reaches the journal any more. Set under the document lock, the lock
    /// every journal write holds, so a deleted pair is never written back.
    forgotten: AtomicBool,
    /// A reset, abandon or reconcile holds admission for its whole run
    /// (taken under the document lock; `admit_round` refuses new rounds
    /// meanwhile).
    reserved: AtomicBool,
    /// A follow-up holds it from its pause check to the end of its send, and
    /// a pair stop takes it after setting the pause: a delivery either went
    /// out before the stop (whose interrupt then reaches it) or sees the
    /// pause and never sends (ADR-076).
    delivery_gate: tokio::sync::Mutex<()>,
    /// Counts pair stops; changed under the document lock with `paused`. A
    /// person's message resumes the pair only if no stop came after the
    /// message was admitted (ADR-076). Memory only.
    pause_epoch: AtomicU64,
    /// The sidekick's turn generation each running round started at. A steer
    /// is sent only while the sidekick is still in that turn, under the send
    /// gate a new round's prompt also takes, so it never reaches the next
    /// round (ADR-076). Memory only: a round of an earlier process is not
    /// steered.
    round_turns: Mutex<HashMap<String, u64>>,
    /// The work-transfer fence (see [`transfer`]): `FENCE_NONE` normally;
    /// frozen while a move waits for the pair to settle (no new round, no
    /// resume, no follow-up), sealed once the checkpoint was exported, and
    /// released for good after the destination owns the pair.
    fence: AtomicU8,
    /// The freeze that owns the fence (a stale handle changes nothing).
    fence_token: AtomicU64,
}

/// Admission held by one reset, abandon or reconcile; released on drop
/// (every path, cancellation included).
struct Reservation<'a>(&'a AtomicBool);

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct BrokerInner {
    host: Arc<dyn FusionHost>,
    store: Arc<dyn FusionStore>,
    codex_sandbox: bool,
    leads: Mutex<HashMap<String, Arc<LeadSlot>>>,
    /// Session id → (role, lead session id).
    members: Mutex<HashMap<String, (FusionRoleName, String, HarnessKind)>>,
    /// Sidekick sessions the broker no longer uses.
    retired: Mutex<HashSet<String>>,
    notifier: Mutex<Option<Notifier>>,
    /// Serializes the adoption of a transferred journal.
    import_gate: tokio::sync::Mutex<()>,
}

/// One tool call waiting for a round's report. Dropping it (the call
/// returned, or its task was aborted when the lead closed) hands a finished
/// report that no tool result took to the follow-up queue.
struct Waiter {
    broker: FusionBroker,
    slot: Arc<LeadSlot>,
    round_id: String,
}

impl Waiter {
    fn new(broker: &FusionBroker, slot: &Arc<LeadSlot>, round_id: &str) -> Self {
        if let Ok(mut waiting) = slot.waiting.lock() {
            *waiting.entry(round_id.to_owned()).or_default() += 1;
        }
        Self {
            broker: broker.clone(),
            slot: Arc::clone(slot),
            round_id: round_id.to_owned(),
        }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let last = self.slot.waiting.lock().is_ok_and(|mut waiting| {
            let Some(count) = waiting.get_mut(&self.round_id) else {
                return false;
            };
            *count = count.saturating_sub(1);
            let last = *count == 0;
            if last {
                waiting.remove(&self.round_id);
            }
            last
        });
        if last && let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let broker = self.broker.clone();
            let slot = Arc::clone(&self.slot);
            let round_id = std::mem::take(&mut self.round_id);
            runtime.spawn(async move { broker.queue_unclaimed(&slot, &round_id).await });
        }
    }
}

/// Why a round's turn did not start.
enum TurnStart {
    Refused(HostFailure),
    /// A stop reached the round before its prompt was sent.
    Cancelled,
    /// The prompt was written but its acceptance is unknown.
    Unknown,
}

fn set_delivery(document: &mut FusionDocument, round_id: &str, delivery: Option<FusionDelivery>) {
    if let Some((brief, index)) = find_round(document, round_id) {
        put_delivery(&mut brief.rounds[index], delivery);
    }
}

/// Replaces a round's delivery record unless the person withdrew it. A
/// withdrawal is final: nothing (a reconcile, a finishing watcher, a failed
/// write-back or a delivery worker) replaces it.
fn put_delivery(round: &mut FusionRound, delivery: Option<FusionDelivery>) {
    if !withdrawn(round) {
        round.delivery = delivery;
    }
}

fn delivery(via: DeliveryVia, state: DeliveryState) -> Option<FusionDelivery> {
    Some(FusionDelivery {
        via,
        state,
        updated_at: now(),
    })
}

fn withdrawn(round: &FusionRound) -> bool {
    round
        .delivery
        .as_ref()
        .is_some_and(|delivery| delivery.state == DeliveryState::Withdrawn)
}

fn delivery_is(round: &FusionRound, via: DeliveryVia, state: DeliveryState) -> bool {
    round
        .delivery
        .as_ref()
        .is_some_and(|delivery| delivery.via == via && delivery.state == state)
}

/// A report waiting for its handoff: none recorded yet, or `queued` (for a
/// tool call or as a follow-up). A tool result may take it.
fn claimable(round: &FusionRound) -> bool {
    round
        .delivery
        .as_ref()
        .is_none_or(|delivery| delivery.state == DeliveryState::Queued)
}

/// A delivery that is not settled: queued or being handed over.
fn delivery_pending(round: &FusionRound) -> bool {
    round.delivery.as_ref().is_some_and(|delivery| {
        matches!(
            delivery.state,
            DeliveryState::Queued | DeliveryState::Sending
        )
    })
}

/// Whether `(block_id, text)` is an answer given after the round's
/// baseline. After a restart (`by_hash`) block ids may have changed with the
/// reloaded history, so an answer with the baseline's text is not new.
fn new_answer(round: &FusionRound, block_id: &str, text: &str, by_hash: bool) -> bool {
    if round.baseline_block_id.as_deref() == Some(block_id) {
        return false;
    }
    if !by_hash {
        return true;
    }
    round
        .baseline_hash
        .as_deref()
        .is_none_or(|hash| hash != crate::git::sha256_hex(text.as_bytes()))
}

/// The compact identity of an evicted call record: digests of its key and
/// operation hash.
fn tombstone(key: &str, op_hash: &str) -> (String, String) {
    let digest = |text: &str, length: usize| {
        let mut hex = crate::git::sha256_hex(text.as_bytes());
        hex.truncate(length);
        hex
    };
    (digest(key, 16), digest(op_hash, 8))
}

/// The session runs no turn: it is not live, or its status is neither
/// starting, running nor stopping. Waits up to `limit` for that.
async fn turn_ended(host: &dyn FusionHost, session_id: &str, limit: Duration) -> bool {
    let Ok(mut receiver) = host.turns(session_id) else {
        return true;
    };
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let status = receiver.borrow_and_update().status;
        if !matches!(
            status,
            SessionStatus::Starting | SessionStatus::Running | SessionStatus::Stopping
        ) {
            return true;
        }
        tokio::select! {
            changed = receiver.changed() => {
                if changed.is_err() {
                    // The session's runtime is gone.
                    return true;
                }
            }
            () = tokio::time::sleep_until(deadline) => return false,
        }
    }
}

/// The stable id of a report in the lead's history: the head of its
/// envelope. A report body cannot forge it ([`super::logic::escape_body`]).
fn report_marker(brief_id: &str, round_id: &str) -> String {
    format!("[PiUI sidekick report {brief_id} · {round_id} ·")
}

fn paused_error() -> ToolError {
    error(
        SidekickErrorCode::PairStopping,
        "The person stopped this pair; nothing new starts until they resume it.",
    )
}

fn stopped_error() -> ToolError {
    error(
        SidekickErrorCode::PairStopping,
        "The person stopped this round; its report is not handed over.",
    )
}

fn duration_between(started_at: &str, finished_at: Option<&str>) -> u64 {
    let parse = |text: &str| DateTime::parse_from_rfc3339(text).ok();
    match (parse(started_at), finished_at.and_then(parse)) {
        (Some(start), Some(end)) => u64::try_from((end - start).num_milliseconds()).unwrap_or(0),
        _ => 0,
    }
}

#[derive(Clone)]
pub struct FusionBroker {
    inner: Arc<BrokerInner>,
}

type ToolError = (SidekickErrorCode, String);

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn epoch_ms() -> u64 {
    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0)
}

fn error_result(op: &str, code: SidekickErrorCode, message: &str) -> Value {
    let label = serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    json!({
        "ok": false,
        "op": op,
        "code": code,
        "message": message,
        "text": format!("[PiUI sidekick {op} refused: {label}] {message}"),
    })
}

fn error(code: SidekickErrorCode, message: &str) -> ToolError {
    (code, message.to_owned())
}

/// Puts [`IDLE_NUDGE`] after the report envelope of a tool result that hands
/// a report over (not inside the envelope, whose format is fixed). A result
/// without a report is left alone.
fn append_idle_nudge(value: &mut Value) {
    if value.get("report").is_none() {
        return;
    }
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        let nudged = format!("{text}\n{IDLE_NUDGE}");
        value["text"] = json!(nudged);
    }
}

fn find_round<'a>(
    document: &'a mut FusionDocument,
    round_id: &str,
) -> Option<(&'a mut FusionBrief, usize)> {
    document.briefs.iter_mut().find_map(|brief| {
        let index = brief
            .rounds
            .iter()
            .position(|round| round.round_id == round_id)?;
        Some((brief, index))
    })
}

fn open_round(document: &FusionDocument) -> Option<(&FusionBrief, &FusionRound)> {
    document.briefs.iter().find_map(|brief| {
        brief
            .rounds
            .iter()
            .find(|round| round.state.open())
            .map(|round| (brief, round))
    })
}

/// What a `roundId`/`briefId` selector is resolved for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RoundUse {
    Wait,
    Steer,
    Stop,
    Report,
}

fn round_number(round: &FusionRound) -> u64 {
    round
        .round_id
        .strip_prefix('r')
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}

/// Resolves the selector of `wait`, `steer`, `stop` and `report` to a round
/// id: the `roundId` as given, or the round of the `briefId`, or (neither)
/// the round the operation most plausibly means. Called under the document
/// lock. Both selectors together are refused. `wait` without a selector keeps
/// its own default (the open round, else the newest uncollected report) and is
/// not resolved here.
fn resolve_round(
    document: &FusionDocument,
    usage: RoundUse,
    round_id: Option<&str>,
    brief_id: Option<&str>,
) -> Result<String, ToolError> {
    match (round_id, brief_id) {
        (Some(_), Some(_)) => Err(error(
            SidekickErrorCode::UnknownRound,
            "Give roundId or briefId, not both.",
        )),
        (Some(round_id), None) => Ok(round_id.to_owned()),
        (None, Some(brief_id)) => {
            let Some(brief) = document
                .briefs
                .iter()
                .find(|brief| brief.brief_id == brief_id)
            else {
                return Err(error(
                    SidekickErrorCode::UnknownBrief,
                    "There is no such brief.",
                ));
            };
            let open = brief.rounds.iter().find(|round| round.state.open());
            let chosen = match usage {
                RoundUse::Wait => open.or_else(|| brief.rounds.last()),
                // A running correction does not hide the report before it.
                RoundUse::Report => brief
                    .rounds
                    .iter()
                    .rev()
                    .find(|round| round.state == RoundState::Finished && !withdrawn(round))
                    .or(open)
                    .or_else(|| brief.rounds.last()),
                RoundUse::Steer | RoundUse::Stop => {
                    let Some(round) = open else {
                        return Err((
                            SidekickErrorCode::RoundFinished,
                            format!(
                                "Brief {brief_id} has no running round: its last round already finished. Use message for a new round."
                            ),
                        ));
                    };
                    Some(round)
                }
            };
            chosen.map(|round| round.round_id.clone()).ok_or_else(|| {
                (
                    SidekickErrorCode::UnknownRound,
                    format!("Brief {brief_id} has no round."),
                )
            })
        }
        (None, None) => {
            let round = match usage {
                RoundUse::Wait => None,
                RoundUse::Steer | RoundUse::Stop => open_round(document).map(|(_, round)| round),
                RoundUse::Report => document
                    .briefs
                    .iter()
                    .flat_map(|brief| &brief.rounds)
                    .filter(|round| round.state == RoundState::Finished && !withdrawn(round))
                    .max_by_key(|round| round_number(round)),
            };
            round.map(|round| round.round_id.clone()).ok_or_else(|| {
                error(
                    SidekickErrorCode::UnknownRound,
                    match usage {
                        RoundUse::Report => "No sidekick round has a report yet.",
                        _ => "No sidekick round is running.",
                    },
                )
            })
        }
    }
}

async fn resolve(
    slot: &LeadSlot,
    usage: RoundUse,
    round_id: Option<String>,
    brief_id: Option<String>,
) -> Result<String, ToolError> {
    let document = slot.document.lock().await;
    resolve_round(&document, usage, round_id.as_deref(), brief_id.as_deref())
}

fn current_session(document: &FusionDocument) -> Option<&FusionSidekickSession> {
    document
        .sessions
        .iter()
        .rev()
        .find(|session| !session.retired)
}

fn sidekick_state(document: &FusionDocument) -> SidekickState {
    if let Some((_, round)) = open_round(document) {
        return match round.state {
            RoundState::WaitingApproval => SidekickState::WaitingApproval,
            RoundState::Stopping => SidekickState::Stopping,
            _ => SidekickState::Working,
        };
    }
    let uncertain = document
        .briefs
        .iter()
        .flat_map(|brief| &brief.rounds)
        .any(|round| round.state == RoundState::Uncertain);
    match current_session(document) {
        _ if uncertain => SidekickState::Unavailable,
        Some(_) => SidekickState::Idle,
        None => SidekickState::None,
    }
}

fn wait_seconds(requested: Option<u64>) -> u64 {
    requested
        .unwrap_or(DEFAULT_WAIT_SECONDS)
        .min(MAX_WAIT_SECONDS)
}

impl FusionBroker {
    /// Loads every stored chat. A round or delivery that was in flight when
    /// PiUI stopped is `uncertain`: it is reconciled, never replayed.
    pub fn new(
        host: Arc<dyn FusionHost>,
        store: Arc<dyn FusionStore>,
        codex_sandbox: bool,
    ) -> Self {
        let broker = Self {
            inner: Arc::new(BrokerInner {
                host,
                store,
                codex_sandbox,
                leads: Mutex::new(HashMap::new()),
                members: Mutex::new(HashMap::new()),
                retired: Mutex::new(HashSet::new()),
                notifier: Mutex::new(None),
                import_gate: tokio::sync::Mutex::new(()),
            }),
        };
        for mut document in broker.inner.store.load_all() {
            let mut changed = false;
            let auto = document.pair.options.auto_deliver;
            for round in document
                .briefs
                .iter_mut()
                .flat_map(|brief| &mut brief.rounds)
            {
                if round.state.open() {
                    round.state = RoundState::Uncertain;
                    changed = true;
                }
                // A handoff in flight (a tool result or a follow-up) may or
                // may not have reached the lead: never sent again.
                if let Some(delivery) = round.delivery.as_mut()
                    && delivery.state == DeliveryState::Sending
                {
                    delivery.state = DeliveryState::Uncertain;
                    changed = true;
                }
                // A finished report no call took (reserved for a call that
                // ended with the process, or, in an older journal, an answer
                // without any record) goes to the follow-up queue.
                let unclaimed = round.state == RoundState::Finished
                    && (delivery_is(round, DeliveryVia::Tool, DeliveryState::Queued)
                        || (round.delivery.is_none() && round.answer_block_id.is_some()));
                if unclaimed && auto {
                    round.delivery = delivery(DeliveryVia::FollowUp, DeliveryState::Queued);
                    changed = true;
                } else if unclaimed && round.delivery.is_none() {
                    round.delivery = delivery(DeliveryVia::Tool, DeliveryState::Queued);
                    changed = true;
                }
            }
            if changed {
                document.revision += 1;
                let _ = broker.inner.store.save(&document);
            }
            broker.install(document);
        }
        broker
    }

    pub fn codex_sandbox(&self) -> bool {
        self.inner.codex_sandbox
    }

    pub fn set_notifier(&self, notifier: Notifier) {
        if let Ok(mut slot) = self.inner.notifier.lock() {
            *slot = Some(notifier);
        }
    }

    fn install(&self, document: FusionDocument) -> Arc<LeadSlot> {
        let lead = document.lead_session_id.clone();
        let released = document.transferred.is_some();
        if let Ok(mut members) = self.inner.members.lock() {
            members.insert(
                lead.clone(),
                (
                    FusionRoleName::Lead,
                    lead.clone(),
                    document.pair.lead.harness,
                ),
            );
            for session in &document.sessions {
                members.insert(
                    session.session_id.clone(),
                    (FusionRoleName::Sidekick, lead.clone(), session.harness),
                );
            }
        }
        if let Ok(mut retired) = self.inner.retired.lock() {
            retired.extend(
                document
                    .sessions
                    .iter()
                    .filter(|session| session.retired)
                    .map(|session| session.session_id.clone()),
            );
        }
        let slot = Arc::new(LeadSlot {
            lead_session_id: lead.clone(),
            options: document.pair.options,
            revision: watch::channel(document.revision).0,
            document: tokio::sync::Mutex::new(document),
            waiting: Mutex::new(HashMap::new()),
            answers: Mutex::new((HashMap::new(), VecDeque::new())),
            activity: Mutex::new(HashMap::new()),
            send_gate: tokio::sync::Mutex::new(()),
            forgotten: AtomicBool::new(false),
            reserved: AtomicBool::new(false),
            delivery_gate: tokio::sync::Mutex::new(()),
            pause_epoch: AtomicU64::new(0),
            round_turns: Mutex::new(HashMap::new()),
            // A journal that records its release is fenced from the start.
            fence: AtomicU8::new(if released {
                transfer::FENCE_RELEASED
            } else {
                transfer::FENCE_NONE
            }),
            fence_token: AtomicU64::new(0),
        });
        if let Ok(mut leads) = self.inner.leads.lock() {
            leads.insert(lead, Arc::clone(&slot));
        }
        slot
    }

    /// Starts the deliveries left queued by an earlier process.
    pub async fn resume_deliveries(&self) {
        let slots: Vec<_> = self
            .inner
            .leads
            .lock()
            .map(|leads| leads.values().cloned().collect())
            .unwrap_or_default();
        for slot in slots {
            self.resume_slot_deliveries(&slot).await;
        }
    }

    /// Starts the queued follow-ups of one pair unless the person stopped it.
    async fn resume_slot_deliveries(&self, slot: &Arc<LeadSlot>) {
        let queued: Vec<String> = {
            let document = slot.document.lock().await;
            if document.paused || transfer::fenced(slot) {
                return;
            }
            document
                .briefs
                .iter()
                .flat_map(|brief| &brief.rounds)
                .filter(|round| delivery_is(round, DeliveryVia::FollowUp, DeliveryState::Queued))
                .map(|round| round.round_id.clone())
                .collect()
        };
        for round_id in queued {
            self.spawn_delivery(slot, round_id);
        }
    }

    fn slot(&self, lead: &str) -> Option<Arc<LeadSlot>> {
        self.inner
            .leads
            .lock()
            .ok()
            .and_then(|leads| leads.get(lead).cloned())
    }

    /// The Fusion role and harness of a session, with the lead id and pair options.
    pub fn membership(
        &self,
        session_id: &str,
    ) -> Option<(FusionRoleName, String, HarnessKind, FusionOptions)> {
        let (role, lead, harness) = self.inner.members.lock().ok()?.get(session_id).cloned()?;
        let options = self.slot(&lead)?.options;
        Some((role, lead, harness, options))
    }

    /// A sidekick session the broker may still use (not retired).
    pub fn is_current_sidekick(&self, session_id: &str) -> bool {
        self.membership(session_id)
            .is_some_and(|(role, ..)| role == FusionRoleName::Sidekick)
            && self
                .inner
                .retired
                .lock()
                .is_ok_and(|retired| !retired.contains(session_id))
    }

    fn mark_retired(&self, session_id: &str) {
        if let Ok(mut retired) = self.inner.retired.lock() {
            retired.insert(session_id.to_owned());
        }
    }

    /// Whether the person may delete this session's chat: a lead only while
    /// no sidekick round of its pair is open or uncertain.
    pub async fn deletable(&self, session_id: &str) -> bool {
        let Some((role, lead, ..)) = self.membership(session_id) else {
            return true;
        };
        if role != FusionRoleName::Lead {
            return !self.is_current_sidekick(session_id);
        }
        let Some(slot) = self.slot(&lead) else {
            return true;
        };
        let document = slot.document.lock().await;
        !slot.reserved.load(Ordering::Acquire)
            && !transfer::in_flight(&slot)
            && open_round(&document).is_none()
            && !document
                .briefs
                .iter()
                .flat_map(|brief| &brief.rounds)
                .any(|round| round.state == RoundState::Uncertain)
    }

    /// A chat was deleted. A deleted lead takes its pair with it: the broker
    /// forgets the chat, removes its journal, ends queued deliveries and
    /// closes the idle sidekick (its catalog entry and history stay). A
    /// deleted retired sidekick is forgotten.
    pub async fn session_deleted(&self, session_id: &str) {
        let Some((role, lead, ..)) = self.membership(session_id) else {
            return;
        };
        if role == FusionRoleName::Sidekick {
            if let Ok(mut members) = self.inner.members.lock() {
                members.remove(session_id);
            }
            if let Ok(mut retired) = self.inner.retired.lock() {
                retired.remove(session_id);
            }
            return;
        }
        let Some(slot) = self.slot(&lead) else {
            return;
        };
        let (sessions, current) = {
            // Under the document lock, which every journal write holds: a
            // write either landed before the journal is removed or sees the
            // slot forgotten and is dropped, so nothing recreates it.
            let document = slot.document.lock().await;
            slot.forgotten.store(true, Ordering::Release);
            if self.inner.store.forget(&lead).is_err() {
                eprintln!("event=fusion_forget_failed");
            }
            (
                document
                    .sessions
                    .iter()
                    .map(|session| session.session_id.clone())
                    .collect::<Vec<_>>(),
                current_session(&document).map(|session| session.session_id.clone()),
            )
        };
        self.forget_lead(&lead);
        if let Ok(mut retired) = self.inner.retired.lock() {
            retired.retain(|session| !sessions.contains(session));
        }
        // Wake waiters so they see the chat is gone.
        slot.revision.send_modify(|revision| *revision += 1);
        if let Some(current) = current {
            self.inner.host.close(current).await;
        }
    }

    /// Records a new Fusion chat before its lead session starts, so the start
    /// already gets the `sidekick` tool and the lead instructions.
    pub fn register_lead(
        &self,
        lead_session_id: &str,
        workspace_id: &str,
        pair: FusionPair,
    ) -> Result<(), FusionError> {
        let document = FusionDocument {
            protocol: FUSION_PROTOCOL,
            lead_session_id: lead_session_id.to_owned(),
            workspace_id: workspace_id.to_owned(),
            pair,
            sessions: Vec::new(),
            briefs: Vec::new(),
            stats: FusionStats::default(),
            revision: 1,
            next_brief: 0,
            next_round: 0,
            calls: Vec::new(),
            folded_briefs: 0,
            call_tombstones: Vec::new(),
            round_hosts: Vec::new(),
            paused: false,
            transferred: None,
        };
        self.inner
            .store
            .save(&document)
            .map_err(|_| FusionError::io())?;
        self.install(document);
        Ok(())
    }

    /// Forgets a chat whose lead never started (the stored document stays as
    /// a harmless orphan: no session refers to it).
    pub fn forget_lead(&self, lead_session_id: &str) {
        if let Ok(mut leads) = self.inner.leads.lock()
            && let Some(slot) = leads.remove(lead_session_id)
        {
            slot.forgotten.store(true, Ordering::Release);
        }
        if let Ok(mut members) = self.inner.members.lock() {
            members.retain(|_, (_, lead, _)| lead != lead_session_id);
        }
    }

    /// Writes the document as a new journal generation. Every caller holds
    /// the slot's document lock; a forgotten (deleted) pair writes nothing.
    async fn persist(&self, slot: &LeadSlot, document: &mut FusionDocument) -> bool {
        if slot.forgotten.load(Ordering::Acquire) {
            return false;
        }
        document.revision += 1;
        let saved = self.inner.store.save(document).is_ok();
        if !saved {
            eprintln!("event=fusion_persist_failed revision={}", document.revision);
        }
        self.publish_revision(slot, document.revision);
        saved
    }

    fn publish_revision(&self, slot: &LeadSlot, revision: u64) {
        slot.revision.send_replace(revision);
        let notifier = self
            .inner
            .notifier
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(notifier) = notifier {
            notifier(&slot.lead_session_id, revision);
        }
    }

    pub async fn state(&self, lead: &str) -> Option<FusionStateV1> {
        let slot = self.slot(lead)?;
        let document = slot.document.lock().await;
        let sidekick_change_block = self.change_block(&document);
        let current = current_session(&document);
        Some(FusionStateV1 {
            protocol: FUSION_PROTOCOL,
            lead_session_id: document.lead_session_id.clone(),
            workspace_id: document.workspace_id.clone(),
            pair: document.pair.clone(),
            sidekick: sidekick_state(&document),
            sessions: document.sessions.clone(),
            briefs: document.briefs.clone(),
            stats: document.stats,
            revision: document.revision,
            paused: document.paused,
            sidekick_change_block,
            sidekick_replace_block: sidekick_change_block.or_else(|| self.replace_block(&document)),
            sidekick_current_model: current
                .and_then(|session| self.inner.host.sidekick_model(&session.session_id)),
        })
    }

    fn change_block(&self, document: &FusionDocument) -> Option<SidekickChangeBlock> {
        use SidekickChangeBlock::*;
        if open_round(document).is_some() {
            return Some(RoundOpen);
        }
        if uncertain_round(document).is_some() {
            return Some(RoundUncertain);
        }
        let rounds = || document.briefs.iter().flat_map(|brief| &brief.rounds);
        if rounds().any(delivery_needs_check) {
            return Some(ReportUncertain);
        }
        if rounds().any(report_pending) {
            return Some(ReportPending);
        }
        current_session(document)
            .and_then(|session| self.inner.host.turns(&session.session_id).ok())
            .filter(|turns| {
                !matches!(
                    turns.borrow().status,
                    SessionStatus::Idle | SessionStatus::Closed | SessionStatus::Failed
                )
            })
            .map(|_| SidekickBusy)
    }

    fn replace_block(&self, document: &FusionDocument) -> Option<SidekickChangeBlock> {
        let session = current_session(document)?;
        let stopped = document
            .briefs
            .iter()
            .filter(|brief| brief.sidekick_session_id == session.session_id)
            .flat_map(|brief| &brief.rounds)
            .max_by_key(|round| round_number(round))
            .is_some_and(|round| round.outcome == Some(RoundOutcome::Interrupted));
        let attached = self
            .inner
            .host
            .turns(&session.session_id)
            .is_ok_and(|turns| {
                !matches!(
                    turns.borrow().status,
                    SessionStatus::Closed | SessionStatus::Failed
                )
            });
        (!document.paused && !stopped && attached).then_some(SidekickChangeBlock::SidekickAttached)
    }

    pub async fn change_sidekick(
        &self,
        lead: &str,
        change: SidekickChange,
        safe_mode: bool,
    ) -> Result<(), FusionError> {
        if safe_mode {
            return Err(FusionError::safe_mode());
        }
        let slot = self.slot(lead).ok_or_else(FusionError::not_found)?;
        let (reserved, mut candidate, current) = {
            let document = slot.document.lock().await;
            if document.revision != change.revision {
                return Err(FusionError::conflict());
            }
            if let Some(block) = self.change_block(&document) {
                return Err(block.error());
            }
            if slot.reserved.load(Ordering::Acquire) || transfer::fenced(&slot) {
                return Err(SidekickChangeBlock::SidekickBusy.error());
            }
            let mut candidate = document.clone();
            let old = &document.pair.sidekick;
            match change.kind {
                SidekickChangeKind::Model => {
                    if change.sidekick.harness != old.harness
                        || change.sidekick.permission_mode != old.permission_mode
                        || change.sidekick.model.is_none()
                    {
                        return Err(FusionError::invalid());
                    }
                }
                SidekickChangeKind::Replace => {
                    if let Some(block) = self.replace_block(&document) {
                        return Err(block.error());
                    }
                }
            }
            candidate.pair.sidekick = change.sidekick;
            let admission = super::capability::admit(&candidate.pair, self.codex_sandbox())
                .map_err(|_| {
                    sidekick_change_error(
                        "FUSION_SIDEKICK_NOT_ADMITTED",
                        "The pair does not admit this sidekick.",
                    )
                })?;
            candidate.pair.sidekick.permission_mode = admission.sidekick_mode;
            slot.reserved.store(true, Ordering::Release);
            (
                Reservation(&slot.reserved),
                candidate,
                current_session(&document).map(|session| session.session_id.clone()),
            )
        };

        let host = self.inner.host.as_ref();
        candidate.pair.sidekick = host
            .validate_sidekick_role(candidate.workspace_id.clone(), candidate.pair.sidekick)
            .await?;
        let restart = change.kind == SidekickChangeKind::Replace
            || current.as_ref().is_some_and(|id| {
                let before = host.sidekick_model(id);
                super::logic::sidekick_model_requires_restart(
                    &candidate.pair.sidekick,
                    before.as_ref(),
                )
            });
        if restart && !change.allow_context_loss {
            return Err(sidekick_change_error(
                "FUSION_CONTEXT_LOSS",
                "This change starts a fresh sidekick conversation.",
            ));
        }

        let mut fresh = None;
        let mut previous = None;
        if restart {
            if let Some(session) = candidate
                .sessions
                .iter_mut()
                .rev()
                .find(|session| !session.retired)
            {
                session.retired = true;
                session.retired_reason = Some("sidekick changed by the person".into());
            }
            let id = self.sidekick_session_for_new_brief(&mut candidate);
            let launch = host
                .launch_sidekick(SidekickLaunch {
                    session_id: id.clone(),
                    workspace_id: candidate.workspace_id.clone(),
                    lead_session_id: lead.to_owned(),
                    role: candidate.pair.sidekick.clone(),
                })
                .await;
            if let Err(failure) = launch {
                self.discard_sidekick_draft(id).await;
                return Err(sidekick_host_error(failure));
            }
            if let Some(requested) = &candidate.pair.sidekick.model
                && host.sidekick_model(&id).is_none_or(|actual| {
                    actual.id != requested.id || actual.provider != requested.provider
                })
            {
                self.discard_sidekick_draft(id).await;
                return Err(sidekick_host_error(HostFailure::Unavailable));
            }
            fresh = Some(id);
        } else if let Some(id) = &current {
            host.ensure_live(id.clone())
                .await
                .map_err(sidekick_host_error)?;
            previous = Some(
                host.set_sidekick_model(id.clone(), candidate.pair.sidekick.clone())
                    .await?,
            );
        }

        // A pause, delivery or tool call can still change the journal during startup.
        let result = {
            let mut document = slot.document.lock().await;
            if slot.forgotten.load(Ordering::Acquire) || document.revision != change.revision {
                Err(FusionError::conflict())
            } else {
                candidate.revision += 1;
                if self.inner.store.save(&candidate).is_err() {
                    Err(FusionError::io())
                } else {
                    if restart && let Some(id) = &current {
                        self.mark_retired(id);
                    }
                    *document = candidate;
                    Ok(())
                }
            }
        };
        if result.is_err() {
            if let Some(id) = fresh {
                self.discard_sidekick_draft(id).await;
            }
            if let (Some(id), Some(previous)) = (current, previous)
                && host.set_sidekick_model(id.clone(), previous).await.is_err()
            {
                host.close(id).await;
            }
        } else if restart && let Some(id) = current {
            host.close(id).await;
        }
        let document = slot.document.lock().await;
        drop(reserved);
        if result.is_ok() {
            self.publish_revision(&slot, document.revision);
        }
        result
    }

    async fn discard_sidekick_draft(&self, id: String) {
        self.inner.host.discard_sidekick_draft(id.clone()).await;
        if let Ok(mut members) = self.inner.members.lock() {
            members.remove(&id);
        }
    }

    // -----------------------------------------------------------------------
    // Tool calls
    // -----------------------------------------------------------------------

    /// Answers one `sidekick` call of `lead`. The second value names a round
    /// whose report this answer hands over; if the answer cannot reach the
    /// lead, [`Self::delivery_failed`] puts it back.
    pub async fn handle(
        &self,
        lead: &str,
        identity: &SidekickCallIdentity,
        operation: Map<String, Value>,
    ) -> (Value, Option<String>) {
        let op_name = operation
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let Some(slot) = self.slot(lead) else {
            return (
                error_result(
                    &op_name,
                    SidekickErrorCode::SidekickUnavailable,
                    "This chat is not a Fusion chat.",
                ),
                None,
            );
        };
        let key = identity.call_ref.as_ref().map_or_else(
            || format!("seq:{}:{}", identity.epoch, identity.seq),
            |call_ref| format!("ref:{call_ref}"),
        );
        if let Some(replayed) = self
            .replayed(&slot, &key, &identity.op_hash, &op_name)
            .await
        {
            return replayed;
        }
        let parsed: Result<SidekickOperation, _> = serde_json::from_value(Value::Object(operation));
        let (answer, claimed) = match parsed {
            Err(_) => (
                error_result(
                    &op_name,
                    if op_name == "brief" {
                        SidekickErrorCode::InvalidBrief
                    } else {
                        SidekickErrorCode::UnknownRound
                    },
                    "The sidekick operation is invalid.",
                ),
                None,
            ),
            Ok(operation) => {
                let name = operation.name();
                match self.dispatch(&slot, operation).await {
                    Ok((value, claimed)) => (value, claimed),
                    Err((code, message)) => (error_result(name, code, &message), None),
                }
            }
        };
        if let Ok(mut answers) = slot.answers.lock() {
            let (map, order) = &mut *answers;
            map.insert(
                key.clone(),
                CachedAnswer {
                    op_hash: identity.op_hash.clone(),
                    answer: answer.clone(),
                    claimed: claimed.clone(),
                },
            );
            order.push_back(key);
            while order.len() > MAX_CACHED_ANSWERS {
                if let Some(old) = order.pop_front() {
                    map.remove(&old);
                }
            }
        }
        (answer, claimed)
    }

    /// The same call again: the same answer, or a refusal when its operation
    /// differs. A call handled before a restart is never run again. When the
    /// first answer handed over a report that went back to the follow-up
    /// queue (its write-back failed), the replay takes the report back from
    /// the queue, so the lead never gets it twice.
    async fn replayed(
        &self,
        slot: &LeadSlot,
        key: &str,
        op_hash: &str,
        op_name: &str,
    ) -> Option<(Value, Option<String>)> {
        let cached = slot.answers.lock().ok().and_then(|answers| {
            answers.0.get(key).map(|cached| {
                (
                    cached.op_hash.clone(),
                    cached.answer.clone(),
                    cached.claimed.clone(),
                )
            })
        });
        if let Some((hash, answer, claimed)) = cached {
            if hash != op_hash {
                return Some((
                    error_result(
                        op_name,
                        SidekickErrorCode::IdentityConflict,
                        "This tool call id was already used for another operation.",
                    ),
                    None,
                ));
            }
            let reclaimed = match claimed {
                Some(round_id) => self.reclaim(slot, &round_id).await,
                None => None,
            };
            return Some((answer, reclaimed));
        }
        let mut document = slot.document.lock().await;
        let (key_digest, op_digest) = tombstone(key, op_hash);
        let earlier = document
            .calls
            .iter()
            .find(|record| record.key == key)
            .map(|record| record.op_hash == op_hash)
            .or_else(|| {
                // An identity evicted from the full records is still known.
                document.call_tombstones.iter().find_map(|entry| {
                    let (key_part, op_part) = entry.split_once(':')?;
                    (key_part == key_digest).then_some(op_part == op_digest)
                })
            });
        if let Some(same_operation) = earlier {
            return Some((
                if same_operation {
                    error_result(
                        op_name,
                        SidekickErrorCode::Uncertain,
                        "This call was handled before and its answer is no longer kept. Use status or wait.",
                    )
                } else {
                    error_result(
                        op_name,
                        SidekickErrorCode::IdentityConflict,
                        "This tool call id was already used for another operation.",
                    )
                },
                None,
            ));
        }
        document.calls.push(CallRecord {
            key: key.to_owned(),
            op_hash: op_hash.to_owned(),
        });
        let excess = document.calls.len().saturating_sub(MAX_CALL_RECORDS);
        let evicted: Vec<CallRecord> = document.calls.drain(..excess).collect();
        for record in evicted {
            let (key_digest, op_digest) = tombstone(&record.key, &record.op_hash);
            document
                .call_tombstones
                .push(format!("{key_digest}:{op_digest}"));
        }
        None
    }

    /// Takes a report queued as a follow-up back for a replayed tool answer
    /// (`queued → tool/sending`). Anything else (the first handoff still in
    /// flight or done, a follow-up already sending or sent) stays as it is.
    async fn reclaim(&self, slot: &LeadSlot, round_id: &str) -> Option<String> {
        let mut document = slot.document.lock().await;
        let (brief, index) = find_round(&mut document, round_id)?;
        let round = &mut brief.rounds[index];
        let previous = round.delivery.clone();
        if !previous
            .as_ref()
            .is_some_and(|delivery| delivery.state == DeliveryState::Queued)
        {
            return None;
        }
        put_delivery(round, delivery(DeliveryVia::Tool, DeliveryState::Sending));
        if !self.persist(slot, &mut document).await {
            // Not durably taken: it stays with the follow-up queue.
            set_delivery(&mut document, round_id, previous);
            return None;
        }
        Some(round_id.to_owned())
    }

    async fn set_paused(&self, slot: &Arc<LeadSlot>, paused: bool) {
        {
            let mut document = slot.document.lock().await;
            if document.paused == paused || (!paused && transfer::fenced(slot)) {
                return;
            }
            document.paused = paused;
            // A failed write still pauses this process; after a restart the
            // journal decides.
            self.persist(slot, &mut document).await;
        }
        if !paused {
            self.resume_slot_deliveries(slot).await;
        }
    }

    async fn dispatch(
        &self,
        slot: &Arc<LeadSlot>,
        operation: SidekickOperation,
    ) -> Result<(Value, Option<String>), ToolError> {
        // A wait portion counts from the moment the call arrived, so a slow
        // sidekick start-up shortens the wait instead of adding to it (the
        // lead's tool transport has an idle limit of its own).
        let entered = tokio::time::Instant::now();
        let deadline = |seconds: Option<u64>| entered + Duration::from_secs(wait_seconds(seconds));
        // A sealed or released pair only answers reads.
        if transfer::sealed(slot)
            && !matches!(
                operation,
                SidekickOperation::Status {}
                    | SidekickOperation::Report { .. }
                    | SidekickOperation::Diff { .. }
            )
        {
            return Err(transfer::moving_error());
        }
        match operation {
            SidekickOperation::Brief {
                title,
                goal,
                done_when,
                context,
                scope,
                leave_alone,
                constraints,
                verify,
                stop_if,
                wait,
                wait_seconds: seconds,
            } => {
                let fields = BriefFields {
                    title,
                    goal,
                    done_when,
                    context,
                    scope,
                    leave_alone,
                    constraints,
                    verify,
                    stop_if,
                };
                self.brief(slot, fields, wait.unwrap_or(true), deadline(seconds))
                    .await
            }
            SidekickOperation::Wait {
                round_id,
                brief_id,
                wait_seconds: seconds,
            } => {
                // Without a selector `wait` picks its own default round.
                let round_id = if round_id.is_some() || brief_id.is_some() {
                    Some(resolve(slot, RoundUse::Wait, round_id, brief_id).await?)
                } else {
                    None
                };
                self.wait(slot, round_id, deadline(seconds)).await
            }
            SidekickOperation::Status {} => Ok((self.status(slot).await, None)),
            SidekickOperation::Message {
                brief_id,
                text,
                wait,
                wait_seconds: seconds,
            } => {
                self.message(
                    slot,
                    &brief_id,
                    &text,
                    wait.unwrap_or(true),
                    deadline(seconds),
                )
                .await
            }
            SidekickOperation::Steer {
                round_id,
                brief_id,
                text,
            } => {
                let round_id = resolve(slot, RoundUse::Steer, round_id, brief_id).await?;
                self.steer(slot, &round_id, text)
                    .await
                    .map(|value| (value, None))
            }
            SidekickOperation::Stop {
                round_id,
                brief_id,
                take_over,
            } => {
                let round_id = resolve(slot, RoundUse::Stop, round_id, brief_id).await?;
                self.stop(slot, &round_id, take_over.unwrap_or(false), false)
                    .await
            }
            SidekickOperation::Diff {
                paths,
                page,
                fingerprint,
            } => self
                .diff(slot, paths, page.unwrap_or(1), fingerprint)
                .await
                .map(|value| (value, None)),
            SidekickOperation::Report {
                round_id,
                brief_id,
                page,
            } => {
                let round_id = resolve(slot, RoundUse::Report, round_id, brief_id).await?;
                self.report(slot, &round_id, page.unwrap_or(1))
                    .await
                    .map(|value| (value, None))
            }
            SidekickOperation::Close {
                brief_id,
                outcome,
                note,
                reason,
            } => self
                .close_brief(slot, &brief_id, outcome, note.or(reason))
                .await
                .map(|value| (value, None)),
            SidekickOperation::Reset { reason } => self
                .reset(slot, reason.as_deref().unwrap_or("lead reset"))
                .await
                .map(|value| (value, None)),
        }
    }

    async fn brief(
        &self,
        slot: &Arc<LeadSlot>,
        fields: BriefFields,
        wait: bool,
        deadline: tokio::time::Instant,
    ) -> Result<(Value, Option<String>), ToolError> {
        let warnings = check_brief(&fields)
            .map_err(|message| error(SidekickErrorCode::InvalidBrief, &message))?;
        let (brief_id, round_id) = {
            let mut document = slot.document.lock().await;
            Self::admit_round(slot, &document)?;
            let before = document.clone();
            document.next_brief += 1;
            document.next_round += 1;
            let brief_id = format!("b{}", document.next_brief);
            let round_id = format!("r{}", document.next_round);
            let session_id = self.sidekick_session_for_new_brief(&mut document);
            let prompt = brief_prompt(&brief_id, &round_id, &fields);
            document.briefs.push(FusionBrief {
                brief_id: brief_id.clone(),
                title: fields.title.trim().to_owned(),
                goal: preview(&fields.goal),
                done_when: fields.done_when.clone(),
                state: BriefState::Active,
                outcome: None,
                note: None,
                sidekick_session_id: session_id.clone(),
                rounds: vec![Self::queued_round(
                    &round_id,
                    RoundKind::Brief,
                    &fields.goal,
                )],
                created_at: now(),
            });
            document.stats.briefs += 1;
            fold_old_briefs(&mut document);
            if !self.persist(slot, &mut document).await {
                // Nothing of the refused brief stays, not even a new
                // sidekick session id; the revision stays monotonic.
                let revision = document.revision;
                if !before
                    .sessions
                    .iter()
                    .any(|session| session.session_id == session_id)
                    && let Ok(mut members) = self.inner.members.lock()
                {
                    members.remove(&session_id);
                }
                *document = before;
                document.revision = revision;
                return Err(error(
                    SidekickErrorCode::SidekickUnavailable,
                    "Nano Desktop could not record the brief.",
                ));
            }
            drop(document);
            self.start_round(slot, &brief_id, &round_id, &session_id, prompt)
                .await?;
            (brief_id, round_id)
        };
        let mut result = if wait {
            self.collect(slot, &round_id, deadline).await?
        } else {
            (self.progress_result(slot, "brief", &round_id).await, None)
        };
        Self::decorate(
            &mut result.0,
            &brief_id,
            &round_id,
            &warnings,
            slot.options.brief_policy,
        );
        Ok(result)
    }

    fn decorate(
        value: &mut Value,
        brief_id: &str,
        round_id: &str,
        warnings: &[String],
        policy: super::model::BriefPolicy,
    ) {
        if let Some(object) = value.as_object_mut() {
            object.insert("briefId".into(), json!(brief_id));
            object.insert("roundId".into(), json!(round_id));
            if !warnings.is_empty() {
                object.insert("warnings".into(), json!(warnings));
            }
            if let Some(text) = object.get("text").and_then(Value::as_str) {
                let mut text = format!("brief {brief_id} · round {round_id}\n{text}");
                for warning in warnings {
                    text.push_str(&format!("\nwarning: {warning}"));
                }
                text.push_str(&format!("\nbriefing policy: {}", policy_text(policy)));
                object.insert("text".into(), json!(text));
            }
        }
    }

    fn queued_round(round_id: &str, kind: RoundKind, input: &str) -> FusionRound {
        FusionRound {
            round_id: round_id.to_owned(),
            kind,
            state: RoundState::Queued,
            outcome: None,
            status: None,
            started_at: now(),
            finished_at: None,
            answer_block_id: None,
            answer_hash: None,
            preview: preview(input),
            delivery: None,
            take_over: false,
            person_steers: 0,
            baseline_block_id: None,
            baseline_known: false,
            baseline_hash: None,
            started_ms: epoch_ms(),
            report: None,
            full_body: None,
        }
    }

    /// One writer: no round may start while another is open or unproven, or
    /// while a reset, abandon or reconcile holds admission. Called under the
    /// document lock.
    fn admit_round(slot: &LeadSlot, document: &FusionDocument) -> Result<(), ToolError> {
        if transfer::fenced(slot) {
            return Err(transfer::moving_error());
        }
        if slot.reserved.load(Ordering::Acquire) {
            return Err(error(
                SidekickErrorCode::PairStopping,
                "The sidekick is being reset or reconciled; wait for it to finish.",
            ));
        }
        if document.paused {
            return Err(paused_error());
        }
        if let Some((brief, round)) = open_round(document) {
            return Err(if round.state == RoundState::Stopping {
                error(
                    SidekickErrorCode::PairStopping,
                    "The sidekick is stopping; wait for it to finish.",
                )
            } else {
                let advice = if document.pair.options.auto_deliver {
                    "Steer or stop it, or end your turn now: its report is delivered to you automatically when it is ready. Do not call wait in a loop."
                } else {
                    "Call wait to collect it, or steer or stop it."
                };
                (
                    SidekickErrorCode::BriefActive,
                    format!(
                        "The sidekick is still working on brief {} round {}. {advice}",
                        brief.brief_id, round.round_id
                    ),
                )
            });
        }
        if document
            .briefs
            .iter()
            .flat_map(|brief| &brief.rounds)
            .any(|round| round.state == RoundState::Uncertain)
        {
            return Err(error(
                SidekickErrorCode::Uncertain,
                "A sidekick round is uncertain after a restart; the person must reconcile it first.",
            ));
        }
        Ok(())
    }

    fn sidekick_session_for_new_brief(&self, document: &mut FusionDocument) -> String {
        if let Some(session) = current_session(document) {
            return session.session_id.clone();
        }
        let session_id = uuid::Uuid::new_v4().to_string();
        document.sessions.push(FusionSidekickSession {
            session_id: session_id.clone(),
            harness: document.pair.sidekick.harness,
            retired: false,
            retired_reason: None,
            created_at: now(),
        });
        if let Ok(mut members) = self.inner.members.lock() {
            members.insert(
                session_id.clone(),
                (
                    FusionRoleName::Sidekick,
                    document.lead_session_id.clone(),
                    document.pair.sidekick.harness,
                ),
            );
        }
        session_id
    }

    /// Takes admission for a reset, abandon or reconcile (`None`: another one
    /// holds it).
    async fn reserve<'a>(&self, slot: &'a LeadSlot) -> Option<Reservation<'a>> {
        let _document = slot.document.lock().await;
        // A move holds the pair: nothing may reset, reconcile or detach it.
        if transfer::fenced(slot) {
            return None;
        }
        // Built only when taken: dropping a reservation releases admission.
        if slot.reserved.swap(true, Ordering::AcqRel) {
            None
        } else {
            Some(Reservation(&slot.reserved))
        }
    }

    /// Runs an admitted round's start in a task the broker owns, so the
    /// round gets its watcher even when the requesting tool call is
    /// cancelled (the lead closed); the call only waits for it.
    async fn start_round(
        &self,
        slot: &Arc<LeadSlot>,
        brief_id: &str,
        round_id: &str,
        session_id: &str,
        prompt: String,
    ) -> Result<(), ToolError> {
        let broker = self.clone();
        let owned = (
            Arc::clone(slot),
            brief_id.to_owned(),
            round_id.to_owned(),
            session_id.to_owned(),
        );
        let task = tokio::spawn(async move {
            let (slot, brief_id, round_id, session_id) = owned;
            broker
                .run_round(&slot, &brief_id, &round_id, &session_id, prompt)
                .await
        });
        match task.await {
            Ok(result) => result,
            Err(_) => {
                // The start ended abnormally: whether its prompt was sent is
                // unknown, so the round blocks new work until reconciled.
                let mut document = slot.document.lock().await;
                if let Some((brief, index)) = find_round(&mut document, round_id)
                    && brief.rounds[index].state.open()
                {
                    brief.rounds[index].state = RoundState::Uncertain;
                    self.persist(slot, &mut document).await;
                }
                Err(error(
                    SidekickErrorCode::Uncertain,
                    "The sidekick round did not start cleanly; the person reconciles it.",
                ))
            }
        }
    }

    /// Starts the sidekick (if needed) and sends one round as a new turn.
    async fn run_round(
        &self,
        slot: &Arc<LeadSlot>,
        brief_id: &str,
        round_id: &str,
        session_id: &str,
        prompt: String,
    ) -> Result<(), ToolError> {
        let started = self.start_turn(slot, round_id, session_id, prompt).await;
        let mut document = slot.document.lock().await;
        let auto = document.pair.options.auto_deliver;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return Err(error(SidekickErrorCode::UnknownRound, "The round is gone."));
        };
        match started {
            Ok((receiver, generation)) => {
                let round = &mut brief.rounds[index];
                if round.state == RoundState::Queued {
                    round.state = RoundState::Running;
                }
                self.persist(slot, &mut document).await;
                drop(document);
                self.spawn_watcher(
                    slot,
                    round_id.to_owned(),
                    session_id.to_owned(),
                    receiver,
                    generation,
                );
                Ok(())
            }
            Err(TurnStart::Cancelled) => {
                // Stopped before its prompt was sent: nothing ran, and the
                // stop barrier sees the round finish.
                let round = &mut brief.rounds[index];
                let mut deliver = false;
                if round.state.open() {
                    round.state = RoundState::Finished;
                    round.outcome = Some(RoundOutcome::Interrupted);
                    round.finished_at = Some(now());
                    round.report = Some(build_report(
                        brief_id,
                        round_id,
                        "",
                        RoundOutcome::Interrupted,
                        0,
                        file_facts(None),
                        command_facts(None),
                        FactApprovals {
                            source: FactSource::Host,
                            requested: 0,
                        },
                    ));
                    round.full_body = Some(String::new());
                    deliver = settle_delivery(slot, round, auto);
                }
                self.persist(slot, &mut document).await;
                drop(document);
                if deliver {
                    self.spawn_delivery(slot, round_id.to_owned());
                }
                Err(error(
                    SidekickErrorCode::PairStopping,
                    "The round was stopped before the sidekick started it.",
                ))
            }
            Err(TurnStart::Unknown) => {
                // The prompt was written but never confirmed: the sidekick
                // may be running it. One writer: the round blocks new work
                // until the person reconciles it (its baseline is journaled)
                // or its turn is proven over. Nothing is sent again.
                brief.rounds[index].state = RoundState::Uncertain;
                self.persist(slot, &mut document).await;
                Err(error(
                    SidekickErrorCode::Uncertain,
                    "The sidekick may have received this round but did not confirm it; nothing else starts until the person reconciles it.",
                ))
            }
            Err(TurnStart::Refused(failure)) => {
                let round = &mut brief.rounds[index];
                round.state = RoundState::Finished;
                round.outcome = Some(RoundOutcome::Failed);
                round.finished_at = Some(now());
                if brief.rounds.len() == 1 {
                    brief.state = BriefState::Stopped;
                }
                // A sidekick that never started is retired; the next brief
                // gets a fresh one.
                let fresh = !brief_used_session(&document.briefs, session_id, brief_id);
                if fresh
                    && let Some(session) = document
                        .sessions
                        .iter_mut()
                        .find(|session| session.session_id == session_id && !session.retired)
                {
                    session.retired = true;
                    session.retired_reason = Some("could not start".into());
                    self.mark_retired(session_id);
                }
                self.persist(slot, &mut document).await;
                Err(match failure {
                    HostFailure::SignInRequired => error(
                        SidekickErrorCode::SidekickSignInRequired,
                        "The sidekick's harness needs the person to sign in.",
                    ),
                    HostFailure::Unavailable | HostFailure::AcceptanceUnknown => error(
                        SidekickErrorCode::SidekickUnavailable,
                        "The sidekick could not start or receive the brief.",
                    ),
                })
            }
        }
    }

    /// A stop that reached the round while it was not yet sent cancels it.
    async fn still_queued(&self, slot: &LeadSlot, round_id: &str) -> Result<(), TurnStart> {
        let document = slot.document.lock().await;
        let queued = document
            .briefs
            .iter()
            .flat_map(|brief| &brief.rounds)
            .any(|round| round.round_id == round_id && round.state == RoundState::Queued);
        if queued {
            Ok(())
        } else {
            Err(TurnStart::Cancelled)
        }
    }

    async fn start_turn(
        &self,
        slot: &LeadSlot,
        round_id: &str,
        session_id: &str,
        prompt: String,
    ) -> Result<(watch::Receiver<TurnState>, u64), TurnStart> {
        let host = &self.inner.host;
        if host.turns(session_id).is_err() {
            let launched = {
                let document = slot.document.lock().await;
                let exists = document.briefs.iter().any(|brief| {
                    brief.sidekick_session_id == session_id
                        && brief
                            .rounds
                            .iter()
                            .any(|round| round.answer_block_id.is_some() || round.outcome.is_some())
                });
                (
                    exists,
                    document.workspace_id.clone(),
                    document.pair.sidekick.clone(),
                )
            };
            let opened = if launched.0 {
                host.ensure_live(session_id.to_owned()).await
            } else {
                match host.ensure_live(session_id.to_owned()).await {
                    Ok(()) => Ok(()),
                    Err(_) => {
                        host.launch_sidekick(SidekickLaunch {
                            session_id: session_id.to_owned(),
                            workspace_id: launched.1,
                            lead_session_id: slot.lead_session_id.clone(),
                            role: launched.2,
                        })
                        .await
                    }
                }
            };
            opened.map_err(TurnStart::Refused)?;
            self.still_queued(slot, round_id).await?;
        }
        let baseline = host
            .last_answer(session_id.to_owned())
            .await
            .map_err(TurnStart::Refused)?
            .map(|(id, text)| (id, crate::git::sha256_hex(text.as_bytes())));
        let _admission = slot.send_gate.lock().await;
        let receiver = host.turns(session_id).map_err(TurnStart::Refused)?;
        let generation = receiver.borrow().generation;
        {
            let mut document = slot.document.lock().await;
            let Some((brief, index)) = find_round(&mut document, round_id) else {
                return Err(TurnStart::Cancelled);
            };
            let round = &mut brief.rounds[index];
            if round.state != RoundState::Queued {
                return Err(TurnStart::Cancelled);
            }
            // The baseline reaches the journal before the turn starts, so a
            // restart can tell this round's answer from an earlier one. A
            // failed write leaves the round without one: after a restart it
            // is unprovable (`uncertain`), never completed by mistake.
            // The answer hash goes with the block id: a history reloaded
            // after a restart may give the same answer another id.
            (round.baseline_block_id, round.baseline_hash) = baseline.unzip();
            round.baseline_known = true;
            round.started_ms = epoch_ms();
            self.persist(slot, &mut document).await;
        }
        host.send(session_id.to_owned(), prompt, PromptMode::Prompt)
            .await
            .map_err(|failure| match failure {
                HostFailure::AcceptanceUnknown => TurnStart::Unknown,
                refused => TurnStart::Refused(refused),
            })?;
        Ok((receiver, generation))
    }

    fn spawn_watcher(
        &self,
        slot: &Arc<LeadSlot>,
        round_id: String,
        session_id: String,
        mut receiver: watch::Receiver<TurnState>,
        generation: u64,
    ) {
        if let Ok(mut turns) = slot.round_turns.lock() {
            turns.insert(round_id.clone(), generation);
        }
        let broker = self.clone();
        let slot = Arc::clone(slot);
        tokio::spawn(async move {
            let mut approvals: HashSet<String> = HashSet::new();
            let mut waiting_approval = false;
            let outcome = loop {
                let state = *receiver.borrow_and_update();
                if state.generation > generation {
                    break state.outcome;
                }
                if matches!(state.status, SessionStatus::Closed | SessionStatus::Failed) {
                    break Some(TurnOutcome::Failed);
                }
                let activity = broker.inner.host.activity(session_id.clone()).await;
                approvals.extend(activity.approval_ids.iter().cloned());
                if let (Some(latest), Ok(mut map)) = (activity.latest, slot.activity.lock()) {
                    map.insert(round_id.clone(), latest);
                }
                let now_waiting = !activity.approval_ids.is_empty();
                if now_waiting != waiting_approval {
                    waiting_approval = now_waiting;
                    let mut document = slot.document.lock().await;
                    if let Some((brief, index)) = find_round(&mut document, &round_id) {
                        let round = &mut brief.rounds[index];
                        if matches!(
                            round.state,
                            RoundState::Running | RoundState::WaitingApproval
                        ) {
                            round.state = if now_waiting {
                                RoundState::WaitingApproval
                            } else {
                                RoundState::Running
                            };
                            broker.persist(&slot, &mut document).await;
                        }
                    }
                }
                tokio::select! {
                    changed = receiver.changed() => {
                        if changed.is_err() {
                            break Some(TurnOutcome::Failed);
                        }
                    }
                    () = tokio::time::sleep(POLL) => {}
                }
            };
            if let Ok(mut turns) = slot.round_turns.lock() {
                turns.remove(&round_id);
            }
            broker
                .finish_round(
                    &slot,
                    &round_id,
                    &session_id,
                    outcome,
                    approvals.len(),
                    false,
                )
                .await;
        });
    }

    /// The commands fact of a round: the shell commands in the sidekick's own
    /// transcript between the round's prompt header and the next round's
    /// (`native`), else `unknown` (a harness without shell blocks, a round
    /// whose header is not in the transcript, an unreadable or slow
    /// transcript).
    async fn round_command_facts(
        &self,
        slot: &LeadSlot,
        round_id: &str,
        session_id: &str,
    ) -> FactCommands {
        let (harness, brief_id) = {
            let mut document = slot.document.lock().await;
            let harness = document.pair.sidekick.harness;
            let brief_id =
                find_round(&mut document, round_id).map(|(brief, _)| brief.brief_id.clone());
            (harness, brief_id)
        };
        let Some(brief_id) = brief_id.filter(|_| shell_blocks_supported(harness)) else {
            return command_facts(None);
        };
        let read =
            self.inner
                .host
                .round_commands(session_id.to_owned(), brief_id, round_id.to_owned());
        command_facts(
            tokio::time::timeout(COMMANDS_READ_LIMIT, read)
                .await
                .ok()
                .flatten(),
        )
    }

    /// Finishes an open round from the sidekick's last answer. `recovered`:
    /// the round is settled after a restart (reconcile), where block ids may
    /// have changed, so the baseline is also compared by its text hash.
    async fn finish_round(
        &self,
        slot: &Arc<LeadSlot>,
        round_id: &str,
        session_id: &str,
        outcome: Option<TurnOutcome>,
        approvals: usize,
        recovered: bool,
    ) {
        let answer = self.inner.host.last_answer(session_id.to_owned()).await;
        // The working tree of the folder the sidekick works in: the brief's
        // canonical work folder (ADR-076).
        let (changes, commands) = tokio::join!(
            self.inner.host.changes(session_id.to_owned()),
            self.round_command_facts(slot, round_id, session_id),
        );
        let mut document = slot.document.lock().await;
        let auto_deliver = document.pair.options.auto_deliver;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return;
        };
        let brief_id = brief.brief_id.clone();
        let round = &mut brief.rounds[index];
        if !round.state.open() {
            return;
        }
        let (text, block) = match &answer {
            Ok(Some((block_id, text))) if new_answer(round, block_id, text, recovered) => {
                (text.clone(), Some(block_id.clone()))
            }
            _ => (String::new(), None),
        };
        let round_outcome = match (answer.is_ok(), block.is_some(), outcome) {
            (false, ..) => RoundOutcome::Failed,
            (_, _, Some(TurnOutcome::Interrupted)) => RoundOutcome::Interrupted,
            (_, _, Some(TurnOutcome::Failed) | None) => RoundOutcome::Failed,
            (_, false, Some(TurnOutcome::Succeeded)) => RoundOutcome::NoAnswer,
            (_, true, Some(TurnOutcome::Succeeded)) => RoundOutcome::Completed,
        };
        let elapsed = epoch_ms().saturating_sub(round.started_ms);
        let report = build_report(
            &brief_id,
            round_id,
            &text,
            round_outcome,
            elapsed,
            file_facts(changes),
            commands,
            FactApprovals {
                source: FactSource::Host,
                requested: approvals as u64,
            },
        );
        round.state = RoundState::Finished;
        round.outcome = Some(round_outcome);
        round.status = Some(report.status);
        round.finished_at = Some(now());
        round.answer_hash = block
            .as_ref()
            .map(|_| crate::git::sha256_hex(text.as_bytes()));
        round.answer_block_id = block;
        round.report = Some(report);
        round.full_body = Some(text);
        // The pending delivery is part of the write that finishes the round.
        let deliver = settle_delivery(slot, round, auto_deliver);
        if brief.state == BriefState::Active {
            brief.state = BriefState::Reported;
        }
        document.stats.rounds += 1;
        self.persist(slot, &mut document).await;
        drop(document);
        if let Ok(mut activity) = slot.activity.lock() {
            activity.remove(round_id);
        }
        if deliver {
            self.spawn_delivery(slot, round_id.to_owned());
        }
    }

    /// Waits until `deadline` for a round and hands its report over (a
    /// deadline that has passed answers with the state as it is). The waiter
    /// registration ends on every path, cancellation included.
    async fn collect(
        &self,
        slot: &Arc<LeadSlot>,
        round_id: &str,
        deadline: tokio::time::Instant,
    ) -> Result<(Value, Option<String>), ToolError> {
        let _waiter = Waiter::new(self, slot, round_id);
        self.collect_inner(slot, round_id, deadline).await
    }

    /// A report that finished while a waiter was present but that no tool
    /// result took (`tool/queued`) goes to the follow-up queue.
    async fn queue_unclaimed(&self, slot: &Arc<LeadSlot>, round_id: &str) {
        let queued = {
            let mut document = slot.document.lock().await;
            let auto = document.pair.options.auto_deliver;
            let Some((brief, index)) = find_round(&mut document, round_id) else {
                return;
            };
            let round = &mut brief.rounds[index];
            let unclaimed = round.delivery.is_none()
                || delivery_is(round, DeliveryVia::Tool, DeliveryState::Queued);
            let still_waiting = slot
                .waiting
                .lock()
                .is_ok_and(|waiting| waiting.contains_key(round_id));
            if !auto
                || round.state != RoundState::Finished
                || !unclaimed
                || still_waiting
                || slot.forgotten.load(Ordering::Acquire)
            {
                return;
            }
            put_delivery(
                round,
                delivery(DeliveryVia::FollowUp, DeliveryState::Queued),
            );
            if !self.persist(slot, &mut document).await {
                // Not durable: it stays reserved for a tool call and the
                // next start queues it.
                set_delivery(
                    &mut document,
                    round_id,
                    delivery(DeliveryVia::Tool, DeliveryState::Queued),
                );
                return;
            }
            true
        };
        if queued {
            self.spawn_delivery(slot, round_id.to_owned());
        }
    }

    async fn collect_inner(
        &self,
        slot: &Arc<LeadSlot>,
        round_id: &str,
        deadline: tokio::time::Instant,
    ) -> Result<(Value, Option<String>), ToolError> {
        let mut revisions = slot.revision.subscribe();
        let mut expired = false;
        loop {
            if slot.forgotten.load(Ordering::Acquire) {
                return Err(error(
                    SidekickErrorCode::SidekickUnavailable,
                    "The Fusion chat was deleted.",
                ));
            }
            let mut restore = false;
            {
                let mut document = slot.document.lock().await;
                let Some((brief, index)) = find_round(&mut document, round_id) else {
                    return Err(error(
                        SidekickErrorCode::UnknownRound,
                        "There is no such round.",
                    ));
                };
                let round = &mut brief.rounds[index];
                if round.state == RoundState::Uncertain {
                    return Err(error(
                        SidekickErrorCode::Uncertain,
                        "This round is uncertain after a restart; the person reconciles it.",
                    ));
                }
                if round.state == RoundState::Finished && withdrawn(round) {
                    return Err(stopped_error());
                }
                if round.state == RoundState::Finished && round.report.is_none() {
                    // After a restart: read the report back first.
                    restore = true;
                } else if round.state == RoundState::Finished {
                    let previous = round.delivery.clone();
                    let claimed = Self::claim(round);
                    let value = Self::report_result("wait", round, !claimed);
                    let rejected = brief
                        .rounds
                        .iter()
                        .filter(|round| round.status != Some(super::model::ReportStatus::Done))
                        .count();
                    let mut value = value;
                    if rejected >= CORRECTION_HINT_ROUNDS
                        && let Some(text) = value.get("text").and_then(Value::as_str)
                    {
                        let hint = format!(
                            "{text}\nhint: {rejected} rounds of this brief did not finish as done. Dictate the exact change, or stop with takeOver and do it yourself."
                        );
                        value["text"] = json!(hint);
                    } else if claimed {
                        // The hint above points the other way: it wins.
                        append_idle_nudge(&mut value);
                    }
                    if !self.persist(slot, &mut document).await && claimed {
                        // Not durably `tool/sending`: a restart would hand it
                        // over again, so this call does not take it.
                        set_delivery(&mut document, round_id, previous);
                        return Err(error(
                            SidekickErrorCode::SidekickUnavailable,
                            "Nano Desktop could not record the report handoff; call wait for it again.",
                        ));
                    }
                    return Ok((value, claimed.then(|| round_id.to_owned())));
                }
            }
            if restore {
                self.restore_report(slot, round_id).await?;
                continue;
            }
            // The state is checked once more after the deadline, so a round
            // that finished at that moment is still handed over here.
            if expired {
                return Ok((self.progress_result(slot, "wait", round_id).await, None));
            }
            tokio::select! {
                changed = revisions.changed() => {
                    if changed.is_err() {
                        return Err(error(SidekickErrorCode::SidekickUnavailable, "The Fusion chat closed."));
                    }
                }
                () = tokio::time::sleep_until(deadline) => expired = true,
            }
        }
    }

    /// Takes a finished round's report for a tool result: true when this
    /// call delivers it (it was not delivered, or is `queued` for a tool call
    /// or as a follow-up not sent yet). A withdrawn delivery is never taken. The
    /// record is `tool/sending` until the workspace confirms the answer
    /// reached the lead ([`Self::delivery_sent`]).
    fn claim(round: &mut FusionRound) -> bool {
        let unclaimed = claimable(round);
        if unclaimed {
            put_delivery(round, delivery(DeliveryVia::Tool, DeliveryState::Sending));
        }
        unclaimed
    }

    /// Reads a finished round's report back from the sidekick's native
    /// history after a restart: the saved answer block, verified against its
    /// hash, or (block ids may change when a history is reloaded) the newest
    /// answer with that hash. A round without an answer gets its report from
    /// the journal alone. When the answer cannot be read back, a pending
    /// delivery becomes `uncertain` (never a placeholder marked sent).
    async fn restore_report(&self, slot: &LeadSlot, round_id: &str) -> Result<(), ToolError> {
        let found = {
            let mut document = slot.document.lock().await;
            let (brief, index) = find_round(&mut document, round_id)
                .ok_or_else(|| error(SidekickErrorCode::UnknownRound, "There is no such round."))?;
            let round = &brief.rounds[index];
            if round.report.is_some() || round.state != RoundState::Finished {
                return Ok(());
            }
            (
                brief.brief_id.clone(),
                brief.sidekick_session_id.clone(),
                round.answer_block_id.clone(),
                round.answer_hash.clone(),
                round.outcome.unwrap_or(RoundOutcome::Uncertain),
                duration_between(&round.started_at, round.finished_at.as_deref()),
            )
        };
        let (brief_id, session_id, block, hash, outcome, duration) = found;
        let text = match (block, hash) {
            (None, _) => Some(String::new()),
            (Some(block), Some(hash)) => {
                let host = &self.inner.host;
                let matches = |text: &String| crate::git::sha256_hex(text.as_bytes()) == hash;
                match host.ensure_live(session_id.clone()).await {
                    Ok(()) => match host
                        .answer(session_id.clone(), block)
                        .await
                        .ok()
                        .flatten()
                        .filter(matches)
                    {
                        Some(text) => Some(text),
                        None => host
                            .answer_with_hash(session_id, hash.clone())
                            .await
                            .ok()
                            .flatten()
                            .filter(matches),
                    },
                    Err(_) => None,
                }
            }
            (Some(_), None) => None,
        };
        let mut document = slot.document.lock().await;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return Err(error(SidekickErrorCode::UnknownRound, "The round is gone."));
        };
        let round = &mut brief.rounds[index];
        let Some(text) = text else {
            if claimable(round) {
                put_delivery(
                    round,
                    delivery(DeliveryVia::FollowUp, DeliveryState::Uncertain),
                );
                self.persist(slot, &mut document).await;
            }
            return Err(error(
                SidekickErrorCode::Uncertain,
                "Nano Desktop could not read this report back from the sidekick's history; open the sidekick's chat to read it.",
            ));
        };
        if round.report.is_none() {
            round.report = Some(build_report(
                &brief_id,
                round_id,
                &text,
                outcome,
                duration,
                file_facts(None),
                command_facts(None),
                FactApprovals {
                    source: FactSource::Unknown,
                    requested: 0,
                },
            ));
            round.full_body = Some(text);
        }
        Ok(())
    }

    fn report_result(op: &str, round: &FusionRound, already_delivered: bool) -> Value {
        // A handoff that may or may not have reached the lead is said so,
        // never called delivered.
        let unknown = already_delivered
            && round
                .delivery
                .as_ref()
                .is_some_and(|delivery| delivery.state == DeliveryState::Uncertain);
        match &round.report {
            Some(report) => json!({
                "ok": true,
                "op": op,
                "briefId": report.brief_id,
                "roundId": report.round_id,
                "report": report,
                "alreadyDelivered": already_delivered && !unknown,
                "deliveryUnknown": unknown,
                "text": if unknown {
                    report_envelope(report, true).replacen(
                        "(already delivered earlier)",
                        "(delivery unknown: this report may have reached you before)",
                        1,
                    )
                } else {
                    report_envelope(report, already_delivered)
                },
            }),
            None => json!({
                "ok": true,
                "op": op,
                "roundId": round.round_id,
                "alreadyDelivered": already_delivered,
                "text": format!(
                    "[PiUI sidekick round {} finished: {}. The report text is in the sidekick's own history after a restart.]",
                    round.round_id,
                    round.outcome.map_or("unknown", RoundOutcome::label)
                ),
            }),
        }
    }

    async fn progress_result(&self, slot: &LeadSlot, op: &str, round_id: &str) -> Value {
        let document = slot.document.lock().await;
        let found = document.briefs.iter().find_map(|brief| {
            brief
                .rounds
                .iter()
                .find(|round| round.round_id == round_id)
                .map(|round| (brief.brief_id.clone(), round.state, round.started_ms))
        });
        let Some((brief_id, state, started)) = found else {
            return error_result(
                op,
                SidekickErrorCode::UnknownRound,
                "There is no such round.",
            );
        };
        let progress = SidekickProgress {
            brief_id,
            round_id: round_id.to_owned(),
            state,
            elapsed_ms: epoch_ms().saturating_sub(started),
            activity: slot
                .activity
                .lock()
                .ok()
                .and_then(|activity| activity.get(round_id).cloned())
                .map(|line| truncate_utf8(&line, 200).0),
        };
        json!({
            "ok": true,
            "op": op,
            "roundId": round_id,
            "text": progress_text(&progress, document.pair.options.auto_deliver),
            "progress": progress,
        })
    }

    async fn wait(
        &self,
        slot: &Arc<LeadSlot>,
        round_id: Option<String>,
        deadline: tokio::time::Instant,
    ) -> Result<(Value, Option<String>), ToolError> {
        let round_id = match round_id {
            Some(round_id) => round_id,
            None => {
                let document = slot.document.lock().await;
                let open = open_round(&document).map(|(_, round)| round.round_id.clone());
                let pending = document
                    .briefs
                    .iter()
                    .rev()
                    .flat_map(|brief| brief.rounds.iter().rev())
                    .find(|round| {
                        round.state == RoundState::Finished
                            && round
                                .delivery
                                .as_ref()
                                .is_none_or(|delivery| delivery.state == DeliveryState::Queued)
                    })
                    .map(|round| round.round_id.clone());
                match open.or(pending) {
                    Some(round_id) => round_id,
                    None => {
                        return Ok((
                            json!({
                                "ok": true,
                                "op": "wait",
                                "text": "No sidekick round is running and no report is waiting.",
                            }),
                            None,
                        ));
                    }
                }
            }
        };
        self.collect(slot, &round_id, deadline).await
    }

    async fn status(&self, slot: &LeadSlot) -> Value {
        let document = slot.document.lock().await;
        let state = sidekick_state(&document);
        let mut text = format!(
            "[PiUI sidekick status: {}]\nsidekick: {} ({})",
            match state {
                SidekickState::None => "no sidekick session yet (the first brief starts one)",
                SidekickState::Idle => "idle",
                SidekickState::Working => "working",
                SidekickState::WaitingApproval => "waiting for the person to answer an approval",
                SidekickState::Stopping => "stopping",
                SidekickState::Unavailable =>
                    "unavailable until the person reconciles an uncertain round",
            },
            document.pair.sidekick.harness.display_name(),
            document
                .pair
                .sidekick
                .model
                .as_ref()
                .map_or("default model", |model| model.name.as_str())
        );
        if let Some((brief, round)) = open_round(&document) {
            text.push_str(&format!(
                "\nactive: brief {} round {} ({:?})",
                brief.brief_id, round.round_id, round.state
            ));
        }
        for brief in document.briefs.iter().rev().take(5) {
            text.push_str(&format!(
                "\nbrief {} \"{}\": {:?}{}",
                brief.brief_id,
                brief.title,
                brief.state,
                brief
                    .outcome
                    .map(|outcome| format!(" ({outcome:?})"))
                    .unwrap_or_default()
            ));
        }
        if document.paused {
            text.push_str("\npair: stopped by the person; nothing new starts until they resume it");
        }
        for (brief, round) in document.briefs.iter().flat_map(|brief| {
            brief
                .rounds
                .iter()
                .filter(|round| delivery_needs_check(round))
                .map(move |round| (brief, round))
        }) {
            text.push_str(&format!(
                "\nreport {} of brief {}: delivery unknown (the person checks it; wait {} shows it)",
                round.round_id, brief.brief_id, round.round_id
            ));
        }
        text.push_str(&format!(
            "\nbriefing policy: {}",
            policy_text(document.pair.options.brief_policy)
        ));
        json!({ "ok": true, "op": "status", "text": text, "sidekick": state })
    }

    async fn message(
        &self,
        slot: &Arc<LeadSlot>,
        brief_id: &str,
        text: &str,
        wait: bool,
        deadline: tokio::time::Instant,
    ) -> Result<(Value, Option<String>), ToolError> {
        let (round_id, session_id, prompt) = {
            let mut document = slot.document.lock().await;
            Self::admit_round(slot, &document).map_err(|(code, message)| {
                if code == SidekickErrorCode::BriefActive {
                    (SidekickErrorCode::RoundActive, message)
                } else {
                    (code, message)
                }
            })?;
            let before = document.clone();
            let current = current_session(&document).map(|session| session.session_id.clone());
            document.next_round += 1;
            let round_id = format!("r{}", document.next_round);
            let Some(brief) = document
                .briefs
                .iter_mut()
                .find(|brief| brief.brief_id == brief_id)
            else {
                document.next_round -= 1;
                return Err(error(
                    SidekickErrorCode::UnknownBrief,
                    "There is no such brief.",
                ));
            };
            if brief.state == BriefState::Closed {
                document.next_round -= 1;
                return Err(error(
                    SidekickErrorCode::UnknownBrief,
                    "This brief is closed; send a new brief.",
                ));
            }
            if current.as_deref() != Some(brief.sidekick_session_id.as_str()) {
                document.next_round -= 1;
                return Err(error(
                    SidekickErrorCode::SidekickUnavailable,
                    "The sidekick that worked on this brief was reset; send a new brief with the context it needs.",
                ));
            }
            brief
                .rounds
                .push(Self::queued_round(&round_id, RoundKind::Message, text));
            brief.state = BriefState::Active;
            let session_id = brief.sidekick_session_id.clone();
            let prompt = message_prompt(brief_id, &round_id, text);
            if !self.persist(slot, &mut document).await {
                // No correction runs without its durable round and call
                // record; the revision stays monotonic.
                let revision = document.revision;
                *document = before;
                document.revision = revision;
                return Err(error(
                    SidekickErrorCode::SidekickUnavailable,
                    "Nano Desktop could not record the correction.",
                ));
            }
            (round_id, session_id, prompt)
        };
        self.start_round(slot, brief_id, &round_id, &session_id, prompt)
            .await?;
        let mut result = if wait {
            self.collect(slot, &round_id, deadline).await?
        } else {
            (self.progress_result(slot, "message", &round_id).await, None)
        };
        Self::decorate(
            &mut result.0,
            brief_id,
            &round_id,
            &[],
            slot.options.brief_policy,
        );
        Ok(result)
    }

    async fn steer(
        &self,
        slot: &LeadSlot,
        round_id: &str,
        text: String,
    ) -> Result<Value, ToolError> {
        // Held to the end of the send: no next round's prompt starts between
        // the turn check below and the steer reaching the sidekick.
        let _admission = slot.send_gate.lock().await;
        let session_id = {
            let mut document = slot.document.lock().await;
            let Some((brief, index)) = find_round(&mut document, round_id) else {
                return Err(error(
                    SidekickErrorCode::UnknownRound,
                    "There is no such round.",
                ));
            };
            match brief.rounds[index].state {
                RoundState::Running | RoundState::WaitingApproval => {}
                RoundState::Finished => {
                    return Err(error(
                        SidekickErrorCode::RoundFinished,
                        "That round already finished; use message for a new round.",
                    ));
                }
                _ => {
                    return Err(error(
                        SidekickErrorCode::RoundActive,
                        "That round cannot take a steer now.",
                    ));
                }
            }
            brief.sidekick_session_id.clone()
        };
        // The round's own turn must still be the sidekick's current turn: a
        // finished turn the watcher has not settled yet is not steered.
        let expected = slot
            .round_turns
            .lock()
            .ok()
            .and_then(|turns| turns.get(round_id).copied());
        let current = self
            .inner
            .host
            .turns(&session_id)
            .ok()
            .map(|receiver| receiver.borrow().generation);
        if expected.is_none() || expected != current {
            return Err(error(
                SidekickErrorCode::RoundFinished,
                "That round's turn already ended; use message for a new round.",
            ));
        }
        self.inner
            .host
            .send(session_id, text, PromptMode::Steer)
            .await
            .map_err(|failure| match failure {
                HostFailure::AcceptanceUnknown => error(
                    SidekickErrorCode::Uncertain,
                    "The sidekick did not confirm the steer; it may have arrived. Do not send it again; read the next report.",
                ),
                _ => error(
                    SidekickErrorCode::SteerUnsupported,
                    "The sidekick did not accept the steer.",
                ),
            })?;
        Ok(
            json!({ "ok": true, "op": "steer", "roundId": round_id, "text": format!("Steer sent into round {round_id}.") }),
        )
    }

    /// The stop barrier: mark `stopping` before interrupting, wait for the
    /// proof that the turn ended, and only then let anything else start.
    async fn stop(
        &self,
        slot: &Arc<LeadSlot>,
        round_id: &str,
        take_over: bool,
        withdraw_delivery: bool,
    ) -> Result<(Value, Option<String>), ToolError> {
        let (session_id, _waiter) = {
            let mut document = slot.document.lock().await;
            let Some((brief, index)) = find_round(&mut document, round_id) else {
                return Err(error(
                    SidekickErrorCode::UnknownRound,
                    "There is no such round.",
                ));
            };
            let round = &mut brief.rounds[index];
            if round.state == RoundState::Finished {
                return Err(error(
                    SidekickErrorCode::RoundFinished,
                    "That round already finished.",
                ));
            }
            if round.state == RoundState::Uncertain {
                return Err(error(
                    SidekickErrorCode::Uncertain,
                    "That round is uncertain; the person reconciles it.",
                ));
            }
            round.state = RoundState::Stopping;
            round.take_over = take_over;
            if withdraw_delivery {
                put_delivery(
                    round,
                    delivery(DeliveryVia::FollowUp, DeliveryState::Withdrawn),
                );
            }
            let session_id = brief.sidekick_session_id.clone();
            self.persist(slot, &mut document).await;
            // The lead's stop collects the report like a waiting call, and
            // hands it to the queue if the call is cancelled meanwhile.
            let waiter = (!withdraw_delivery).then(|| Waiter::new(self, slot, round_id));
            (session_id, waiter)
        };
        // A start in progress either sent its prompt already (the interrupt
        // below reaches it) or sees `stopping` and never sends.
        drop(slot.send_gate.lock().await);
        let _ = self.inner.host.interrupt(session_id).await;
        let proven = self.wait_finished(slot, round_id, STOP_PROOF).await;
        let mut document = slot.document.lock().await;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return Err(error(SidekickErrorCode::UnknownRound, "The round is gone."));
        };
        if !proven {
            brief.rounds[index].state = RoundState::Uncertain;
            self.persist(slot, &mut document).await;
            return Err(error(
                SidekickErrorCode::Uncertain,
                "The sidekick did not confirm that it stopped; nothing else starts until the person reconciles it.",
            ));
        }
        if take_over {
            brief.state = BriefState::Stopped;
            document.stats.taken_over += 1;
        }
        let Some((_, index)) = find_round(&mut document, round_id) else {
            return Err(error(SidekickErrorCode::UnknownRound, "The round is gone."));
        };
        let brief = document
            .briefs
            .iter_mut()
            .find(|brief| brief.rounds.iter().any(|round| round.round_id == round_id))
            .ok_or_else(|| error(SidekickErrorCode::UnknownRound, "The round is gone."))?;
        let round = &mut brief.rounds[index];
        if !withdraw_delivery && withdrawn(round) {
            // The person withdrew this report while the lead's stop waited.
            self.persist(slot, &mut document).await;
            return Err(stopped_error());
        }
        let previous = round.delivery.clone();
        let claimed = !withdraw_delivery && Self::claim(round);
        let mut value = Self::report_result("stop", round, !claimed);
        if claimed && !take_over {
            // After a take-over the lead does the work itself.
            append_idle_nudge(&mut value);
        }
        if !self.persist(slot, &mut document).await && claimed {
            set_delivery(&mut document, round_id, previous);
            return Err(error(
                SidekickErrorCode::SidekickUnavailable,
                "The round stopped, but Nano Desktop could not record the report handoff; call wait for it.",
            ));
        }
        Ok((value, claimed.then(|| round_id.to_owned())))
    }

    async fn wait_finished(&self, slot: &LeadSlot, round_id: &str, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        let mut revisions = slot.revision.subscribe();
        loop {
            {
                let document = slot.document.lock().await;
                let finished = document
                    .briefs
                    .iter()
                    .flat_map(|brief| &brief.rounds)
                    .find(|round| round.round_id == round_id)
                    .is_none_or(|round| round.state == RoundState::Finished);
                if finished {
                    return true;
                }
            }
            tokio::select! {
                changed = revisions.changed() => if changed.is_err() { return false; },
                () = tokio::time::sleep_until(deadline) => return false,
            }
        }
    }

    async fn diff(
        &self,
        slot: &LeadSlot,
        paths: Vec<String>,
        page: u32,
        fingerprint: Option<String>,
    ) -> Result<Value, ToolError> {
        let lead = slot.lead_session_id.clone();
        let Some((files, truncated)) = self.inner.host.changes(lead.clone()).await else {
            return Err(error(
                SidekickErrorCode::DiffUnavailable,
                "This folder is not a git repository, so Nano Desktop cannot show a diff.",
            ));
        };
        let selected: Vec<&ReviewFileV1> = files
            .iter()
            .filter(|file| {
                paths.is_empty()
                    || paths.iter().any(|path| {
                        file.path == *path
                            || file
                                .path
                                .starts_with(&format!("{}/", path.trim_end_matches('/')))
                    })
            })
            .collect();
        // The fingerprint binds the page to the file list and to each shown
        // file's content fingerprint, so an edit that keeps the line counts
        // still makes later pages stale.
        let mut listing = files
            .iter()
            .map(|file| {
                format!(
                    "{}\u{0}{:?}\u{0}{:?}\u{0}{:?}",
                    file.path, file.area, file.added, file.removed
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut views = Vec::with_capacity(selected.len());
        for file in selected {
            let view = self
                .inner
                .host
                .file_view(lead.clone(), file.path.clone(), file.area)
                .await;
            listing.push_str(&format!(
                "\n{}\u{0}{:?}\u{0}{}",
                file.path,
                file.area,
                view.as_ref()
                    .map_or("(unreadable)", |(_, content)| content.as_str())
            ));
            views.push((file, view));
        }
        let current = crate::git::sha256_hex(listing.as_bytes());
        if fingerprint.as_ref().is_some_and(|given| given != &current) {
            return Err(error(
                SidekickErrorCode::DiffStale,
                "The working tree changed since that page; start again from page 1.",
            ));
        }
        // Every returned byte of every file is on some page; what PiUI did
        // not get (a file list or a file diff cut upstream) is named.
        let mut too_large = 0usize;
        let sections: Vec<(String, String)> = views
            .into_iter()
            .map(|(file, view)| {
                let content = match view {
                    Ok((ReviewContentV1::Text { text, .. }, _)) => text,
                    Ok((ReviewContentV1::Binary { .. }, _)) => "(binary file)".into(),
                    Ok((ReviewContentV1::TooLarge { .. }, _)) => {
                        too_large += 1;
                        "(too large to show; PiUI did not receive this diff)".into()
                    }
                    Ok(_) => "(not shown)".into(),
                    Err(_) => "(changed while reading; ask for the diff again)".into(),
                };
                (format!("{} ({:?})", file.path, file.area), content)
            })
            .collect();
        let empty = sections.is_empty();
        let pages = diff_pages(&sections, DIFF_PAGE_BYTES);
        let total = pages.len();
        let index = usize::try_from(page.saturating_sub(1)).unwrap_or(usize::MAX);
        let body = match pages.get(index) {
            _ if empty => "(no changes)".to_owned(),
            Some(body) => body.clone(),
            None => format!("(no page {page}: this diff has {total} page(s))"),
        };
        let mut notes = String::new();
        if truncated {
            notes.push_str(" · file list truncated upstream");
        }
        if too_large > 0 {
            notes.push_str(&format!(" · {too_large} file diff(s) too large to show"));
        }
        let text =
            format!("[PiUI diff page {page}/{total} · fingerprint {current}{notes}]\n{body}");
        Ok(json!({
            "ok": true,
            "op": "diff",
            "text": text,
            "fingerprint": current,
            "pages": total,
            "truncated": truncated || too_large > 0,
        }))
    }

    async fn report(&self, slot: &LeadSlot, round_id: &str, page: u32) -> Result<Value, ToolError> {
        let restore = {
            let mut document = slot.document.lock().await;
            let Some((brief, index)) = find_round(&mut document, round_id) else {
                return Err(error(
                    SidekickErrorCode::UnknownRound,
                    "There is no such round.",
                ));
            };
            let round = &brief.rounds[index];
            if withdrawn(round) {
                return Err(stopped_error());
            }
            round.state == RoundState::Finished && round.full_body.is_none()
        };
        if restore {
            self.restore_report(slot, round_id).await?;
        }
        let mut document = slot.document.lock().await;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return Err(error(
                SidekickErrorCode::UnknownRound,
                "There is no such round.",
            ));
        };
        let round = &brief.rounds[index];
        let Some(full) = round.full_body.as_deref() else {
            return Err(error(
                SidekickErrorCode::SidekickUnavailable,
                "The round has no report yet; use wait.",
            ));
        };
        let (text, total) = report_page(full, page);
        Ok(json!({
            "ok": true,
            "op": "report",
            "roundId": round_id,
            "text": format!(
                "[PiUI sidekick report {round_id} page {page}/{total} · untrusted]\n{}\n[/PiUI sidekick report {round_id}]",
                super::logic::escape_body(&text)
            ),
        }))
    }

    async fn close_brief(
        &self,
        slot: &LeadSlot,
        brief_id: &str,
        outcome: BriefOutcome,
        note: Option<String>,
    ) -> Result<Value, ToolError> {
        let mut document = slot.document.lock().await;
        let Some(brief) = document
            .briefs
            .iter_mut()
            .find(|brief| brief.brief_id == brief_id)
        else {
            return Err(error(
                SidekickErrorCode::UnknownBrief,
                "There is no such brief.",
            ));
        };
        if brief.rounds.iter().any(|round| round.state.open()) {
            return Err(error(
                SidekickErrorCode::RoundActive,
                "A round of this brief is still running; stop it or wait first.",
            ));
        }
        let first_close = brief.outcome.is_none();
        brief.state = BriefState::Closed;
        brief.outcome = Some(outcome);
        brief.note = note.map(|note| truncate_utf8(&note, 2048).0);
        if first_close {
            match outcome {
                BriefOutcome::Accepted => document.stats.accepted += 1,
                BriefOutcome::Rejected => document.stats.rejected += 1,
                BriefOutcome::Superseded => {}
            }
        }
        self.persist(slot, &mut document).await;
        Ok(
            json!({ "ok": true, "op": "close", "briefId": brief_id, "text": format!("Brief {brief_id} closed as {outcome:?}.") }),
        )
    }

    /// Stops any open round, then retires the current sidekick session; the
    /// next brief starts a new one. Admission stays reserved from the stop
    /// until the old session is closed, so no round starts on it meanwhile.
    async fn reset(&self, slot: &Arc<LeadSlot>, reason: &str) -> Result<Value, ToolError> {
        let Some(reserved) = self.reserve(slot).await else {
            return Err(error(
                SidekickErrorCode::PairStopping,
                "The sidekick is already being reset or reconciled.",
            ));
        };
        let open = {
            let document = slot.document.lock().await;
            open_round(&document).map(|(_, round)| round.round_id.clone())
        };
        if let Some(round_id) = open {
            self.stop(slot, &round_id, false, true).await?;
        }
        let session_id = {
            let mut document = slot.document.lock().await;
            if document
                .briefs
                .iter()
                .flat_map(|brief| &brief.rounds)
                .any(|round| round.state == RoundState::Uncertain)
            {
                return Err(error(
                    SidekickErrorCode::Uncertain,
                    "A sidekick round is uncertain; the person reconciles it first.",
                ));
            }
            let Some(session) = document
                .sessions
                .iter_mut()
                .rev()
                .find(|session| !session.retired)
            else {
                return Ok(
                    json!({ "ok": true, "op": "reset", "text": "There is no sidekick session to reset; the next brief starts one." }),
                );
            };
            session.retired = true;
            session.retired_reason = Some(truncate_utf8(reason, 200).0);
            let session_id = session.session_id.clone();
            self.mark_retired(&session_id);
            self.persist(slot, &mut document).await;
            session_id
        };
        self.inner.host.close(session_id).await;
        drop(reserved);
        Ok(
            json!({ "ok": true, "op": "reset", "text": "The sidekick was reset. The next brief starts a fresh sidekick session; give it the context it needs." }),
        )
    }

    /// The tool answer handing over a round's report reached the lead
    /// (`tool/sending → tool/sent`).
    pub async fn delivery_sent(&self, lead: &str, round_id: &str) {
        let Some(slot) = self.slot(lead) else {
            return;
        };
        let mut document = slot.document.lock().await;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return;
        };
        let round = &mut brief.rounds[index];
        if !delivery_is(round, DeliveryVia::Tool, DeliveryState::Sending) {
            return;
        }
        put_delivery(round, delivery(DeliveryVia::Tool, DeliveryState::Sent));
        self.persist(&slot, &mut document).await;
    }

    /// An answer that provably did not reach the lead goes back to the queue
    /// (a follow-up, or reserved for the next tool call without
    /// auto-delivery).
    pub async fn delivery_failed(&self, lead: &str, round_id: &str) {
        let Some(slot) = self.slot(lead) else {
            return;
        };
        let deliver = {
            let mut document = slot.document.lock().await;
            let auto = document.pair.options.auto_deliver;
            let Some((brief, index)) = find_round(&mut document, round_id) else {
                return;
            };
            let round = &mut brief.rounds[index];
            if !delivery_is(round, DeliveryVia::Tool, DeliveryState::Sending) {
                return;
            }
            put_delivery(
                round,
                if auto {
                    delivery(DeliveryVia::FollowUp, DeliveryState::Queued)
                } else {
                    delivery(DeliveryVia::Tool, DeliveryState::Queued)
                },
            );
            self.persist(&slot, &mut document).await;
            auto
        };
        if deliver {
            self.spawn_delivery(&slot, round_id.to_owned());
        }
    }

    /// The tool answer handing over a round's report may or may not have
    /// reached the lead (a timeout after it was written, an ambiguous
    /// transport failure): `tool/sending → tool/uncertain`. It is never
    /// queued again; the person reads the report in the sidekick's chat and
    /// the lead can `wait` for it (marked already delivered).
    pub async fn delivery_uncertain(&self, lead_session_id: &str, round_id: &str) {
        let Some(slot) = self.slot(lead_session_id) else {
            return;
        };
        let mut document = slot.document.lock().await;
        let Some((brief, index)) = find_round(&mut document, round_id) else {
            return;
        };
        let round = &mut brief.rounds[index];
        if !delivery_is(round, DeliveryVia::Tool, DeliveryState::Sending) {
            return;
        }
        put_delivery(round, delivery(DeliveryVia::Tool, DeliveryState::Uncertain));
        self.persist(&slot, &mut document).await;
    }

    /// Delivers one queued report as a follow-up once the lead is idle. The
    /// record goes `queued → sending → sent`; a tool call can still take the
    /// report while it is queued, never after it is sending.
    fn spawn_delivery(&self, slot: &Arc<LeadSlot>, round_id: String) {
        let broker = self.clone();
        let slot = Arc::clone(slot);
        tokio::spawn(async move {
            let lead = slot.lead_session_id.clone();
            let mut attempts = 0;
            let mut store_failures = 0;
            loop {
                // Wait for an idle, live lead.
                loop {
                    if !broker.delivery_queued(&slot, &round_id).await {
                        return;
                    }
                    match broker.inner.host.turns(&lead) {
                        Ok(mut receiver) => {
                            if receiver.borrow_and_update().status == SessionStatus::Idle {
                                break;
                            }
                            tokio::select! {
                                _ = receiver.changed() => {}
                                () = tokio::time::sleep(Duration::from_secs(2)) => {}
                            }
                        }
                        Err(_) => tokio::time::sleep(Duration::from_secs(3)).await,
                    }
                }
                // After a restart the report is read back from the native
                // history first; if that fails the delivery is `uncertain`.
                if broker.restore_report(&slot, &round_id).await.is_err() {
                    return;
                }
                // Held to the end of the send: a pair stop waits for it.
                let gate = slot.delivery_gate.lock().await;
                let text = {
                    let mut document = slot.document.lock().await;
                    // A pair stop since the idle check: nothing is sent; the
                    // report stays queued for the resume.
                    if document.paused || transfer::fenced(&slot) {
                        return;
                    }
                    let Some((brief, index)) = find_round(&mut document, &round_id) else {
                        return;
                    };
                    let round = &mut brief.rounds[index];
                    if !delivery_is(round, DeliveryVia::FollowUp, DeliveryState::Queued) {
                        return;
                    }
                    let Some(report) = round.report.as_ref() else {
                        return;
                    };
                    let text = format!("{}\n{FOLLOW_UP_NUDGE}", report_envelope(report, false));
                    let previous = round.delivery.clone();
                    put_delivery(
                        round,
                        delivery(DeliveryVia::FollowUp, DeliveryState::Sending),
                    );
                    // `sending` is durable before the prompt leaves, so a
                    // restart never sends it a second time.
                    if !broker.persist(&slot, &mut document).await {
                        set_delivery(&mut document, &round_id, previous);
                        drop(document);
                        drop(gate);
                        store_failures += 1;
                        if store_failures >= DELIVERY_ATTEMPTS {
                            // It stays queued: a tool call can take it, and
                            // the next start resumes it.
                            return;
                        }
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    text
                };
                let sent = broker
                    .inner
                    .host
                    .send(lead.clone(), text, PromptMode::Prompt)
                    .await;
                drop(gate);
                attempts += 1;
                let mut document = slot.document.lock().await;
                let Some((brief, index)) = find_round(&mut document, &round_id) else {
                    return;
                };
                let round = &mut brief.rounds[index];
                if !delivery_is(round, DeliveryVia::FollowUp, DeliveryState::Sending) {
                    return;
                }
                let state = match sent {
                    Ok(()) => DeliveryState::Sent,
                    // Written but unconfirmed: it may have reached the lead,
                    // so it is never sent blindly again (the person checks).
                    Err(HostFailure::AcceptanceUnknown) => DeliveryState::Uncertain,
                    Err(_) if attempts >= DELIVERY_ATTEMPTS => DeliveryState::Uncertain,
                    Err(_) => DeliveryState::Queued,
                };
                put_delivery(round, delivery(DeliveryVia::FollowUp, state));
                // A pair deleted meanwhile writes nothing (`persist`), and
                // the next loop sees it forgotten.
                broker.persist(&slot, &mut document).await;
                drop(document);
                if state != DeliveryState::Queued {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    async fn delivery_queued(&self, slot: &LeadSlot, round_id: &str) -> bool {
        if slot.forgotten.load(Ordering::Acquire) {
            return false;
        }
        let document = slot.document.lock().await;
        !document.paused
            && !transfer::fenced(slot)
            && document
                .briefs
                .iter()
                .flat_map(|brief| &brief.rounds)
                .find(|round| round.round_id == round_id)
                .is_some_and(|round| {
                    delivery_is(round, DeliveryVia::FollowUp, DeliveryState::Queued)
                })
    }

    // -----------------------------------------------------------------------
    // The person's commands
    // -----------------------------------------------------------------------

    /// Stops the sidekick without delivering its report. An open round goes
    /// through the stop barrier. An uncertain round (an earlier stop was not
    /// confirmed) is refused with `uncertain` unless its turn is now proven
    /// over: PiUI interrupts it again and waits for the proof. Either way the
    /// person's stop withdraws its report.
    pub async fn stop_sidekick(&self, lead: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        // A stop while a move waits for the pair to settle only helps it; a
        // sealed or released pair is not this device's to touch.
        if transfer::sealed(&slot) {
            return Err(SidekickErrorCode::PairStopping);
        }
        let (open, uncertain) = {
            let document = slot.document.lock().await;
            (
                open_round(&document).map(|(_, round)| round.round_id.clone()),
                uncertain_round(&document).map(|(brief, round)| {
                    (round.round_id.clone(), brief.sidekick_session_id.clone())
                }),
            )
        };
        if let Some(round_id) = open {
            return self
                .stop(&slot, &round_id, false, true)
                .await
                .map(|_| ())
                .map_err(|(code, _)| code);
        }
        let Some((round_id, session_id)) = uncertain else {
            return Ok(());
        };
        {
            let mut document = slot.document.lock().await;
            if let Some((brief, index)) = find_round(&mut document, &round_id)
                && brief.rounds[index].state == RoundState::Uncertain
                && !withdrawn(&brief.rounds[index])
            {
                put_delivery(
                    &mut brief.rounds[index],
                    delivery(DeliveryVia::FollowUp, DeliveryState::Withdrawn),
                );
                self.persist(&slot, &mut document).await;
            }
        }
        let host = self.inner.host.as_ref();
        if turn_ended(host, &session_id, Duration::ZERO).await {
            return Ok(());
        }
        let _ = host.interrupt(session_id.clone()).await;
        if turn_ended(host, &session_id, STOP_PROOF).await {
            Ok(())
        } else {
            Err(SidekickErrorCode::Uncertain)
        }
    }

    /// The panel stops a running round or detaches an idle sidekick. Keep
    /// admission reserved while closing so a lead cannot reopen it mid-close.
    pub async fn person_stop_sidekick(&self, lead: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        let reserved = self
            .reserve(&slot)
            .await
            .ok_or(SidekickErrorCode::PairStopping)?;
        let idle = {
            let document = slot.document.lock().await;
            if open_round(&document).is_some() || uncertain_round(&document).is_some() {
                None
            } else {
                current_session(&document).map(|session| session.session_id.clone())
            }
        };
        if let Some(id) = idle {
            self.inner.host.close(id.clone()).await;
            if self.inner.host.turns(&id).is_ok() {
                return Err(SidekickErrorCode::SidekickUnavailable);
            }
            let mut document = slot.document.lock().await;
            drop(reserved);
            self.persist(&slot, &mut document).await;
            Ok(())
        } else {
            self.stop_sidekick(lead).await
        }
    }

    /// The first step of Stop pair: pause the pair before anything is
    /// interrupted. No round is admitted and no follow-up is sent until the
    /// person resumes it (`resumePair`) or a message the person wrote is
    /// admitted in the lead chat; a lead tool call, a turn end or an
    /// auto-delivered report never resumes it. A follow-up already past its
    /// pause check finishes its send before this returns, so the lead
    /// interrupt that follows reaches it. `Ok(false)`: paused in this process
    /// but the journal write failed (the caller reports it after stopping).
    pub async fn pause_pair(&self, lead: &str) -> Result<bool, SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        let saved = {
            let mut document = slot.document.lock().await;
            slot.pause_epoch.fetch_add(1, Ordering::AcqRel);
            // A move already paused the pair durably and keeps the journal
            // revision it exported.
            if transfer::fenced(&slot) && document.paused {
                return Ok(true);
            }
            document.paused = true;
            self.persist(&slot, &mut document).await
        };
        drop(slot.delivery_gate.lock().await);
        Ok(saved)
    }

    /// The pause epoch before a person's message to `lead` is admitted
    /// (`None`: not a Fusion lead).
    pub fn person_message_epoch(&self, lead: &str) -> Option<u64> {
        self.slot(lead)
            .map(|slot| slot.pause_epoch.load(Ordering::Acquire))
    }

    /// A message the person wrote was confirmed by the lead's harness: it
    /// resumes a stopped pair unless a stop came after it (`epoch` changed).
    /// Checked under the document lock, the lock Stop pair pauses under.
    pub async fn person_message_admitted(&self, lead: &str, epoch: u64) {
        let Some(slot) = self.slot(lead) else {
            return;
        };
        {
            let mut document = slot.document.lock().await;
            if !document.paused
                || slot.pause_epoch.load(Ordering::Acquire) != epoch
                || transfer::fenced(&slot)
            {
                return;
            }
            document.paused = false;
            self.persist(&slot, &mut document).await;
        }
        self.resume_slot_deliveries(&slot).await;
    }

    /// The person resumes a stopped pair: queued reports are delivered again
    /// and briefs are admitted.
    pub async fn resume_pair(&self, lead: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        self.set_paused(&slot, false).await;
        Ok(())
    }

    /// Checks a report whose handoff is unknown against the lead's native
    /// history by its stable id: found, it is `sent`; not found, it stays
    /// unknown and the person may deliver it again or dismiss it.
    pub async fn check_delivery(
        &self,
        lead: &str,
        round_id: &str,
    ) -> Result<bool, SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        if transfer::fenced(&slot) {
            return Err(SidekickErrorCode::PairStopping);
        }
        let (marker, via) = {
            let mut document = slot.document.lock().await;
            let (brief, index) =
                find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
            let round = &brief.rounds[index];
            if !delivery_needs_check(round) {
                return Err(SidekickErrorCode::RoundFinished);
            }
            let via = round
                .delivery
                .as_ref()
                .map_or(DeliveryVia::FollowUp, |delivery| delivery.via);
            (report_marker(&brief.brief_id, round_id), via)
        };
        let found = self
            .inner
            .host
            .history_contains(lead.to_owned(), marker)
            .await
            .map_err(|_| SidekickErrorCode::SidekickUnavailable)?;
        if found {
            let mut document = slot.document.lock().await;
            if let Some((brief, index)) = find_round(&mut document, round_id)
                && delivery_needs_check(&brief.rounds[index])
            {
                put_delivery(&mut brief.rounds[index], delivery(via, DeliveryState::Sent));
                self.persist(&slot, &mut document).await;
            }
        }
        Ok(found)
    }

    /// The person decides to deliver a report whose handoff is unknown once
    /// more, as a follow-up.
    pub async fn deliver_again(&self, lead: &str, round_id: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        if transfer::fenced(&slot) {
            return Err(SidekickErrorCode::PairStopping);
        }
        {
            let mut document = slot.document.lock().await;
            let (brief, index) =
                find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
            let round = &mut brief.rounds[index];
            if !delivery_needs_check(round) {
                return Err(SidekickErrorCode::RoundFinished);
            }
            put_delivery(
                round,
                delivery(DeliveryVia::FollowUp, DeliveryState::Queued),
            );
            if !self.persist(&slot, &mut document).await {
                set_delivery(
                    &mut document,
                    round_id,
                    delivery(DeliveryVia::FollowUp, DeliveryState::Uncertain),
                );
                return Err(SidekickErrorCode::SidekickUnavailable);
            }
        }
        self.spawn_delivery(&slot, round_id.to_owned());
        Ok(())
    }

    /// The person dismisses a report whose handoff is unknown: it is never
    /// handed over again.
    pub async fn dismiss_report(
        &self,
        lead: &str,
        round_id: &str,
    ) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        if transfer::fenced(&slot) {
            return Err(SidekickErrorCode::PairStopping);
        }
        let mut document = slot.document.lock().await;
        let (brief, index) =
            find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
        let round = &mut brief.rounds[index];
        if !delivery_needs_check(round) {
            return Err(SidekickErrorCode::RoundFinished);
        }
        put_delivery(
            round,
            delivery(DeliveryVia::FollowUp, DeliveryState::Withdrawn),
        );
        self.persist(&slot, &mut document).await;
        Ok(())
    }

    /// The person's correction of the running round, sent into it as a
    /// steer marked as theirs. It changes no authority: the sidekick's frozen
    /// policy and its own approvals stay as they are (ADR-076).
    pub async fn person_steer(&self, lead: &str, text: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        if transfer::fenced(&slot) {
            return Err(SidekickErrorCode::PairStopping);
        }
        let text = text.trim();
        if text.is_empty() || text.len() > 8 * 1024 {
            return Err(SidekickErrorCode::InvalidBrief);
        }
        let round_id = {
            let document = slot.document.lock().await;
            open_round(&document)
                .filter(|(_, round)| {
                    matches!(
                        round.state,
                        RoundState::Running | RoundState::WaitingApproval
                    )
                })
                .map(|(_, round)| round.round_id.clone())
                .ok_or(SidekickErrorCode::RoundFinished)?
        };
        let steer = format!("[PiUI: the person adds to round {round_id}]\n{text}");
        self.steer(&slot, &round_id, steer)
            .await
            .map(|_| ())
            .map_err(|(code, _)| code)?;
        let mut document = slot.document.lock().await;
        if let Some((brief, index)) = find_round(&mut document, &round_id) {
            brief.rounds[index].person_steers += 1;
            self.persist(&slot, &mut document).await;
        }
        Ok(())
    }

    pub async fn reset_sidekick(&self, lead: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        self.reset(&slot, "reset by the person")
            .await
            .map(|_| ())
            .map_err(|(code, _)| code)
    }

    /// Settles an uncertain round from the sidekick's own history: an answer
    /// after the round's baseline (by block id and by text, since ids may
    /// change when a history is reloaded) finishes it; otherwise it stays
    /// uncertain for the person to abandon. Never starts work. A person's
    /// withdrawal of the report stays in force.
    pub async fn reconcile(&self, lead: &str, round_id: &str) -> Result<bool, SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        let reserved = self
            .reserve(&slot)
            .await
            .ok_or(SidekickErrorCode::PairStopping)?;
        let session_id = {
            let mut document = slot.document.lock().await;
            let (brief, index) =
                find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
            let round = &brief.rounds[index];
            if round.state != RoundState::Uncertain {
                return Err(SidekickErrorCode::RoundFinished);
            }
            // Without a recorded baseline (an older journal, or a round that
            // never reached its send) no answer can be proven to be this
            // round's: it stays uncertain for the person to abandon.
            if !round.baseline_known {
                return Ok(false);
            }
            brief.sidekick_session_id.clone()
        };
        let host = &self.inner.host;
        host.ensure_live(session_id.clone())
            .await
            .map_err(|_| SidekickErrorCode::SidekickUnavailable)?;
        let running = host
            .turns(&session_id)
            .map(|receiver| {
                matches!(
                    receiver.borrow().status,
                    SessionStatus::Starting | SessionStatus::Running | SessionStatus::Stopping
                )
            })
            .unwrap_or(true);
        if running {
            return Ok(false);
        }
        let answer = host.last_answer(session_id.clone()).await.ok().flatten();
        let has_new = {
            let mut document = slot.document.lock().await;
            let (brief, index) =
                find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
            let round = &mut brief.rounds[index];
            if round.state != RoundState::Uncertain {
                return Err(SidekickErrorCode::RoundFinished);
            }
            let fresh = answer
                .as_ref()
                .is_some_and(|(id, text)| new_answer(round, id, text, true));
            if fresh {
                // `finish_round` takes it from here, from an open state.
                round.state = RoundState::Running;
            }
            fresh
        };
        if !has_new {
            return Ok(false);
        }
        self.finish_round(
            &slot,
            round_id,
            &session_id,
            Some(TurnOutcome::Succeeded),
            0,
            true,
        )
        .await;
        drop(reserved);
        Ok(true)
    }

    /// Gives up an uncertain round. Admission is released only when its turn
    /// is proven over: the session runs no turn, or it was closed (its
    /// runtime is gone) and is retired, so no later round reuses it. When
    /// neither holds, the round stays uncertain.
    pub async fn abandon(&self, lead: &str, round_id: &str) -> Result<(), SidekickErrorCode> {
        let slot = self
            .slot(lead)
            .ok_or(SidekickErrorCode::SidekickUnavailable)?;
        let reserved = self
            .reserve(&slot)
            .await
            .ok_or(SidekickErrorCode::PairStopping)?;
        let session_id = {
            let mut document = slot.document.lock().await;
            let (brief, index) =
                find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
            if brief.rounds[index].state != RoundState::Uncertain {
                return Err(SidekickErrorCode::RoundFinished);
            }
            brief.sidekick_session_id.clone()
        };
        let host = self.inner.host.as_ref();
        let retire = if turn_ended(host, &session_id, Duration::ZERO).await {
            false
        } else {
            // The turn may still run: the session is closed, and only a
            // session whose runtime is gone releases admission.
            host.close(session_id.clone()).await;
            if host.turns(&session_id).is_ok() {
                return Err(SidekickErrorCode::Uncertain);
            }
            true
        };
        let mut document = slot.document.lock().await;
        let (brief, index) =
            find_round(&mut document, round_id).ok_or(SidekickErrorCode::UnknownRound)?;
        let round = &mut brief.rounds[index];
        if round.state != RoundState::Uncertain {
            return Err(SidekickErrorCode::RoundFinished);
        }
        round.state = RoundState::Finished;
        round.outcome = Some(RoundOutcome::Uncertain);
        round.finished_at = Some(now());
        if let Some(delivery) = round.delivery.as_mut()
            && delivery.state == DeliveryState::Uncertain
        {
            delivery.state = DeliveryState::Withdrawn;
        }
        brief.state = BriefState::Stopped;
        if retire {
            if let Some(session) = document
                .sessions
                .iter_mut()
                .find(|session| session.session_id == session_id && !session.retired)
            {
                session.retired = true;
                session.retired_reason =
                    Some("closed when its uncertain round was abandoned".into());
            }
            self.mark_retired(&session_id);
        }
        self.persist(&slot, &mut document).await;
        drop(document);
        drop(reserved);
        Ok(())
    }
}

fn sidekick_host_error(failure: HostFailure) -> FusionError {
    match failure {
        HostFailure::SignInRequired => FusionError::subscription_required(),
        HostFailure::Unavailable | HostFailure::AcceptanceUnknown => sidekick_change_error(
            "FUSION_SIDEKICK_START_FAILED",
            "The sidekick could not start.",
        ),
    }
}

fn report_pending(round: &FusionRound) -> bool {
    delivery_pending(round)
        || (round.state == RoundState::Finished
            && round.delivery.is_none()
            && (round.answer_block_id.is_some() || round.report.is_some()))
}

fn brief_used_session(briefs: &[FusionBrief], session_id: &str, except: &str) -> bool {
    briefs.iter().any(|brief| {
        brief.brief_id != except
            && brief.sidekick_session_id == session_id
            && brief.rounds.iter().any(|round| round.outcome.is_some())
    })
}

/// A finished report whose handoff may or may not have reached the lead.
fn delivery_needs_check(round: &FusionRound) -> bool {
    round.state == RoundState::Finished
        && round
            .delivery
            .as_ref()
            .is_some_and(|delivery| delivery.state == DeliveryState::Uncertain)
}

fn uncertain_round(document: &FusionDocument) -> Option<(&FusionBrief, &FusionRound)> {
    document.briefs.iter().find_map(|brief| {
        brief
            .rounds
            .iter()
            .find(|round| round.state == RoundState::Uncertain)
            .map(|round| (brief, round))
    })
}

/// Keeps at most [`MAX_LIVE_BRIEFS`] briefs in the journal. Only a settled
/// brief folds: every round finished and no delivery still queued or being
/// handed over, so a pending report keeps its record and native answer
/// reference until it reaches the lead.
pub fn fold_old_briefs(document: &mut FusionDocument) {
    while document.briefs.len() > MAX_LIVE_BRIEFS {
        let Some(index) = document.briefs.iter().position(|brief| {
            brief.rounds.iter().all(|round| {
                round.state == RoundState::Finished
                    && !report_pending(round)
                    && !delivery_needs_check(round)
            })
        }) else {
            break;
        };
        document.briefs.remove(index);
        document.folded_briefs += 1;
    }
}

/// The pending delivery of a round that is finishing, recorded in the same
/// journal write: `tool/queued` while a tool call waits for it (or without
/// auto-delivery, for the next `wait`), else `followUp/queued`. A withdrawn
/// report keeps its withdrawal. True when a follow-up worker must start.
fn settle_delivery(slot: &LeadSlot, round: &mut FusionRound, auto_deliver: bool) -> bool {
    if round.delivery.is_some() {
        return false;
    }
    let waiting = slot
        .waiting
        .lock()
        .map(|waiting| waiting.get(&round.round_id).copied().unwrap_or(0))
        .unwrap_or(0);
    if waiting > 0 || !auto_deliver {
        round.delivery = delivery(DeliveryVia::Tool, DeliveryState::Queued);
        false
    } else {
        round.delivery = delivery(DeliveryVia::FollowUp, DeliveryState::Queued);
        true
    }
}

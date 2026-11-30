//! Portable Fusion core (ADR-043, docs/FUSION.md): the document model, the
//! pure workflow rules, the capability gate, the durable store and the
//! sidekick broker, behind the typed [`broker::FusionHost`] boundary. A host
//! (Nano Desktop through Tauri, a headless CLI through its own session
//! runner) supplies the workspace; this module never starts a process, runs a
//! shell command, reads credentials or widens a permission by itself. An
//! unknown outcome (an unconfirmed send, an unproven stop, an unconfirmed
//! delivery) is `uncertain` until the person decides; nothing retries it.
//!
//! Desktop keeps only the adapter (`apps/desktop/src-tauri/src/fusion`):
//! the `FusionHost` implementation over its workspace host, the Tauri command
//! and event, and the session hooks. There is one broker.
//!
//! # Headless CLI wiring
//!
//! A CLI (`piui-nano-headless`) uses the same pieces, in this order:
//!
//! 1. **Store**: [`FileFusionStore::open`]`(<state dir>)` keeps
//!    `fusion-v1/<chat dir>/fusion-<generation>.json`, the layout Desktop
//!    writes; read-only inspection may use [`OfflineHost`] with it.
//! 2. **Host**: implement [`FusionHost`] over the CLI's session runner. The
//!    contract per method is on the trait; the ones that decide safety are
//!    `send` (a write the harness never confirmed is
//!    [`HostFailure::AcceptanceUnknown`], never a refusal), `turns` (a
//!    `watch` of [`TurnState`]: generation, status, outcome),
//!    `interrupt`/`close` (the stop proof), `launch_sidekick`/`ensure_live`
//!    (the sidekick starts with the frozen policy below) and `changes`/
//!    `file_view` (the working tree through `crate::git` and the
//!    [`review`] shapes). `answer_with_hash`, `history_contains` and
//!    `round_commands` have safe defaults: unknown stays unknown.
//! 3. **Broker**: `FusionBroker::new(host, store, codex_sandbox)`, then
//!    `set_notifier` for revision changes and `resume_deliveries()` once at
//!    start (re-queues deliveries an earlier process left; it never resends
//!    one that was in flight).
//! 4. **Session policy** (Desktop's `FusionSessionHooks`, which stays in the
//!    adapter): ask `broker.membership(session_id)` for `(role, lead,
//!    harness, options)`. A lead of a harness with
//!    `supports_sidekick_tool()` gets the `sidekick` host tool and
//!    [`logic::LEAD_INSTRUCTIONS`]; a sidekick gets no host tool, no board,
//!    no plugin MCP, no native subagents and
//!    [`logic::sidekick_instructions`]`(options.pushback)`. A `sidekick`
//!    tool call from a lead goes to `broker.handle(lead, &identity,
//!    operation)`; the host reports `delivery_sent`/`delivery_failed`/
//!    `delivery_uncertain` for follow-ups it writes,
//!    `person_message_epoch`/`person_message_admitted` around a message the
//!    person wrote, and `deletable`/`session_deleted` around deleting a chat.
//! 5. **Commands**: [`ops::guard`] (safe mode, Nano native-subagents), then
//!    [`ops::create_chat`] (the host starts the lead in `start`),
//!    [`ops::stop_pair`] (the host interrupts the lead in `interrupt_lead`)
//!    or [`ops::broker_command`] for every other `FusionCommandV1`. Errors
//!    are [`FusionError`] with the stable codes; a CLI maps them to exit
//!    codes and never retries `CONFLICT` by itself.
//!
//! Not part of this core: how a session process is spawned, its approvals UI,
//! and any credential. Approval and cancellation stay with the host's
//! sessions (`SessionActivity::approval_ids`, `interrupt`).

pub mod broker;
pub mod capability;
pub mod error;
pub mod logic;
pub mod model;
pub mod offline;
pub mod ops;
pub mod review;
pub mod store;
#[cfg(test)]
mod tests;
pub mod transfer;

pub use broker::{
    FusionBroker, FusionHost, HostFailure, HostFuture, Imported, SessionActivity, SidekickLaunch,
    TransferFreeze, TransferInfo, TurnState,
};
pub use error::FusionError;
pub use offline::OfflineHost;
pub use store::{FileFusionStore, FusionStore, MemoryFusionStore};

//! A whole Nano Fusion pair received from, or handed back to, another device
//! as one piece of work (ADR-043, ADR-080). It is a role of the local Fusion
//! host ([`super::Inner`]), not a second one: the same session policy, pump,
//! console and shared [`piui_runtime::fusion::FusionBroker`] run it.
//!
//! What this adds on top of the plain transfer:
//!
//! * **One owner.** A pair is one WorkId, one Git worktree, one shared journal
//!   and two native histories. [`Owner`] re-reads the durable ownership record
//!   (`owns_received_at` for the exact accepted offer and
//!   `can_execute_generation_at` for the generation that acceptance advanced
//!   to) before every mutable operation: a prompt to either model, a `sidekick`
//!   tool call, a queued follow-up, and each decision the person types. The
//!   running host also holds the installation lock and closes both native
//!   sessions before it releases the work.
//! * **Admit before accepting.** [`admit`] runs on the staged checkpoint
//!   before the destination accepts the release, so a pair this host cannot
//!   honour (a mode it has no approval terminal for, a model the workspace
//!   no longer offers, a journal that is not settled, a sidekick that does not
//!   match the signed manifest) is refused while the source still owns it.
//! * **Adopt the journal first, run later.** [`Pairs::start`] hands the signed
//!   journal to the broker (`import_transferred`, idempotent for a replay or a
//!   restart), registers both histories at the exact paths the checkpoint
//!   supplied, and only when both native bindings are confirmed does the
//!   caller acknowledge Active. The pair stays **paused**: nothing is sent to
//!   either model until the person types `fusion <id> resume`.
//! * **Return.** [`Pair::eligibility`] rejects unsupported pairs before
//!   anything stops; [`Pair::quiesce`] freezes the pair (durably paused, no
//!   admission), waits for what is in flight, closes both sessions, and
//!   exports the journal at that exact revision. `handback` captures it as
//!   one version 3 checkpoint and the same atomic offer/release fence as a
//!   plain return decides the owner. A failure before the release cancels
//!   the offer and reopens both sessions paused; after the release the pair
//!   is fenced for good. Nothing unknown is retried.
//!
//! Dependencies on shared code, all in `piui-runtime`:
//! `fusion::transfer` (`SettledDocument`, `Rebase`, `received_mode`),
//! `FusionBroker::{import_transferred, transfer_eligibility,
//! freeze_for_transfer, mark_transferred}`, `TransferFreeze`, and
//! `work_checkpoint::{PreparedFusion, FusionCapture, capture_git_fusion_work}`.

#[path = "fusion_handoff/admit.rs"]
mod admit;
#[path = "fusion_handoff/owner.rs"]
mod owner;
#[path = "fusion_handoff/pairs.rs"]
mod pairs;
#[cfg(test)]
#[path = "fusion_handoff/tests.rs"]
pub(crate) mod tests;

// Used by `main.rs` (receive, resume, console) once it is wired.
#[allow(unused_imports)]
pub(crate) use admit::{Admitted, Refusal, admit, local_ids, rebase};
pub(crate) use owner::Owner;
#[allow(unused_imports)]
pub(crate) use pairs::{Pair, Pairs, Sealed, Start, parse, work_text};

//! A host with no live sessions: every action that would touch a native
//! session is refused as unavailable and every read is empty. A broker over
//! it serves the journal alone (`state`, `find`, and the person's decisions
//! that need no live process), which is what a headless inspection command
//! and the host-adapter tests need. It starts nothing, sends nothing and
//! counts nothing as delivered.

use super::broker::{
    FusionHost, HostFailure, HostFuture, SessionActivity, SidekickLaunch, TurnState,
};
use super::error::FusionError;
use super::model::FusionRole;
use super::review::{ReviewArea, ReviewContentV1, ReviewFileV1};
use crate::workspace_runtime::{PromptMode, WorkspaceModel};
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Default)]
pub struct OfflineHost;

fn unavailable<T: Send + 'static>() -> HostFuture<Result<T, HostFailure>> {
    Box::pin(async { Err(HostFailure::Unavailable) })
}

impl FusionHost for OfflineHost {
    fn launch_sidekick(&self, _launch: SidekickLaunch) -> HostFuture<Result<(), HostFailure>> {
        unavailable()
    }

    fn ensure_live(&self, _session_id: String) -> HostFuture<Result<(), HostFailure>> {
        unavailable()
    }

    fn sidekick_model(&self, _session_id: &str) -> Option<WorkspaceModel> {
        None
    }

    fn validate_sidekick_role(
        &self,
        _workspace_id: String,
        _role: FusionRole,
    ) -> HostFuture<Result<FusionRole, FusionError>> {
        Box::pin(async { Err(FusionError::not_supported()) })
    }

    fn set_sidekick_model(
        &self,
        _session_id: String,
        _role: FusionRole,
    ) -> HostFuture<Result<FusionRole, FusionError>> {
        Box::pin(async { Err(FusionError::not_supported()) })
    }

    fn discard_sidekick_draft(&self, _session_id: String) -> HostFuture<()> {
        Box::pin(async {})
    }

    fn turns(&self, _session_id: &str) -> Result<watch::Receiver<TurnState>, HostFailure> {
        Err(HostFailure::Unavailable)
    }

    fn send(
        &self,
        _session_id: String,
        _text: String,
        _mode: PromptMode,
    ) -> HostFuture<Result<(), HostFailure>> {
        unavailable()
    }

    fn interrupt(&self, _session_id: String) -> HostFuture<Result<(), HostFailure>> {
        unavailable()
    }

    fn close(&self, _session_id: String) -> HostFuture<()> {
        Box::pin(async {})
    }

    fn last_answer(
        &self,
        _session_id: String,
    ) -> HostFuture<Result<Option<(String, String)>, HostFailure>> {
        unavailable()
    }

    fn answer(
        &self,
        _session_id: String,
        _block_id: String,
    ) -> HostFuture<Result<Option<String>, HostFailure>> {
        unavailable()
    }

    fn activity(&self, _session_id: String) -> HostFuture<SessionActivity> {
        Box::pin(async { SessionActivity::default() })
    }

    fn changes(&self, _lead_session_id: String) -> HostFuture<Option<(Vec<ReviewFileV1>, bool)>> {
        Box::pin(async { None })
    }

    fn file_view(
        &self,
        _lead_session_id: String,
        _path: String,
        _area: ReviewArea,
    ) -> HostFuture<Result<(ReviewContentV1, String), HostFailure>> {
        unavailable()
    }
}

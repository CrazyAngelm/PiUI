//! The typed error of the broker's public operations. Its shape is the
//! `{ code, message, recoverable }` of the workspace error every Fusion
//! caller already sees: Desktop converts both ways without changing a code or
//! a message (a test there pins every constructor), and a headless host maps
//! it onto its own exit codes. The codes and messages are the stable
//! contract; nothing here carries a path, a prompt or a credential.

use crate::workspace_runtime::CLAUDE_SIGN_IN_MESSAGE;
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FusionError {
    pub code: &'static str,
    pub message: &'static str,
    pub recoverable: bool,
}

impl FusionError {
    #[must_use]
    pub const fn new(code: &'static str, message: &'static str) -> Self {
        Self {
            code,
            message,
            recoverable: true,
        }
    }

    #[must_use]
    pub const fn invalid() -> Self {
        Self::new("INVALID_ARGUMENT", "The workspace request is invalid.")
    }

    #[must_use]
    pub const fn safe_mode() -> Self {
        Self::new(
            "SAFE_MODE",
            "Only the workspace catalog is available in safe mode.",
        )
    }

    #[must_use]
    pub const fn not_found() -> Self {
        Self::new("NOT_FOUND", "The workspace session was not found.")
    }

    #[must_use]
    pub const fn conflict() -> Self {
        Self::new(
            "CONFLICT",
            "The workspace session changed during this operation.",
        )
    }

    #[must_use]
    pub const fn io() -> Self {
        Self::new(
            "IO_ERROR",
            "Nano Desktop could not update the local workspace catalog.",
        )
    }

    #[must_use]
    pub const fn not_supported() -> Self {
        Self::new(
            "NOT_SUPPORTED",
            "The selected native harness does not support this operation.",
        )
    }

    /// Claude Code is signed out or signed in with something other than the
    /// person's Claude subscription. Nothing signs in on their behalf.
    #[must_use]
    pub const fn subscription_required() -> Self {
        Self::new("SIGN_IN_REQUIRED", CLAUDE_SIGN_IN_MESSAGE)
    }
}

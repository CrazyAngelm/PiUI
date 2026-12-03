//! The permission a transferred session runs with on this host, and why.
//!
//! The result is the lowest of the mode the sender signed into the manifest
//! (the only mode the work may ever claim) and the ceiling this installation's
//! owner chose with `--permission`. Nothing here raises a mode.

use piui_runtime::work_checkpoint::{NativeHistoryFormat, PermissionMode as Signed};
use piui_runtime::workspace_runtime::PermissionMode as Runtime;
use serde::{Deserialize, Serialize};

/// Ordered from the least to the most authority, so `min` is the safe choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Permission {
    /// Records written before this setting existed ran read-only.
    #[default]
    ReadOnly,
    WorkspaceWrite,
    Native,
    FullAccess,
}

impl Permission {
    /// The exact manifest spelling, as in `--permission`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        Signed::parse(text).map(Self::from)
    }

    pub(crate) fn as_str(self) -> &'static str {
        Signed::from(self).as_str()
    }

    /// The mode the native runtime is configured with.
    pub(crate) fn runtime(self) -> Runtime {
        match self {
            Self::ReadOnly => Runtime::ReadOnly,
            Self::WorkspaceWrite => Runtime::WorkspaceWrite,
            Self::Native => Runtime::Native,
            Self::FullAccess => Runtime::FullAccess,
        }
    }
}

impl From<Signed> for Permission {
    fn from(mode: Signed) -> Self {
        match mode {
            Signed::ReadOnly => Self::ReadOnly,
            Signed::WorkspaceWrite => Self::WorkspaceWrite,
            Signed::Native => Self::Native,
            Signed::FullAccess => Self::FullAccess,
        }
    }
}

impl From<Permission> for Signed {
    fn from(mode: Permission) -> Self {
        match mode {
            Permission::ReadOnly => Self::ReadOnly,
            Permission::WorkspaceWrite => Self::WorkspaceWrite,
            Permission::Native => Self::Native,
            Permission::FullAccess => Self::FullAccess,
        }
    }
}

/// Native mode asks a person before every `bash`, `write` and `edit` call,
/// through Pi extension dialogs. This host's session runner does not carry
/// those dialogs to its terminal, so nobody could answer and the first tool
/// call would wait forever. The mode is therefore unavailable here.
pub(crate) fn approval_chain() -> Result<(), &'static str> {
    Err("native tool approvals have no answering terminal in this host")
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub mode: Permission,
    /// Set only when `mode` is lower than the signed mode, with the exact cause.
    pub reduced: Option<&'static str>,
}

pub(crate) fn decide_checkpoint(
    provider: Option<NativeHistoryFormat>,
    signed: Permission,
    ceiling: Permission,
    approvals: Result<(), &'static str>,
) -> Option<Decision> {
    let local = match provider {
        None => {
            let ceiling = if ceiling == Permission::WorkspaceWrite {
                Permission::ReadOnly
            } else {
                ceiling
            };
            return Some(decide(signed, ceiling, approvals));
        }
        Some(NativeHistoryFormat::AntigravityConversationV1) => {
            if signed != Permission::Native
                || !matches!(ceiling, Permission::Native | Permission::FullAccess)
            {
                return None;
            }
            Permission::Native
        }
        Some(NativeHistoryFormat::CodexRolloutV1)
            if signed == Permission::WorkspaceWrite
                && matches!(ceiling, Permission::WorkspaceWrite | Permission::FullAccess) =>
        {
            Permission::WorkspaceWrite
        }
        Some(_) => Permission::ReadOnly,
    };
    Some(Decision {
        mode: local,
        reduced: (local != signed).then_some("the receiver uses a lower native permission mode"),
    })
}

/// The mode to run: never above `signed` or `ceiling`. A native result needs a
/// working approval chain; without one the work runs read-only instead.
pub(crate) fn decide(
    signed: Permission,
    ceiling: Permission,
    approvals: Result<(), &'static str>,
) -> Decision {
    let mode = signed.min(ceiling);
    let (mode, reduced) = match (mode, approvals) {
        (Permission::Native, Err(reason)) => (Permission::ReadOnly, Some(reason)),
        (mode, _) if mode < signed => (
            mode,
            Some("the local --permission ceiling is lower than the signed mode"),
        ),
        (mode, _) => (mode, None),
    };
    Decision { mode, reduced }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Permission; 3] = [
        Permission::ReadOnly,
        Permission::Native,
        Permission::FullAccess,
    ];

    #[test]
    fn the_default_and_the_unrecorded_mode_are_read_only() {
        assert_eq!(Permission::default(), Permission::ReadOnly);
        assert_eq!(Permission::parse("read-only"), Some(Permission::ReadOnly));
        assert_eq!(Permission::parse("native"), Some(Permission::Native));
        assert_eq!(
            Permission::parse("full-access"),
            Some(Permission::FullAccess)
        );
        for bad in ["", "Native", "workspace-write", "read_only", "full"] {
            assert_eq!(Permission::parse(bad), None);
        }
        for mode in ALL {
            assert_eq!(Permission::parse(mode.as_str()), Some(mode));
            assert_eq!(Permission::from(Signed::from(mode)), mode);
        }
    }

    #[test]
    fn the_mode_is_never_above_the_signed_mode_or_the_local_ceiling() {
        for signed in ALL {
            for ceiling in ALL {
                for approvals in [Ok(()), approval_chain()] {
                    let decision = decide(signed, ceiling, approvals);
                    assert!(decision.mode <= signed);
                    assert!(decision.mode <= ceiling);
                }
            }
        }
    }

    #[test]
    fn full_access_needs_both_the_signature_and_the_explicit_local_choice() {
        let full = |signed, ceiling| decide(signed, ceiling, approval_chain()).mode;
        assert_eq!(
            full(Permission::FullAccess, Permission::FullAccess),
            Permission::FullAccess
        );
        // The default ceiling never runs more than read-only.
        for signed in ALL {
            assert_eq!(full(signed, Permission::default()), Permission::ReadOnly);
        }
        // A read-only or native signature is not raised by a full-access ceiling.
        assert_eq!(
            full(Permission::ReadOnly, Permission::FullAccess),
            Permission::ReadOnly
        );
        assert_eq!(
            decide(Permission::Native, Permission::FullAccess, Ok(())).mode,
            Permission::Native
        );
    }

    #[test]
    fn native_without_an_approval_chain_is_reduced_with_its_exact_cause() {
        let reason = approval_chain().unwrap_err();
        for signed in [Permission::Native, Permission::FullAccess] {
            let decision = decide(signed, Permission::Native, Err(reason));
            assert_eq!(
                decision,
                Decision {
                    mode: Permission::ReadOnly,
                    reduced: Some(reason)
                }
            );
        }
        // A working chain keeps native.
        assert_eq!(
            decide(Permission::Native, Permission::Native, Ok(())),
            Decision {
                mode: Permission::Native,
                reduced: None
            }
        );
        // Full access does not use the approval chain.
        assert_eq!(
            decide(Permission::FullAccess, Permission::FullAccess, Err(reason)),
            Decision {
                mode: Permission::FullAccess,
                reduced: None
            }
        );
    }

    #[test]
    fn a_lower_ceiling_is_named_as_the_cause() {
        let decision = decide(Permission::FullAccess, Permission::ReadOnly, Ok(()));
        assert_eq!(decision.mode, Permission::ReadOnly);
        assert!(
            decision
                .reduced
                .is_some_and(|text| text.contains("ceiling"))
        );
        assert_eq!(
            decide(Permission::ReadOnly, Permission::ReadOnly, Ok(())).reduced,
            None
        );
    }
}

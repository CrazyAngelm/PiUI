//! Native history formats bound by the signed version 4 work manifest.

use serde::{Deserialize, Serialize};

pub const MANIFEST_VERSION: u8 = 4;

/// Format identifies the provider and the artifact together. This prevents
/// a receiver from choosing a different adapter for the offered bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HistoryFormat {
    CodexRolloutV1,
    ClaudeTranscriptV1,
    AntigravityConversationV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    ReadOnly,
    WorkspaceWrite,
    Native,
    FullAccess,
}

impl Permission {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::Native => "native",
            Self::FullAccess => "full-access",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "read-only" => Some(Self::ReadOnly),
            "workspace-write" => Some(Self::WorkspaceWrite),
            "native" => Some(Self::Native),
            "full-access" => Some(Self::FullAccess),
            _ => None,
        }
    }
}

/// The exact requested adapter route. Its acceptance is local to one pinned
/// channel. The source binds the same route into the signed manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Route {
    pub format: HistoryFormat,
    pub permission_mode: Permission,
}

impl Route {
    pub fn from_manifest(producer: &Producer, permission_mode: Permission) -> Self {
        Self {
            format: producer.format,
            permission_mode,
        }
    }
}

/// Version of the artifact producer. The receiver still verifies the locally
/// installed executable and its own authorization before admitting execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Producer {
    pub format: HistoryFormat,
    pub version: String,
    /// Codex derives its lookup key from the original rollout filename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollout_file_name: Option<String>,
}

impl Producer {
    /// Only known artifact layout versions are eligible for preflight. A
    /// provider's protocol handshake alone does not prove history compatibility.
    pub fn supports_layout(&self) -> bool {
        self.format.supports_version(&self.version)
    }

    pub fn checkpoint_filename(&self, native_id: &str) -> Option<String> {
        if !canonical_id(native_id) {
            return None;
        }
        match (self.format, &self.rollout_file_name) {
            (HistoryFormat::CodexRolloutV1, Some(name)) => {
                let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
                let stamp = stem.strip_suffix(native_id)?.strip_suffix('-')?;
                let bytes = stamp.as_bytes();
                if bytes.len() != 19
                    || !bytes.iter().enumerate().all(|(index, byte)| match index {
                        4 | 7 | 13 | 16 => *byte == b'-',
                        10 => *byte == b'T',
                        _ => byte.is_ascii_digit(),
                    })
                {
                    return None;
                }
                Some(name.clone())
            }
            (HistoryFormat::ClaudeTranscriptV1, None) => Some(format!("{native_id}.jsonl")),
            (HistoryFormat::AntigravityConversationV1, None) => Some(format!("{native_id}.db")),
            _ => None,
        }
    }
}

impl HistoryFormat {
    pub fn supports_version(self, version: &str) -> bool {
        matches!(
            (self, version),
            (HistoryFormat::CodexRolloutV1, "0.169.0" | "0.173.0")
                | (HistoryFormat::ClaudeTranscriptV1, "2.1.332" | "2.1.335")
                | (HistoryFormat::AntigravityConversationV1, "1.5.22")
        )
    }
}

fn canonical_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_route_requires_exactly_one_typed_format_and_permission() {
        let route: Route = serde_json::from_str(
            r#"{"format":"codex-rollout-v1","permissionMode":"workspace-write"}"#,
        )
        .unwrap();
        assert_eq!(route.format, HistoryFormat::CodexRolloutV1);
        assert_eq!(route.permission_mode, Permission::WorkspaceWrite);
        for invalid in [
            r#"{"format":"jsonl","permissionMode":"workspace-write"}"#,
            r#"{"format":"codex-rollout-v1","permissionMode":"workspace-write","provider":"claude"}"#,
            r#"{"format":"codex-rollout-v1","format":"claude-transcript-v1","permissionMode":"native"}"#,
        ] {
            assert!(serde_json::from_str::<Route>(invalid).is_err());
        }
    }
}

//! Host-private supervisor for the native multi-harness Node bridge.
//!
//! Native session references and paths in this module must be mapped to opaque
//! workspace ids before any WebView IPC. The bridge owns no model or tool loop.

use crate::acp::{AcpLaunch, acp_environment};

#[path = "workspace_native_work.rs"]
mod native_work_support;
use crate::codec::{RpcCodec, RpcCodecConfig};
pub use crate::nano::{NANO_GUARD_EXTENSION_SOURCE, NanoRelayKey, NanoRuntimeLaunch};
pub use crate::native_version::NativeVersionStatus;
use crate::native_version::{
    CLAUDE_CODE, CODEX_APP_SERVER, HERMES, NANO_PI, PRIME_AGENT, VerifiedRange,
};
use crate::prime_nano::{self, PrimeNanoSource};
use crate::real_rpc::resolve_pi_launch;
use crate::script_runner::process_directory;
pub use native_work_support::{
    antigravity_work_home, antigravity_work_installation, codex_work_home, codex_work_installation,
    native_work_harness, resolve_work_vendor_login, work_antigravity_command,
};
pub use piui_contracts::harness_identity::AcpAgentId;
use piui_contracts::harness_identity::{
    ACP_HARNESS_PREFIX, parse_harness_identity, unknown_harness_identity,
};
#[cfg(any(unix, windows))]
use piui_platform::ProcessContainment;
#[cfg(unix)]
use piui_platform::{ProcessGroupId, UnixProcessGroup};
#[cfg(windows)]
use piui_platform::{ProcessId, SuspendedProcess, WindowsJob};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::time::timeout;

// These are the established live runtime watchdogs from real_rpc.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Resource discovery waits for the harness's own MCP servers to start (Codex:
/// every configured server, each up to its own startup timeout), so it gets
/// far longer than an ordinary request. It never blocks a model picker: the
/// models are answered first.
const RESOURCES_TIMEOUT: Duration = Duration::from_secs(90);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(6);
const READ_BUFFER_BYTES: usize = 16 * 1024;
/// Bound of each runtime's event queue. A full queue is backpressure: the
/// bridge reader waits for capacity, it never fails the runtime.
const EVENT_CHANNEL_CAPACITY: usize = 256;

const RUNNER_SOURCE: &str = include_str!("../bridge/runner.mjs");
const PI_SOURCE: &str = include_str!("../bridge/pi.mjs");
const PRIME_SOURCE: &str = include_str!("../bridge/prime.mjs");
const HERMES_SOURCE: &str = include_str!("../bridge/hermes.mjs");
const CODEX_SOURCE: &str = include_str!("../bridge/codex.mjs");
const CODEX_POOL_SOURCE: &str = include_str!("../bridge/codex-pool.mjs");
const CLAUDE_SOURCE: &str = include_str!("../bridge/claude.mjs");
const ACP_SOURCE: &str = include_str!("../bridge/acp.mjs");
/// Longest list of sign-in method names an ACP agent may report.
const MAX_SIGN_IN_METHODS: usize = 6;

/// Fixed, user-facing sign-in guidance for a Claude Code login that is not
/// the user's Claude subscription. PiUI never signs in on the user's behalf.
pub const CLAUDE_SIGN_IN_MESSAGE: &str = "Sign in to Claude Code with your Claude subscription: run `claude` in a terminal and use /login.";

/// Fixed, user-facing text of [`BridgeFailureCode::Incompatible`]: the
/// installed harness answered a startup request with a protocol or version PiUI
/// does not implement. Native error text is never shown.
pub const INCOMPATIBLE_HARNESS_MESSAGE: &str = "The installed harness speaks a protocol this Nano Desktop version does not support. Update Nano Desktop or the harness.";

/// Environment removed before the Claude Code bridge starts. Only the user's
/// Claude subscription login may reach the CLI: API keys, bearer, identity and
/// federation tokens, provider switches, base-URL/socket/header routing,
/// billing and account overrides, and the coupling a parent Claude Code
/// session injects into its children are all dropped. The bridge filters the
/// same list again; a unit test keeps both lists identical. Values are never
/// read or logged.
pub const CLAUDE_SCRUBBED_ENVIRONMENT: &[&str] = &[
    // Non-subscription credentials, provider switches and API routing.
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_HOST",
    "ANTHROPIC_UNIX_SOCKET",
    "ANTHROPIC_CUSTOM_HEADERS",
    "ANTHROPIC_BEDROCK_BASE_URL",
    "ANTHROPIC_BEDROCK_MANTLE_BASE_URL",
    "AWS_BEARER_TOKEN_BEDROCK",
    "ANTHROPIC_VERTEX_PROJECT_ID",
    "ANTHROPIC_VERTEX_BASE_URL",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    "ANTHROPIC_FOUNDRY_BASE_URL",
    "ANTHROPIC_FOUNDRY_RESOURCE",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_AWS_BASE_URL",
    "ANTHROPIC_GOOGLE_CLOUD_BASE_URL",
    "ANTHROPIC_IDENTITY_TOKEN",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_SERVICE_ACCOUNT_ID",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
    "CLAUDE_CODE_SKIP_VERTEX_AUTH",
    "CLAUDE_CODE_SKIP_FOUNDRY_AUTH",
    "CLAUDE_CODE_SKIP_MANTLE_AUTH",
    "CLAUDE_CODE_SKIP_ANTHROPIC_AWS_AUTH",
    "CLAUDE_CODE_SKIP_ANTHROPIC_GOOGLE_CLOUD_AUTH",
    "CLAUDE_CODE_API_BASE_URL",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_HFI_BEARER_TOKEN",
    "CLAUDE_CODE_CUSTOM_OAUTH_URL",
    "CLAUDE_CODE_OAUTH_CLIENT_ID",
    "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
    // Billing, account and speed overrides.
    "CLAUDE_CODE_EXTRA_BODY",
    "CLAUDE_CODE_SUBSCRIPTION_TYPE",
    "CLAUDE_CODE_RATE_LIMIT_TIER",
    "CLAUDE_CODE_ACCOUNT_UUID",
    "CLAUDE_CODE_ACCOUNT_TAGGED_ID",
    "CLAUDE_CODE_ORGANIZATION_UUID",
    "CLAUDE_CODE_USER_EMAIL",
    "CLAUDE_CODE_SKIP_FAST_MODE_ORG_CHECK",
    "CLAUDE_CODE_SKIP_FAST_MODE_NETWORK_ERRORS",
    // Coupling a parent Claude Code session or host injects into its children.
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SDK_HAS_HOST_AUTH_REFRESH",
    "CLAUDE_CODE_SDK_HAS_OAUTH_REFRESH",
    "CLAUDE_CODE_OAUTH_SCOPES",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_AGENT_SDK_CLIENT_APP",
    "CLAUDE_PID",
    "CLAUDE_CODE_HOST_AUTH_ENV_VAR",
    "CLAUDE_CODE_HOST_CREDS_FILE",
    "CLAUDE_CODE_HOST_HTTP_PROXY_PORT",
    "CLAUDE_CODE_HOST_SOCKS_PROXY_PORT",
    "CLAUDE_CODE_SESSION_ACCESS_TOKEN",
    "CLAUDE_CODE_WEBSOCKET_AUTH_FILE_DESCRIPTOR",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_BRIDGE_REATTACH_SESSION",
    "CLAUDE_BRIDGE_SESSION_INGRESS_URL",
    "CLAUDE_SESSION_INGRESS_TOKEN_FILE",
    "CLAUDE_CODE_REMOTE",
    "CLAUDE_CODE_REMOTE_SESSION_ID",
    "CLAUDE_CODE_REMOTE_SESSION_UUID",
    "CLAUDE_SESSION_ID",
    "CLAUDE_RUNNER_SESSION_ID",
    "CLAUDE_RUNNER_SESSION_UUID",
    "CLAUDE_CODE_IDE_HOST_OVERRIDE",
];

/// Operator capabilities that no managed native process may inherit.
const OPERATOR_ENVIRONMENT: &[&str] = &[
    "PIUI_AGENT_API_TOKEN",
    "PIUI_AGENT_API_PORT",
    "PIUI_AGENT_API_CONNECTION",
];

const CLAUDE_VERSION_TIMEOUT: Duration = Duration::from_secs(10);
/// A failed version probe is repeated after this delay; a success is kept
/// until the executable changes.
const CLAUDE_VERSION_RETRY: Duration = Duration::from_secs(60);
const CLAUDE_VERSION_OUTPUT_LIMIT: u64 = 4 * 1024;
/// Claude Code resolves plugins, hooks and MCP servers before it answers the
/// `initialize` control request; add that native phase to the transport
/// allowance, like the Hermes ACP startup below.
const CLAUDE_STARTUP_ALLOWANCE: Duration = Duration::from_secs(25);
/// An ACP agent answers `session/new` or `session/load` only after its own
/// startup (sign-in refresh, MCP servers, history replay); add that native
/// phase to the transport allowance, like the Hermes ACP startup below.
const ACP_STARTUP_ALLOWANCE: Duration = Duration::from_secs(40);

// The full bridge source is sent through stdin because CreateProcess has a
// 32767 UTF--16 command-line limit. This fixed ESM bootstrap reads exactly the
// trusted length-prefixed source bytes, leaving subsequent LF JSON untouched.
const NODE_BOOTSTRAP: &str = r#"const fs=await import('node:fs');const h=Buffer.alloc(4);let o=0;while(o<4){const n=fs.readSync(0,h,o,4-o,null);if(n===0)throw new Error('bridge source EOF');o+=n}const z=h.readUInt32LE(0),b=Buffer.alloc(z);o=0;while(o<z){const n=fs.readSync(0,b,o,z-o,null);if(n===0)throw new Error('bridge source EOF');o+=n}await import('data:text/javascript;base64,'+b.toString('base64'));"#;

/// Harness identity (grammar v3, see `piui_contracts::harness_identity`):
/// the built-in names, serialized in kebab-case, or `acp:<descriptor id>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HarnessKind {
    Pi,
    PrimeAgent,
    Codex,
    Hermes,
    ClaudeCode,
    /// Nano Desktop's own harness (identity v3, ADR-048): the user's installed
    /// upstream Pi driven through a host-owned agent directory and relay. Its
    /// history is Pi JSONL.
    Nano,
    /// An Agent Client Protocol agent from the host descriptor registry.
    Acp(AcpAgentId),
}

impl HarnessKind {
    /// Every built-in harness in presentation order. ACP agents come from
    /// the host descriptor registry.
    pub const ALL: [Self; 6] = [
        Self::Pi,
        Self::PrimeAgent,
        Self::Codex,
        Self::Hermes,
        Self::ClaudeCode,
        Self::Nano,
    ];

    const BUILTIN: [(&'static str, Self); 6] = [
        ("pi", Self::Pi),
        ("prime-agent", Self::PrimeAgent),
        ("codex", Self::Codex),
        ("hermes", Self::Hermes),
        ("claude-code", Self::ClaudeCode),
        ("nano", Self::Nano),
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::PrimeAgent => "Prime Agent",
            Self::Codex => "Codex",
            Self::Hermes => "Hermes",
            Self::ClaudeCode => "Claude Code",
            Self::Nano => "Nano",
            Self::Acp(_) => "ACP agent",
        }
    }

    /// The harness takes an MCP server for one session without touching the
    /// user's own configuration: Claude Code (`--mcp-config`), Pi (a
    /// host-written extension calling `registerMcpServer`, Pi 1.4.0), and
    /// Hermes and ACP agents (`mcpServers` of `session/new` and
    /// `session/load`). Codex, Nano and Prime Agent do not, so plugin MCP
    /// servers never reach them.
    #[must_use]
    pub const fn accepts_session_mcp(self) -> bool {
        matches!(
            self,
            Self::ClaudeCode | Self::Pi | Self::Hermes | Self::Acp(_)
        )
    }

    /// Whether the adapter can take the board host tool. Pi RPC has no custom
    /// tools, and Nano is Pi underneath. Some answers are known only after the adapter starts: an ACP agent
    /// needs `mcpCapabilities.http` ([`NativeNoticeCode::UnsupportedBoardTool`]),
    /// and Codex takes dynamic tools only on `thread/start`, so a resumed Codex
    /// thread keeps the board only if its rollout shows it was started with it
    /// ([`NativeNoticeCode::UnsupportedBoardToolResume`] otherwise).
    #[must_use]
    pub const fn supports_board_tool(self) -> bool {
        !matches!(self, Self::Pi | Self::Nano)
    }

    /// A new session can fork native history without translating its chat format.
    /// Pi copies its own session file (`--fork`, or RPC `fork` for a cut), so a
    /// Pi branch also needs the source's file path; Nano keeps linked branches.
    #[must_use]
    pub const fn supports_native_branch(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Codex | Self::Pi)
    }

    /// Linked chats use the same per-session host-tool transport as the board.
    #[must_use]
    pub const fn supports_sessions_tool(self) -> bool {
        self.supports_board_tool()
    }

    /// Whether a resumed session restores its model and reasoning level from
    /// its own native history (Pi JSONL `model_change` and
    /// `thinking_level_change` entries; Nano is Pi underneath). The host never
    /// re-applies remembered settings to these: native history is authoritative.
    #[must_use]
    pub const fn restores_session_settings(self) -> bool {
        matches!(self, Self::Pi | Self::Nano)
    }

    /// Whether the adapter can take the Fusion `sidekick` host tool (ADR-043):
    /// Claude Code through its session MCP server, and Codex through a dynamic
    /// tool registered on `thread/start` (a resumed thread keeps it only when
    /// it was started with it). Nano loads its bundled tool on the private RPC
    /// pipe when the local Fusion membership grants it.
    #[must_use]
    pub const fn supports_sidekick_tool(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Codex | Self::Nano)
    }

    /// The ACP descriptor id of an ACP identity.
    #[must_use]
    pub const fn acp_agent(self) -> Option<AcpAgentId> {
        match self {
            Self::Acp(id) => Some(id),
            _ => None,
        }
    }

    /// Parses a v3 harness identity.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        parse_harness_identity(value, &Self::BUILTIN, Self::Acp)
    }
}

impl fmt::Display for HarnessKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Acp(id) => write!(formatter, "{ACP_HARNESS_PREFIX}{id}"),
            builtin => formatter.write_str(
                Self::BUILTIN
                    .iter()
                    .find(|(_, kind)| kind == builtin)
                    .map_or("", |(name, _)| name),
            ),
        }
    }
}

impl Serialize for HarnessKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for HarnessKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value)
            .ok_or_else(|| unknown_harness_identity(&value, &Self::BUILTIN.map(|(name, _)| name)))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionStatus {
    Starting,
    Idle,
    Running,
    Stopping,
    Closed,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    Native,
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeResourceKind {
    Tool,
    Skill,
    Mcp,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeResource {
    pub kind: NativeResourceKind,
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub configurable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeResourceCatalog {
    pub items: Vec<NativeResource>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Enforcement {
    Native,
    Coordinator,
    Advisory,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Capability {
    pub supported: bool,
    pub enforcement: Enforcement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarnessCapabilities {
    pub prompt: Capability,
    pub resume: Capability,
    pub models: Capability,
    pub approvals: Capability,
    pub instructions: Capability,
    pub tool_policy: Capability,
    pub native_subagents: Capability,
}

/// Additive host-private composer contract; absence never implies support.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComposerCapabilities {
    pub steer: bool,
    pub compact: bool,
    /// The harness protocol and the current model accept image input.
    #[serde(default)]
    pub images: bool,
}

/// One image of a prompt: sniffed bytes, base64-encoded for the bridge frame.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptImage {
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub mime_type: String,
    pub data: String,
}

impl fmt::Debug for ComposerCatalog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComposerCatalog")
            .field("commands", &self.commands.len())
            .field("skills", &self.skills.len())
            .finish()
    }
}

/// Where a native slash command comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeCommandSource {
    Command,
    Extension,
    Prompt,
    Skill,
}

/// A slash command the harness runs itself when a message starts with
/// `/<name>`. PiUI only inserts the text; it never executes the command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeCommandEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub source: NativeCommandSource,
}

/// A skill the harness resolves from its own mention syntax (`mention`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSkillEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub mention: String,
}

/// Native `/` commands and `$` skills of a live session (`composerCatalog`).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComposerCatalog {
    #[serde(default)]
    pub commands: Vec<NativeCommandEntry>,
    #[serde(default)]
    pub skills: Vec<NativeSkillEntry>,
}

/// Most commands and skills one catalog keeps.
pub const MAX_COMPOSER_CATALOG_ENTRIES: usize = 500;
const MAX_COMPOSER_NAME_CHARS: usize = 160;
const MAX_COMPOSER_DESCRIPTION_CHARS: usize = 300;
const MAX_COMPOSER_HINT_CHARS: usize = 120;

fn valid_composer_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_COMPOSER_NAME_CHARS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

/// Stands in for the slash of a one-segment `/command` token during path
/// redaction, which would otherwise read it as an absolute POSIX path.
const SLASH_COMMAND_SENTINEL: char = '\u{fdd0}';

fn protect_slash_command(word: &str) -> String {
    let body = word.trim_start_matches(['(', '`', '"', '\'']);
    let prefix = &word[..word.len() - body.len()];
    match body.strip_prefix('/') {
        Some(rest) if !rest.is_empty() && !rest.contains(['/', '\\']) => {
            format!("{prefix}{SLASH_COMMAND_SENTINEL}{rest}")
        }
        _ => word.to_owned(),
    }
}

/// One bounded display line: controls removed, absolute paths redacted,
/// longer text cut at a character boundary with an ellipsis. One-segment
/// `/command` mentions stay readable.
fn composer_line(value: Option<String>, max_chars: usize) -> Option<String> {
    let value = value?;
    let line = value
        .split_whitespace()
        .map(protect_slash_command)
        .collect::<Vec<_>>()
        .join(" ");
    let cut = if line.chars().count() > max_chars {
        let mut cut = line.chars().take(max_chars - 1).collect::<String>();
        cut.push('…');
        cut
    } else {
        line
    };
    crate::extension_ui::sanitize_single_line(&cut, max_chars * 2)
        .map(|line| line.replace(SLASH_COMMAND_SENTINEL, "/"))
        .filter(|line| !line.trim().is_empty())
}

impl ComposerCatalog {
    /// Keeps only well-formed, distinct entries within the catalog bounds.
    /// Names that appear twice are dropped entirely: PiUI never guesses which
    /// of two same-name native commands the harness would run.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let mut counts = HashMap::<String, usize>::new();
        for command in &self.commands {
            *counts.entry(command.name.clone()).or_default() += 1;
        }
        let commands = self
            .commands
            .into_iter()
            .filter(|command| {
                valid_composer_name(&command.name) && counts.get(&command.name) == Some(&1)
            })
            .take(MAX_COMPOSER_CATALOG_ENTRIES)
            .map(|command| NativeCommandEntry {
                description: composer_line(command.description, MAX_COMPOSER_DESCRIPTION_CHARS),
                hint: composer_line(command.hint, MAX_COMPOSER_HINT_CHARS),
                ..command
            })
            .collect();
        let mut seen = HashSet::new();
        let skills = self
            .skills
            .into_iter()
            .filter(|skill| {
                let mut mention = skill.mention.chars();
                valid_composer_name(&skill.name)
                    && matches!(mention.next(), Some('$' | '/'))
                    && valid_composer_name(mention.as_str())
                    && seen.insert(skill.name.clone())
            })
            .take(MAX_COMPOSER_CATALOG_ENTRIES)
            .map(|skill| NativeSkillEntry {
                description: composer_line(skill.description, MAX_COMPOSER_DESCRIPTION_CHARS),
                ..skill
            })
            .collect();
        Self { commands, skills }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_levels: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeCatalogModel {
    pub id: String,
    pub provider: Option<String>,
    pub name: String,
    pub thinking_levels: Option<Vec<String>>,
    pub supports_fast: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Custom,
    Error,
    Compaction,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockStatus {
    Complete,
    Streaming,
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeBlock {
    pub id: String,
    pub kind: BlockKind,
    pub label: String,
    pub status: BlockStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapsible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalDecision {
    ApproveOnce,
    ApproveSession,
    Deny,
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalKind {
    Command,
    FileChange,
    Permission,
    Input,
}

/// One choice of a native select-style request. The id is adapter-owned and
/// opaque; the host answers with it through the `text` of `respond`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalOption {
    pub id: String,
    pub label: String,
}

/// Native text formats of a form text field (MCP elicitation string formats).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalTextFormat {
    Email,
    Uri,
    Date,
    DateTime,
}

/// One primitive field of a native form request (a Codex MCP elicitation).
/// Ids are adapter-owned and opaque; the adapter maps them back to the exact
/// native property names and choice values when it answers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ApprovalField {
    Text {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<ApprovalTextFormat>,
    },
    Number {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
        integer: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<serde_json::Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minimum: Option<serde_json::Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        maximum: Option<serde_json::Number>,
    },
    Boolean {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    /// A single choice; `default` names one option id.
    Choice {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        options: Vec<ApprovalOption>,
    },
}

/// What a form request asked for that PiUI cannot show.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalFormLimitation {
    /// Optional values PiUI cannot show are left empty on accept.
    OptionalFieldsOmitted,
    /// A required value cannot be shown, so the request can only be declined.
    InputUnsupported,
}

/// A native form request (a Codex MCP elicitation). `approve-once` answers
/// with `text` set to a JSON object of field id -> value; the adapter
/// validates every value and rejects anything else while the request stays
/// pending.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalForm {
    /// One-line display name of the MCP server that asked (native text).
    pub server: String,
    pub fields: Vec<ApprovalField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limitation: Option<ApprovalFormLimitation>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeApproval {
    pub id: String,
    pub kind: ApprovalKind,
    pub title: String,
    pub description: String,
    pub decisions: Vec<ApprovalDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ApprovalOption>>,
    /// Initial answer text, e.g. a Pi `editor` dialog's prefill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    /// The harness resolves the request itself after this many milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// A native form request (Codex MCP elicitation); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<ApprovalForm>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    pub native_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_path: Option<String>,
    /// Native persistence truth when reported by the adapter. `None` is
    /// conservatively unknown for compatibility with older private bridges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized: Option<bool>,
    pub title: String,
    pub status: SessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<WorkspaceModel>,
    pub blocks: Vec<NativeBlock>,
    pub approvals: Vec<NativeApproval>,
    pub capabilities: HarnessCapabilities,
    pub models: Vec<WorkspaceModel>,
    /// Session modes the agent advertises (ACP). Additive: other adapters
    /// never report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<NativeSessionModes>,
    /// Additive; only adapters that track native tasks report it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<NativeTask>,
}

/// One unit of work the native agent runs beside its turn: a subagent or a
/// shell command. Every text is one bounded line; the id is adapter-opaque.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTask {
    pub id: String,
    pub kind: NativeTaskKind,
    pub title: String,
    pub status: NativeTaskStatus,
    pub background: bool,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_uses: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_id: Option<String>,
}

/// What kind of work a native task is; `Task` is the generic fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeTaskKind {
    Agent,
    Command,
    Task,
}

/// How a native task stands; anything but `Running` is final.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeTaskStatus {
    Running,
    Completed,
    Failed,
    Stopped,
}

/// One agent-defined session mode (ACP `session/set_mode` or a `mode`
/// config option). Names and descriptions are the agent's own text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSessionMode {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSessionModes {
    pub current: String,
    pub available: Vec<NativeSessionMode>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PromptMode {
    Prompt,
    Steer,
    FollowUp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CoordinatorOperation {
    Roster,
    Send {
        recipient_member_id: String,
        body: String,
    },
    Observe {
        target_member_id: String,
    },
    Wait {
        target_member_id: String,
    },
    Spawn {
        step_id: String,
    },
    SpawnAgent {
        profile_id: String,
        name: String,
        instructions: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum CoordinatorResponse {
    Success(Value),
    Failure { code: String, message: String },
}

/// A host tool one session receives beside (and independent of) the
/// managed-run coordinator. Enabling one never changes coordination or
/// native subagent policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostTool {
    /// The project board tool (`BoardToolOperationV1`, contracts/board-v1.ts).
    Board,
    /// The Fusion lead's tool (`SidekickToolOperationV1`, contracts/fusion-v1.ts).
    Sidekick,
    /// Linked chats (`SessionsToolOperationV1`, contracts/session-links-v1.ts).
    Sessions,
    /// User-approved ordinary form input in a host-owned site tab.
    BrowserForm,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserFormField {
    GivenName,
    FamilyName,
    Organization,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum BrowserFormOperation {
    Open {
        url: String,
        field: BrowserFormField,
        value: String,
    },
    Fill,
}

/// Who asked for one `sidekick` call, added by the bridge
/// (`SidekickCallIdentityV1`): the bridge generation, its call counter, the
/// native call id when the harness gives one, and the operation hash.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidekickCallIdentity {
    pub epoch: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_ref: Option<String>,
    pub op_hash: String,
}

/// Board card status (`CardStatusV1`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardCardStatus {
    Backlog,
    Todo,
    InProgress,
    InReview,
    Blocked,
    Done,
    Cancelled,
}

/// The only statuses a card may be created in.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardInitialStatus {
    Backlog,
    Todo,
}

/// Board card priority (`CardPriorityV1`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardCardPriority {
    Urgent,
    High,
    Normal,
    Low,
}

/// One agent board tool call, mirroring `BoardToolOperationV1` exactly. The
/// bridge already checked key sets, types and length caps; the host checks
/// again and derives actor and scope from the session binding, never from
/// these fields.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BoardToolOperation {
    Context {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
    },
    Search {
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_closed: Option<bool>,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<BoardCardStatus>,
    },
    Get {
        card: u64,
    },
    Create {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<BoardCardPriority>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        labels: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<BoardInitialStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm_new: Option<bool>,
    },
    Update {
        card: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<BoardCardPriority>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        labels: Option<Vec<String>>,
    },
    Move {
        card: u64,
        to: BoardCardStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Comment {
        card: u64,
        body: String,
    },
    Claim {
        card: u64,
    },
    Release {
        card: u64,
    },
    Link {
        card: u64,
    },
    Roster {},
    Assign {
        card: u64,
        handle: String,
    },
    Handoff {
        handle: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<BoardCardPriority>,
    },
}

/// A non-fatal adapter notice. The session keeps running; the host shows the
/// matching fixed text (for example "Board tools unavailable in this chat").
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeNoticeCode {
    /// The harness (or this agent) cannot receive the board tool.
    UnsupportedBoardTool,
    /// A resumed Codex thread was started without the board tool and cannot
    /// gain dynamic tools after `thread/start`.
    UnsupportedBoardToolResume,
    /// The harness (or this agent) cannot receive the Fusion `sidekick` tool.
    UnsupportedSidekickTool,
    /// A resumed Codex thread was started without the `sidekick` tool.
    UnsupportedSidekickToolResume,
    /// The harness (or this agent) cannot receive the linked-chat `sessions` tool.
    UnsupportedSessionsTool,
    /// A resumed Codex thread was started without the `sessions` tool.
    UnsupportedSessionsToolResume,
    /// Host-decided: the settings remembered for a reopened chat could not be
    /// re-applied; the chat runs with the harness's own settings.
    SettingsNotRestored,
    /// Host-decided: the settings a person just confirmed could not be saved,
    /// so after a restart the chat runs with the harness's own settings.
    SettingsNotRemembered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TurnOutcome {
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NativeEvent {
    Usage {
        usage: crate::workspace_usage::NativeUsage,
    },
    Block {
        block: NativeBlock,
    },
    TextDelta {
        block_id: String,
        text: String,
    },
    Status {
        status: SessionStatus,
    },
    Approval {
        approval: NativeApproval,
    },
    ApprovalResolved {
        request_id: String,
    },
    Binding {
        native_id: String,
        #[serde(default)]
        native_path: Option<String>,
    },
    TurnCompleted {
        outcome: TurnOutcome,
    },
    CoordinatorRequest {
        request_id: String,
        operation: CoordinatorOperation,
    },
    /// An agent board tool call. Answer exactly once with
    /// [`NativeRuntime::board_response`]; the actor and board come from the
    /// emitting runtime's session binding, never from `operation`.
    BoardRequest {
        request_id: String,
        operation: BoardToolOperation,
    },
    /// An agent's linked-chat tool call, shape-checked by the bridge and parsed
    /// again by the broker. The caller is the emitting session, never a field
    /// of `operation`. Answer with [`NativeRuntime::sessions_response`].
    SessionsRequest {
        request_id: String,
        operation: Map<String, Value>,
    },
    /// The emitting live session owns this request. The operation carries no
    /// session, tab, selector, script, or browser protocol authority.
    BrowserFormRequest {
        request_id: String,
        operation: BrowserFormOperation,
    },
    BrowserFormCancel {
        request_id: String,
    },
    /// A Fusion lead's `sidekick` tool call (shape-checked by the bridge;
    /// the host parses it again). Answer exactly once with
    /// [`NativeRuntime::sidekick_response`]; the lead comes from the emitting
    /// runtime's session binding, never from `operation`.
    SidekickRequest {
        request_id: String,
        operation: Map<String, Value>,
        identity: SidekickCallIdentity,
    },
    /// A non-fatal notice; the session keeps running.
    Notice {
        code: NativeNoticeCode,
    },
    /// The whole new task list of the session (replaces the previous one).
    Tasks {
        tasks: Vec<NativeTask>,
    },
    /// An older part of the conversation, read after the chat opened (Codex
    /// history pages, `bridge/CONTRACT.md` "History pages"). The blocks, oldest
    /// first, go before every block already shown; one that is already shown is
    /// kept as it is. Each event is one bounded frame, so no history size
    /// reaches the frame cap.
    HistoryPage {
        blocks: Vec<NativeBlock>,
    },
    /// A fire-and-forget extension UI request (Pi `notify`, `setStatus`,
    /// `setWidget`, `setTitle`, `set_editor_text`, or an unknown method).
    /// The bridge forwards only known presentation fields; the host projects
    /// it with [`crate::extension_ui::project_surface_request`] before any
    /// value can reach a WebView.
    ExtensionUi {
        request: Map<String, Value>,
    },
    /// A file a tool block wrote, read, generated or returned (additive bridge
    /// event, `bridge/CONTRACT.md` "File events"). The host turns it into a
    /// typed [`crate::chat_file::ChatFileEvent`] with
    /// [`NativeChatFile::into_event`](crate::chat_file::NativeChatFile::into_event)
    /// for the session it is delivered for. The payload parses leniently: a bad
    /// frame is dropped there and never ends the runtime.
    File(crate::chat_file::NativeChatFile),
    Error {
        message: String,
    },
}

/// A stdio MCP server one session receives (a plugin's `mcpServers` entry the
/// person offered to chats): the harness starts `command args` itself, inside
/// the session's containment. Never written to the user's configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMcpServer {
    /// `[a-z0-9_-]{1,64}`, unique in the session.
    pub name: String,
    /// An absolute executable (Node.js).
    pub command: PathBuf,
    pub args: Vec<String>,
}

/// Most plugin MCP servers one session receives.
pub const MAX_SESSION_MCP_SERVERS: usize = 16;

/// A host-private native fork performed before the new chat's first turn.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeFork {
    pub native_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_block_id: Option<String>,
}

/// Host-only metadata about a saved conversation. Native references stay off the WebView.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSessionCandidate {
    pub native_id: String,
    pub cwd: PathBuf,
    pub native_path: Option<PathBuf>,
    pub source: NativeSessionSource,
    pub title: Option<String>,
    pub updated_at: Option<String>,
    pub identity: Option<String>,
    #[serde(default)]
    pub busy: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NativeSessionSource {
    Cli,
    Desktop,
    SharedLocal,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSessionPage {
    pub sessions: Vec<NativeSessionCandidate>,
    pub cursor: Option<String>,
    pub profile: Option<String>,
}

/// Exact host-owned native session configuration. It is never serialized to a
/// WebView and its Debug output omits paths, instructions and native ids.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeRuntimeConfig {
    pub harness: HarnessKind,
    pub cwd: PathBuf,
    pub session_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<NativeFork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<WorkspaceModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    pub base_instructions: Option<String>,
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_rules: Option<serde_json::Value>,
    pub permission_mode: PermissionMode,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub network_access: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_subagents: Option<bool>,
    /// `Some(false)`: the harness must not run work past the end of a turn
    /// (Claude Code background Bash and agents, Codex background terminals).
    /// A Fusion sidekick's round ends with its turn (ADR-076); a bridge that
    /// cannot prove the switch refuses the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_tasks: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_socket: Option<String>,
    /// Verified native package root. Required for the Prime SDK adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_root: Option<PathBuf>,
    /// Native auth/settings/resource directory chosen by the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_dir: Option<PathBuf>,
    /// Interpreter resolved by Prime's native environment API, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel_python: Option<PathBuf>,
    /// Enables the authenticated host coordinator tool for managed runs only.
    #[serde(default)]
    pub coordination: bool,
    /// Plugin MCP servers for an ordinary chat of a harness that
    /// [`HarnessKind::accepts_session_mcp`]; empty everywhere else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugin_mcp_servers: Vec<SessionMcpServer>,
    /// Host tools for this session (board, Fusion and linked chats), independent of
    /// `coordination`: they never disable native subagents. A harness that
    /// cannot take one starts without it and emits [`NativeEvent::Notice`]
    /// (see [`HarnessKind::supports_board_tool`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_tools: Vec<HostTool>,
    /// Launch data of a `nano` session (agent directory, guard extension and
    /// relay key), filled by the host before a start. A Nano start without it
    /// is refused with [`NativeRuntimeError::NanoNotReady`]; any other harness
    /// with it set is an invalid configuration, so the key reaches only the
    /// Nano lane of the bridge. The relay key is a secret: it serializes into
    /// the bridge `initialize` frame only and is redacted from `Debug`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nano: Option<NanoRuntimeLaunch>,
}

impl NativeRuntimeConfig {
    /// The configuration as a native process may see it. Windows `canonicalize`
    /// yields verbatim `\\?\` paths: the working directory, the session and
    /// agent directories and the native session file all reach the bridge, the
    /// agent and the tools it runs, where such a path breaks MSBuild, .NET and
    /// Node. Every path field is respelled plainly; host-side containment and
    /// trust checks keep their own canonical copy of the path.
    fn with_process_paths(mut self) -> Self {
        let plain = |path: &mut PathBuf| *path = process_directory(path);
        plain(&mut self.cwd);
        plain(&mut self.session_dir);
        for path in [
            &mut self.native_path,
            &mut self.package_root,
            &mut self.agent_dir,
            &mut self.kernel_python,
        ]
        .into_iter()
        .flatten()
        {
            plain(path);
        }
        if let Some(path) = self
            .fork
            .as_mut()
            .and_then(|fork| fork.native_path.as_mut())
        {
            plain(path);
        }
        if let Some(nano) = self.nano.as_mut() {
            plain(&mut nano.agent_dir);
            plain(&mut nano.bundle_cache_dir);
            if let Some(path) = nano.guard_extension.as_mut() {
                plain(path);
            }
        }
        self
    }
}

impl fmt::Debug for NativeRuntimeConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeRuntimeConfig")
            .field("harness", &self.harness)
            .field("has_native_id", &self.native_id.is_some())
            .field("has_native_path", &self.native_path.is_some())
            .field("has_fork", &self.fork.is_some())
            .field("has_title", &self.title.is_some())
            .field("has_model", &self.model.is_some())
            .field("has_thinking_level", &self.thinking_level.is_some())
            .field("has_instructions", &self.instructions.is_some())
            .field("permission_mode", &self.permission_mode)
            .field("network_access", &self.network_access)
            .field("has_tool_policy", &self.allowed_tools.is_some())
            .field("native_subagents", &self.native_subagents)
            .field("background_tasks", &self.background_tasks)
            .field("has_daemon_socket", &self.daemon_socket.is_some())
            .field("has_package_root", &self.package_root.is_some())
            .field("has_agent_dir", &self.agent_dir.is_some())
            .field("has_kernel_python", &self.kernel_python.is_some())
            .field("coordination", &self.coordination)
            .field("plugin_mcp_servers", &self.plugin_mcp_servers.len())
            .field("host_tools", &self.host_tools)
            .field("has_nano", &self.nano.is_some())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessAvailability {
    Available,
    Unavailable,
    Unverified,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeHarnessSummary {
    pub kind: HarnessKind,
    pub name: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub status: HarnessAvailability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The detected executable or entry script, for Settings only. It is not
    /// part of the workspace catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<PathBuf>,
    /// How the admitted version relates to the tested range: `verified`, or
    /// `newer` (launchable, shown as "Newer than tested"). Absent for an
    /// adapter without a version range and for a version that is not admitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_status: Option<NativeVersionStatus>,
}

/// The versions each built-in adapter was tested with, for display. A newer
/// installed version still launches (`NativeHarnessSummary::version_status`);
/// the enforced minimum of each adapter is the first version listed.
#[must_use]
pub const fn builtin_verified_versions(kind: HarnessKind) -> Option<&'static str> {
    match kind {
        HarnessKind::Codex => Some("0.147.0 and newer"),
        HarnessKind::ClaudeCode => Some("2.1.0 and newer"),
        HarnessKind::PrimeAgent => Some("0.9.2 and newer"),
        HarnessKind::Hermes => Some("0.21.0 and newer"),
        HarnessKind::Nano => Some("1.4.0 and newer"),
        HarnessKind::Pi | HarnessKind::Acp(_) => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BridgeFailureCode {
    NativeThreadBusy,
    TurnActive,
    NoActiveTurn,
    UnsupportedMethod,
    UnsupportedPolicy,
    InvalidRequest,
    InvalidResponse,
    StaleApproval,
    RuntimeUnavailable,
    NativeCommandRejected,
    AlreadyInitialized,
    NotInitialized,
    NotRunning,
    /// The installed harness speaks a protocol or version PiUI does not
    /// implement (a rejected or malformed startup handshake). Show
    /// [`INCOMPATIBLE_HARNESS_MESSAGE`]; the native text is never surfaced.
    Incompatible,
    /// The native login is not the user's Claude subscription (Claude Code
    /// only): signed out, an API key, a cloud provider or a bearer token.
    SubscriptionRequired,
    /// The Codex app server requires a sign-in to list this account's sessions.
    CodexSignInRequired,
    /// The harness or its current model does not accept an input kind of the
    /// prompt (images). Nothing was sent.
    UnsupportedInput,
    /// This harness cannot create the requested native history branch.
    BranchUnsupported,
    /// The requested source message is no longer available to fork from.
    BranchPointNotFound,
    /// The request reached the native harness, but its outcome is unknown (a
    /// lost acknowledgement, the harness exited before answering, an answer
    /// without the started turn): it may be running. Never a refusal
    /// (`native-outcome-unknown`, CONTRACT.md, ADR-076).
    OutcomeUnknown,
    OperationFailed,
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum NativeRuntimeError {
    #[error("The Node runtime is unavailable")]
    NodeUnavailable,
    #[error("The selected native harness is unavailable")]
    HarnessUnavailable,
    #[error("The native runtime configuration is invalid")]
    InvalidConfiguration,
    #[error("The native bridge source is too large")]
    BridgeSourceTooLarge,
    #[error("Could not spawn the native runtime")]
    Spawn,
    #[error("Native runtime process containment is unavailable")]
    Containment,
    #[error("The native bridge protocol failed")]
    Protocol,
    #[error("The native bridge request timed out")]
    Timeout,
    #[error("The native runtime is not running")]
    NotRunning,
    #[error("The native runtime exited unexpectedly")]
    UnexpectedExit,
    #[error("The native runtime response channel closed")]
    Channel,
    #[error("The native runtime rejected the request: {0:?}")]
    Bridge(BridgeFailureCode),
    /// An ACP agent refused to create or load a session until the user signs
    /// in through the agent's own flow. `methods` are the agent's advertised
    /// sign-in method names (bounded plain text); PiUI never authenticates.
    #[error("The agent requires sign-in")]
    AgentSignInRequired { methods: Vec<String> },
    /// A Nano start without host launch data (no signed-in Nano account, no
    /// relay): refused before anything is spawned. The host maps it to the
    /// workspace error code `NANO_SIGN_IN_REQUIRED`.
    #[error("Nano is not ready: sign in to your Nano account")]
    NanoNotReady,
    #[error("The bundled Nano runtime could not be verified or prepared")]
    NanoRuntimeUnavailable,
    /// Catalog-only spawns are never used for Nano: the host serves the Nano
    /// model catalog itself from the account's entitled modes, so no Pi
    /// process is started to discover models.
    #[error("The Nano catalog is served by the host")]
    NanoCatalogHostServed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InitializeConfig<'a> {
    #[serde(flatten)]
    config: &'a NativeRuntimeConfig,
    runtime_program: String,
    runtime_args: Vec<String>,
    pool_host: bool,
    catalog_only: bool,
    /// Descriptor data the generic ACP adapter needs: identity, display name
    /// and restriction overrides. Never the command line or environment.
    #[serde(skip_serializing_if = "Option::is_none")]
    acp: Option<AcpBridgeConfig<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AcpBridgeConfig<'a> {
    id: &'a str,
    display_name: &'a str,
    disable: AcpBridgeDisable,
    /// The Nano source's provider and entitled modes. Never its key or URL:
    /// those travel only in the bridge process environment.
    #[serde(skip_serializing_if = "Option::is_none")]
    nano: Option<AcpBridgeNano<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AcpBridgeNano<'a> {
    provider: &'static str,
    modes: Vec<AcpBridgeNanoMode<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AcpBridgeNanoMode<'a> {
    id: &'a str,
    name: &'a str,
}

/// Features a descriptor switched off (restrictions only).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AcpBridgeDisable {
    load_session: bool,
    models: bool,
    modes: bool,
    mcp_http: bool,
}

impl<'a> AcpBridgeConfig<'a> {
    fn from_launch(launch: &'a AcpLaunch) -> Self {
        let off = |value: Option<bool>| value == Some(false);
        Self {
            id: launch.agent.as_str(),
            display_name: &launch.display_name,
            disable: AcpBridgeDisable {
                load_session: off(launch.capabilities.load_session),
                models: off(launch.capabilities.models),
                modes: off(launch.capabilities.modes),
                mcp_http: off(launch.capabilities.mcp_http),
            },
            nano: launch.nano.as_ref().map(|source| AcpBridgeNano {
                provider: source.provider(),
                modes: source
                    .modes()
                    .iter()
                    .map(|mode| AcpBridgeNanoMode {
                        id: &mode.id,
                        name: &mode.name,
                    })
                    .collect(),
            }),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgeFrame {
    #[serde(default, rename = "sessionId")]
    session_id: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<BridgeError>,
    #[serde(default)]
    event: Option<NativeEvent>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgeError {
    code: String,
    #[allow(dead_code)]
    message: String,
    /// Optional adapter-built safe details (the runner bounds them).
    #[serde(default)]
    details: Option<Value>,
}

/// Maps a failure frame. Only an ACP sign-in refusal carries details: the
/// agent's sign-in method names, kept as bounded single-line text.
fn bridge_failure(error: BridgeError) -> NativeRuntimeError {
    if error.code == "acp-sign-in-required" {
        let methods = error
            .details
            .as_ref()
            .and_then(|details| details.get("authMethods"))
            .and_then(Value::as_array)
            .map(|methods| {
                methods
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|method| {
                        method
                            .chars()
                            .filter(|character| !character.is_control())
                            .take(80)
                            .collect::<String>()
                            .trim()
                            .to_owned()
                    })
                    .filter(|method| !method.is_empty())
                    .take(MAX_SIGN_IN_METHODS)
                    .collect()
            })
            .unwrap_or_default();
        return NativeRuntimeError::AgentSignInRequired { methods };
    }
    NativeRuntimeError::Bridge(map_bridge_failure(&error.code))
}

type SessionEventRoute = (mpsc::Sender<NativeEvent>, Arc<AtomicBool>);

struct RuntimeShared {
    session_events: Mutex<HashMap<String, SessionEventRoute>>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, NativeRuntimeError>>>>,
    timed_out: Mutex<HashSet<String>>,
    next_id: AtomicU64,
    accepting: Arc<AtomicBool>,
    shutting_down: AtomicBool,
    /// Host-owned value of this runtime ([`NativeRuntime::attach_lease`]).
    lease: StdMutex<LeaseSlot>,
}

/// The lease of one runtime: released (dropped) once, when the native side
/// ended terminally or the runtime is dropped, whichever comes first.
enum LeaseSlot {
    Empty,
    /// Kept only for its `Drop`.
    Held {
        _lease: Box<dyn std::any::Any + Send + Sync>,
    },
    /// The runtime already ended: a lease attached now is dropped at once.
    Released,
}

impl RuntimeShared {
    /// Drops the lease (outside the lock) and refuses any later one.
    fn release_lease(&self) {
        let released = {
            let mut slot = self
                .lease
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            std::mem::replace(&mut *slot, LeaseSlot::Released)
        };
        drop(released);
    }
}

struct RuntimeContainment {
    #[cfg(unix)]
    unix_group: StdMutex<Option<UnixProcessGroup>>,
    #[cfg(windows)]
    windows_job: StdMutex<Option<WindowsJob>>,
}

impl RuntimeContainment {
    fn terminate(&self) -> Result<(), NativeRuntimeError> {
        #[cfg(unix)]
        {
            let mut slot = self
                .unix_group
                .lock()
                .map_err(|_| NativeRuntimeError::Containment)?;
            if let Some(mut group) = slot.take() {
                let result = group
                    .force_terminate_tree()
                    .map_err(|_| NativeRuntimeError::Containment);
                group.discard_after_supervisor_cleanup();
                result?;
            }
        }
        #[cfg(windows)]
        {
            let mut slot = self
                .windows_job
                .lock()
                .map_err(|_| NativeRuntimeError::Containment)?;
            if let Some(mut job) = slot.take() {
                let terminated = job.force_terminate_tree();
                let closed = job.close();
                if terminated.is_err() || closed.is_err() {
                    return Err(NativeRuntimeError::Containment);
                }
            }
        }
        Ok(())
    }
}

impl Drop for RuntimeContainment {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

/// One owned native bridge and all descendants it creates.
pub struct NativeRuntime {
    pooled: Option<(Arc<NativeRuntime>, String)>,
    shared: Arc<RuntimeShared>,
    child: Mutex<Option<Child>>,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr: Mutex<Option<tokio::task::JoinHandle<()>>>,
    containment: Arc<RuntimeContainment>,
}

enum IsolatedLaunch<'a> {
    Acp(&'a AcpLaunch),
    PrimeNano(&'a PrimeNanoSource),
    CodexNano(&'a crate::codex_nano::CodexNanoSource),
}

impl NativeRuntime {
    /// Ties a host-owned value to this runtime. It is dropped when the
    /// runtime is dropped (after the process tree was terminated) or earlier,
    /// as soon as the native side ends terminally: the bridge reports a
    /// `failed` runtime status or the bridge process exits unexpectedly. The
    /// host uses it to release per-session resources (the Nano relay key)
    /// without tracking every close path. A second call keeps the first
    /// lease; a call after the runtime ended drops the new lease at once.
    pub fn attach_lease(&self, lease: Box<dyn std::any::Any + Send + Sync>) {
        let mut slot = self
            .shared
            .lease
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if matches!(*slot, LeaseSlot::Empty) {
            *slot = LeaseSlot::Held { _lease: lease };
            return;
        }
        drop(slot);
        drop(lease);
    }

    async fn spawn_pooled(
        config: NativeRuntimeConfig,
        node: PathBuf,
        launch: ResolvedHarnessLaunch,
        source: Vec<u8>,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        let config = config.with_process_paths();
        type PoolKey = (PathBuf, Option<std::ffi::OsString>);
        type Pools = Mutex<HashMap<PoolKey, Weak<NativeRuntime>>>;
        static POOLS: OnceLock<Pools> = OnceLock::new();
        let key = (config.cwd.clone(), std::env::var_os("CODEX_HOME"));
        let mut pools = POOLS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .await;
        pools.retain(|_, pool| pool.strong_count() > 0);
        let initialize = json!(InitializeConfig {
            config: &config,
            runtime_program: launch.program.to_string_lossy().into_owned(),
            runtime_args: launch.args.clone(),
            pool_host: false,
            catalog_only: false,
            acp: None,
        });
        let pool = if let Some(pool) = pools
            .get(&key)
            .and_then(Weak::upgrade)
            .filter(|pool| pool.shared.accepting.load(Ordering::Acquire))
        {
            pool
        } else {
            let (pool, _events) =
                Self::spawn_resolved(config.clone(), node, launch, source, true, false, None)
                    .await?;
            let pool = Arc::new(pool);
            pools.insert(key, Arc::downgrade(&pool));
            pool
        };
        drop(pools);
        let session_id = config.session_dir.to_string_lossy().into_owned();
        let (sender, receiver) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let mut events = NativeEventReceiver::from(receiver);
        let accepting = Arc::new(AtomicBool::new(true));
        pool.shared
            .session_events
            .lock()
            .await
            .insert(session_id.clone(), (sender, accepting.clone()));
        // If this start is dropped before it completes, its route stops
        // accepting: a late event of the abandoned session is discarded
        // instead of failing every session that shares the pool.
        let route = UnfinishedPooledRoute(Some(Arc::clone(&accepting)));
        // The shared-stdin request runs detached, so dropping this start can
        // never truncate a frame that the other pooled sessions depend on.
        let open = tokio::spawn({
            let pool = Arc::clone(&pool);
            let params = json!({"sessionId":session_id,"config":initialize});
            async move {
                pool.request("openSession", params, REQUEST_TIMEOUT, false)
                    .await
            }
        });
        // Events of this session routed during `openSession` (for example a
        // resumed history page) must be drained: the shared reader would
        // otherwise wait on them before it can route the response.
        let opened = events
            .buffer_while(open)
            .await
            .unwrap_or(Err(NativeRuntimeError::Channel));
        if let Err(error) = opened {
            pool.shared.session_events.lock().await.remove(&session_id);
            return Err(error);
        }
        route.complete();
        Ok((
            Self {
                pooled: Some((pool, session_id)),
                shared: Arc::new(RuntimeShared {
                    session_events: Mutex::new(HashMap::new()),
                    stdin: Mutex::new(None),
                    pending: Mutex::new(HashMap::new()),
                    timed_out: Mutex::new(HashSet::new()),
                    next_id: AtomicU64::new(1),
                    accepting,
                    shutting_down: AtomicBool::new(false),
                    lease: StdMutex::new(LeaseSlot::Empty),
                }),
                child: Mutex::new(None),
                reader: Mutex::new(None),
                stderr: Mutex::new(None),
                containment: Arc::new(RuntimeContainment {
                    #[cfg(unix)]
                    unix_group: StdMutex::new(None),
                    #[cfg(windows)]
                    windows_job: StdMutex::new(None),
                }),
            },
            events,
        ))
    }

    /// Starts one native runtime. Dropping the returned future before it
    /// completes terminates the partially started process tree and never
    /// affects another session.
    pub async fn spawn(
        config: NativeRuntimeConfig,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        // Before any package root is resolved, not only before the launch.
        settle_search_path().await?;
        let config = resolve_native_runtime_config(config)?;
        validate_config(&config)?;
        let (node, launch) = resolve_session_launch(&config).await?;
        let source = bridge_source(config.harness)?;
        let harness = config.harness;
        let spawned = if harness == HarnessKind::Codex && config.coordination {
            Self::spawn_pooled(config, node, launch, source).await
        } else {
            Self::spawn_resolved(config, node, launch, source, false, false, None).await
        };
        record_native_account(harness, spawned.as_ref().map(|_| ()));
        spawned
    }

    /// Starts the same contained Nano bridge against the locally selected
    /// standalone Nano Harness installation. No global harness is resolved.
    pub async fn spawn_installed_nano(
        config: NativeRuntimeConfig,
        node: &Path,
        cli: &Path,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        if config.harness != HarnessKind::Nano || config.native_path.is_none() {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        validate_config(&config)?;
        let (node, cli) = crate::work_checkpoint::installed_nano_paths(node, cli)
            .map_err(|_| NativeRuntimeError::NanoRuntimeUnavailable)?;
        let node = process_directory(&node);
        let cli = process_directory(&cli)
            .into_os_string()
            .into_string()
            .map_err(|_| NativeRuntimeError::NanoRuntimeUnavailable)?;
        let launch = ResolvedHarnessLaunch {
            program: node.clone(),
            args: vec![cli, "embedded".into()],
            version: None,
        };
        let source = bridge_source(HarnessKind::Nano)?;
        Self::spawn_resolved(config, node, launch, source, false, false, None).await
    }

    /// Starts verified Prime on the host's isolated Nano provider. The lease
    /// travels only in this bridge process's environment, then in its registry.
    pub async fn spawn_prime_nano(
        mut config: NativeRuntimeConfig,
        source: PrimeNanoSource,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        if !cfg!(windows)
            || config.harness != HarnessKind::PrimeAgent
            || !config.model.as_ref().is_some_and(|model| {
                model.provider.as_deref() == Some(prime_nano::PROVIDER)
                    && source.has_mode(&model.id)
            })
        {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        if !valid_prime_nano_options(&config) {
            return Err(NativeRuntimeError::Bridge(
                BridgeFailureCode::UnsupportedPolicy,
            ));
        }
        config.agent_dir = Some(source.home().join("agent"));
        let config = resolve_native_runtime_config(config)?;
        let (node, launch) = resolve_session_launch(&config).await?;
        if launch.version.as_deref() != Some(prime_nano::VERSION) {
            return Err(NativeRuntimeError::HarnessUnavailable);
        }
        validate_config(&config)?;
        std::fs::create_dir_all(source.home().join("tmp"))
            .map_err(|_| NativeRuntimeError::Spawn)?;
        let bridge = bridge_source(config.harness)?;
        Self::spawn_resolved(
            config,
            node,
            launch,
            bridge,
            false,
            false,
            Some(IsolatedLaunch::PrimeNano(&source)),
        )
        .await
    }

    /// Starts a standalone app-server without sharing the native user's home or pool.
    pub async fn spawn_codex_nano(
        config: NativeRuntimeConfig,
        source: crate::codex_nano::CodexNanoSource,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        if config.harness != HarnessKind::Codex
            || config.coordination
            || config.native_subagents == Some(true)
            || config.service_tier.is_some()
            || config.thinking_level.is_some()
            || config
                .resource_rules
                .as_ref()
                .is_some_and(|rules| rules.as_array().is_none_or(|items| !items.is_empty()))
            || !config.plugin_mcp_servers.is_empty()
            || !config.host_tools.is_empty()
            || !config.model.as_ref().is_some_and(|model| {
                model.provider.as_deref() == Some(crate::codex_nano::PROVIDER)
                    && source.has_mode(&model.id)
            })
        {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        validate_config(&config)?;
        let node = resolve_node()?;
        let launch = tokio::task::spawn_blocking(resolve_codex_nano_launch)
            .await
            .map_err(|_| NativeRuntimeError::Spawn)??;
        std::fs::create_dir_all(source.home()).map_err(|_| NativeRuntimeError::Spawn)?;
        let bridge = bridge_source(config.harness)?;
        Self::spawn_resolved(
            config,
            node,
            launch,
            bridge,
            false,
            false,
            Some(IsolatedLaunch::CodexNano(&source)),
        )
        .await
    }

    /// Starts an ACP agent from a host-resolved descriptor launch. The bridge
    /// and the agent receive only the base environment plus the launch's
    /// allowlisted names, the program starts without a shell, and the whole
    /// tree is contained like every other runtime.
    pub async fn spawn_acp(
        config: NativeRuntimeConfig,
        launch: AcpLaunch,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        if config.harness != HarnessKind::Acp(launch.agent) || !launch.command.program.is_absolute()
        {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        // Match an explicit Nano source to its agent and selected entitlement.
        let model_provider = config
            .model
            .as_ref()
            .and_then(|model| model.provider.as_deref());
        let source_matches = match &launch.nano {
            Some(source) => {
                source.agent() == launch.agent.as_str()
                    && model_provider == Some(source.provider())
                    && config
                        .model
                        .as_ref()
                        .is_some_and(|model| source.modes().iter().any(|mode| mode.id == model.id))
            }
            None => model_provider != Some(crate::acp_nano::GOOSE_NANO_SOURCE_PROVIDER),
        };
        if !source_matches {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        validate_config(&config)?;
        let node = resolve_node()?;
        let source = bridge_source(config.harness)?;
        let resolved = ResolvedHarnessLaunch {
            program: launch.command.program.clone(),
            args: launch
                .nano
                .as_ref()
                .and_then(crate::acp_nano::AcpNanoSource::args)
                .map_or_else(
                    || launch.command.args.clone(),
                    |args| args.iter().map(ToString::to_string).collect(),
                ),
            version: None,
        };
        Self::spawn_resolved(
            config,
            node,
            resolved,
            source,
            false,
            false,
            Some(IsolatedLaunch::Acp(&launch)),
        )
        .await
    }

    pub async fn spawn_catalog(
        config: NativeRuntimeConfig,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        // The host serves the Nano catalog from the account's entitled modes;
        // a catalog probe never starts Pi (and never carries a relay key).
        if config.harness == HarnessKind::Nano {
            return Err(NativeRuntimeError::NanoCatalogHostServed);
        }
        settle_search_path().await?;
        let config = resolve_native_runtime_config(config)?;
        validate_config(&config)?;
        let node = resolve_node()?;
        let launch = resolve_harness_launch_for_config(&config)?;
        let source = bridge_source(config.harness)?;
        let harness = config.harness;
        let spawned = Self::spawn_resolved(config, node, launch, source, false, true, None).await;
        record_native_account(harness, spawned.as_ref().map(|_| ()));
        spawned
    }

    /// Starts a contained metadata-only adapter. No native conversation is opened.
    pub async fn spawn_native_session_discovery(
        config: NativeRuntimeConfig,
        acp: Option<AcpLaunch>,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        if !matches!(config.harness, HarnessKind::ClaudeCode | HarnessKind::Codex)
            && !config
                .harness
                .acp_agent()
                .is_some_and(|agent| agent.as_str() == "antigravity")
        {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        let acp = match (config.harness.acp_agent(), acp) {
            (None, None) => None,
            (Some(agent), Some(launch)) if launch.agent == agent && launch.nano.is_none() => {
                Some(launch)
            }
            _ => return Err(NativeRuntimeError::InvalidConfiguration),
        };
        settle_search_path().await?;
        validate_config(&config)?;
        let node = resolve_node()?;
        let source = if config.harness == HarnessKind::ClaudeCode {
            format!("{CLAUDE_SOURCE}\nglobalThis.__PIUI_BRIDGE_FACTORY__=(config,...args)=>createClaudeAdapter({{...config,nativeSessionDiscovery:true}},...args);\n{RUNNER_SOURCE}").into_bytes()
        } else {
            bridge_source(config.harness)?
        };
        let launch = match &acp {
            Some(acp) => ResolvedHarnessLaunch {
                program: acp.command.program.clone(),
                args: acp.command.args.clone(),
                version: None,
            },
            None => resolve_harness_launch_for_config(&config)?,
        };
        Self::spawn_resolved(
            config,
            node,
            launch,
            source,
            false,
            true,
            acp.as_ref().map(IsolatedLaunch::Acp),
        )
        .await
    }

    async fn spawn_resolved(
        config: NativeRuntimeConfig,
        node: PathBuf,
        launch: ResolvedHarnessLaunch,
        source: Vec<u8>,
        pool_host: bool,
        catalog_only: bool,
        isolated: Option<IsolatedLaunch<'_>>,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        let config = config.with_process_paths();
        let source_len =
            u32::try_from(source.len()).map_err(|_| NativeRuntimeError::BridgeSourceTooLarge)?;
        #[cfg(windows)]
        let mut windows_job = WindowsJob::new().map_err(|_| NativeRuntimeError::Containment)?;

        let acp = match isolated {
            Some(IsolatedLaunch::Acp(launch)) => Some(launch),
            _ => None,
        };
        // A Nano-source start passes no descriptor name (API keys, proxies, a
        // configuration path): its exact environment is the source's.
        let environment = acp.map(|launch| {
            if launch.nano.is_some() {
                &[][..]
            } else {
                launch.environment.as_slice()
            }
        });
        let mut bridge = bridge_command(&node, &config, environment);
        if let Some(source) = acp.and_then(|launch| launch.nano.as_ref()) {
            for (name, value) in source.environment() {
                bridge.env(name, value);
            }
        }
        if let Some(IsolatedLaunch::PrimeNano(source)) = isolated {
            prime_nano_environment(&mut bridge, source);
        }
        if let Some(IsolatedLaunch::CodexNano(source)) = isolated {
            let host = crate::search_path::host_environment();
            bridge
                .env_clear()
                .envs(crate::nano::nano_bridge_environment(&host, cfg!(windows)))
                .env(
                    crate::codex_nano::SOURCE_ENV,
                    source
                        .bridge_environment()
                        .map_err(|_| NativeRuntimeError::InvalidConfiguration)?,
                );
        }
        let mut command = Command::from(bridge);
        command.kill_on_drop(false);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|_| NativeRuntimeError::Spawn)?;

        #[cfg(windows)]
        {
            let assignment = child
                .id()
                .and_then(|pid| ProcessId::new(pid).ok())
                .and_then(|pid| {
                    windows_job
                        .assign_before_resume(SuspendedProcess::from_created_suspended(pid))
                        .ok()
                });
            let Some(assignment) = assignment else {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(NativeRuntimeError::Containment);
            };
            if windows_job.resume_assigned(assignment).is_err() {
                let _ = windows_job.force_terminate_tree();
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(NativeRuntimeError::Containment);
            }
        }

        #[cfg(unix)]
        let unix_group = {
            let id = child
                .id()
                .and_then(|pid| i32::try_from(pid).ok())
                .and_then(|pid| ProcessGroupId::new(pid).ok());
            let Some(id) = id else {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(NativeRuntimeError::Containment);
            };
            UnixProcessGroup::from_spawned_group(id)
        };

        let stdin = child.stdin.take().ok_or(NativeRuntimeError::Spawn)?;
        let stdout = child.stdout.take().ok_or(NativeRuntimeError::Spawn)?;
        let stderr = child.stderr.take();
        let shared = Arc::new(RuntimeShared {
            session_events: Mutex::new(HashMap::new()),
            stdin: Mutex::new(Some(stdin)),
            pending: Mutex::new(HashMap::new()),
            timed_out: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
            accepting: Arc::new(AtomicBool::new(true)),
            shutting_down: AtomicBool::new(false),
            lease: StdMutex::new(LeaseSlot::Empty),
        });
        let containment = Arc::new(RuntimeContainment {
            #[cfg(unix)]
            unix_group: StdMutex::new(Some(unix_group)),
            #[cfg(windows)]
            windows_job: StdMutex::new(Some(windows_job)),
        });
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let mut events = NativeEventReceiver::from(event_rx);
        let reader_shared = Arc::clone(&shared);
        let reader_containment = Arc::clone(&containment);
        let reader = tokio::spawn(async move {
            read_bridge_stdout(stdout, reader_shared, event_tx, Some(reader_containment)).await;
        });
        let stderr = stderr.map(|mut stream| {
            tokio::spawn(async move {
                let mut buffer = [0u8; READ_BUFFER_BYTES];
                while let Ok(read) = stream.read(&mut buffer).await {
                    if read == 0 {
                        break;
                    }
                    // Deliberately drain and discard. Native stderr may contain paths,
                    // prompts, environment values or authentication diagnostics.
                }
            })
        });
        let runtime = Self {
            pooled: None,
            shared,
            child: Mutex::new(Some(child)),
            reader: Mutex::new(Some(reader)),
            stderr: Mutex::new(stderr),
            containment,
        };

        if runtime.write_source(source_len, &source).await.is_err() {
            let _ = runtime.terminate().await;
            return Err(NativeRuntimeError::Protocol);
        }
        let initialize = InitializeConfig {
            config: &config,
            runtime_program: launch.program.to_string_lossy().into_owned(),
            runtime_args: launch.args,
            pool_host,
            catalog_only,
            acp: acp.map(AcpBridgeConfig::from_launch),
        };
        // Hermes 0.21 ACP permits a 30-second late MCP discovery phase.
        // Add that native phase to the existing 20-second transport allowance.
        let startup_timeout = match config.harness {
            HarnessKind::Hermes => REQUEST_TIMEOUT + Duration::from_secs(30),
            HarnessKind::ClaudeCode => REQUEST_TIMEOUT + CLAUDE_STARTUP_ALLOWANCE,
            HarnessKind::Acp(_) => REQUEST_TIMEOUT + ACP_STARTUP_ALLOWANCE,
            HarnessKind::Pi | HarnessKind::Nano | HarnessKind::PrimeAgent | HarnessKind::Codex => {
                REQUEST_TIMEOUT
            }
        };
        // An adapter may replay native history while it initializes (a Hermes
        // `session/load` or a resumed Codex page). Those events are retained
        // so the reader can route the initialize response queued behind them.
        let initialized = events
            .buffer_while(runtime.request("initialize", json!(initialize), startup_timeout, false))
            .await;
        if let Err(error) = initialized {
            runtime.begin_retirement();
            drop(events);
            let _ = runtime.terminate().await;
            return Err(error);
        }
        Ok((runtime, events))
    }

    async fn write_source(&self, length: u32, source: &[u8]) -> Result<(), NativeRuntimeError> {
        let mut stdin = self.shared.stdin.lock().await;
        let stream = stdin.as_mut().ok_or(NativeRuntimeError::NotRunning)?;
        stream
            .write_all(&length.to_le_bytes())
            .await
            .map_err(|_| NativeRuntimeError::Protocol)?;
        stream
            .write_all(source)
            .await
            .map_err(|_| NativeRuntimeError::Protocol)?;
        stream
            .flush()
            .await
            .map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn snapshot(&self) -> Result<NativeSnapshot, NativeRuntimeError> {
        let value = self
            .request("snapshot", json!({}), REQUEST_TIMEOUT, false)
            .await?;
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn prompt(&self, text: String, mode: PromptMode) -> Result<(), NativeRuntimeError> {
        self.prompt_with_images(text, mode, Vec::new()).await
    }

    /// A prompt with native image input. An adapter that cannot deliver the
    /// images (protocol or current model) rejects the whole prompt with
    /// `unsupported-input` before anything is sent; images are never dropped.
    pub async fn prompt_with_images(
        &self,
        text: String,
        mode: PromptMode,
        images: Vec<PromptImage>,
    ) -> Result<(), NativeRuntimeError> {
        let params = if images.is_empty() {
            json!({ "text": text, "mode": mode })
        } else {
            json!({ "text": text, "mode": mode, "images": images })
        };
        self.request("prompt", params, REQUEST_TIMEOUT, false)
            .await
            .map(|_| ())
    }

    pub async fn composer_capabilities(&self) -> Result<ComposerCapabilities, NativeRuntimeError> {
        let value = self
            .request("composerCapabilities", json!({}), REQUEST_TIMEOUT, false)
            .await?;
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)
    }

    /// Native `/` commands and `$` skills the session reports, bounded and
    /// sanitized. PiUI only inserts their text; the harness runs them.
    pub async fn composer_catalog(&self) -> Result<ComposerCatalog, NativeRuntimeError> {
        let value = self
            .request("composerCatalog", json!({}), REQUEST_TIMEOUT, false)
            .await?;
        serde_json::from_value::<ComposerCatalog>(value)
            .map(ComposerCatalog::sanitized)
            .map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn compact(&self) -> Result<(), NativeRuntimeError> {
        self.request("compact", json!({}), REQUEST_TIMEOUT, false)
            .await
            .map(|_| ())
    }

    pub async fn interrupt(&self) -> Result<(), NativeRuntimeError> {
        self.request("interrupt", json!({}), INTERRUPT_TIMEOUT, false)
            .await
            .map(|_| ())
    }

    pub async fn resources(&self) -> Result<NativeResourceCatalog, NativeRuntimeError> {
        let value = self
            .request("resources", json!({}), RESOURCES_TIMEOUT, false)
            .await?;
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn native_sessions(
        &self,
        cwd: &Path,
        cursor: Option<&str>,
        native_id: Option<&str>,
    ) -> Result<NativeSessionPage, NativeRuntimeError> {
        let value = self
            .request(
                "nativeSessions",
                json!({ "cwd": process_directory(cwd), "cursor": cursor, "nativeId": native_id }),
                REQUEST_TIMEOUT,
                false,
            )
            .await?;
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn catalog_models(&self) -> Result<Vec<NativeCatalogModel>, NativeRuntimeError> {
        let value = self
            .request("catalogModels", json!({}), REQUEST_TIMEOUT, false)
            .await?;
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn models(&self) -> Result<Vec<WorkspaceModel>, NativeRuntimeError> {
        let value = self
            .request("models", json!({}), REQUEST_TIMEOUT, false)
            .await?;
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)
    }

    pub async fn set_model(
        &self,
        model: WorkspaceModel,
        thinking_level: Option<String>,
        service_tier: Option<String>,
    ) -> Result<(), NativeRuntimeError> {
        self.request(
            "setModel",
            json!({ "model": model, "thinkingLevel": thinking_level, "serviceTier": service_tier }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Selects one of the session modes the agent advertised (ACP). Adapters
    /// without modes reject the request as an unsupported method.
    pub async fn set_mode(&self, mode_id: String) -> Result<(), NativeRuntimeError> {
        self.request(
            "setMode",
            json!({ "modeId": mode_id }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Stops one running native task (a background command or a subagent).
    /// Adapters that track no native tasks reject the request as an unsupported method.
    pub async fn stop_task(&self, task_id: String) -> Result<(), NativeRuntimeError> {
        self.request(
            "stopTask",
            json!({ "taskId": task_id }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    pub async fn respond(
        &self,
        request_id: String,
        decision: ApprovalDecision,
        text: Option<String>,
    ) -> Result<(), NativeRuntimeError> {
        self.request(
            "respond",
            json!({ "requestId": request_id, "decision": decision, "text": text }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Resolves one origin-bound coordinator tool request. This is host-private
    /// and must never be exposed as workspace WebView IPC.
    pub async fn coordinator_response(
        &self,
        request_id: String,
        response: CoordinatorResponse,
    ) -> Result<(), NativeRuntimeError> {
        let response = match response {
            CoordinatorResponse::Success(result) => json!({ "ok": true, "result": result }),
            CoordinatorResponse::Failure { code, message } => {
                json!({ "ok": false, "error": { "code": code, "message": message } })
            }
        };
        self.request(
            "coordinatorResponse",
            json!({ "requestId": request_id, "response": response }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Resolves one origin-bound board tool request with the host's
    /// `BoardToolResultV1` JSON (an object with a boolean `ok`; a refusal is
    /// `{ok:false,code,message}` and still reaches the agent as its result).
    /// Host-private; never workspace WebView IPC.
    pub async fn board_response(
        &self,
        request_id: String,
        result: Value,
    ) -> Result<(), NativeRuntimeError> {
        if !result.get("ok").is_some_and(Value::is_boolean) {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        self.request(
            "boardResponse",
            json!({ "requestId": request_id, "result": result }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Resolves one origin-bound linked-chat tool request with the host's
    /// `SessionsToolResultV1` JSON. An object with boolean `ok` is required;
    /// refusals remain ordinary tool results. Host-private, never WebView IPC.
    pub async fn sessions_response(
        &self,
        request_id: String,
        result: Value,
    ) -> Result<(), NativeRuntimeError> {
        if !result.get("ok").is_some_and(Value::is_boolean) {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        self.request(
            "sessionsResponse",
            json!({ "requestId": request_id, "result": result }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    pub async fn browser_form_response(
        &self,
        request_id: String,
        result: Value,
    ) -> Result<(), NativeRuntimeError> {
        self.request(
            "browserFormResponse",
            json!({ "requestId": request_id, "result": result }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    /// Resolves one origin-bound `sidekick` tool request with the host's
    /// `SidekickToolResultV1` JSON (an object with a boolean `ok`; a refusal
    /// still reaches the lead as its result). Host-private.
    pub async fn sidekick_response(
        &self,
        request_id: String,
        result: Value,
    ) -> Result<(), NativeRuntimeError> {
        if !result.get("ok").is_some_and(Value::is_boolean) {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        self.request(
            "sidekickResponse",
            json!({ "requestId": request_id, "result": result }),
            REQUEST_TIMEOUT,
            false,
        )
        .await
        .map(|_| ())
    }

    pub async fn rename(&self, title: String) -> Result<(), NativeRuntimeError> {
        self.request("rename", json!({ "title": title }), REQUEST_TIMEOUT, false)
            .await
            .map(|_| ())
    }

    /// Stops new command admission before the host retires its event consumer.
    /// During this explicit retirement window a closed event sink is expected,
    /// while a closed sink during active operation remains fatal. A full sink
    /// is never fatal: the reader waits for capacity.
    pub fn begin_retirement(&self) {
        self.shared.accepting.store(false, Ordering::Release);
    }

    /// Requests graceful native disposal, then retires the owned process tree.
    /// Both the native acknowledgement and containment cleanup must succeed.
    pub async fn dispose(&self) -> Result<(), NativeRuntimeError> {
        if self.shared.shutting_down.swap(true, Ordering::AcqRel) {
            return self.shutdown_child().await;
        }
        self.shared.accepting.store(false, Ordering::Release);
        let graceful = self
            .request("dispose", json!({}), SHUTDOWN_TIMEOUT, true)
            .await;
        if let Some((pool, session_id)) = &self.pooled {
            pool.shared.session_events.lock().await.remove(session_id);
            if graceful.is_err() {
                let _ = pool.terminate_containment();
            }
            return graceful.map(|_| ());
        }
        let shutdown = self.shutdown_child().await;
        match (graceful, shutdown) {
            (Err(error), _) => Err(error),
            (_, Err(error)) => Err(error),
            _ => Ok(()),
        }
    }

    /// Emergency host retirement for trust revocation or protocol failure.
    pub async fn terminate(&self) -> Result<(), NativeRuntimeError> {
        self.shared.shutting_down.store(true, Ordering::Release);
        self.shared.accepting.store(false, Ordering::Release);
        if let Some((pool, _)) = &self.pooled {
            // Emergency trust/protocol retirement stops the shared workspace
            // process too; it must never leave native tools running.
            return pool.terminate_containment();
        }
        self.shutdown_child().await
    }

    async fn request<T: Serialize>(
        &self,
        method: &str,
        params: T,
        deadline: Duration,
        allow_shutdown: bool,
    ) -> Result<Value, NativeRuntimeError> {
        if (self.shared.shutting_down.load(Ordering::Acquire)
            || !self.shared.accepting.load(Ordering::Acquire))
            && !allow_shutdown
        {
            return Err(NativeRuntimeError::NotRunning);
        }
        if let Some((pool, session_id)) = &self.pooled {
            return Box::pin(pool.request(
                "sessionRequest",
                json!({"sessionId":session_id,"method":method,"params":params}),
                deadline,
                false,
            ))
            .await;
        }
        let id = format!(
            "piui-bridge-{}",
            self.shared.next_id.fetch_add(1, Ordering::Relaxed)
        );
        let mut encoded =
            serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))
                .map_err(|_| NativeRuntimeError::Protocol)?;
        encoded.push(b'\n');
        let (tx, rx) = oneshot::channel();
        self.shared.pending.lock().await.insert(id.clone(), tx);
        let exchange = async {
            {
                let mut stdin = self.shared.stdin.lock().await;
                let stream = stdin.as_mut().ok_or(NativeRuntimeError::NotRunning)?;
                stream
                    .write_all(&encoded)
                    .await
                    .map_err(|_| NativeRuntimeError::NotRunning)?;
                stream
                    .flush()
                    .await
                    .map_err(|_| NativeRuntimeError::NotRunning)?;
            }
            rx.await.map_err(|_| NativeRuntimeError::Channel)?
        };
        match timeout(deadline, exchange).await {
            Ok(result) => {
                if result.is_err() {
                    self.shared.pending.lock().await.remove(&id);
                }
                result
            }
            Err(_) => {
                let was_pending = self.shared.pending.lock().await.remove(&id).is_some();
                if was_pending {
                    self.shared.timed_out.lock().await.insert(id);
                }
                Err(NativeRuntimeError::Timeout)
            }
        }
    }

    fn terminate_containment(&self) -> Result<(), NativeRuntimeError> {
        self.containment.terminate()
    }

    async fn shutdown_child(&self) -> Result<(), NativeRuntimeError> {
        self.shared.accepting.store(false, Ordering::Release);
        fail_pending(&self.shared, NativeRuntimeError::NotRunning).await;
        *self.shared.stdin.lock().await = None;
        if let Some(handle) = self.reader.lock().await.take() {
            let _ = timeout(SHUTDOWN_TIMEOUT, handle).await;
        }
        if let Some(handle) = self.stderr.lock().await.take() {
            let _ = timeout(Duration::from_secs(1), handle).await;
        }
        let mut child_slot = self.child.lock().await;
        let Some(mut child) = child_slot.take() else {
            return self.terminate_containment();
        };
        match timeout(SHUTDOWN_TIMEOUT, child.wait()).await {
            Ok(Ok(_)) => self.terminate_containment(),
            _ => {
                let containment = self.terminate_containment();
                let _ = child.kill().await;
                let _ = child.wait().await;
                containment
            }
        }
    }
}

impl Drop for NativeRuntime {
    fn drop(&mut self) {
        if let Some((pool, _)) = &self.pooled
            && !self.shared.shutting_down.load(Ordering::Acquire)
        {
            let _ = pool.terminate_containment();
        }
        let _ = self.terminate_containment();
        // The reader task may still hold the shared state; the lease goes now.
        self.shared.release_lease();
    }
}

#[cfg(any(test, feature = "test-support"))]
impl NativeRuntime {
    /// Test support only: runs the production runner, transport and process
    /// containment around a caller-supplied adapter factory body. It is not
    /// compiled into application builds, so bridge code cannot be injected.
    #[doc(hidden)]
    pub async fn spawn_test_adapter(
        config: NativeRuntimeConfig,
        factory_body: &str,
    ) -> Result<(Self, NativeEventReceiver), NativeRuntimeError> {
        let node = resolve_node()?;
        let source = format!(
            "export async function createTestAdapter(config,emit,coordinatorRequest,boardRequest,sidekickRequest,sessionsRequest){{{factory_body}}}\nglobalThis.__PIUI_BRIDGE_FACTORY__=createTestAdapter;\n{RUNNER_SOURCE}"
        )
        .into_bytes();
        Self::spawn_resolved(
            config,
            node.clone(),
            ResolvedHarnessLaunch {
                program: node,
                args: Vec::new(),
                version: None,
            },
            source,
            false,
            false,
            None,
        )
        .await
    }
}

/// Ordered stream of one runtime's native events.
///
/// The bridge reader applies backpressure: while this stream is not drained it
/// stops reading the bridge's stdout, so the native pipe throttles the bridge
/// instead of a full queue failing the runtime. The owner must therefore never
/// await a response from the same runtime without draining the stream;
/// [`NativeEventReceiver::buffer_while`] keeps it draining for such waits.
pub struct NativeEventReceiver {
    /// Events retained while the owner awaited a response, in arrival order.
    retained: VecDeque<NativeEvent>,
    live: mpsc::Receiver<NativeEvent>,
    live_closed: bool,
}

impl NativeEventReceiver {
    /// Receives the next event in arrival order. Cancel-safe.
    pub async fn recv(&mut self) -> Option<NativeEvent> {
        if let Some(event) = self.retained.pop_front() {
            return Some(event);
        }
        if self.live_closed {
            return None;
        }
        self.live.recv().await
    }

    /// Returns the next event only if it is already available.
    pub fn try_recv(&mut self) -> Option<NativeEvent> {
        self.retained
            .pop_front()
            .or_else(|| self.live.try_recv().ok())
    }

    /// Drives `future` to completion while retaining every event that
    /// arrives meanwhile, so the reader can always route an awaited response
    /// that the bridge wrote after those events. Consecutive text deltas of
    /// one block are merged while retained; order is otherwise unchanged.
    pub async fn buffer_while<F: Future>(&mut self, future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        loop {
            if self.live_closed {
                return future.await;
            }
            tokio::select! {
                biased;
                output = &mut future => return output,
                event = self.live.recv() => match event {
                    Some(event) => self.retain(event),
                    None => self.live_closed = true,
                },
            }
        }
    }

    fn retain(&mut self, event: NativeEvent) {
        if let NativeEvent::TextDelta { block_id, text } = &event
            && let Some(NativeEvent::TextDelta {
                block_id: previous_block,
                text: previous_text,
            }) = self.retained.back_mut()
            && previous_block == block_id
        {
            previous_text.push_str(text);
            return;
        }
        self.retained.push_back(event);
    }
}

impl From<mpsc::Receiver<NativeEvent>> for NativeEventReceiver {
    fn from(live: mpsc::Receiver<NativeEvent>) -> Self {
        Self {
            retained: VecDeque::new(),
            live,
            live_closed: false,
        }
    }
}

/// Route of a pooled session whose start has not completed. Dropping it stops
/// the route from accepting, so an abandoned start never fails the pool.
struct UnfinishedPooledRoute(Option<Arc<AtomicBool>>);

impl UnfinishedPooledRoute {
    fn complete(mut self) {
        self.0 = None;
    }
}

impl Drop for UnfinishedPooledRoute {
    fn drop(&mut self) {
        if let Some(accepting) = self.0.take() {
            accepting.store(false, Ordering::Release);
        }
    }
}

async fn read_bridge_stdout<R: tokio::io::AsyncRead + Unpin>(
    mut stdout: R,
    shared: Arc<RuntimeShared>,
    events: mpsc::Sender<NativeEvent>,
    containment: Option<Arc<RuntimeContainment>>,
) {
    let mut codec = match RpcCodec::new(RpcCodecConfig::default()) {
        Ok(codec) => codec,
        Err(_) => return,
    };
    let mut buffer = vec![0u8; READ_BUFFER_BYTES];
    let mut failed = false;
    loop {
        match stdout.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                let values = match codec.push(&buffer[..read]) {
                    Ok(values) => values,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                };
                for value in values {
                    if route_bridge_frame(value, &shared, &events).await.is_err() {
                        failed = true;
                        break;
                    }
                }
                if failed {
                    break;
                }
            }
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    if codec.finish().is_err() {
        failed = true;
    }
    let expected = shared.shutting_down.load(Ordering::Acquire);
    if failed || !expected {
        shared.accepting.store(false, Ordering::Release);
        let error = if failed {
            NativeRuntimeError::Protocol
        } else {
            NativeRuntimeError::UnexpectedExit
        };
        fail_pending(&shared, error.clone()).await;
        // Retire the process tree before awaiting anything it could hold: a
        // bridge blocked on its stdout pipe no longer drains its stdin.
        if let Some(containment) = containment {
            let _ = containment.terminate();
        }
        shared.release_lease();
        *shared.stdin.lock().await = None;
        let routes = shared
            .session_events
            .lock()
            .await
            .values()
            .map(|(sender, _)| sender.clone())
            .collect::<Vec<_>>();
        for sender in routes {
            notify_failure(sender, "The shared Codex runtime stopped.");
        }
        notify_failure(
            events,
            if failed {
                "The native bridge protocol failed."
            } else {
                "The native runtime exited unexpectedly."
            },
        );
    }
}

/// Delivers the terminal notifications of a failed transport with the same
/// backpressure as every other event, from a detached task so that a stalled
/// consumer cannot keep the failed reader alive.
fn notify_failure(sender: mpsc::Sender<NativeEvent>, message: &'static str) {
    tokio::spawn(async move {
        let _ = sender
            .send(NativeEvent::Status {
                status: SessionStatus::Failed,
            })
            .await;
        let _ = sender
            .send(NativeEvent::Error {
                message: message.into(),
            })
            .await;
    });
}

/// Waits for queue capacity instead of failing: a slow consumer throttles the
/// bridge through its stdout pipe and never kills the runtime. A closed queue
/// is expected only after explicit retirement stopped command admission.
async fn deliver_event(
    sender: &mpsc::Sender<NativeEvent>,
    accepting: &AtomicBool,
    event: NativeEvent,
) -> Result<(), NativeRuntimeError> {
    match sender.send(event).await {
        Ok(()) => Ok(()),
        Err(_) if !accepting.load(Ordering::Acquire) => Ok(()),
        Err(_) => Err(NativeRuntimeError::Protocol),
    }
}

async fn route_bridge_frame(
    value: Value,
    shared: &Arc<RuntimeShared>,
    events: &mpsc::Sender<NativeEvent>,
) -> Result<(), NativeRuntimeError> {
    let frame: BridgeFrame =
        serde_json::from_value(value).map_err(|_| NativeRuntimeError::Protocol)?;
    if let Some(session_id) = frame.session_id {
        if frame.id.is_some() || frame.ok.is_some() {
            return Err(NativeRuntimeError::Protocol);
        }
        let event = frame.event.ok_or(NativeRuntimeError::Protocol)?;
        // Release the route table before waiting for capacity: opening or
        // retiring another pooled session never queues behind this consumer.
        let route = shared.session_events.lock().await.get(&session_id).cloned();
        if let Some((sender, accepting)) = route {
            deliver_event(&sender, &accepting, event).await?;
        }
        return Ok(());
    }
    match (frame.id, frame.ok, frame.event) {
        (None, None, Some(event)) => {
            // A failed runtime status is terminal for the native side (the Pi
            // bridge reports it only once its child exited): its lease ends.
            if matches!(
                event,
                NativeEvent::Status {
                    status: SessionStatus::Failed
                }
            ) {
                shared.release_lease();
            }
            deliver_event(events, &shared.accepting, event).await
        }
        (Some(id), Some(ok), None) => {
            let slot = shared.pending.lock().await.remove(&id);
            let Some(slot) = slot else {
                if shared.timed_out.lock().await.remove(&id) {
                    return Ok(());
                }
                return Err(NativeRuntimeError::Protocol);
            };
            let result = if ok {
                if frame.error.is_some() {
                    Err(NativeRuntimeError::Protocol)
                } else {
                    Ok(frame.result.unwrap_or(Value::Null))
                }
            } else if let Some(error) = frame.error {
                Err(bridge_failure(error))
            } else {
                Err(NativeRuntimeError::Protocol)
            };
            let _ = slot.send(result);
            Ok(())
        }
        _ => Err(NativeRuntimeError::Protocol),
    }
}

async fn fail_pending(shared: &Arc<RuntimeShared>, error: NativeRuntimeError) {
    let pending = std::mem::take(&mut *shared.pending.lock().await);
    for sender in pending.into_values() {
        let _ = sender.send(Err(error.clone()));
    }
}

fn map_bridge_failure(code: &str) -> BridgeFailureCode {
    match code {
        "turn-active" | "busy" => BridgeFailureCode::TurnActive,
        "no-active-turn" => BridgeFailureCode::NoActiveTurn,
        "unsupported-method" => BridgeFailureCode::UnsupportedMethod,
        "unsupported-policy" => BridgeFailureCode::UnsupportedPolicy,
        "invalid-request" => BridgeFailureCode::InvalidRequest,
        "invalid-response" => BridgeFailureCode::InvalidResponse,
        "stale-approval" => BridgeFailureCode::StaleApproval,
        "runtime-unavailable" => BridgeFailureCode::RuntimeUnavailable,
        "native-command-rejected" => BridgeFailureCode::NativeCommandRejected,
        "already-initialized" => BridgeFailureCode::AlreadyInitialized,
        "not-initialized" => BridgeFailureCode::NotInitialized,
        "native-thread-busy" => BridgeFailureCode::NativeThreadBusy,
        "not-running" => BridgeFailureCode::NotRunning,
        "native-protocol-mismatch"
        | "unsupported-native-version"
        | "unsupported-version"
        | "unsupported-protocol" => BridgeFailureCode::Incompatible,
        "claude-subscription-required" => BridgeFailureCode::SubscriptionRequired,
        "codex-sign-in-required" => BridgeFailureCode::CodexSignInRequired,
        "unsupported-input" => BridgeFailureCode::UnsupportedInput,
        "branch-unsupported" => BridgeFailureCode::BranchUnsupported,
        "branch-point-not-found" => BridgeFailureCode::BranchPointNotFound,
        "native-outcome-unknown" => BridgeFailureCode::OutcomeUnknown,
        _ => BridgeFailureCode::OperationFailed,
    }
}

/// Resolves native package/auth-resource locations from installed package
/// metadata and the native runtime's documented directory convention. This is
/// host-only, offline, and never reads credentials.
pub fn resolve_native_runtime_config(
    mut config: NativeRuntimeConfig,
) -> Result<NativeRuntimeConfig, NativeRuntimeError> {
    if config.harness == HarnessKind::Hermes {
        if config.agent_dir.is_none() {
            config.agent_dir = Some(
                std::env::var_os("HERMES_HOME")
                    .map(PathBuf::from)
                    .unwrap_or(native_home_dir()?.join(".hermes")),
            );
        }
        return Ok(config);
    }
    if config.harness != HarnessKind::PrimeAgent {
        return Ok(config);
    }
    let package_root = match config.package_root.take() {
        Some(root) => root,
        None => find_prime_package_root().ok_or(NativeRuntimeError::HarnessUnavailable)?,
    };
    if !verified_prime_package_root(&package_root) {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    if config.agent_dir.is_none() {
        config.agent_dir = Some(resolve_native_agent_dir(&package_root)?);
    }
    config.package_root = Some(package_root);
    Ok(config)
}

/// The Prime Agent package root, found the way discovery and a launch find
/// every npm package (`package_search_roots`).
fn find_prime_package_root() -> Option<PathBuf> {
    find_prime_package_root_in(crate::search_path::current())
}

fn find_prime_package_root_in(path_env: Option<OsString>) -> Option<PathBuf> {
    package_search_roots_in("prime-agent", "prime-agent", "dist/bundle/cli.js", path_env)
        .into_iter()
        .map(|root| root.join("prime-agent"))
        .find(|root| verified_prime_package_root(root))
}

/// Checks the installed Prime build without starting the CLI or its daemon.
#[must_use]
pub fn prime_nano_available() -> bool {
    cfg!(windows)
        && system_node_available()
        && find_prime_package_root().is_some_and(|root| {
            let cli = root.join("dist/bundle/cli.js");
            cli.is_file()
                && root.join("dist/index.js").is_file()
                && package_version(&cli).as_deref() == Some(prime_nano::VERSION)
        })
}

fn resolve_native_agent_dir(package_root: &Path) -> Result<PathBuf, NativeRuntimeError> {
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(package_root.join("package.json"))
            .map_err(|_| NativeRuntimeError::HarnessUnavailable)?,
    )
    .map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
    let native_name = manifest
        .pointer("/piConfig/name")
        .and_then(Value::as_str)
        .unwrap_or("prime-agent");
    let config_dir = manifest
        .pointer("/piConfig/configDir")
        .and_then(Value::as_str)
        .unwrap_or(".prime/agent");
    let env_prefix = native_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_owned();
    let environment_name = format!("{env_prefix}_CODING_AGENT_DIR");
    if let Some(value) = std::env::var_os(environment_name) {
        let raw = PathBuf::from(value);
        if raw.is_absolute() {
            return Ok(raw);
        }
        if raw == Path::new("~") || raw.starts_with("~/") {
            let home = native_home_dir()?;
            return Ok(if raw == Path::new("~") {
                home
            } else {
                home.join(
                    raw.strip_prefix("~/")
                        .map_err(|_| NativeRuntimeError::InvalidConfiguration)?,
                )
            });
        }
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    Ok(native_home_dir()?.join(config_dir))
}

fn native_home_dir() -> Result<PathBuf, NativeRuntimeError> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(NativeRuntimeError::InvalidConfiguration)
}

/// The `nano` lane's launch rules. A Nano start without host launch data is a
/// typed refusal before any process exists; every other malformed or
/// over-broad request fails closed as an invalid configuration. Nano is Pi
/// without workspace-write, the coordinator, host tools and plugin MCP, and
/// its approval guard must be present wherever the native mode relies on it.
fn validate_nano_config(config: &NativeRuntimeConfig) -> Result<(), NativeRuntimeError> {
    if config.harness != HarnessKind::Nano {
        // The relay key belongs to the Nano lane only; no other bridge may
        // receive it.
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    let Some(nano) = config.nano.as_ref() else {
        return Err(NativeRuntimeError::NanoNotReady);
    };
    if config.permission_mode == PermissionMode::WorkspaceWrite
        || config.coordination
        || config.native_subagents == Some(true)
        || !matches!(config.host_tools.as_slice(), [] | [HostTool::Sidekick])
        // No speed setting exists for Nano; it is never silently ignored.
        || config.service_tier.is_some()
        || !nano.agent_dir.is_absolute()
        || !nano.bundle_cache_dir.is_absolute()
        || nano
            .guard_extension
            .as_deref()
            .is_some_and(|path| !path.is_absolute())
        || !nano.relay_key.is_well_formed()
        // `native` asks through the guard; without it Pi would run bash,
        // write and edit unasked.
        || (config.permission_mode == PermissionMode::Native && nano.guard_extension.is_none())
    {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    Ok(())
}

fn valid_prime_nano_options(config: &NativeRuntimeConfig) -> bool {
    config.permission_mode == PermissionMode::Native
        && !config.coordination
        && config.native_subagents != Some(true)
        && config.kernel_python.is_none()
        && config.plugin_mcp_servers.is_empty()
        && config
            .host_tools
            .iter()
            .all(|tool| matches!(tool, HostTool::Board | HostTool::Sessions))
        && config
            .resource_rules
            .as_ref()
            .is_none_or(|rules| rules.is_null() || rules.as_array().is_some_and(Vec::is_empty))
        && config.allowed_tools.as_ref().is_none_or(|tools| {
            tools.iter().all(|tool| match tool.as_str() {
                "bash" | "edit" => true,
                "board" => config.host_tools.contains(&HostTool::Board),
                "sessions" => config.host_tools.contains(&HostTool::Sessions),
                _ => false,
            })
        })
        && config
            .thinking_level
            .as_deref()
            .is_none_or(|level| level == "off")
        && config
            .service_tier
            .as_deref()
            .is_none_or(|tier| tier == "standard")
}

fn validate_config(config: &NativeRuntimeConfig) -> Result<(), NativeRuntimeError> {
    if let Some(fork) = config.fork.as_ref()
        && (!config.harness.supports_native_branch()
            || config.native_id.is_some()
            || config.coordination
            || fork.native_id.trim().is_empty()
            || fork
                .native_path
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
            || (config.harness == HarnessKind::Pi && fork.native_path.is_none())
            || fork.before_block_id.as_ref().is_some_and(|id| {
                id.is_empty() || id.chars().count() > 256 || id.chars().any(char::is_control)
            }))
    {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    if config.harness == HarnessKind::Nano || config.nano.is_some() {
        validate_nano_config(config)?;
    }
    if !config.cwd.is_absolute() || !config.cwd.is_dir() || !config.session_dir.is_absolute() {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    if !valid_session_mcp(config) {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    std::fs::create_dir_all(&config.session_dir)
        .map_err(|_| NativeRuntimeError::InvalidConfiguration)?;
    if let Some(path) = &config.native_path
        && !path.is_absolute()
    {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    // Claude Code runs only at standard speed: fast mode can use paid extra
    // usage. The host rejects it earlier with a typed error; this is the
    // runtime's own fail-closed guard.
    if config.harness == HarnessKind::ClaudeCode
        && config
            .service_tier
            .as_deref()
            .is_some_and(|tier| tier != "standard")
    {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    if config.harness == HarnessKind::PrimeAgent {
        if !is_isolated_daemon(config.daemon_socket.as_deref()) {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        let Some(package_root) = config.package_root.as_deref() else {
            return Err(NativeRuntimeError::InvalidConfiguration);
        };
        let Some(agent_dir) = config.agent_dir.as_deref() else {
            return Err(NativeRuntimeError::InvalidConfiguration);
        };
        if !verified_prime_package_root(package_root) || !agent_dir.is_absolute() {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
        std::fs::create_dir_all(agent_dir).map_err(|_| NativeRuntimeError::InvalidConfiguration)?;
        if config
            .kernel_python
            .as_deref()
            .is_some_and(|path| !path.is_absolute() || !path.is_file())
        {
            return Err(NativeRuntimeError::InvalidConfiguration);
        }
    }
    Ok(())
}

/// Plugin MCP servers only for a harness that takes them per session, never
/// with the managed-run coordinator or a tool allowlist, with unique plain
/// names, an absolute command and bounded arguments.
fn valid_session_mcp(config: &NativeRuntimeConfig) -> bool {
    let servers = &config.plugin_mcp_servers;
    if servers.is_empty() {
        return true;
    }
    if !config.harness.accepts_session_mcp()
        || config.coordination
        || config.allowed_tools.is_some()
        || servers.len() > MAX_SESSION_MCP_SERVERS
    {
        return false;
    }
    let mut names = std::collections::BTreeSet::new();
    servers.iter().all(|server| {
        !server.name.is_empty()
            && server.name.len() <= 64
            && server.name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
            })
            && server.name != "piui-workspace"
            && names.insert(server.name.as_str())
            && server.command.is_absolute()
            && server.args.len() <= 64
            && server
                .args
                .iter()
                .all(|arg| arg.len() <= 4096 && !arg.chars().any(char::is_control))
    })
}

/// A Prime Agent package root: the `prime-agent` manifest identity and a
/// version at or above the enforced minimum. A newer release is admitted; the
/// bridge validates the SDK exports it actually imports (fail closed).
fn verified_prime_package_root(root: &Path) -> bool {
    if !root.is_absolute() || !root.is_dir() {
        return false;
    }
    let Ok(bytes) = std::fs::read(root.join("package.json")) else {
        return false;
    };
    let Ok(package) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    package.get("name").and_then(Value::as_str) == Some("prime-agent")
        && PRIME_AGENT
            .check(package.get("version").and_then(Value::as_str))
            .admits()
}

fn is_isolated_daemon(socket: Option<&str>) -> bool {
    let Some(socket) = socket else {
        return false;
    };
    #[cfg(windows)]
    {
        socket.starts_with(r"\\.\pipe\piui-")
    }
    #[cfg(not(windows))]
    {
        let path = Path::new(socket);
        path.is_absolute()
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("piui-"))
    }
}

fn bridge_source(kind: HarnessKind) -> Result<Vec<u8>, NativeRuntimeError> {
    if kind == HarnessKind::Codex {
        return Ok(format!("{CODEX_SOURCE}\n{CODEX_POOL_SOURCE}\nglobalThis.__PIUI_BRIDGE_FACTORY__=(config,emit,coordinator,board,sidekick,sessions)=>config.poolHost?createCodexPool(config,emit):createCodexAdapter(config,emit,coordinator,undefined,board,sidekick,{{}},sessions);\n{RUNNER_SOURCE}").into_bytes());
    }
    let (factory, name) = match kind {
        // The Pi bridge serves both: it selects the nano lane from
        // `config.harness`.
        HarnessKind::Pi | HarnessKind::Nano => (PI_SOURCE, "createPiAdapter"),
        HarnessKind::PrimeAgent => (
            PRIME_SOURCE,
            "(config,emit,coordinator,board,_sidekick,sessions)=>createPrimeAdapter(config,emit,coordinator,board,sessions)",
        ),
        HarnessKind::Codex => (CODEX_SOURCE, "createCodexAdapter"),
        HarnessKind::Hermes => (
            HERMES_SOURCE,
            "(config,emit,coordinator,board,sidekick,sessions)=>createHermesAdapter(config,emit,coordinator,board,sidekick,undefined,sessions)",
        ),
        HarnessKind::ClaudeCode => (CLAUDE_SOURCE, "createClaudeAdapter"),
        // One generic adapter; the agent itself comes from a host-resolved
        // descriptor (`NativeRuntime::spawn_acp`).
        HarnessKind::Acp(_) => (
            ACP_SOURCE,
            "(config,emit,coordinator,board,_sidekick,sessions)=>createAcpAdapter(config,emit,coordinator,board,sessions)",
        ),
    };
    if factory.trim().is_empty() {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    Ok(
        format!("{factory}\nglobalThis.__PIUI_BRIDGE_FACTORY__={name};\n{RUNNER_SOURCE}")
            .into_bytes(),
    )
}

struct ResolvedHarnessLaunch {
    program: PathBuf,
    args: Vec<String>,
    version: Option<String>,
}

/// The native sign-in command of a harness (ADR-054). `display` and `then` are
/// shown to the user; `args` follow the launcher's own arguments. Fixed text:
/// nothing here comes from a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeSignInEntry {
    /// `codex login`, `claude`, `pi`. Display text, never a path.
    pub display: &'static str,
    /// Typed inside the CLI once it runs, for example `/login`.
    pub then: Option<&'static str>,
    /// Arguments appended to the resolved launch.
    pub args: &'static [&'static str],
}

/// Only Pi, Codex and Claude Code sign in through their own CLI. Nano shares
/// Pi's resolution but signs in through the Nano account, so it has no entry.
#[must_use]
pub const fn native_sign_in_entry(kind: HarnessKind) -> Option<NativeSignInEntry> {
    match kind {
        HarnessKind::Pi => Some(NativeSignInEntry {
            display: "pi",
            then: Some("/login"),
            args: &[],
        }),
        HarnessKind::Codex => Some(NativeSignInEntry {
            display: "codex login",
            then: None,
            args: &["login"],
        }),
        HarnessKind::ClaudeCode => Some(NativeSignInEntry {
            display: "claude",
            then: Some("/login"),
            args: &[],
        }),
        HarnessKind::PrimeAgent | HarnessKind::Hermes | HarnessKind::Nano | HarnessKind::Acp(_) => {
            None
        }
    }
}

/// A resolved program and its complete argument list for a native sign-in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeSignInLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Resolves the user's installed harness exactly as a session launch does
/// (`resolve_harness_launch`) and appends the fixed sign-in arguments. Fails
/// with `HarnessUnavailable` for a harness without a sign-in entry or one that
/// is not installed. Never runs anything beyond that resolution.
pub fn resolve_native_sign_in(kind: HarnessKind) -> Result<NativeSignInLaunch, NativeRuntimeError> {
    // Runs on a blocking thread: wait for the login shell's PATH (Unix).
    crate::search_path::settle();
    let entry = native_sign_in_entry(kind).ok_or(NativeRuntimeError::HarnessUnavailable)?;
    let launch = resolve_harness_launch(kind)?;
    let mut args = launch.args;
    args.extend(entry.args.iter().map(|arg| (*arg).to_owned()));
    Ok(NativeSignInLaunch {
        program: launch.program,
        args,
    })
}

/// The environment a native sign-in terminal starts with: `vars` (normally the
/// host's `std::env::vars_os()`) minus everything a managed harness process
/// never inherits (`bridge_command`): the operator capabilities, the Prime and
/// Codex Nano lease sources and, for Claude Code, every name of
/// [`CLAUDE_SCRUBBED_ENVIRONMENT`] (API keys, provider switches, parent-session
/// markers such as `CLAUDECODE`). Names compare case-insensitively on Windows,
/// where the environment is case-insensitive. Values are never read or logged.
#[must_use]
pub fn native_sign_in_environment(
    kind: HarnessKind,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    native_sign_in_environment_with(kind, vars, cfg!(windows))
}

/// Native Claude identity and login checks for moving its own transcript.
/// Only the native binary can report a subscription login. Keep the status
/// output in the host and discard all account-identifying fields.
pub async fn claude_work_installation(
    probe_cwd: &Path,
) -> Result<piui_contracts::native_work::Producer, NativeRuntimeError> {
    if std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .is_some_and(|value| !Path::new(&value).is_absolute())
    {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    settle_search_path().await?;
    let launch = resolve_claude_launch()?;
    let producer = piui_contracts::native_work::Producer {
        format: piui_contracts::native_work::HistoryFormat::ClaudeTranscriptV1,
        rollout_file_name: None,
        version: launch
            .version
            .ok_or(NativeRuntimeError::HarnessUnavailable)?,
    };
    if !producer.supports_layout() {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    let environment = native_sign_in_environment(
        HarnessKind::ClaudeCode,
        crate::search_path::host_environment(),
    );
    let result = crate::git::runner::run_contained(
        &launch.program,
        crate::git::GitRequest {
            cwd: probe_cwd,
            args: ["auth", "status", "--json"]
                .into_iter()
                .map(Into::into)
                .collect(),
            stdin: &[],
            stdout_limit: crate::git::STATUS_OUTPUT_LIMIT,
            timeout: crate::git::READ_TIMEOUT,
            access: crate::git::GitAccess::Read,
        },
        &environment,
    )
    .await
    .map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
    let verified = result.success()
        && serde_json::from_slice::<Value>(&result.stdout).is_ok_and(|status| {
            status["loggedIn"].as_bool() == Some(true)
                && status["authMethod"].as_str() == Some("claude.ai")
                && status["apiProvider"].as_str() == Some("firstParty")
                && status["subscriptionType"]
                    .as_str()
                    .is_some_and(|plan| !plan.is_empty())
        });
    if !verified {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    Ok(producer)
}

/// Claude Code derives its transcript directory from the native cwd. This
/// mirrors the bridge's layout, including the JavaScript UTF-16 key hash.
pub fn claude_work_transcript(cwd: &Path, id: &str) -> Result<PathBuf, NativeRuntimeError> {
    if !uuid::Uuid::parse_str(id).is_ok_and(|uid| uid.hyphenated().to_string() == id) {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    let cwd = process_directory(cwd);
    let text = cwd
        .to_str()
        .ok_or(NativeRuntimeError::InvalidConfiguration)?;
    let sanitized = text
        .encode_utf16()
        .map(|code| {
            u8::try_from(code)
                .ok()
                .filter(u8::is_ascii_alphanumeric)
                .unwrap_or(b'-') as char
        })
        .collect::<String>();
    let key = if sanitized.len() <= 200 {
        sanitized
    } else {
        let hash = text.encode_utf16().fold(0i32, |hash, code| {
            hash.wrapping_mul(31).wrapping_add(i32::from(code))
        });
        let mut magnitude = hash.unsigned_abs();
        let mut digits = String::new();
        loop {
            let ch = char::from_digit(magnitude % 36, 36)
                .ok_or(NativeRuntimeError::InvalidConfiguration)?;
            digits.insert(0, ch);
            magnitude /= 36;
            if magnitude == 0 {
                break;
            }
        }
        format!("{}-{digits}", &sanitized[..200])
    };
    let home = claude_work_home()?;
    Ok(home.join("projects").join(key).join(format!("{id}.jsonl")))
}

pub(crate) fn claude_work_home() -> Result<PathBuf, NativeRuntimeError> {
    let configured = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|home| !home.is_empty());
    let home = configured
        .map(PathBuf::from)
        .map_or_else(|| native_home_dir().map(|home| home.join(".claude")), Ok)?;
    if !home.is_absolute() {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    let parent = home
        .parent()
        .ok_or(NativeRuntimeError::InvalidConfiguration)?;
    let parent =
        std::fs::canonicalize(parent).map_err(|_| NativeRuntimeError::InvalidConfiguration)?;
    Ok(parent.join(
        home.file_name()
            .ok_or(NativeRuntimeError::InvalidConfiguration)?,
    ))
}

fn native_sign_in_environment_with(
    kind: HarnessKind,
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    case_insensitive: bool,
) -> Vec<(OsString, OsString)> {
    let claude = kind == HarnessKind::ClaudeCode;
    let withheld = |name: &OsStr| {
        // A name that is not valid Unicode cannot equal any listed ASCII name.
        let Some(name) = name.to_str() else {
            return false;
        };
        let listed = |candidate: &str| {
            if case_insensitive {
                candidate.eq_ignore_ascii_case(name)
            } else {
                candidate == name
            }
        };
        OPERATOR_ENVIRONMENT
            .iter()
            .any(|candidate| listed(candidate))
            || listed(prime_nano::SOURCE_ENV)
            || listed(crate::codex_nano::SOURCE_ENV)
            || (claude
                && CLAUDE_SCRUBBED_ENVIRONMENT
                    .iter()
                    .any(|candidate| listed(candidate)))
    };
    vars.into_iter()
        .filter(|(name, _)| !withheld(name))
        .collect()
}

/// The lease environment is supported by the verified, direct Windows binary.
pub fn codex_nano_available() -> bool {
    resolve_node().is_ok() && resolve_codex_nano_launch().is_ok()
}

fn resolve_codex_nano_launch() -> Result<ResolvedHarnessLaunch, NativeRuntimeError> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    let launcher = resolve_harness_launch(HarnessKind::Codex)?;
    if launcher.version.as_deref() != Some(crate::codex_nano::VERSION) {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    let program = launcher
        .args
        .first()
        .map(Path::new)
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(|root| root.join(crate::codex_nano::NATIVE_ENTRY))
        .filter(|path| path.is_absolute() && crate::codex_nano::verified_binary(path))
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    Ok(ResolvedHarnessLaunch {
        program,
        args: Vec::new(),
        version: launcher.version,
    })
}

/// A start or a catalog probe must see the login shell's `PATH`, not a
/// half-ready one: waits for it off the async executor (Unix, bounded).
async fn settle_search_path() -> Result<(), NativeRuntimeError> {
    #[cfg(unix)]
    tokio::task::spawn_blocking(crate::search_path::settle)
        .await
        .map_err(|_| NativeRuntimeError::Spawn)?;
    Ok(())
}

async fn resolve_session_launch(
    config: &NativeRuntimeConfig,
) -> Result<(PathBuf, ResolvedHarnessLaunch), NativeRuntimeError> {
    settle_search_path().await?;
    #[cfg(bundled_nano_runtime)]
    if config.harness == HarnessKind::Nano {
        use crate::bundled_nano::{NANO_CLI, NODE, PI_VERSION};

        if !harness_version_supported(HarnessKind::Nano, Some(PI_VERSION)) {
            return Err(NativeRuntimeError::NanoRuntimeUnavailable);
        }
        let cache = config
            .nano
            .as_ref()
            .map(|launch| launch.bundle_cache_dir.clone())
            .ok_or(NativeRuntimeError::NanoNotReady)?;
        let root = tokio::task::spawn_blocking(move || crate::bundled_nano::prepare(&cache))
            .await
            .map_err(|_| NativeRuntimeError::Spawn)?
            .map_err(|_| NativeRuntimeError::NanoRuntimeUnavailable)?;
        let node = root.join(NODE);
        let entry = root.join(NANO_CLI);
        return Ok((
            node.clone(),
            ResolvedHarnessLaunch {
                program: node,
                args: vec![entry.to_string_lossy().into_owned(), "embedded".into()],
                version: Some(PI_VERSION.to_owned()),
            },
        ));
    }
    Ok((resolve_node()?, resolve_harness_launch_for_config(config)?))
}

fn resolve_harness_launch_for_config(
    config: &NativeRuntimeConfig,
) -> Result<ResolvedHarnessLaunch, NativeRuntimeError> {
    // Launch and discovery share `harness_version_supported`: a version below
    // the minimum, or one that cannot be recognized, never starts; a newer
    // version does (the bridge handshake is the compatibility gate).
    if matches!(
        config.harness,
        HarnessKind::Codex | HarnessKind::ClaudeCode | HarnessKind::Hermes | HarnessKind::Nano
    ) {
        let launch = resolve_harness_launch(config.harness)?;
        if !harness_version_supported(config.harness, launch.version.as_deref()) {
            return Err(NativeRuntimeError::HarnessUnavailable);
        }
        return Ok(launch);
    }
    if config.harness != HarnessKind::PrimeAgent {
        return resolve_harness_launch(config.harness);
    }
    let root = config
        .package_root
        .as_deref()
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    if !verified_prime_package_root(root) {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    let entry = root.join("dist/bundle/cli.js");
    if !entry.is_file() {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    Ok(ResolvedHarnessLaunch {
        program: package_node(&entry)?,
        args: vec![entry.to_string_lossy().into_owned()],
        version: package_version(&entry),
    })
}

fn resolve_harness_launch(kind: HarnessKind) -> Result<ResolvedHarnessLaunch, NativeRuntimeError> {
    match kind {
        // Nano is upstream Pi: the same launcher resolution; only the version
        // gate differs (`harness_version_supported`).
        HarnessKind::Pi | HarnessKind::Nano => {
            let launch = resolve_pi_launch().map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
            if launch.leading_args.is_empty() {
                return Err(NativeRuntimeError::HarnessUnavailable);
            }
            if !launch.program.is_file() {
                // The package was found but no Node.js runs it: say so (Unix).
                return Err(if cfg!(unix) {
                    NativeRuntimeError::NodeUnavailable
                } else {
                    NativeRuntimeError::HarnessUnavailable
                });
            }
            // Every Node.js found is older than the package's `engines.node`:
            // Pi would exit at startup (`enableCompileCache` on Node.js 20).
            if launch.leading_args.first().is_some_and(|entry| {
                crate::node_runtime::shortfall(&launch.program, Path::new(entry)).is_some()
            }) {
                return Err(NativeRuntimeError::NodeUnavailable);
            }
            let version = launch
                .leading_args
                .first()
                .and_then(|path| package_version(Path::new(path)));
            Ok(ResolvedHarnessLaunch {
                program: launch.program,
                args: launch.leading_args,
                version,
            })
        }
        HarnessKind::PrimeAgent => {
            resolve_package_launch("prime-agent", "prime-agent", "dist/bundle/cli.js")
        }
        HarnessKind::Codex => resolve_package_launch("codex", "@openai/codex", "bin/codex.js"),
        HarnessKind::Hermes => resolve_hermes_launch(),
        HarnessKind::ClaudeCode => resolve_claude_launch(),
        // Resolved by the host from its descriptor registry, never here.
        HarnessKind::Acp(_) => Err(NativeRuntimeError::HarnessUnavailable),
    }
}

/// Resolves the user's own installed Claude Code executable and verifies its
/// identity and version with `claude --version`. Only a native executable is
/// accepted: `.cmd`/`.ps1`/`.bat` shims need a shell, which is never used.
/// `PIUI_CLAUDE_BIN` is an authoritative override without fallback.
fn resolve_claude_launch() -> Result<ResolvedHarnessLaunch, NativeRuntimeError> {
    let program = claude_executable_candidates()
        .into_iter()
        .find(|candidate| is_native_claude_executable(candidate))
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    let version = probe_claude_version(&program);
    Ok(ResolvedHarnessLaunch {
        program,
        args: Vec::new(),
        version,
    })
}

fn claude_executable_candidates() -> Vec<PathBuf> {
    if let Some(value) = std::env::var_os("PIUI_CLAUDE_BIN") {
        return vec![PathBuf::from(value)];
    }
    let executable = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let mut candidates = Vec::new();
    if cfg!(windows) {
        // The npm package installs the native executable itself as
        // `bin/claude.exe`; the global `claude.cmd` shim is never used.
        candidates.extend(
            global_package_roots()
                .into_iter()
                .map(|root| root.join("@anthropic-ai/claude-code/bin/claude.exe")),
        );
        if let Ok(home) = native_home_dir() {
            candidates.push(home.join(".local/bin/claude.exe"));
        }
    } else {
        if let Ok(home) = native_home_dir() {
            candidates.push(home.join(".local/bin/claude"));
            candidates.push(home.join(".claude/local/claude"));
        }
        candidates.extend(global_package_roots().into_iter().flat_map(|root| {
            let bin = root.join("@anthropic-ai/claude-code/bin");
            [bin.join("claude.exe"), bin.join("claude")]
        }));
    }
    if let Some(path) = crate::search_path::current() {
        // Relative PATH entries would resolve against an arbitrary working
        // directory and are never searched.
        candidates.extend(
            std::env::split_paths(&path)
                .filter(|directory| directory.is_absolute())
                .map(|directory| directory.join(executable)),
        );
    }
    candidates
}

fn is_native_claude_executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    if cfg!(windows) {
        return path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    }
    // A `.js` entry needs an interpreter; only a native executable is spawned.
    !path
        .extension()
        .is_some_and(|extension| matches!(extension.to_str(), Some("js" | "cjs" | "mjs")))
}

/// Parses `claude --version` output such as `2.1.232 (Claude Code)`. The
/// product marker proves the executable is Claude Code, not another `claude`.
fn parse_claude_version(output: &str) -> Option<String> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let version = line.strip_suffix("(Claude Code)")?.trim();
    parse_version_core(version)?;
    Some(version.to_owned())
}

fn parse_version_core(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let parsed = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(parsed)
}

struct ClaudeVersionProbe {
    length: u64,
    modified: Option<std::time::SystemTime>,
    probed_at: std::time::Instant,
    version: Option<String>,
}

/// Runs `claude --version` at most once per executable revision. Discovery is
/// otherwise filesystem-only, so the result is cached; a failed probe is
/// retried after [`CLAUDE_VERSION_RETRY`]. Probes are serialized by the cache.
fn probe_claude_version(program: &Path) -> Option<String> {
    static CACHE: OnceLock<StdMutex<HashMap<PathBuf, ClaudeVersionProbe>>> = OnceLock::new();
    let metadata = std::fs::metadata(program).ok()?;
    let length = metadata.len();
    let modified = metadata.modified().ok();
    let mut cache = CACHE
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .ok()?;
    if let Some(probe) = cache.get(program)
        && probe.length == length
        && probe.modified == modified
        && (probe.version.is_some() || probe.probed_at.elapsed() < CLAUDE_VERSION_RETRY)
    {
        return probe.version.clone();
    }
    let version = run_claude_version(program);
    cache.insert(
        program.to_path_buf(),
        ClaudeVersionProbe {
            length,
            modified,
            probed_at: std::time::Instant::now(),
            version: version.clone(),
        },
    );
    version
}

/// The contained bridge process: the fixed bootstrap reads the bridge source
/// from stdin. Operator capabilities are never inherited; a Claude Code
/// bridge additionally starts without any non-subscription credential,
/// provider switch, billing override or parent-session coupling. An ACP
/// bridge (`acp_environment` = the launch's allowlisted names) starts from
/// a cleared environment: the base locations plus exactly those names, which
/// its agent inherits.
fn bridge_command(
    node: &Path,
    config: &NativeRuntimeConfig,
    acp_names: Option<&[String]>,
) -> std::process::Command {
    let mut standard = std::process::Command::new(node);
    #[cfg(unix)]
    {
        // A desktop launch lacks the login shell's PATH; the harness the
        // bridge starts needs it (the cleared branches below add it back).
        if let Some(path) = crate::search_path::current() {
            standard.env("PATH", path);
        }
    }
    for name in OPERATOR_ENVIRONMENT {
        standard.env_remove(name);
    }
    standard.env_remove(prime_nano::SOURCE_ENV);
    standard.env_remove(crate::codex_nano::SOURCE_ENV);
    if config.harness == HarnessKind::ClaudeCode {
        scrub_claude_environment(&mut standard);
    }
    if let Some(names) = acp_names {
        let host = crate::search_path::host_environment();
        standard.env_clear().envs(acp_environment(&host, names));
    }
    if config.harness == HarnessKind::Nano {
        // A Nano bridge inherits only the OS allowlist; its relay key comes
        // through this process environment, never the initialize frame.
        let host = crate::search_path::host_environment();
        standard
            .env_clear()
            .envs(crate::nano::nano_bridge_environment(&host, cfg!(windows)));
        #[cfg(bundled_nano_runtime)]
        if let Some(tools) = node.parent().filter(|directory| directory.is_absolute()) {
            let inherited_path = crate::search_path::current().unwrap_or_default();
            let paths = std::iter::once(tools.to_path_buf())
                .chain(std::env::split_paths(&inherited_path).filter(|path| path.is_absolute()));
            let path = std::env::join_paths(paths).unwrap_or_else(|_| tools.as_os_str().to_owned());
            standard.env("PATH", path);
            // Pi resolves fd and rg by name. Windows must search the bundle
            // ahead of executables in the project working directory.
            standard.env("NoDefaultCurrentDirectoryInExePath", "1");
        }
        if let Some(nano) = config.nano.as_ref() {
            standard.env(
                crate::nano::NANO_RELAY_KEY_BRIDGE_ENV,
                nano.relay_key.expose(),
            );
        }
    }
    standard
        .args(["--input-type=module", "-e", NODE_BOOTSTRAP])
        .current_dir(process_directory(&config.cwd))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        standard.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    }
    standard
}

fn prime_nano_environment(command: &mut std::process::Command, source: &PrimeNanoSource) {
    let host = crate::search_path::host_environment();
    let home = source.home();
    let home_variables = [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
    ];
    let xdg_variables = [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
    ];
    command
        .env_clear()
        .envs(crate::nano::nano_bridge_environment(&host, cfg!(windows)))
        .env_remove("HOMEDRIVE")
        .env_remove("HOMEPATH")
        .envs(
            home_variables
                .into_iter()
                .chain(xdg_variables)
                .map(|name| (name, home)),
        )
        .envs(["TEMP", "TMP", "TMPDIR"].map(|name| (name, home.join("tmp"))))
        .env("PRIME_AGENT_CODING_AGENT_DIR", home.join("agent"))
        .env("PI_CODING_AGENT_DIR", home.join("agent"))
        .env("PRIME_AGENT_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1")
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .env(prime_nano::SOURCE_ENV, source.bridge_environment_value());
}

/// Removes every non-subscription credential, provider switch, billing
/// override and parent-session coupling from a Claude Code child environment.
fn scrub_claude_environment(command: &mut std::process::Command) {
    for name in CLAUDE_SCRUBBED_ENVIRONMENT
        .iter()
        .chain(OPERATOR_ENVIRONMENT)
    {
        command.env_remove(name);
    }
}

/// Executes `claude --version` inside the same containment as a runtime: a
/// Windows Job assigned before resume or an owned Unix process group. The
/// output is bounded and only the parsed version survives.
fn run_claude_version(program: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut command = std::process::Command::new(program);
    #[cfg(unix)]
    {
        if let Some(path) = crate::search_path::current() {
            command.env("PATH", path);
        }
    }
    scrub_claude_environment(&mut command);
    command
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    let mut job = WindowsJob::new().ok()?;
    let mut child = command.spawn().ok()?;
    #[cfg(windows)]
    {
        let resumed = ProcessId::new(child.id())
            .ok()
            .and_then(|pid| {
                job.assign_before_resume(SuspendedProcess::from_created_suspended(pid))
                    .ok()
            })
            .and_then(|assignment| job.resume_assigned(assignment).ok());
        if resumed.is_none() {
            let _ = job.force_terminate_tree();
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    }
    #[cfg(unix)]
    let mut group = {
        let Some(id) = i32::try_from(child.id())
            .ok()
            .and_then(|pid| ProcessGroupId::new(pid).ok())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        UnixProcessGroup::from_spawned_group(id)
    };
    let deadline = std::time::Instant::now() + CLAUDE_VERSION_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => break None,
        }
    };
    // The whole tree is retired whether or not the probe finished in time.
    #[cfg(windows)]
    {
        let _ = job.force_terminate_tree();
        let _ = job.close();
    }
    #[cfg(unix)]
    {
        let _ = group.force_terminate_tree();
        group.discard_after_supervisor_cleanup();
    }
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if !status.success() {
        return None;
    }
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(CLAUDE_VERSION_OUTPUT_LIMIT)
        .read_to_string(&mut output)
        .ok()?;
    parse_claude_version(&output)
}

/// Last native account verdict of Claude Code in this host process: set when
/// a start is refused because the login is not a Claude subscription, cleared
/// by the next start that verifies one. No credential is read or stored.
static CLAUDE_SIGN_IN_REQUIRED: AtomicBool = AtomicBool::new(false);

fn record_native_account(harness: HarnessKind, outcome: Result<(), &NativeRuntimeError>) {
    if harness != HarnessKind::ClaudeCode {
        return;
    }
    match outcome {
        Ok(()) => CLAUDE_SIGN_IN_REQUIRED.store(false, Ordering::Release),
        Err(NativeRuntimeError::Bridge(BridgeFailureCode::SubscriptionRequired)) => {
            CLAUDE_SIGN_IN_REQUIRED.store(true, Ordering::Release);
        }
        Err(_) => {}
    }
}

/// Whether the last Claude Code start was refused for a missing Claude
/// subscription login.
#[must_use]
pub fn claude_sign_in_required() -> bool {
    CLAUDE_SIGN_IN_REQUIRED.load(Ordering::Acquire)
}

fn resolve_hermes_launch() -> Result<ResolvedHarnessLaunch, NativeRuntimeError> {
    let root = std::env::var_os("PIUI_HERMES_ROOT")
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                std::env::var_os("LOCALAPPDATA")
                    .map(|base| PathBuf::from(base).join("hermes/hermes-agent"))
            } else {
                native_home_dir()
                    .ok()
                    .map(|home| home.join(".hermes/hermes-agent"))
            }
        })
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    let python = root.join(if cfg!(windows) {
        "venv/Scripts/python.exe"
    } else {
        "venv/bin/python"
    });
    if !python.is_file() {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    let manifest = std::fs::read_to_string(root.join("hermes_cli/__init__.py"))
        .map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
    let version = manifest.lines().find_map(parse_hermes_version);
    Ok(ResolvedHarnessLaunch {
        program: python,
        args: vec!["-m".into(), "acp_adapter".into()],
        version,
    })
}

/// Extracts `0.21.0` from a `__version__ = "0.21.0"` line of
/// `hermes_cli/__init__.py` (either quote style; a trailing comment is
/// ignored).
fn parse_hermes_version(line: &str) -> Option<String> {
    let value = line
        .strip_prefix("__version__")?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let quote = value
        .chars()
        .next()
        .filter(|quote| matches!(quote, '"' | '\''))?;
    let rest = &value[quote.len_utf8()..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_owned())
}

/// The folders that can hold the npm package `package`, most specific first:
/// the one its launcher on the search path points into (Unix; the symlink
/// names the prefix the user really runs), then the global package roots.
/// Discovery, the model catalog and a launch all find a package through this.
fn package_search_roots_in(
    launcher: &str,
    package: &str,
    relative_entry: &str,
    path_env: Option<OsString>,
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    #[cfg(unix)]
    if let Some(entry) =
        crate::real_rpc::package_entry_from_launchers(launcher, package, relative_entry, path_env)
    {
        let depth = Path::new(package).components().count()
            + Path::new(relative_entry).components().count();
        roots.extend(entry.ancestors().nth(depth).map(Path::to_path_buf));
    }
    #[cfg(not(unix))]
    let _ = (launcher, package, relative_entry, path_env);
    roots.extend(global_package_roots());
    roots
}

/// The entry file of a Node-packaged harness (`<root>/<package>/<entry>`).
fn find_package_entry_in(
    launcher: &str,
    package: &str,
    relative_entry: &str,
    path_env: Option<OsString>,
) -> Option<PathBuf> {
    package_search_roots_in(launcher, package, relative_entry, path_env)
        .into_iter()
        .map(|root| root.join(package).join(relative_entry))
        .find(|path| path.is_file())
}

fn resolve_package_launch(
    launcher: &str,
    package: &str,
    relative_entry: &str,
) -> Result<ResolvedHarnessLaunch, NativeRuntimeError> {
    let entry = find_package_entry_in(
        launcher,
        package,
        relative_entry,
        crate::search_path::current(),
    )
    .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    let node = package_node(&entry)?;
    let version = package_version(&entry);
    Ok(ResolvedHarnessLaunch {
        program: node,
        args: vec![entry.to_string_lossy().into_owned()],
        version,
    })
}

/// The Node.js that runs a package entry: a valid `PIUI_NODE` first, then the
/// Node.js of the package's own prefix (Unix), then the one on the search path.
fn package_node(entry: &Path) -> Result<PathBuf, NativeRuntimeError> {
    package_node_in(
        entry,
        std::env::var_os("PIUI_NODE"),
        crate::search_path::current(),
    )
}

fn package_node_in(
    entry: &Path,
    override_program: Option<OsString>,
    path_env: Option<OsString>,
) -> Result<PathBuf, NativeRuntimeError> {
    if let Some(node) = valid_node_override(override_program) {
        return Ok(node);
    }
    #[cfg(unix)]
    if let Some(node) = crate::real_rpc::node_beside_package(entry) {
        return Ok(node);
    }
    #[cfg(not(unix))]
    let _ = entry;
    resolve_node_in(None, path_env)
}

/// Whether the installed plain Pi registers session MCP servers
/// (`pi.registerMcpServer`, Pi 1.4.0 and newer). An older or unidentified
/// installation does not get them offered.
#[must_use]
pub fn installed_pi_takes_session_mcp() -> bool {
    let version = resolve_pi_launch().ok().and_then(|launch| {
        launch
            .leading_args
            .first()
            .and_then(|entry| package_version(Path::new(entry)))
    });
    pi_version_takes_session_mcp(version.as_deref())
}

fn pi_version_takes_session_mcp(version: Option<&str>) -> bool {
    // The same minimum as the Nano lane: both rely on Pi 1.4.0 extension APIs.
    NANO_PI.check(version).admits()
}

fn package_version(entry: &Path) -> Option<String> {
    for ancestor in entry.ancestors().skip(1) {
        let manifest = ancestor.join("package.json");
        if !manifest.is_file() {
            continue;
        }
        let value: Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
        if let Some(version) = value.get("version").and_then(Value::as_str) {
            return Some(version.to_owned());
        }
    }
    None
}

/// Whether this process can start a bridge that needs the system Node runtime.
#[must_use]
pub fn system_node_available() -> bool {
    resolve_node().is_ok()
}

pub(crate) fn resolve_node() -> Result<PathBuf, NativeRuntimeError> {
    resolve_node_in(std::env::var_os("PIUI_NODE"), crate::search_path::current())
}

/// `PIUI_NODE` when it names an existing absolute file.
fn valid_node_override(value: Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    (path.is_absolute() && path.is_file()).then_some(path)
}

fn resolve_node_in(
    override_program: Option<OsString>,
    path: Option<OsString>,
) -> Result<PathBuf, NativeRuntimeError> {
    if let Some(node) = valid_node_override(override_program) {
        return Ok(node);
    }
    let names: &[&str] = if cfg!(windows) {
        &["node.exe", "node"]
    } else {
        &["node"]
    };
    let path = path.ok_or(NativeRuntimeError::NodeUnavailable)?;
    for directory in std::env::split_paths(&path) {
        for name in names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(NativeRuntimeError::NodeUnavailable)
}

/// The folders that can hold globally installed npm packages (shared with the
/// Pi resolver).
fn global_package_roots() -> Vec<PathBuf> {
    crate::real_rpc::global_package_roots()
}

fn capability(supported: bool, enforcement: Enforcement, reason: Option<&str>) -> Capability {
    Capability {
        supported,
        enforcement,
        reason: reason.map(str::to_owned),
    }
}

fn unavailable_capabilities(reason: &str) -> HarnessCapabilities {
    let unavailable = capability(false, Enforcement::Unsupported, Some(reason));
    HarnessCapabilities {
        prompt: unavailable.clone(),
        resume: unavailable.clone(),
        models: unavailable.clone(),
        approvals: unavailable.clone(),
        instructions: unavailable.clone(),
        tool_policy: unavailable.clone(),
        native_subagents: unavailable,
    }
}

/// Side-effect-free capability description for scheduler admission. If the
/// installed version or platform is not verified, every capability is returned
/// unsupported so no durable task can reserve against an unproven adapter.
///
/// A cached Claude Code sign-in verdict is not a capability: every start
/// verifies the login again at the native handshake, before any task text is
/// written, and a refusal there is a typed pre-execution failure. So a step
/// runs again as soon as the user has signed in.
#[must_use]
pub fn offline_harness_capabilities(kind: HarnessKind) -> HarnessCapabilities {
    let summary = probe_native_harnesses()
        .into_iter()
        .find(|summary| summary.kind == kind);
    if !summary.is_some_and(|summary| summary.status == HarnessAvailability::Available) {
        return unavailable_capabilities(
            "The installed native adapter is unavailable or unverified.",
        );
    }
    verified_harness_capabilities(kind)
}

/// Capabilities of a verified, available adapter.
fn verified_harness_capabilities(kind: HarnessKind) -> HarnessCapabilities {
    match kind {
        // Nano is Pi minus workspace-write, the coordinator, host tools and
        // native subagents. Permission modes are the only tool-side setting:
        // `read-only` restricts Pi to its read tools natively and an empty
        // set runs no tool; per-tool allowlists are not exposed.
        HarnessKind::Nano => HarnessCapabilities {
            prompt: capability(true, Enforcement::Native, None),
            resume: capability(true, Enforcement::Native, None),
            models: capability(
                true,
                Enforcement::Native,
                Some("Models are the entitled Nano modes served by the host."),
            ),
            approvals: capability(
                true,
                Enforcement::Native,
                Some("The approval guard asks before bash, write and edit in native mode."),
            ),
            instructions: capability(true, Enforcement::Native, None),
            tool_policy: capability(
                true,
                Enforcement::Native,
                Some(
                    "Nano supports the native read-only policy or no tools; per-tool allowlists are not exposed.",
                ),
            ),
            native_subagents: capability(
                false,
                Enforcement::Unsupported,
                Some("Nano has no native subagents."),
            ),
        },
        HarnessKind::Pi => HarnessCapabilities {
            prompt: capability(true, Enforcement::Native, None),
            resume: capability(true, Enforcement::Native, None),
            models: capability(true, Enforcement::Native, None),
            approvals: capability(true, Enforcement::Native, None),
            instructions: capability(true, Enforcement::Native, None),
            tool_policy: capability(
                true,
                Enforcement::Native,
                Some("Pi RPC supports a native read-only or explicit tool allowlist policy."),
            ),
            native_subagents: capability(
                false,
                Enforcement::Unsupported,
                Some("Native subagent policy is not exposed by Pi RPC."),
            ),
        },
        HarnessKind::PrimeAgent => HarnessCapabilities {
            prompt: capability(true, Enforcement::Native, None),
            resume: capability(true, Enforcement::Native, None),
            models: capability(true, Enforcement::Native, None),
            approvals: capability(
                false,
                Enforcement::Unsupported,
                Some("Prime headless approval mapping is not implemented."),
            ),
            instructions: capability(true, Enforcement::Native, None),
            tool_policy: capability(true, Enforcement::Native, None),
            native_subagents: capability(true, Enforcement::Native, None),
        },
        HarnessKind::Hermes => HarnessCapabilities {
            prompt: capability(true, Enforcement::Native, None),
            resume: capability(true, Enforcement::Native, None),
            models: capability(true, Enforcement::Native, None),
            approvals: capability(true, Enforcement::Native, None),
            instructions: capability(true, Enforcement::Coordinator, None),
            tool_policy: capability(
                false,
                Enforcement::Unsupported,
                Some("Hermes ACP does not expose per-session tool restrictions."),
            ),
            native_subagents: capability(
                false,
                Enforcement::Unsupported,
                Some("Hermes ACP does not expose native delegation restrictions."),
            ),
        },
        HarnessKind::Codex => HarnessCapabilities {
            prompt: capability(true, Enforcement::Native, None),
            resume: capability(true, Enforcement::Native, None),
            models: capability(true, Enforcement::Native, None),
            approvals: capability(true, Enforcement::Native, None),
            instructions: capability(true, Enforcement::Native, None),
            tool_policy: capability(
                false,
                Enforcement::Unsupported,
                Some("Codex app-server has no restrictive tool allowlist contract."),
            ),
            native_subagents: capability(true, Enforcement::Native, None),
        },
        // These labels describe managed runs, the only consumer of the offline
        // table. They are Claude Code's own engine, not an OS sandbox.
        HarnessKind::ClaudeCode => HarnessCapabilities {
            prompt: capability(true, Enforcement::Native, None),
            resume: capability(true, Enforcement::Native, None),
            models: capability(
                true,
                Enforcement::Native,
                Some("Models and effort levels come from the Claude Code initialize catalog."),
            ),
            approvals: capability(
                true,
                Enforcement::Native,
                Some(
                    "Claude Code permission prompts; read-only and workspace-write sessions can only deny them.",
                ),
            ),
            instructions: capability(
                true,
                Enforcement::Native,
                Some("Appended to Claude Code's own system prompt; the base prompt is kept."),
            ),
            tool_policy: capability(
                true,
                Enforcement::Native,
                Some(
                    "Claude Code built-in tool allowlist; user MCP servers are excluded under a policy.",
                ),
            ),
            native_subagents: capability(
                true,
                Enforcement::Coordinator,
                Some(
                    "Managed runs disable the native Agent tool and delegate through the Nano Desktop coordinator.",
                ),
            ),
        },
        HarnessKind::Acp(_) => acp_harness_capabilities(),
    }
}

/// Capabilities of an available generic ACP agent. The protocol has no
/// per-session tool, file or delegation restriction; instructions travel with
/// the first prompt (PiUI-composed text, not a replacement system prompt).
#[must_use]
pub fn acp_harness_capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        prompt: capability(true, Enforcement::Native, None),
        resume: capability(
            true,
            Enforcement::Native,
            Some("Only when the agent advertises session/load."),
        ),
        models: capability(
            true,
            Enforcement::Native,
            Some("Models, modes and reasoning come from the agent's own session options."),
        ),
        approvals: capability(true, Enforcement::Native, None),
        instructions: capability(
            true,
            Enforcement::Coordinator,
            Some("Sent with the first prompt; the agent keeps its own system prompt."),
        ),
        tool_policy: capability(
            false,
            Enforcement::Unsupported,
            Some("ACP does not expose per-session tool restrictions."),
        ),
        native_subagents: capability(
            false,
            Enforcement::Unsupported,
            Some("ACP does not expose native delegation restrictions."),
        ),
    }
}

/// Tested version range of each built-in adapter. Plain Pi is resolved from its
/// own verified CLI launcher and has none; Nano requires upstream Pi 1.4.0 or
/// newer; each ACP descriptor declares its own (host registry).
fn harness_version_range(kind: HarnessKind) -> Option<VerifiedRange> {
    match kind {
        HarnessKind::Codex => Some(CODEX_APP_SERVER),
        HarnessKind::ClaudeCode => Some(CLAUDE_CODE),
        HarnessKind::PrimeAgent => Some(PRIME_AGENT),
        HarnessKind::Hermes => Some(HERMES),
        HarnessKind::Nano => Some(NANO_PI),
        HarnessKind::Pi | HarnessKind::Acp(_) => None,
    }
}

/// Whether an installed native version may launch: from the adapter's minimum
/// on, newer-than-tested releases included. An older or unrecognized version
/// (for Claude Code and Codex that includes a missing identity line) does not.
fn harness_version_supported(kind: HarnessKind, version: Option<&str>) -> bool {
    match harness_version_range(kind) {
        Some(range) => range.check(version).admits(),
        None => kind == HarnessKind::Pi,
    }
}

/// Fixed discovery reason (a locale-catalog key) for a version that is not
/// admitted; `None` when it is.
fn version_refusal_reason(kind: HarnessKind, version: Option<&str>) -> Option<&'static str> {
    if harness_version_supported(kind, version) {
        return None;
    }
    if kind == HarnessKind::ClaudeCode && version.is_none() {
        return Some("Claude Code could not be verified with `claude --version`.");
    }
    Some(
        harness_version_range(kind)
            .and_then(|range| range.check(version).unverified_reason())
            .unwrap_or("The installed native harness version is not supported by this adapter."),
    )
}

/// Fixed discovery reason (a locale-catalog key) where native lifecycle
/// containment has not been verified yet.
const CONTAINMENT_UNVERIFIED_REASON: &str =
    "Native lifecycle containment is not yet verified on this platform.";

/// Fixed discovery reason (a locale-catalog key) when no Node.js runtime is
/// found. Every bridge runs on Node.js, so a harness that is installed but has
/// no Node.js to start its bridge is not ready.
const NODE_UNAVAILABLE_REASON: &str = if cfg!(unix) {
    "Node.js was not found. Install Node.js or set PIUI_NODE to its full path, then choose Check again."
} else {
    "Node is unavailable."
};

/// Offline installed-harness metadata. This performs filesystem reads only,
/// except Claude Code's cached `claude --version` identity probe.
///
/// A version newer than the tested range is `Available` with
/// `version_status: Newer` and no reason; only a version below the minimum or
/// one that cannot be recognized is `Unverified`.
///
/// The result is reused for `DISCOVERY_CACHE_TTL` while the discovery inputs
/// are unchanged (`DiscoveryKey`); `invalidate_native_harness_probe`
/// drops it. Launching never reads this cache: every start resolves and
/// verifies its own launch (`resolve_harness_launch_for_config`).
#[must_use]
pub fn probe_native_harnesses() -> Vec<NativeHarnessSummary> {
    NATIVE_DISCOVERY.get_or_probe(
        DiscoveryKey::current(),
        std::time::Instant::now(),
        DISCOVERY_CACHE_TTL,
        discover_native_harnesses,
    )
}

/// Drops the cached discovery so the next probe reads the machine again. The
/// user's "check again" action calls it.
pub fn invalidate_native_harness_probe() {
    NATIVE_DISCOVERY.invalidate();
}

fn discover_native_harnesses() -> Vec<NativeHarnessSummary> {
    HarnessKind::ALL
        .into_iter()
        .map(discover_native_harness)
        .collect()
}

fn discover_native_harness(kind: HarnessKind) -> NativeHarnessSummary {
    #[cfg(bundled_nano_runtime)]
    if kind == HarnessKind::Nano {
        let version = Some(crate::bundled_nano::PI_VERSION);
        let reason = version_refusal_reason(kind, version);
        return NativeHarnessSummary {
            kind,
            name: kind.display_name().into(),
            installed: true,
            version: version.map(str::to_owned),
            status: if reason.is_none() {
                HarnessAvailability::Available
            } else {
                HarnessAvailability::Unverified
            },
            reason: reason.map(str::to_owned),
            location: std::env::current_exe().ok(),
            version_status: reason.is_none().then_some(NativeVersionStatus::Verified),
        };
    }
    match resolve_harness_launch(kind) {
        Ok(launch) => {
            // Unix: Claude Code, Hermes and native ACP agents are found
            // without Node.js, yet every session and catalog probe starts a
            // Node.js bridge, so "ready" would be followed by a failed load.
            if cfg!(unix) && resolve_node().is_err() {
                return NativeHarnessSummary {
                    kind,
                    name: kind.display_name().into(),
                    installed: true,
                    version: launch.version,
                    status: HarnessAvailability::Unavailable,
                    reason: Some(NODE_UNAVAILABLE_REASON.into()),
                    location: None,
                    version_status: None,
                };
            }
            let version_status = harness_version_range(kind)
                .and_then(|range| range.check(launch.version.as_deref()).status());
            // Windows: a job object. Linux: the bridge's own process group,
            // retired by the host on stop and by the bridge when the host is
            // gone (`linux_session_stop_ends_tool_processes_left_in_the_bridge_group`,
            // bridge/runner.test.mjs). A descendant that starts its own
            // session (`setsid`) leaves the group; macOS is unverified.
            let platform_verified = cfg!(any(windows, target_os = "linux"));
            let (status, reason) =
                if let Some(reason) = version_refusal_reason(kind, launch.version.as_deref()) {
                    (HarnessAvailability::Unverified, Some(reason.into()))
                } else if !platform_verified {
                    (
                        HarnessAvailability::Unverified,
                        Some(CONTAINMENT_UNVERIFIED_REASON.into()),
                    )
                } else if kind == HarnessKind::ClaudeCode && claude_sign_in_required() {
                    // Still startable: the next start verifies the native login again.
                    (
                        HarnessAvailability::Available,
                        Some(CLAUDE_SIGN_IN_MESSAGE.into()),
                    )
                } else {
                    (HarnessAvailability::Available, None)
                };
            // The entry script of a Node package, else the executable.
            let location = launch
                .args
                .first()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .unwrap_or(launch.program);
            NativeHarnessSummary {
                kind,
                name: kind.display_name().into(),
                installed: true,
                version: launch.version,
                status,
                reason,
                location: Some(location),
                version_status,
            }
        }
        Err(NativeRuntimeError::NodeUnavailable) => {
            let too_old = node_too_old_reason(kind);
            NativeHarnessSummary {
                kind,
                name: kind.display_name().into(),
                installed: too_old.is_some(),
                version: None,
                status: HarnessAvailability::Unavailable,
                reason: Some(too_old.unwrap_or_else(|| NODE_UNAVAILABLE_REASON.into())),
                location: None,
                version_status: None,
            }
        }
        Err(_) => NativeHarnessSummary {
            kind,
            name: kind.display_name().into(),
            installed: false,
            version: None,
            status: HarnessAvailability::Unavailable,
            reason: Some("The native harness is not installed.".into()),
            location: None,
            version_status: None,
        },
    }
}

/// Pi is installed, yet every Node.js found is older than its `engines.node`.
fn node_too_old_reason(kind: HarnessKind) -> Option<String> {
    if !matches!(kind, HarnessKind::Pi | HarnessKind::Nano) {
        return None;
    }
    let launch = resolve_pi_launch().ok()?;
    let entry = launch.leading_args.first()?;
    let (required, found) = crate::node_runtime::shortfall(&launch.program, Path::new(entry))?;
    Some(format!(
        "Pi needs Node.js {} or newer, but the Node.js it found is {}. Install a newer Node.js (nvm, fnm or your package manager) or set PIUI_PI_NODE to its full path, then choose Check again.",
        crate::node_runtime::display(required),
        crate::node_runtime::display(found),
    ))
}

/// How long a native discovery result is reused.
const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(30);

/// Every process environment variable that discovery reads (`resolve_node`,
/// `resolve_pi_launch`, `global_package_roots`, `native_home_dir`,
/// `claude_executable_candidates`, `resolve_hermes_launch`). The effective
/// search path (login shell, install folders) is a separate key field.
const DISCOVERY_ENVIRONMENT: &[&str] = &[
    "PATH",
    "APPDATA",
    "LOCALAPPDATA",
    "HOME",
    "USERPROFILE",
    "PIUI_NODE",
    "PIUI_PI_CLI",
    "PIUI_PI_NODE",
    "PIUI_HERMES_ROOT",
    "PIUI_CLAUDE_BIN",
    "PNPM_HOME",
];

/// The inputs of one discovery run. A cached result is reused only for an
/// equal key, so a changed environment never returns another run's result.
/// The working directory is included because relative `PATH` or `PIUI_PI_CLI`
/// entries resolve against it; the sign-in verdict is part of the result.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DiscoveryKey {
    environment: Vec<Option<std::ffi::OsString>>,
    /// The search path discovery used: it changes when the login shell answers
    /// or "Check again" runs it, with the process `PATH` unchanged.
    search_path: Option<std::ffi::OsString>,
    working_directory: Option<PathBuf>,
    claude_sign_in_required: bool,
}

impl DiscoveryKey {
    fn current() -> Self {
        Self {
            environment: DISCOVERY_ENVIRONMENT
                .iter()
                .copied()
                .map(std::env::var_os)
                .collect(),
            search_path: crate::search_path::current(),
            working_directory: std::env::current_dir().ok(),
            claude_sign_in_required: claude_sign_in_required(),
        }
    }
}

static NATIVE_DISCOVERY: DiscoveryCache<DiscoveryKey, Vec<NativeHarnessSummary>> =
    DiscoveryCache::new();

struct CachedDiscovery<K, T> {
    key: K,
    probed_at: std::time::Instant,
    value: T,
}

struct DiscoverySlot<K, T> {
    /// Bumped by every invalidation; a probe that began before one is not stored.
    generation: u64,
    entry: Option<CachedDiscovery<K, T>>,
}

/// A single-entry, time-limited result cache. The lock is never held while
/// probing, so concurrent callers may both probe; the last one is kept.
struct DiscoveryCache<K, T> {
    slot: StdMutex<DiscoverySlot<K, T>>,
}

impl<K, T> DiscoveryCache<K, T> {
    const fn new() -> Self {
        Self {
            slot: StdMutex::new(DiscoverySlot {
                generation: 0,
                entry: None,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DiscoverySlot<K, T>> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn invalidate(&self) {
        let mut slot = self.lock();
        slot.generation = slot.generation.wrapping_add(1);
        slot.entry = None;
    }
}

impl<K: PartialEq, T: Clone> DiscoveryCache<K, T> {
    /// The cached value for an equal `key` younger than `ttl` at `now`, else
    /// the result of `probe`.
    fn get_or_probe(
        &self,
        key: K,
        now: std::time::Instant,
        ttl: Duration,
        probe: impl FnOnce() -> T,
    ) -> T {
        let generation = {
            let slot = self.lock();
            if let Some(entry) = &slot.entry
                && entry.key == key
                && now.saturating_duration_since(entry.probed_at) < ttl
            {
                return entry.value.clone();
            }
            slot.generation
        };
        let value = probe();
        let mut slot = self.lock();
        if slot.generation == generation {
            slot.entry = Some(CachedDiscovery {
                key,
                probed_at: now,
                value: value.clone(),
            });
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capabilities() -> Value {
        json!({
            "prompt": {"supported":true,"enforcement":"native"},
            "resume": {"supported":true,"enforcement":"native"},
            "models": {"supported":true,"enforcement":"native"},
            "approvals": {"supported":true,"enforcement":"native"},
            "instructions": {"supported":false,"enforcement":"unsupported"},
            "toolPolicy": {"supported":true,"enforcement":"native"},
            "nativeSubagents": {"supported":false,"enforcement":"unsupported"}
        })
    }

    fn test_config() -> NativeRuntimeConfig {
        let cwd = std::env::current_dir().expect("cwd");
        NativeRuntimeConfig {
            harness: HarnessKind::Pi,
            cwd: cwd.clone(),
            session_dir: cwd,
            native_id: None,
            native_path: None,
            fork: None,
            title: None,
            model: None,
            thinking_level: None,
            base_instructions: None,
            service_tier: None,
            resource_rules: None,
            instructions: None,
            permission_mode: PermissionMode::Native,
            network_access: false,
            allowed_tools: None,
            native_subagents: None,
            background_tasks: None,
            daemon_socket: None,
            package_root: None,
            agent_dir: None,
            kernel_python: None,
            coordination: false,
            plugin_mcp_servers: Vec::new(),
            host_tools: Vec::new(),
            nano: None,
        }
    }

    #[test]
    fn fork_configuration_matches_the_native_wire_shape_and_redacts_debug() {
        let mut config = test_config();
        assert!(
            serde_json::to_value(&config)
                .expect("config")
                .get("fork")
                .is_none()
        );
        config.harness = HarnessKind::ClaudeCode;
        let fork = NativeFork {
            native_id: "private-source-id".into(),
            native_path: Some(config.cwd.join("source.jsonl")),
            before_block_id: Some("source-message-id".into()),
        };
        let value = serde_json::to_value(&fork).expect("native fork");
        assert_eq!(value["nativeId"], json!("private-source-id"));
        assert_eq!(value["beforeBlockId"], json!("source-message-id"));
        assert_eq!(
            serde_json::from_value::<NativeFork>(value.clone()).expect("fork round trip"),
            fork
        );
        config.fork = Some(fork);
        let initialize = serde_json::to_value(&config).expect("fork config");
        assert_eq!(initialize["fork"], value);
        assert!(initialize.get("nativeId").is_none());
        let debug = format!("{config:?}");
        assert!(debug.contains("has_fork: true"));
        assert!(!debug.contains("private-source-id"));
        assert!(!debug.contains("source-message-id"));
        assert!(!debug.contains("source.jsonl"));
        assert_eq!(
            serde_json::to_value(NativeFork {
                native_id: "source-id".into(),
                native_path: None,
                before_block_id: None,
            })
            .expect("fork at end"),
            json!({"nativeId": "source-id"})
        );
    }

    #[test]
    fn fork_validation_allows_only_unbound_standalone_claude_codex_and_pi() {
        let mut config = test_config();
        config.fork = Some(NativeFork {
            native_id: "source-id".into(),
            native_path: None,
            before_block_id: None,
        });
        for harness in [HarnessKind::ClaudeCode, HarnessKind::Codex] {
            config.harness = harness;
            assert!(harness.supports_native_branch());
            assert_eq!(validate_config(&config), Ok(()));
            config.fork.as_mut().expect("fork").before_block_id = Some(" ".into());
            assert_eq!(
                validate_config(&config),
                Ok(()),
                "a non-control id may contain spaces"
            );
            config.fork.as_mut().expect("fork").before_block_id = None;
            config.native_id = Some("already-bound".into());
            assert_eq!(
                validate_config(&config),
                Err(NativeRuntimeError::InvalidConfiguration)
            );
            config.native_id = None;
            config.coordination = true;
            assert_eq!(
                validate_config(&config),
                Err(NativeRuntimeError::InvalidConfiguration)
            );
            config.coordination = false;
        }
        // Pi copies a session file, so its fork must name one.
        config.harness = HarnessKind::Pi;
        assert!(HarnessKind::Pi.supports_native_branch());
        assert_eq!(
            validate_config(&config),
            Err(NativeRuntimeError::InvalidConfiguration),
            "a Pi fork without its source file"
        );
        config.fork.as_mut().expect("fork").native_path = Some(config.cwd.join("source.jsonl"));
        assert_eq!(validate_config(&config), Ok(()));
        config.fork.as_mut().expect("fork").before_block_id = Some("pi-entry-cut".into());
        assert_eq!(validate_config(&config), Ok(()));
        config.native_id = Some("already-bound".into());
        assert_eq!(
            validate_config(&config),
            Err(NativeRuntimeError::InvalidConfiguration)
        );
        config.native_id = None;
        config.fork.as_mut().expect("fork").native_path = None;
        config.fork.as_mut().expect("fork").before_block_id = None;
        for harness in [
            HarnessKind::Nano,
            HarnessKind::PrimeAgent,
            HarnessKind::Hermes,
            HarnessKind::Acp(AcpAgentId::new("opencode").expect("agent id")),
        ] {
            config.harness = harness;
            assert!(!harness.supports_native_branch());
            assert_eq!(
                validate_config(&config),
                Err(NativeRuntimeError::InvalidConfiguration)
            );
        }
        config.harness = HarnessKind::ClaudeCode;
        for invalid in [
            NativeFork {
                native_id: String::new(),
                native_path: None,
                before_block_id: None,
            },
            NativeFork {
                native_id: "source".into(),
                native_path: Some(PathBuf::from("relative.jsonl")),
                before_block_id: None,
            },
            NativeFork {
                native_id: "source".into(),
                native_path: None,
                before_block_id: Some(String::new()),
            },
            NativeFork {
                native_id: "source".into(),
                native_path: None,
                before_block_id: Some("cut\npoint".into()),
            },
            NativeFork {
                native_id: "source".into(),
                native_path: None,
                before_block_id: Some("x".repeat(257)),
            },
        ] {
            config.fork = Some(invalid);
            assert_eq!(
                validate_config(&config),
                Err(NativeRuntimeError::InvalidConfiguration)
            );
        }
    }

    #[test]
    fn fork_refusals_keep_the_native_branch_failure_codes() {
        assert_eq!(
            map_bridge_failure("branch-unsupported"),
            BridgeFailureCode::BranchUnsupported
        );
        assert_eq!(
            map_bridge_failure("branch-point-not-found"),
            BridgeFailureCode::BranchPointNotFound
        );
    }

    #[test]
    fn prime_nano_launch_keeps_its_key_off_native_launches_and_initialize() {
        let mut config = test_config();
        config.harness = HarnessKind::PrimeAgent;
        let home = config.cwd.join("prime-nano-test-home");
        let key = "z".repeat(43);
        let source = PrimeNanoSource::new(
            "http://127.0.0.1:3219/c/1/v1",
            &key,
            vec![prime_nano::PrimeNanoMode {
                id: "auto".into(),
                name: "Auto".into(),
                context_window: None,
                max_output_tokens: None,
            }],
            home.clone(),
        )
        .expect("source");
        assert!(valid_prime_nano_options(&config));
        config.allowed_tools = Some(vec!["ipython".to_owned()]);
        assert!(!valid_prime_nano_options(&config));
        config.allowed_tools = Some(vec!["board".to_owned()]);
        assert!(!valid_prime_nano_options(&config));
        config.host_tools = vec![HostTool::Board];
        assert!(valid_prime_nano_options(&config));
        config.coordination = true;
        assert!(!valid_prime_nano_options(&config));

        let command = bridge_command(Path::new("node"), &config, None);
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == prime_nano::SOURCE_ENV && value.is_none())
        );
        let mut command = command;
        prime_nano_environment(&mut command, &source);
        let entries: Vec<_> = command.get_envs().collect();
        assert_eq!(
            entries
                .iter()
                .filter(
                    |(_, value)| value.is_some_and(|value| value.to_string_lossy().contains(&key))
                )
                .count(),
            1
        );
        assert!(
            entries
                .iter()
                .any(|(name, value)| *name == prime_nano::SOURCE_ENV && value.is_some())
        );
        assert!(
            entries
                .iter()
                .any(|(name, value)| *name == "USERPROFILE" && *value == Some(home.as_os_str()))
        );
        let initialize = InitializeConfig {
            config: &config,
            runtime_program: "node".into(),
            runtime_args: Vec::new(),
            pool_host: false,
            catalog_only: false,
            acp: None,
        };
        assert!(
            !serde_json::to_string(&initialize)
                .expect("bridge frame")
                .contains(&key)
        );
    }

    fn nano_launch(guard: bool) -> NanoRuntimeLaunch {
        let root = std::env::current_dir().expect("cwd");
        NanoRuntimeLaunch {
            agent_dir: root.join("nano-agent"),
            bundle_cache_dir: root.join("runtime"),
            guard_extension: guard.then(|| root.join("nano-agent").join("nano-guard.ts")),
            relay_key: NanoRelayKey::new("rk-test-secret"),
        }
    }

    fn nano_config() -> NativeRuntimeConfig {
        let mut config = test_config();
        config.harness = HarnessKind::Nano;
        config.nano = Some(nano_launch(true));
        config
    }

    #[cfg(bundled_nano_runtime)]
    #[tokio::test]
    async fn bundled_nano_starts_native_pi_with_only_its_shipped_resources() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let root = tempfile::tempdir_in(target).expect("isolated bundle test root");
        const CLEAN_CHILD: &str = "PIUI_TEST_BUNDLED_NANO_CLEAN_CHILD";
        if std::env::var_os(CLEAN_CHILD).is_none() {
            let system_root = std::env::var_os("SystemRoot").expect("Windows system directory");
            let result = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "workspace_runtime::tests::bundled_nano_starts_native_pi_with_only_its_shipped_resources",
                    "--nocapture",
                ])
                .env_clear()
                .env(CLEAN_CHILD, "1")
                .env("SystemRoot", &system_root)
                .env("PATH", Path::new(&system_root).join("System32"))
                .env("USERPROFILE", root.path())
                .env("APPDATA", root.path())
                .env("LOCALAPPDATA", root.path())
                .env("TEMP", root.path())
                .env("TMP", root.path())
                .output()
                .expect("launch the isolated test child");
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr),
            );
            return;
        }
        let mut config = nano_config();
        let summary = discover_native_harness(HarnessKind::Nano);
        assert_eq!(
            summary.version.as_deref(),
            Some(crate::bundled_nano::PI_VERSION)
        );
        assert_eq!(summary.version_status, Some(NativeVersionStatus::Verified));
        config.cwd = root.path().join("project");
        config.session_dir = root.path().join("sessions");
        config.model = Some(WorkspaceModel {
            id: "auto".into(),
            provider: Some("nano".into()),
            name: "Nano Auto".into(),
            thinking_levels: None,
        });
        std::fs::create_dir_all(&config.session_dir).expect("sessions");
        let project_skill = config.cwd.join(".agents/skills/project-only");
        std::fs::create_dir_all(&project_skill).expect("project skill");
        std::fs::write(
            project_skill.join("SKILL.md"),
            "---\nname: project-only\ndescription: Untrusted project skill\n---\n",
        )
        .expect("untrusted skill fixture");

        let agent = root.path().join("nano/agent");
        let guard = agent.join("nano-guard.ts");
        std::fs::create_dir_all(&agent).expect("private agent directory");
        std::fs::write(&guard, crate::nano::NANO_GUARD_EXTENSION_SOURCE).expect("guard");
        for (relative, source) in crate::nano::NANO_BUNDLED_ASSETS {
            let asset = agent.join("bundled").join(relative);
            std::fs::create_dir_all(asset.parent().expect("asset directory"))
                .expect("asset directory");
            std::fs::write(asset, source).expect("write shipped resource");
        }
        std::fs::write(
            agent.join("models.json"),
            json!({
                "providers": {
                    "nano": {
                        "baseUrl": "http://127.0.0.1:1/v1",
                        "api": "openai-completions",
                        "apiKey": "$NANO_RELAY_KEY",
                        "models": [{
                            "id": "auto", "name": "Nano Auto", "contextWindow": 8192,
                            "maxTokens": 2048, "input": ["text"], "reasoning": false
                        }]
                    }
                }
            })
            .to_string(),
        )
        .expect("synthetic model configuration");
        std::fs::write(
            agent.join("settings.json"),
            r#"{"defaultProvider":"nano","defaultModel":"auto","defaultTools":["-bash","+powershell"]}"#,
        )
        .expect("Windows tool defaults");
        config.nano = Some(NanoRuntimeLaunch {
            agent_dir: agent,
            bundle_cache_dir: root.path().join("nano/runtime"),
            guard_extension: Some(guard),
            relay_key: NanoRelayKey::new("rk-bundled-test"),
        });

        let (runtime, mut events) = NativeRuntime::spawn(config)
            .await
            .expect("bundled Nano starts");
        let snapshot = runtime.snapshot().await.expect("live Nano snapshot");
        assert_eq!(
            snapshot.model.and_then(|model| model.provider).as_deref(),
            Some("nano")
        );
        let commands = runtime
            .composer_catalog()
            .await
            .expect("native command catalog")
            .commands;
        assert!(commands.iter().any(|command| command.name == "skill-paths"));
        assert!(
            commands
                .iter()
                .any(|command| command.name.contains("bes-deep-mode"))
        );
        assert!(
            commands
                .iter()
                .all(|command| !command.name.contains("project-only"))
        );
        runtime
            .prompt("/skill-paths".into(), PromptMode::Prompt)
            .await
            .expect("bundled Nano accepts its local command");
        timeout(REQUEST_TIMEOUT, async {
            while let Some(event) = events.recv().await {
                if let NativeEvent::TurnCompleted { outcome } = event {
                    assert_eq!(outcome, TurnOutcome::Succeeded);
                    return;
                }
            }
            panic!("the bundled command retired without completing");
        })
        .await
        .expect("bundled command completes without model inference");
        runtime.dispose().await.expect("retire native runtime");
    }

    #[tokio::test]
    #[ignore = "uses the installed Codex for prompt-free lifecycle verification"]
    async fn pooled_codex_sessions_share_process_and_close_independently() {
        let root =
            std::env::temp_dir().join(format!("piui-codex-pool-lifecycle-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("isolated cwd");
        let mut config = test_config();
        config.cwd = std::fs::canonicalize(&root).expect("canonical cwd");
        config.harness = HarnessKind::Codex;
        config.coordination = true;
        config.session_dir = root.join("one");
        let (one, _one_events) = NativeRuntime::spawn(config.clone())
            .await
            .expect("first pooled session");
        config.session_dir = root.join("two");
        let (two, _two_events) = NativeRuntime::spawn(config)
            .await
            .expect("second pooled session");
        let one_pool = &one.pooled.as_ref().expect("pooled").0;
        let two_pool = &two.pooled.as_ref().expect("pooled").0;
        assert!(Arc::ptr_eq(one_pool, two_pool));
        assert_ne!(
            one.snapshot().await.expect("first").native_id,
            two.snapshot().await.expect("second").native_id
        );
        one.begin_retirement();
        one.dispose().await.expect("close first only");
        assert_eq!(
            two.snapshot().await.expect("second stays open").status,
            SessionStatus::Idle
        );
        two.dispose().await.expect("close second");
    }

    async fn spawn_test_bridge(
        factory_body: &str,
    ) -> Result<(NativeRuntime, NativeEventReceiver), NativeRuntimeError> {
        NativeRuntime::spawn_test_adapter(test_config(), factory_body).await
    }

    fn test_shared(shutting_down: bool) -> Arc<RuntimeShared> {
        Arc::new(RuntimeShared {
            session_events: Mutex::new(HashMap::new()),
            stdin: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            timed_out: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
            accepting: Arc::new(AtomicBool::new(true)),
            shutting_down: AtomicBool::new(shutting_down),
            lease: StdMutex::new(LeaseSlot::Empty),
        })
    }

    fn delta_frame(session_id: Option<&str>, block_id: &str, text: &str) -> Vec<u8> {
        let event = json!({"type":"textDelta","blockId":block_id,"text":text});
        let frame = match session_id {
            Some(session_id) => json!({"sessionId":session_id,"event":event}),
            None => json!({"event":event}),
        };
        let mut bytes = serde_json::to_vec(&frame).expect("frame");
        bytes.push(b'\n');
        bytes
    }

    fn delta_text(event: Option<NativeEvent>, expected_block: &str) -> String {
        match event {
            Some(NativeEvent::TextDelta { block_id, text }) if block_id == expected_block => text,
            other => panic!("expected a text delta for {expected_block}, got {other:?}"),
        }
    }

    const MOCK_SNAPSHOT: &str = r#"{nativeId:'native-private',materialized:false,title:'Mock',status:'idle',blocks:[],approvals:[],capabilities:{prompt:{supported:true,enforcement:'native'},resume:{supported:true,enforcement:'native'},models:{supported:true,enforcement:'native'},approvals:{supported:true,enforcement:'native'},instructions:{supported:false,enforcement:'unsupported'},toolPolicy:{supported:true,enforcement:'native'},nativeSubagents:{supported:false,enforcement:'unsupported'}},models:[]}"#;

    #[tokio::test]
    async fn burst_beyond_the_event_queue_waits_for_a_slow_consumer_in_order() {
        const BURST: usize = EVENT_CHANNEL_CAPACITY * 8;
        let shared = test_shared(true);
        let bytes = (0..BURST)
            .flat_map(|index| delta_frame(None, "answer", &format!("{index},")))
            .collect::<Vec<_>>();
        let (events, mut receiver) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let reader = tokio::spawn(read_bridge_stdout(
            std::io::Cursor::new(bytes),
            Arc::clone(&shared),
            events,
            None,
        ));
        // The reader fills the queue and then waits instead of failing.
        tokio::time::timeout(Duration::from_secs(10), async {
            while receiver.len() < EVENT_CHANNEL_CAPACITY {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the reader fills the queue");
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!reader.is_finished(), "a full queue is backpressure");
        assert!(shared.accepting.load(Ordering::Acquire));
        let mut received = Vec::with_capacity(BURST);
        while received.len() < BURST {
            received.push(delta_text(receiver.recv().await, "answer"));
            if received.len() % 64 == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        reader.await.expect("reader finishes after the burst");
        assert!(
            received
                .iter()
                .enumerate()
                .all(|(index, text)| *text == format!("{index},"))
        );
        assert!(receiver.recv().await.is_none(), "no failure notification");
        assert!(shared.accepting.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn pooled_backpressure_waits_outside_the_route_table_and_keeps_order() {
        const FRAMES: usize = 40;
        let shared = test_shared(true);
        let (first_sender, mut first) = mpsc::channel(2);
        let (second_sender, mut second) = mpsc::channel(FRAMES);
        for (session_id, sender) in [("first", first_sender), ("second", second_sender)] {
            shared
                .session_events
                .lock()
                .await
                .insert(session_id.into(), (sender, Arc::new(AtomicBool::new(true))));
        }
        let bytes = (0..FRAMES)
            .flat_map(|index| {
                let mut frames = delta_frame(Some("first"), "first", &index.to_string());
                frames.extend(delta_frame(Some("second"), "second", &index.to_string()));
                frames
            })
            .collect::<Vec<_>>();
        let (own_events, _own_receiver) = mpsc::channel(1);
        let reader = tokio::spawn(read_bridge_stdout(
            std::io::Cursor::new(bytes),
            Arc::clone(&shared),
            own_events,
            None,
        ));
        tokio::time::timeout(Duration::from_secs(10), async {
            while first.len() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the stalled session queue fills");
        assert!(
            !reader.is_finished(),
            "a stalled pooled consumer is backpressure"
        );
        // Opening or retiring another pooled session is not blocked by it.
        drop(
            tokio::time::timeout(Duration::from_secs(1), shared.session_events.lock())
                .await
                .expect("the route table is free while the reader waits"),
        );
        let mut first_texts = Vec::new();
        while first_texts.len() < FRAMES {
            first_texts.push(delta_text(first.recv().await, "first"));
        }
        reader.await.expect("reader finishes");
        let mut second_texts = Vec::new();
        while let Ok(event) = second.try_recv() {
            second_texts.push(delta_text(Some(event), "second"));
        }
        let expected = (0..FRAMES)
            .map(|index| index.to_string())
            .collect::<Vec<_>>();
        assert_eq!(first_texts, expected);
        assert_eq!(second_texts, expected);
        assert!(shared.accepting.load(Ordering::Acquire));
    }

    fn delta(block_id: &str, text: &str) -> NativeEvent {
        NativeEvent::TextDelta {
            block_id: block_id.into(),
            text: text.into(),
        }
    }

    /// Joins adjacent deltas of one block, the only transformation retention
    /// may apply, so streams can be compared independent of scheduling.
    fn normalized(events: Vec<NativeEvent>) -> Vec<NativeEvent> {
        let mut merged: Vec<NativeEvent> = Vec::new();
        for event in events {
            if let NativeEvent::TextDelta { block_id, text } = &event
                && let Some(NativeEvent::TextDelta {
                    block_id: previous_block,
                    text: previous_text,
                }) = merged.last_mut()
                && previous_block == block_id
            {
                previous_text.push_str(text);
                continue;
            }
            merged.push(event);
        }
        merged
    }

    #[tokio::test]
    async fn buffer_while_drains_beyond_capacity_and_preserves_order() {
        let (sender, receiver) = mpsc::channel(2);
        let mut events = NativeEventReceiver::from(receiver);
        let sent = vec![
            delta("one", "a"),
            delta("one", "b"),
            delta("one", "c"),
            NativeEvent::Status {
                status: SessionStatus::Idle,
            },
            delta("one", "d"),
            delta("two", "e"),
            delta("two", "f"),
        ];
        // More events than the queue holds: the awaited work can only finish
        // because `buffer_while` keeps draining meanwhile.
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            events.buffer_while(async {
                for event in sent.clone() {
                    sender.send(event).await.expect("receiver alive");
                }
                "response"
            }),
        )
        .await
        .expect("the awaited work is never blocked by its own events");
        assert_eq!(response, "response");
        drop(sender);
        let mut received = Vec::new();
        while let Some(event) = events.recv().await {
            received.push(event);
        }
        assert_eq!(normalized(received), normalized(sent));
    }

    #[test]
    fn retained_deltas_merge_only_within_one_consecutive_block() {
        let (_sender, receiver) = mpsc::channel(1);
        let mut events = NativeEventReceiver::from(receiver);
        for event in [
            delta("one", "a"),
            delta("one", "b"),
            NativeEvent::Status {
                status: SessionStatus::Running,
            },
            delta("one", "c"),
            delta("two", "d"),
            delta("two", "e"),
        ] {
            events.retain(event);
        }
        assert_eq!(delta_text(events.try_recv(), "one"), "ab");
        assert!(matches!(
            events.try_recv(),
            Some(NativeEvent::Status {
                status: SessionStatus::Running
            })
        ));
        assert_eq!(delta_text(events.try_recv(), "one"), "c");
        assert_eq!(delta_text(events.try_recv(), "two"), "de");
        assert!(events.try_recv().is_none());
    }

    #[tokio::test]
    async fn native_burst_beyond_queue_capacity_keeps_the_runtime_alive() {
        const BURST: usize = 5_000;
        let factory = format!(
            "return {{snapshot(){{return {MOCK_SNAPSHOT}}},prompt(){{for(let i=0;i<{BURST};i+=1)emit({{type:'textDelta',blockId:'answer',text:`${{i}},`}});return {{accepted:true}}}},dispose(){{}}}}"
        );
        let (runtime, mut events) = spawn_test_bridge(&factory)
            .await
            .expect("spawn mock bridge");
        let runtime = Arc::new(runtime);
        let prompt = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move { runtime.prompt("burst".into(), PromptMode::Prompt).await }
        });
        let mut text = String::new();
        for index in 0..BURST {
            text.push_str(&delta_text(events.recv().await, "answer"));
            if index % 250 == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        prompt
            .await
            .expect("prompt task")
            .expect("a slow consumer never fails the runtime");
        let expected = (0..BURST)
            .map(|index| format!("{index},"))
            .collect::<String>();
        assert_eq!(text, expected);
        assert_eq!(
            runtime.snapshot().await.expect("still healthy").status,
            SessionStatus::Idle
        );
        runtime.dispose().await.expect("dispose");
    }

    #[tokio::test]
    async fn initialize_history_replay_beyond_queue_capacity_is_retained_in_order() {
        const HISTORY: usize = EVENT_CHANNEL_CAPACITY * 4;
        let factory = format!(
            "for(let i=0;i<{HISTORY};i+=1)emit({{type:'block',block:{{id:`history-${{i}}`,kind:'user',label:'You',status:'complete',text:`message ${{i}}`}}}});return {{dispose(){{}}}}"
        );
        let (runtime, mut events) = spawn_test_bridge(&factory)
            .await
            .expect("initialize is not blocked by its own history replay");
        for index in 0..HISTORY {
            match events.recv().await {
                Some(NativeEvent::Block { block }) => {
                    assert_eq!(block.id, format!("history-{index}"));
                }
                other => panic!("expected replayed history, got {other:?}"),
            }
        }
        runtime.dispose().await.expect("dispose");
    }

    #[tokio::test]
    async fn retirement_releases_a_reader_waiting_on_an_undrained_queue() {
        let factory = format!(
            "return {{snapshot(){{for(let i=0;i<2000;i+=1)emit({{type:'textDelta',blockId:'b',text:'x'}});return {MOCK_SNAPSHOT}}},dispose(){{}}}}"
        );
        let (runtime, events) = spawn_test_bridge(&factory)
            .await
            .expect("spawn mock bridge");
        let runtime = Arc::new(runtime);
        let snapshot = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move { runtime.snapshot().await }
        });
        // Nobody drains: the response stays queued behind the burst.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!snapshot.is_finished());
        runtime.begin_retirement();
        drop(events);
        tokio::time::timeout(Duration::from_secs(10), snapshot)
            .await
            .expect("the response is routed after retirement")
            .expect("snapshot task")
            .expect("in-flight snapshot completes");
        tokio::time::timeout(Duration::from_secs(10), runtime.dispose())
            .await
            .expect("dispose is not blocked by the retired queue")
            .expect("dispose");
    }

    #[test]
    fn serde_matches_contract_spellings() {
        assert_eq!(
            serde_json::to_value(PermissionMode::Native).ok(),
            Some(json!("native"))
        );
        assert_eq!(
            serde_json::to_value(PromptMode::FollowUp).ok(),
            Some(json!("follow-up"))
        );
        assert_eq!(
            serde_json::to_value(ApprovalDecision::ApproveOnce).ok(),
            Some(json!("approve-once"))
        );
        let event: NativeEvent =
            serde_json::from_value(json!({"type":"textDelta","blockId":"b","text":"x"}))
                .expect("event");
        assert!(matches!(event, NativeEvent::TextDelta { .. }));
        let terminal: NativeEvent =
            serde_json::from_value(json!({"type":"turnCompleted","outcome":"failed"}))
                .expect("terminal event");
        assert!(matches!(
            terminal,
            NativeEvent::TurnCompleted {
                outcome: TurnOutcome::Failed
            }
        ));
    }

    #[tokio::test]
    async fn routes_parallel_out_of_order_responses() {
        let shared = Arc::new(RuntimeShared {
            session_events: Mutex::new(HashMap::new()),
            stdin: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            timed_out: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
            accepting: Arc::new(AtomicBool::new(true)),
            shutting_down: AtomicBool::new(false),
            lease: StdMutex::new(LeaseSlot::Empty),
        });
        let (tx1, rx1) = oneshot::channel();
        let (tx2, rx2) = oneshot::channel();
        shared.pending.lock().await.insert("one".into(), tx1);
        shared.pending.lock().await.insert("two".into(), tx2);
        let (events, _) = mpsc::channel(1);
        route_bridge_frame(json!({"id":"two","ok":true,"result":2}), &shared, &events)
            .await
            .expect("second");
        route_bridge_frame(json!({"id":"one","ok":true,"result":1}), &shared, &events)
            .await
            .expect("first");
        assert_eq!(rx1.await.expect("rx").expect("ok"), json!(1));
        assert_eq!(rx2.await.expect("rx").expect("ok"), json!(2));
    }

    #[tokio::test]
    async fn rejects_unknown_response_but_ignores_late_timeout() {
        let shared = Arc::new(RuntimeShared {
            session_events: Mutex::new(HashMap::new()),
            stdin: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            timed_out: Mutex::new(HashSet::from(["late".into()])),
            next_id: AtomicU64::new(1),
            accepting: Arc::new(AtomicBool::new(true)),
            shutting_down: AtomicBool::new(false),
            lease: StdMutex::new(LeaseSlot::Empty),
        });
        let (events, _) = mpsc::channel(1);
        route_bridge_frame(
            json!({"id":"late","ok":true,"result":null}),
            &shared,
            &events,
        )
        .await
        .expect("late timeout ignored");
        assert_eq!(
            route_bridge_frame(
                json!({"id":"unknown","ok":true,"result":null}),
                &shared,
                &events
            )
            .await,
            Err(NativeRuntimeError::Protocol)
        );
    }

    #[tokio::test]
    async fn lf_codec_keeps_unicode_separators_inside_one_corrupt_frame() {
        let shared = Arc::new(RuntimeShared {
            session_events: Mutex::new(HashMap::new()),
            stdin: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            timed_out: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
            accepting: Arc::new(AtomicBool::new(true)),
            shutting_down: AtomicBool::new(false),
            lease: StdMutex::new(LeaseSlot::Empty),
        });
        let (events, mut receiver) = mpsc::channel(4);
        let bytes = b"{\"event\":{\"type\":\"status\",\"status\":\"idle\"}}\xe2\x80\xa8{\"event\":{\"type\":\"status\",\"status\":\"idle\"}}\n";
        read_bridge_stdout(&bytes[..], shared, events, None).await;
        assert!(matches!(
            receiver.recv().await,
            Some(NativeEvent::Status {
                status: SessionStatus::Failed
            })
        ));
    }

    #[test]
    fn approval_options_are_optional_and_strict() {
        let legacy: NativeEvent = serde_json::from_value(json!({
            "type": "approval",
            "approval": {"id":"a","kind":"input","title":"t","description":"d","decisions":["cancel"]}
        }))
        .expect("approval without options");
        assert!(matches!(
            legacy,
            NativeEvent::Approval { approval } if approval.options.is_none()
        ));

        let select = json!({
            "id": "a", "kind": "input", "title": "Allow?", "description": "d",
            "decisions": ["approve-once", "cancel"],
            "options": [{"id":"option-1","label":"Allow"},{"id":"option-2","label":"Block"}]
        });
        let approval: NativeApproval = serde_json::from_value(select.clone()).expect("select");
        assert_eq!(
            approval.options,
            Some(vec![
                ApprovalOption {
                    id: "option-1".into(),
                    label: "Allow".into()
                },
                ApprovalOption {
                    id: "option-2".into(),
                    label: "Block".into()
                },
            ])
        );
        assert_eq!(serde_json::to_value(&approval).ok(), Some(select));

        let leaked = json!({
            "id": "a", "kind": "input", "title": "t", "description": "d", "decisions": ["cancel"],
            "options": [{"id":"option-1","label":"Allow","value":"native"}]
        });
        assert!(serde_json::from_value::<NativeApproval>(leaked).is_err());
    }

    #[test]
    fn approval_forms_round_trip_typed_primitive_fields_only() {
        let form = json!({
            "id": "approval-1", "kind": "input", "title": "MCP server request",
            "description": "Create the issue?", "decisions": ["approve-once", "deny", "cancel"],
            "form": {
                "server": "issues",
                "fields": [
                    {"type":"text","id":"field-1","label":"Title","required":true,"minLength":3,"maxLength":80},
                    {"type":"text","id":"field-2","label":"Contact","required":false,"format":"email"},
                    {"type":"number","id":"field-3","label":"Count","required":false,"integer":true,"default":2,"minimum":1,"maximum":9},
                    {"type":"boolean","id":"field-4","label":"Notify","description":"Mail the team","required":false,"default":true},
                    {"type":"choice","id":"field-5","label":"Priority","required":true,"default":"choice-2",
                     "options":[{"id":"choice-1","label":"Low"},{"id":"choice-2","label":"High"}]}
                ],
                "limitation": "optional-fields-omitted"
            }
        });
        let approval: NativeApproval = serde_json::from_value(form.clone()).expect("form approval");
        let parsed = approval.form.as_ref().expect("form");
        assert_eq!(parsed.server, "issues");
        assert_eq!(parsed.fields.len(), 5);
        assert_eq!(
            parsed.limitation,
            Some(ApprovalFormLimitation::OptionalFieldsOmitted)
        );
        assert!(matches!(
            &parsed.fields[1],
            ApprovalField::Text {
                format: Some(ApprovalTextFormat::Email),
                ..
            }
        ));
        assert_eq!(serde_json::to_value(&approval).ok(), Some(form.clone()));

        // Native property names, JSON schemas and unknown field kinds never
        // cross the contract: every shape outside the typed fields is refused.
        for (pointer, value) in [
            ("/form/fields/0/name", json!("title")),
            ("/form/fields/0/type", json!("array")),
            ("/form/fields/2/default", json!("2")),
            ("/form/fields/1/format", json!("regex")),
            ("/form/fields/4/options/0/value", json!("low")),
            ("/form/limitation", json!("partial")),
            ("/form/schema", json!({"type":"object"})),
        ] {
            let mut invalid = form.clone();
            let (parent, key) = pointer.rsplit_once('/').expect("pointer");
            invalid
                .pointer_mut(parent)
                .and_then(serde_json::Value::as_object_mut)
                .expect("parent object")
                .insert(key.into(), value);
            assert!(
                serde_json::from_value::<NativeApproval>(invalid).is_err(),
                "{pointer} must be rejected"
            );
        }
    }

    #[test]
    fn snapshot_contract_deserializes() {
        let value = json!({"nativeId":"private","materialized":false,"title":"title","status":"idle","blocks":[],"approvals":[],"capabilities":capabilities(),"models":[]});
        let snapshot: NativeSnapshot = serde_json::from_value(value).expect("snapshot");
        assert_eq!(snapshot.native_id, "private");
        assert_eq!(snapshot.materialized, Some(false));

        let legacy = json!({"nativeId":"private","title":"title","status":"idle","blocks":[],"approvals":[],"capabilities":capabilities(),"models":[]});
        let legacy: NativeSnapshot = serde_json::from_value(legacy).expect("legacy snapshot");
        assert_eq!(legacy.materialized, None);
    }

    #[test]
    fn prime_daemon_guard_is_platform_specific_and_fail_closed() {
        assert!(!is_isolated_daemon(None));
        assert!(!is_isolated_daemon(Some("default")));
        #[cfg(windows)]
        assert!(is_isolated_daemon(Some(r"\\.\pipe\piui-test")));
        #[cfg(not(windows))]
        assert!(is_isolated_daemon(Some("/tmp/piui-test")));
    }

    #[tokio::test]
    async fn fragmented_lf_frame_decodes() {
        let shared = Arc::new(RuntimeShared {
            session_events: Mutex::new(HashMap::new()),
            stdin: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            timed_out: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
            accepting: Arc::new(AtomicBool::new(true)),
            shutting_down: AtomicBool::new(true),
            lease: StdMutex::new(LeaseSlot::Empty),
        });
        let (events, mut receiver) = mpsc::channel(2);
        let (mut writer, reader) = tokio::io::duplex(128);
        let task = tokio::spawn(read_bridge_stdout(reader, shared, events, None));
        writer
            .write_all(b"{\"event\":{\"type\":\"status\",")
            .await
            .expect("first");
        writer
            .write_all(b"\"status\":\"idle\"}}\n")
            .await
            .expect("second");
        drop(writer);
        task.await.expect("reader");
        assert!(matches!(
            receiver.recv().await,
            Some(NativeEvent::Status {
                status: SessionStatus::Idle
            })
        ));
    }

    #[tokio::test]
    async fn mock_bridge_lifecycle_snapshot_and_dispose() {
        let factory = r#"return {snapshot(){return {nativeId:'native-private',materialized:false,title:'Mock',status:'idle',blocks:[],approvals:[],capabilities:{prompt:{supported:true,enforcement:'native'},resume:{supported:true,enforcement:'native'},models:{supported:true,enforcement:'native'},approvals:{supported:true,enforcement:'native'},instructions:{supported:false,enforcement:'unsupported'},toolPolicy:{supported:true,enforcement:'native'},nativeSubagents:{supported:false,enforcement:'unsupported'}},models:[]}},prompt(){return {accepted:true}},interrupt(){},models(){return []},setModel(){},respond(){},rename(){},dispose(){}}"#;
        let (runtime, _events) = spawn_test_bridge(factory).await.expect("spawn mock bridge");
        let snapshot = runtime.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.native_id, "native-private");
        runtime.dispose().await.expect("dispose");
        assert_eq!(
            runtime.snapshot().await,
            Err(NativeRuntimeError::NotRunning)
        );
    }

    #[tokio::test]
    async fn explicit_retirement_routes_dispose_after_event_receiver_closes() {
        let factory = r#"return {dispose(){emit({type:'status',status:'closed'})}}"#;
        let (runtime, events) = spawn_test_bridge(factory).await.expect("spawn mock bridge");
        runtime.begin_retirement();
        drop(events);
        runtime
            .dispose()
            .await
            .expect("dispose response remains routable during explicit retirement");
    }

    #[tokio::test]
    async fn unexpectedly_closed_active_event_receiver_fails_closed() {
        let factory = r#"return {prompt(){emit({type:'status',status:'idle'});return {accepted:true}},dispose(){}}"#;
        let (runtime, events) = spawn_test_bridge(factory).await.expect("spawn mock bridge");
        drop(events);
        assert_eq!(
            runtime.prompt("test".into(), PromptMode::Prompt).await,
            Err(NativeRuntimeError::Protocol)
        );
        runtime.terminate().await.expect("terminate containment");
    }

    #[tokio::test]
    async fn unexpected_bridge_exit_fails_pending_request() {
        let factory = r#"return {snapshot(){process.exit(17)},dispose(){}}"#;
        let (runtime, mut events) = spawn_test_bridge(factory).await.expect("spawn mock bridge");
        assert_eq!(
            runtime.snapshot().await,
            Err(NativeRuntimeError::UnexpectedExit)
        );
        assert!(matches!(
            events.recv().await,
            Some(NativeEvent::Status {
                status: SessionStatus::Failed
            })
        ));
        runtime.terminate().await.expect("terminate containment");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_bridge_initializes_only_after_job_assignment_and_resume() {
        // Node cannot answer initialize while suspended. A successful handshake
        // therefore proves assignment + resume completed before adapter code ran.
        let factory = r#"return {dispose(){}}"#;
        let (runtime, _events) = spawn_test_bridge(factory)
            .await
            .expect("contained handshake");
        runtime.dispose().await.expect("contained dispose");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_bridge_initializes_inside_owned_process_group() {
        let factory = r#"return {dispose(){}}"#;
        let (runtime, _events) = spawn_test_bridge(factory).await.expect("group handshake");
        runtime.dispose().await.expect("group dispose");
    }

    /// Linux containment: a tool process the harness left behind (a shell's
    /// background job, now only in the bridge's process group) ends when the
    /// host stops the session, both on emergency termination and on dispose.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn linux_session_stop_ends_tool_processes_left_in_the_bridge_group() {
        fn alive(pid: u32) -> bool {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
            })
        }
        let directory =
            std::env::temp_dir().join(format!("piui-linux-group-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("fixture directory");
        for (round, emergency) in [true, false].into_iter().enumerate() {
            let marker = directory.join(format!("tool-{round}.pid"));
            let factory = format!(
                r#"const {{execFileSync}}=await import('node:child_process');const {{writeFileSync}}=await import('node:fs');writeFileSync({path},execFileSync('/bin/sh',['-c','sleep 60 >/dev/null 2>&1 & echo $!'],{{encoding:'utf8'}}).trim());return {{dispose(){{}}}};"#,
                path = serde_json::to_string(&marker.to_string_lossy()).expect("path literal"),
            );
            let (runtime, _events) = spawn_test_bridge(&factory).await.expect("bridge starts");
            let pid: u32 = std::fs::read_to_string(&marker)
                .expect("tool pid")
                .trim()
                .parse()
                .expect("numeric pid");
            assert!(alive(pid), "the tool process runs before the stop");
            if emergency {
                runtime.terminate().await.expect("terminate");
            } else {
                runtime.dispose().await.expect("dispose");
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while alive(pid) && std::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(
                !alive(pid),
                "stopping (emergency: {emergency}) ends the tool process"
            );
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn claude_code_identity_is_additive_kebab_case() {
        assert_eq!(
            serde_json::to_value(HarnessKind::ClaudeCode).ok(),
            Some(json!("claude-code"))
        );
        assert_eq!(
            serde_json::from_value::<HarnessKind>(json!("claude-code")).ok(),
            Some(HarnessKind::ClaudeCode)
        );
        assert_eq!(HarnessKind::ClaudeCode.display_name(), "Claude Code");
        // Existing identities keep their exact spelling.
        for (kind, name) in [
            (HarnessKind::Pi, "pi"),
            (HarnessKind::PrimeAgent, "prime-agent"),
            (HarnessKind::Codex, "codex"),
            (HarnessKind::Hermes, "hermes"),
            (HarnessKind::Nano, "nano"),
        ] {
            assert_eq!(serde_json::to_value(kind).ok(), Some(json!(name)));
            assert_eq!(
                serde_json::from_value::<HarnessKind>(json!(name)).ok(),
                Some(kind)
            );
        }
        for alias in ["claude", "claude_code", "ClaudeCode"] {
            assert!(serde_json::from_value::<HarnessKind>(json!(alias)).is_err());
        }
        assert_eq!(HarnessKind::ALL.len(), 6);
        // Identity grammar v3: `nano` is built in, `acp:nano` stays an ACP agent.
        assert_eq!(HarnessKind::Nano.display_name(), "Nano");
        assert_eq!(HarnessKind::Nano.to_string(), "nano");
        assert_eq!(HarnessKind::parse("nano"), Some(HarnessKind::Nano));
        assert_eq!(
            HarnessKind::parse("acp:nano"),
            Some(HarnessKind::Acp(AcpAgentId::new("nano").expect("slug")))
        );
        for alias in ["Nano", "NANO", "nano-agent", "nano "] {
            assert_eq!(HarnessKind::parse(alias), None, "{alias:?}");
        }
    }

    async fn completed_turn(events: &mut NativeEventReceiver) -> TurnOutcome {
        loop {
            match timeout(Duration::from_secs(20), events.recv()).await {
                Ok(Some(NativeEvent::TurnCompleted { outcome })) => return outcome,
                Ok(Some(_)) => {}
                other => panic!("turn did not complete: {}", other.is_ok()),
            }
        }
    }

    /// Full stack: production runner and ACP bridge, the fake ACP agent, the
    /// cleared environment and process containment.
    #[tokio::test]
    async fn acp_agents_start_contained_with_only_allowlisted_environment() {
        use crate::acp::{AcpCapabilityOverrides, AcpResolvedCommand};
        let Ok(node) = resolve_node() else {
            return;
        };
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("bridge/acp.test-fixture.mjs")
            .to_string_lossy()
            .into_owned();
        let agent = AcpAgentId::new("fixture-agent").expect("agent id");
        let launch = |extra: &[&str], environment: Vec<String>| AcpLaunch {
            agent,
            display_name: "Fixture Agent".into(),
            command: AcpResolvedCommand::test_command(
                node.clone(),
                std::iter::once(fixture.clone())
                    .chain(extra.iter().map(|arg| (*arg).to_owned()))
                    .collect(),
            ),
            environment,
            capabilities: AcpCapabilityOverrides::default(),
            nano: None,
        };
        let mut config = test_config();
        config.harness = HarnessKind::Acp(agent);
        // A name the test process has but the base environment never passes.
        let probe = ["CARGO_MANIFEST_DIR", "CARGO", "CARGO_HOME", "RUSTUP_HOME"]
            .into_iter()
            .find(|name| std::env::var_os(name).is_some());

        let (runtime, mut events) =
            NativeRuntime::spawn_acp(config.clone(), launch(&[], Vec::new()))
                .await
                .expect("ACP agent starts");
        let snapshot = runtime.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.status, SessionStatus::Idle);
        assert_eq!(snapshot.native_id, "fixture-session");
        assert_eq!(snapshot.models.len(), 2);
        let modes = snapshot.modes.expect("advertised modes");
        assert_eq!(modes.current, "default");
        runtime.set_mode("plan".into()).await.expect("mode");
        assert_eq!(
            runtime
                .snapshot()
                .await
                .expect("snapshot")
                .modes
                .map(|modes| modes.current),
            Some("plan".into())
        );
        if let Some(name) = probe {
            runtime
                .prompt(format!("env {name}"), PromptMode::Prompt)
                .await
                .expect("prompt");
            assert_eq!(completed_turn(&mut events).await, TurnOutcome::Succeeded);
            let text = runtime.snapshot().await.expect("snapshot").blocks;
            assert!(
                text.iter()
                    .any(|block| block.text.as_deref() == Some(&format!("{name}=absent"))),
                "an unlisted variable never reaches the agent"
            );
        }
        runtime.dispose().await.expect("dispose");

        if let Some(name) = probe {
            let (runtime, mut events) =
                NativeRuntime::spawn_acp(config.clone(), launch(&[], vec![name.to_owned()]))
                    .await
                    .expect("ACP agent starts");
            runtime
                .prompt(format!("env {name}"), PromptMode::Prompt)
                .await
                .expect("prompt");
            assert_eq!(completed_turn(&mut events).await, TurnOutcome::Succeeded);
            assert!(
                runtime
                    .snapshot()
                    .await
                    .expect("snapshot")
                    .blocks
                    .iter()
                    .any(|block| block.text.as_deref() == Some(&format!("{name}=visible"))),
                "an allowlisted variable passes through"
            );
            runtime.dispose().await.expect("dispose");
        }

        match NativeRuntime::spawn_acp(config.clone(), launch(&["--auth-required"], Vec::new()))
            .await
        {
            Err(NativeRuntimeError::AgentSignInRequired { methods }) => {
                assert_eq!(methods, ["Agent login", "API key"]);
            }
            other => panic!("expected a typed sign-in refusal: {:?}", other.err()),
        }
        let mut codex = config.clone();
        codex.harness = HarnessKind::Codex;
        assert_eq!(
            NativeRuntime::spawn_acp(codex, launch(&[], Vec::new()))
                .await
                .err(),
            Some(NativeRuntimeError::InvalidConfiguration)
        );
        let mut other = config;
        other.harness = HarnessKind::Acp(AcpAgentId::new("other-agent").expect("id"));
        assert_eq!(
            NativeRuntime::spawn_acp(other, launch(&[], Vec::new()))
                .await
                .err(),
            Some(NativeRuntimeError::InvalidConfiguration)
        );
    }

    /// Full stack on the Nano model source (ADR-050): the production runner and
    /// ACP bridge, the fake agent (it lists `provider/model` rows), the source's
    /// exact environment, and the source/model agreement that never falls back.
    #[tokio::test]
    async fn the_nano_source_starts_the_agent_with_its_exact_environment_and_never_falls_back() {
        use crate::acp::{AcpCapabilityOverrides, AcpResolvedCommand};
        use crate::acp_nano::{AcpNanoMode, AcpNanoSource};
        let Ok(node) = resolve_node() else {
            return;
        };
        // The OpenCode guard accepts only the PID of the process the bridge
        // spawned. A launcher first on PATH (a pip or version-manager
        // `node.exe` that starts the real runtime as its child) would load
        // the plugin under another PID and be refused, so the fake agent runs
        // on the runtime itself.
        let node = std::process::Command::new(&node)
            .args(["-p", "process.execPath"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
            .filter(|runtime| runtime.is_absolute() && runtime.is_file())
            .unwrap_or(node);
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("bridge/acp.test-fixture.mjs")
            .to_string_lossy()
            .into_owned();
        let agent = AcpAgentId::new("opencode").expect("agent id");
        let home = std::env::temp_dir().join(format!("piui-nano-source-{}", std::process::id()));
        let source = || {
            AcpNanoSource::opencode(
                "http://127.0.0.1:4455/c/7/v1",
                "lease-key-0123456789",
                vec![
                    AcpNanoMode {
                        id: "auto".into(),
                        name: "Auto".into(),
                    },
                    AcpNanoMode {
                        id: "fast".into(),
                        name: "Fast".into(),
                    },
                ],
                home.clone(),
            )
            .expect("source")
        };
        // A name the test process has but no base environment passes.
        let probe = ["CARGO_MANIFEST_DIR", "CARGO", "CARGO_HOME", "RUSTUP_HOME"]
            .into_iter()
            .find(|name| std::env::var_os(name).is_some());
        let launch = |nano: Option<AcpNanoSource>| AcpLaunch {
            agent,
            display_name: "OpenCode".into(),
            command: AcpResolvedCommand::test_command(
                node.clone(),
                vec![fixture.clone(), "--nano-models".to_owned()],
            ),
            // A descriptor name that passes on the native source.
            environment: probe.map(str::to_owned).into_iter().collect(),
            capabilities: AcpCapabilityOverrides::default(),
            nano,
        };
        let nano_model = WorkspaceModel {
            id: "auto".into(),
            provider: Some("nano".into()),
            name: "Auto".into(),
            thinking_levels: None,
        };
        let mut config = test_config();
        config.harness = HarnessKind::Acp(agent);
        config.model = Some(nano_model.clone());

        let (runtime, mut events) =
            NativeRuntime::spawn_acp(config.clone(), launch(Some(source())))
                .await
                .expect("the Nano-source agent starts");
        let snapshot = runtime.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.model, Some(nano_model.clone()));
        assert_eq!(
            snapshot
                .models
                .iter()
                .map(|model| (model.provider.as_deref(), model.id.as_str()))
                .collect::<Vec<_>>(),
            [(Some("nano"), "auto"), (Some("nano"), "fast")],
            "only the entitled modes, named by the host"
        );
        let source_environment = [
            "OPENCODE_CONFIG_CONTENT",
            "OPENCODE_DISABLE_PROJECT_CONFIG",
            "XDG_DATA_HOME",
        ];
        for name in source_environment.into_iter().chain(probe) {
            runtime
                .prompt(format!("env {name}"), PromptMode::Prompt)
                .await
                .expect("prompt");
            assert_eq!(completed_turn(&mut events).await, TurnOutcome::Succeeded);
        }
        let blocks = runtime.snapshot().await.expect("snapshot").blocks;
        let said = |text: &str| {
            blocks
                .iter()
                .any(|block| block.text.as_deref() == Some(text))
        };
        for name in source_environment {
            assert!(said(&format!("{name}=visible")), "{name} reaches the agent");
        }
        if let Some(name) = probe {
            assert!(
                said(&format!("{name}=absent")),
                "a descriptor pass-through name never reaches the Nano source"
            );
        }
        runtime.dispose().await.expect("dispose");

        // The source and the model agree in both directions; nothing falls back.
        assert!(
            NativeRuntime::spawn_acp(config.clone(), launch(None))
                .await
                .is_err(),
            "an unqualified Nano mode is not substituted for a native model"
        );
        let mut native = config.clone();
        native.model = None;
        assert_eq!(
            NativeRuntime::spawn_acp(native, launch(Some(source())))
                .await
                .err(),
            Some(NativeRuntimeError::InvalidConfiguration),
            "the Nano source never starts without a Nano mode"
        );
        let other = AcpAgentId::new("other-agent").expect("id");
        let mut elsewhere = config;
        elsewhere.harness = HarnessKind::Acp(other);
        let mut shadow = launch(Some(source()));
        shadow.agent = other;
        assert_eq!(
            NativeRuntime::spawn_acp(elsewhere, shadow).await.err(),
            Some(NativeRuntimeError::InvalidConfiguration),
            "the OpenCode source cannot start another agent"
        );
    }

    #[test]
    fn acp_identities_extend_the_grammar_without_changing_builtin_names() {
        let gemini = HarnessKind::Acp(AcpAgentId::new("gemini-cli").expect("slug"));
        assert_eq!(
            serde_json::to_value(gemini).ok(),
            Some(json!("acp:gemini-cli"))
        );
        assert_eq!(
            serde_json::from_value::<HarnessKind>(json!("acp:gemini-cli")).ok(),
            Some(gemini)
        );
        assert_eq!(gemini.to_string(), "acp:gemini-cli");
        assert_eq!(
            gemini.acp_agent().map(|id| id.to_string()),
            Some("gemini-cli".into())
        );
        assert_eq!(HarnessKind::Codex.acp_agent(), None);
        // Built-in names never resolve to an ACP agent, and `acp:` needs a slug.
        for kind in HarnessKind::ALL {
            assert_eq!(HarnessKind::parse(&kind.to_string()), Some(kind));
        }
        for invalid in [
            "acp:",
            "acp:Gemini",
            "acp:gemini_cli",
            "gemini-cli",
            "ACP:gemini-cli",
        ] {
            assert!(
                serde_json::from_value::<HarnessKind>(json!(invalid)).is_err(),
                "{invalid}"
            );
        }
        assert!(!HarnessKind::ALL.contains(&gemini));
        // One generic adapter serves every ACP agent, but an agent never
        // starts without a host-resolved descriptor launch (`spawn_acp`).
        let source = String::from_utf8(bridge_source(gemini).expect("ACP bridge source"))
            .expect("bridge source is UTF-8");
        assert!(source.contains("export async function createAcpAdapter"));
        assert!(source.contains(
            "globalThis.__PIUI_BRIDGE_FACTORY__=(config,emit,coordinator,board,_sidekick,sessions)=>createAcpAdapter(config,emit,coordinator,board,sessions);"
        ));
        assert!(source.contains("export function runBridge"));
        assert!(resolve_harness_launch(gemini).is_err());
        assert!(!harness_version_supported(gemini, Some("1.0.0")));
        let offline = offline_harness_capabilities(gemini);
        assert!(!offline.prompt.supported && !offline.models.supported);
        let verified = verified_harness_capabilities(gemini);
        assert!(verified.prompt.supported && verified.approvals.supported);
        assert!(!verified.tool_policy.supported && !verified.native_subagents.supported);
        assert_eq!(verified.instructions.enforcement, Enforcement::Coordinator);
    }

    #[test]
    fn claude_bridge_embeds_the_claude_factory_and_common_runner() {
        let source = String::from_utf8(
            bridge_source(HarnessKind::ClaudeCode).expect("Claude Code bridge source"),
        )
        .expect("bridge source is UTF-8");
        assert!(source.contains("export async function createClaudeAdapter("));
        assert!(source.contains("globalThis.__PIUI_BRIDGE_FACTORY__=createClaudeAdapter;"));
        assert!(source.contains("export function runBridge("));
        assert!(
            !source.contains("\"--bare\""),
            "bare mode requires an API key and is never passed"
        );
    }

    #[test]
    fn claude_version_is_verified_by_identity_and_a_range() {
        assert_eq!(
            parse_claude_version("2.1.232 (Claude Code)\n").as_deref(),
            Some("2.1.232")
        );
        assert_eq!(
            parse_claude_version("\n  2.4.0 (Claude Code)  \n").as_deref(),
            Some("2.4.0")
        );
        for output in [
            "2.1.232",
            "claude 2.1.232",
            "2.1 (Claude Code)",
            "(Claude Code)",
            "",
            "2.1.x (Claude Code)",
            "2.1.232.1 (Claude Code)",
        ] {
            assert_eq!(parse_claude_version(output), None, "{output:?}");
        }
        // Only the minimum is enforced: 3.x and later are "newer than tested".
        for (version, supported) in [
            ("2.1.0", true),
            ("2.1.232", true),
            ("2.1.318", true),
            ("2.9.14", true),
            ("2.1.232-beta.1", true),
            ("3.0.0", true),
            ("10.1.0", true),
            ("2.0.99", false),
            ("1.0.128", false),
            ("garbage", false),
        ] {
            assert_eq!(
                harness_version_supported(HarnessKind::ClaudeCode, Some(version)),
                supported,
                "{version}"
            );
        }
        // No identity line, no version, no launch.
        assert!(!harness_version_supported(HarnessKind::ClaudeCode, None));
        assert!(harness_version_supported(HarnessKind::Pi, None));
    }

    #[test]
    fn newer_native_versions_launch_and_only_older_or_unrecognized_ones_do_not() {
        for (kind, version, supported) in [
            // The installed Codex CLI that the 0.158.0 ceiling used to refuse.
            (HarnessKind::Codex, "0.165.0", true),
            (HarnessKind::Codex, "1.0.0", true),
            (HarnessKind::Codex, "0.157.1", true),
            (HarnessKind::Codex, "0.147.0", true),
            (HarnessKind::Codex, "0.146.9", false),
            (HarnessKind::Codex, "0.147.0-alpha.1", false),
            // Prime Agent: a minimum instead of the exact 0.9.2 / 0.9.3 pin.
            (HarnessKind::PrimeAgent, "0.9.2", true),
            (HarnessKind::PrimeAgent, "0.9.3", true),
            (HarnessKind::PrimeAgent, "0.9.5", true),
            (HarnessKind::PrimeAgent, "0.10.0", true),
            (HarnessKind::PrimeAgent, "0.9.1", false),
            // Hermes: a minimum instead of the exact 0.21.0 pin.
            (HarnessKind::Hermes, "0.21.0", true),
            (HarnessKind::Hermes, "0.21.4", true),
            (HarnessKind::Hermes, "0.22.0", true),
            (HarnessKind::Hermes, "1.2.0", true),
            (HarnessKind::Hermes, "0.20.9", false),
            (HarnessKind::Hermes, "unknown", false),
        ] {
            assert_eq!(
                harness_version_supported(kind, Some(version)),
                supported,
                "{kind} {version}"
            );
        }
        for kind in [
            HarnessKind::Codex,
            HarnessKind::PrimeAgent,
            HarnessKind::Hermes,
        ] {
            assert!(!harness_version_supported(kind, None), "{kind}");
        }
        assert!(harness_version_supported(HarnessKind::Pi, None));
        assert!(harness_version_supported(HarnessKind::Pi, Some("1.4.0")));
        // Nano needs upstream Pi 1.4.0 or newer; a missing or older version
        // never launches.
        for (version, supported) in [
            (Some("1.4.0"), true),
            (Some("1.4.7"), true),
            (Some("1.5.0"), true),
            (Some("2.0.0"), true),
            (Some("1.3.9"), false),
            (Some("1.4.0-rc.1"), false),
            (Some("garbage"), false),
            (None, false),
        ] {
            assert_eq!(
                harness_version_supported(HarnessKind::Nano, version),
                supported,
                "{version:?}"
            );
        }
        assert_eq!(
            version_refusal_reason(HarnessKind::Nano, Some("1.3.0")),
            Some("Older than the oldest version supported by Nano Desktop.")
        );
        assert_eq!(
            version_refusal_reason(HarnessKind::Nano, Some("1.4.0")),
            None
        );
    }

    #[test]
    fn version_refusals_use_fixed_reasons_and_never_name_newer_versions() {
        // A newer or tested version has no refusal reason at all.
        for (kind, version) in [
            (HarnessKind::Codex, "0.157.1"),
            (HarnessKind::Codex, "0.165.0"),
            (HarnessKind::ClaudeCode, "3.2.0"),
            (HarnessKind::PrimeAgent, "0.9.5"),
            (HarnessKind::Hermes, "0.22.0"),
            (HarnessKind::Pi, "1.4.0"),
        ] {
            assert_eq!(version_refusal_reason(kind, Some(version)), None, "{kind}");
        }
        for kind in [
            HarnessKind::Codex,
            HarnessKind::PrimeAgent,
            HarnessKind::Hermes,
        ] {
            assert_eq!(
                version_refusal_reason(kind, Some("0.1.0")),
                Some("Older than the oldest version supported by Nano Desktop."),
                "{kind}"
            );
            assert_eq!(
                version_refusal_reason(kind, Some("garbage")),
                Some("The installed version could not be recognized."),
                "{kind}"
            );
            assert_eq!(
                version_refusal_reason(kind, None),
                Some("The installed version could not be recognized."),
                "{kind}"
            );
        }
        assert_eq!(
            version_refusal_reason(HarnessKind::ClaudeCode, None),
            Some("Claude Code could not be verified with `claude --version`.")
        );
        assert_eq!(
            version_refusal_reason(HarnessKind::ClaudeCode, Some("2.0.99")),
            Some("Older than the oldest version supported by Nano Desktop.")
        );
    }

    #[test]
    fn harness_summary_reports_the_version_status_only_when_present() {
        let mut summary = NativeHarnessSummary {
            kind: HarnessKind::Codex,
            name: "Codex".into(),
            installed: true,
            version: Some("0.165.0".into()),
            status: HarnessAvailability::Available,
            reason: None,
            location: None,
            version_status: Some(NativeVersionStatus::Newer),
        };
        let value = serde_json::to_value(&summary).expect("summary");
        assert_eq!(value["versionStatus"], json!("newer"));
        assert_eq!(value["status"], json!("available"));
        assert!(value.get("reason").is_none());
        summary.version_status = Some(NativeVersionStatus::Verified);
        assert_eq!(
            serde_json::to_value(&summary).expect("summary")["versionStatus"],
            json!("verified")
        );
        summary.version_status = None;
        let value = serde_json::to_value(&summary).expect("summary");
        assert!(value.get("versionStatus").is_none());
        // A document written before the field existed still loads.
        let parsed: NativeHarnessSummary = serde_json::from_value(value).expect("summary");
        assert_eq!(parsed, summary);
    }

    #[test]
    fn displayed_tested_versions_start_at_the_enforced_minimum() {
        for (kind, range) in [
            (HarnessKind::Codex, CODEX_APP_SERVER),
            (HarnessKind::ClaudeCode, CLAUDE_CODE),
            (HarnessKind::PrimeAgent, PRIME_AGENT),
            (HarnessKind::Hermes, HERMES),
            (HarnessKind::Nano, NANO_PI),
        ] {
            let (major, minor, patch) = range.minimum;
            let minimum = format!("{major}.{minor}.{patch}");
            let tested = builtin_verified_versions(kind).expect("tested versions");
            assert!(tested.starts_with(&minimum), "{kind}: {tested}");
            assert_eq!(harness_version_range(kind), Some(range));
        }
        assert_eq!(builtin_verified_versions(HarnessKind::Pi), None);
        assert_eq!(harness_version_range(HarnessKind::Pi), None);
    }

    #[test]
    fn prime_package_root_needs_the_manifest_identity_and_a_minimum_version() {
        let root = std::env::temp_dir().join(format!(
            "piui-prime-root-{}-{}",
            std::process::id(),
            uuid_like_suffix()
        ));
        std::fs::create_dir_all(&root).expect("package root");
        let manifest = root.join("package.json");
        let check = |content: &str| {
            std::fs::write(&manifest, content).expect("manifest");
            verified_prime_package_root(&root)
        };
        for version in ["0.9.2", "0.9.3", "0.9.5", "0.10.0", "1.0.0"] {
            assert!(
                check(&format!(
                    r#"{{"name":"prime-agent","version":"{version}"}}"#
                )),
                "{version}"
            );
        }
        for version in ["0.9.1", "0.8.1", "0.9.2-rc.1", "garbage"] {
            assert!(
                !check(&format!(
                    r#"{{"name":"prime-agent","version":"{version}"}}"#
                )),
                "{version}"
            );
        }
        assert!(!check(r#"{"name":"prime-agent"}"#));
        assert!(!check(r#"{"name":"other-agent","version":"0.9.5"}"#));
        assert!(!check("not json"));
        std::fs::remove_dir_all(&root).expect("clean package root");
        assert!(!verified_prime_package_root(&root));
        assert!(!verified_prime_package_root(Path::new(
            "relative/prime-agent"
        )));
    }

    #[test]
    fn hermes_version_is_read_from_the_manifest_line() {
        for (line, version) in [
            (r#"__version__ = "0.21.0""#, Some("0.21.0")),
            (r#"__version__ = '0.22.1'"#, Some("0.22.1")),
            (r#"__version__="0.21.0"  # release"#, Some("0.21.0")),
            (r#"__version__ = "0.21.0-rc.1""#, Some("0.21.0-rc.1")),
            (r#"__version__ = 0.21.0"#, None),
            (r#"__version__ = "0.21.0"#, None),
            (r#"__version_info__ = "0.21.0""#, None),
            (r#"version = "0.21.0""#, None),
            ("", None),
        ] {
            assert_eq!(parse_hermes_version(line).as_deref(), version, "{line}");
        }
    }

    #[test]
    fn incompatible_bridge_codes_map_to_one_typed_failure() {
        for code in [
            "native-protocol-mismatch",
            "unsupported-native-version",
            "unsupported-version",
            "unsupported-protocol",
        ] {
            assert_eq!(
                map_bridge_failure(code),
                BridgeFailureCode::Incompatible,
                "{code}"
            );
        }
        // Neighbouring codes keep their meaning.
        assert_eq!(
            map_bridge_failure("unsupported-policy"),
            BridgeFailureCode::UnsupportedPolicy
        );
        assert_eq!(
            map_bridge_failure("unsupported-method"),
            BridgeFailureCode::UnsupportedMethod
        );
        assert_eq!(
            map_bridge_failure("something-new"),
            BridgeFailureCode::OperationFailed
        );
        // Sent but unconfirmed is its own outcome, never a refusal (ADR-076).
        assert_eq!(
            map_bridge_failure("native-outcome-unknown"),
            BridgeFailureCode::OutcomeUnknown
        );
        assert_eq!(
            INCOMPATIBLE_HARNESS_MESSAGE,
            "The installed harness speaks a protocol this Nano Desktop version does not support. Update Nano Desktop or the harness."
        );
    }

    #[test]
    fn claude_launch_accepts_only_a_native_executable() {
        let root = std::env::temp_dir().join(format!(
            "piui-claude-candidates-{}-{}",
            std::process::id(),
            uuid_like_suffix()
        ));
        std::fs::create_dir_all(&root).expect("candidate directory");
        let names = [
            "claude.exe",
            "claude.cmd",
            "claude.ps1",
            "claude.bat",
            "claude",
            "cli.js",
        ];
        for name in names {
            std::fs::write(root.join(name), b"fixture").expect("candidate file");
        }
        let accepted = names
            .into_iter()
            .filter(|name| is_native_claude_executable(&root.join(name)))
            .collect::<Vec<_>>();
        if cfg!(windows) {
            assert_eq!(accepted, ["claude.exe"], "shell shims are never spawned");
        } else {
            assert_eq!(
                accepted,
                [
                    "claude.exe",
                    "claude.cmd",
                    "claude.ps1",
                    "claude.bat",
                    "claude"
                ]
            );
        }
        assert!(!is_native_claude_executable(Path::new("claude.exe")));
        assert!(!is_native_claude_executable(&root.join("missing.exe")));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn sign_in_vars(names: &[&str]) -> Vec<(OsString, OsString)> {
        names
            .iter()
            .map(|name| (OsString::from(*name), OsString::from("value")))
            .collect()
    }

    fn sign_in_names(vars: &[(OsString, OsString)]) -> Vec<String> {
        vars.iter()
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn native_sign_in_environment_withholds_host_capabilities_for_every_harness() {
        let mut names = OPERATOR_ENVIRONMENT.to_vec();
        names.extend([prime_nano::SOURCE_ENV, crate::codex_nano::SOURCE_ENV]);
        names.extend(["PATH", "HOME", "ANTHROPIC_API_KEY", "CLAUDECODE"]);
        for kind in [HarnessKind::Pi, HarnessKind::Codex] {
            let kept = native_sign_in_environment_with(kind, sign_in_vars(&names), false);
            // Only Claude Code drops the subscription-policy names.
            assert_eq!(
                sign_in_names(&kept),
                ["PATH", "HOME", "ANTHROPIC_API_KEY", "CLAUDECODE"],
                "{kind}"
            );
        }
    }

    #[test]
    fn native_sign_in_environment_scrubs_every_claude_name_and_keeps_the_rest() {
        let mut names: Vec<&str> = CLAUDE_SCRUBBED_ENVIRONMENT.to_vec();
        names.extend(OPERATOR_ENVIRONMENT);
        names.extend([prime_nano::SOURCE_ENV, crate::codex_nano::SOURCE_ENV]);
        names.extend(["PATH", "USERPROFILE", "CLAUDE_CONFIG_DIR"]);
        let kept =
            native_sign_in_environment_with(HarnessKind::ClaudeCode, sign_in_vars(&names), false);
        assert_eq!(
            sign_in_names(&kept),
            ["PATH", "USERPROFILE", "CLAUDE_CONFIG_DIR"]
        );
        assert!(CLAUDE_SCRUBBED_ENVIRONMENT.contains(&"CLAUDECODE"));
        // Values travel untouched.
        assert!(kept.iter().all(|(_, value)| value == "value"));
    }

    #[test]
    fn native_sign_in_environment_compares_names_by_the_platform_rule() {
        let vars = sign_in_vars(&["claudecode", "Piui_Agent_Api_Token", "Path"]);
        let windows = native_sign_in_environment_with(HarnessKind::ClaudeCode, vars.clone(), true);
        assert_eq!(sign_in_names(&windows), ["Path"]);
        let unix = native_sign_in_environment_with(HarnessKind::ClaudeCode, vars, false);
        assert_eq!(sign_in_names(&unix).len(), 3);
        assert!(native_sign_in_environment(HarnessKind::Pi, Vec::new()).is_empty());
    }

    fn uuid_like_suffix() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    }

    #[test]
    fn claude_bridge_command_removes_every_billing_and_parent_override() {
        let mut config = test_config();
        config.harness = HarnessKind::ClaudeCode;
        let command = bridge_command(Path::new("node"), &config, None);
        let removed = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(key, _)| key.to_string_lossy().to_uppercase())
            .collect::<HashSet<_>>();
        for name in CLAUDE_SCRUBBED_ENVIRONMENT
            .iter()
            .chain(OPERATOR_ENVIRONMENT)
        {
            assert!(removed.contains(*name), "{name} must be removed");
        }
        // The explicit subscription-only list from ADR-029 and the rework plan.
        for name in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_BEDROCK_BASE_URL",
            "ANTHROPIC_VERTEX_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
            "AWS_BEARER_TOKEN_BEDROCK",
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_SSE_PORT",
        ] {
            assert!(removed.contains(name), "{name} must be removed");
        }
        // Unix also hands the child the effective search path (`PATH`).
        assert!(
            command
                .get_envs()
                .filter(|(name, _)| *name != "PATH")
                .all(|(_, value)| value.is_none()),
            "the launcher only removes variables"
        );
        // Other harnesses keep the user's environment minus host-only capabilities.
        config.harness = HarnessKind::Codex;
        let other = bridge_command(Path::new("node"), &config, None);
        let other_removed = other
            .get_envs()
            .filter(|(key, _)| *key != "PATH")
            .map(|(key, _)| key.to_string_lossy().into_owned())
            .collect::<HashSet<_>>();
        assert_eq!(
            other_removed,
            OPERATOR_ENVIRONMENT
                .iter()
                .chain([&prime_nano::SOURCE_ENV, &crate::codex_nano::SOURCE_ENV])
                .map(|name| (*name).to_owned())
                .collect::<HashSet<_>>()
        );
    }

    #[test]
    fn claude_scrubbed_child_environment_lacks_every_override() {
        let node = resolve_node().expect("node for the environment proof");
        let mut command = std::process::Command::new(node);
        for name in CLAUDE_SCRUBBED_ENVIRONMENT
            .iter()
            .chain(OPERATOR_ENVIRONMENT)
        {
            command.env(name, "SECRET-MUST-NOT-LEAK");
        }
        command.env("PIUI_TEST_USER_SETTING", "kept");
        scrub_claude_environment(&mut command);
        // Only variable names cross back; values are never printed.
        let output = command
            .args([
                "-e",
                "process.stdout.write(JSON.stringify(Object.keys(process.env).map((key) => key.toUpperCase())))",
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .expect("node reports its environment names");
        let names: Vec<String> = serde_json::from_slice(&output.stdout).expect("name list");
        for name in CLAUDE_SCRUBBED_ENVIRONMENT
            .iter()
            .chain(OPERATOR_ENVIRONMENT)
        {
            assert!(
                !names.iter().any(|value| value == name),
                "{name} reached the child"
            );
        }
        assert!(names.iter().any(|value| value == "PIUI_TEST_USER_SETTING"));
    }

    #[test]
    fn claude_scrub_list_matches_the_bridge_list() {
        let start = CLAUDE_SOURCE
            .find("const SCRUBBED_ENVIRONMENT = new Set([")
            .expect("bridge scrub list");
        let body = &CLAUDE_SOURCE[start..];
        let end = body.find("]);").expect("end of bridge scrub list");
        let bridge = body[..end]
            .split('"')
            .skip(1)
            .step_by(2)
            .collect::<std::collections::BTreeSet<_>>();
        let host = CLAUDE_SCRUBBED_ENVIRONMENT
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(bridge, host);
        assert_eq!(
            host.len(),
            CLAUDE_SCRUBBED_ENVIRONMENT.len(),
            "no duplicates"
        );
    }

    #[test]
    fn claude_subscription_refusal_is_typed_and_tracked() {
        assert_eq!(
            map_bridge_failure("claude-subscription-required"),
            BridgeFailureCode::SubscriptionRequired
        );
        let refused = NativeRuntimeError::Bridge(BridgeFailureCode::SubscriptionRequired);
        record_native_account(HarnessKind::ClaudeCode, Ok(()));
        // Other adapters never change the Claude Code verdict.
        record_native_account(HarnessKind::Codex, Err(&refused));
        assert!(!claude_sign_in_required());
        record_native_account(HarnessKind::ClaudeCode, Err(&refused));
        assert!(claude_sign_in_required());
        // An unrelated failure proves nothing about the login.
        record_native_account(HarnessKind::ClaudeCode, Err(&NativeRuntimeError::Timeout));
        assert!(claude_sign_in_required());
        record_native_account(HarnessKind::ClaudeCode, Ok(()));
        assert!(!claude_sign_in_required());
    }

    #[test]
    fn claude_capabilities_are_native_with_coordinator_delegation() {
        let capabilities = verified_harness_capabilities(HarnessKind::ClaudeCode);
        for capability in [
            &capabilities.prompt,
            &capabilities.resume,
            &capabilities.models,
            &capabilities.approvals,
            &capabilities.instructions,
            &capabilities.tool_policy,
        ] {
            assert!(capability.supported);
            assert_eq!(capability.enforcement, Enforcement::Native);
        }
        assert!(capabilities.native_subagents.supported);
        assert_eq!(
            capabilities.native_subagents.enforcement,
            Enforcement::Coordinator
        );
        assert!(
            capabilities
                .approvals
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("only deny"))
        );
    }

    #[test]
    fn pi_takes_session_mcp_from_1_4_0() {
        for (version, admitted) in [
            (Some("1.4.0"), true),
            (Some("1.5.2"), true),
            (Some("1.3.9"), false),
            (Some("0.80.4"), false),
            (None, false),
        ] {
            assert_eq!(
                super::pi_version_takes_session_mcp(version),
                admitted,
                "{version:?}"
            );
        }
    }

    #[test]
    fn plugin_mcp_servers_reach_only_harnesses_that_take_them_per_session() {
        let server = SessionMcpServer {
            name: "example-tool-cards-issues".into(),
            command: std::env::current_exe().expect("exe"),
            args: vec!["--permission".into(), "server.mjs".into()],
        };
        let mut config = test_config();
        config.plugin_mcp_servers = vec![server.clone()];
        assert!(!HarnessKind::Nano.accepts_session_mcp());
        for harness in [HarnessKind::Codex, HarnessKind::PrimeAgent] {
            config.harness = harness;
            assert!(!harness.accepts_session_mcp());
            assert_eq!(
                validate_config(&config),
                Err(NativeRuntimeError::InvalidConfiguration),
                "{harness:?}"
            );
        }
        for harness in [
            HarnessKind::ClaudeCode,
            HarnessKind::Pi,
            HarnessKind::Hermes,
        ] {
            config.harness = harness;
            assert_eq!(validate_config(&config), Ok(()), "{harness:?}");
        }
        // Never with the managed-run coordinator or a tool allowlist.
        config.coordination = true;
        assert!(validate_config(&config).is_err());
        config.coordination = false;
        config.allowed_tools = Some(vec!["Read".into()]);
        assert!(validate_config(&config).is_err());
        config.allowed_tools = None;
        for bad in [
            SessionMcpServer {
                name: "Bad Name".into(),
                ..server.clone()
            },
            SessionMcpServer {
                name: "piui-workspace".into(),
                ..server.clone()
            },
            SessionMcpServer {
                command: "node".into(),
                ..server.clone()
            },
            SessionMcpServer {
                args: vec!["line\nbreak".into()],
                ..server.clone()
            },
        ] {
            config.plugin_mcp_servers = vec![bad];
            assert!(validate_config(&config).is_err());
        }
        config.plugin_mcp_servers = vec![server.clone(), server];
        assert!(validate_config(&config).is_err(), "names are unique");
        // The Debug form never shows the command line.
        assert!(!format!("{config:?}").contains("server.mjs"));
    }

    #[test]
    fn claude_fast_mode_is_rejected_by_the_runtime_guard() {
        let mut config = test_config();
        config.harness = HarnessKind::ClaudeCode;
        config.service_tier = Some("fast".into());
        assert_eq!(
            validate_config(&config),
            Err(NativeRuntimeError::InvalidConfiguration)
        );
        config.service_tier = Some("standard".into());
        assert_eq!(validate_config(&config), Ok(()));
        config.service_tier = None;
        assert_eq!(validate_config(&config), Ok(()));
    }

    #[test]
    fn composer_capabilities_default_to_no_images_and_stay_strict() {
        let older: ComposerCapabilities =
            serde_json::from_value(json!({"steer": true, "compact": false}))
                .expect("a bridge without the images field");
        assert!(!older.images);
        let current: ComposerCapabilities =
            serde_json::from_value(json!({"steer": true, "compact": true, "images": true}))
                .expect("current bridge");
        assert!(current.images);
        assert!(
            serde_json::from_value::<ComposerCapabilities>(
                json!({"steer": true, "compact": true, "images": true, "video": true})
            )
            .is_err()
        );
    }

    #[test]
    fn prompt_images_use_the_bridge_spelling() {
        let image = PromptImage {
            mime_type: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        };
        assert_eq!(
            serde_json::to_value(&image).expect("serializes"),
            json!({"mimeType": "image/png", "data": "iVBORw0KGgo="})
        );
    }

    #[test]
    fn composer_catalog_keeps_only_bounded_unambiguous_entries() {
        let catalog: ComposerCatalog = serde_json::from_value(json!({
            "commands": [
                {"name": "review", "description": "Review   the\ndiff with /review", "hint": "<ref>", "source": "command"},
                {"name": "skill:release-notes", "description": r"Draft notes from C:\Users\example\notes.md", "source": "skill"},
                {"name": "twice", "source": "prompt"},
                {"name": "twice", "source": "extension"},
                {"name": "bad name", "source": "command"},
                {"name": "", "source": "command"},
                {"name": "long", "description": "x".repeat(400), "source": "command"},
            ],
            "skills": [
                {"name": "test-runner", "description": "Runs tests", "mention": "$test-runner"},
                {"name": "test-runner", "mention": "$test-runner"},
                {"name": "spaced", "mention": "$spaced name"},
                {"name": "plain", "mention": "plain"},
            ]
        }))
        .expect("bridge catalog");
        let catalog = catalog.sanitized();
        let names: Vec<_> = catalog
            .commands
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        assert_eq!(names, ["review", "skill:release-notes", "long"]);
        assert_eq!(
            catalog.commands[0].description.as_deref(),
            Some("Review the diff with /review")
        );
        assert_eq!(catalog.commands[0].hint.as_deref(), Some("<ref>"));
        let redacted = catalog.commands[1]
            .description
            .as_deref()
            .unwrap_or_default();
        assert!(!redacted.contains("Users"), "{redacted}");
        let long = catalog.commands[2]
            .description
            .as_deref()
            .unwrap_or_default();
        assert_eq!(long.chars().count(), 300);
        assert!(long.ends_with('…'));
        assert_eq!(catalog.skills.len(), 1);
        assert_eq!(catalog.skills[0].mention, "$test-runner");
        assert!(
            serde_json::from_value::<ComposerCatalog>(
                json!({"commands": [{"name": "x", "source": "command", "path": "/private"}]})
            )
            .is_err(),
            "native paths never cross the bridge boundary"
        );
        let many = ComposerCatalog {
            commands: (0..(MAX_COMPOSER_CATALOG_ENTRIES + 10))
                .map(|index| NativeCommandEntry {
                    name: format!("command-{index}"),
                    description: None,
                    hint: None,
                    source: NativeCommandSource::Command,
                })
                .collect(),
            skills: Vec::new(),
        };
        assert_eq!(
            many.sanitized().commands.len(),
            MAX_COMPOSER_CATALOG_ENTRIES
        );
    }

    #[test]
    fn unsupported_input_is_a_typed_bridge_refusal() {
        assert_eq!(
            map_bridge_failure("unsupported-input"),
            BridgeFailureCode::UnsupportedInput
        );
    }

    #[test]
    fn board_operations_round_trip_exactly() {
        let cases = [
            json!({"op": "context"}),
            json!({"op": "context", "query": "login"}),
            json!({"op": "search", "query": "login", "includeClosed": true}),
            json!({"op": "list", "status": "inProgress"}),
            json!({"op": "get", "card": 42}),
            json!({"op": "create", "title": "Fix login", "description": "Steps", "priority": "high", "labels": ["auth"], "status": "todo", "confirmNew": true}),
            json!({"op": "update", "card": 42, "title": "Fix login flow"}),
            json!({"op": "move", "card": 42, "to": "inReview", "reason": "Ready"}),
            json!({"op": "comment", "card": 42, "body": "Done here."}),
            json!({"op": "claim", "card": 42}),
            json!({"op": "release", "card": 42}),
            json!({"op": "link", "card": 42}),
            json!({"op": "roster"}),
            json!({"op": "assign", "card": 42, "handle": "reviewer"}),
            json!({"op": "handoff", "handle": "reviewer", "title": "Review", "priority": "low"}),
        ];
        for case in cases {
            let operation: BoardToolOperation =
                serde_json::from_value(case.clone()).expect("valid board operation");
            assert_eq!(serde_json::to_value(&operation).expect("serialize"), case);
        }
        assert_eq!(
            serde_json::from_value::<BoardToolOperation>(
                json!({"op": "move", "card": 7, "to": "done"})
            )
            .expect("move"),
            BoardToolOperation::Move {
                card: 7,
                to: BoardCardStatus::Done,
                reason: None
            }
        );
    }

    #[test]
    fn board_operations_deny_unknown_fields_and_values() {
        for case in [
            json!({"op": "roster", "extra": true}),
            json!({"op": "get", "card": 1, "actor": "someone"}),
            json!({"op": "create", "title": "x", "status": "done"}),
            json!({"op": "list", "status": "open"}),
            json!({"op": "update", "card": 1, "priority": "p1"}),
            json!({"op": "get", "card": -1}),
            json!({"op": "get"}),
            json!({"op": "delete", "card": 1}),
            json!({"type": "roster"}),
        ] {
            assert!(
                serde_json::from_value::<BoardToolOperation>(case.clone()).is_err(),
                "{case}"
            );
        }
    }

    #[test]
    fn tasks_event_and_snapshot_field_parse() {
        let value = json!({"type":"tasks","tasks":[{"id":"opaque","kind":"command","title":"pnpm test","status":"running","background":true,"startedAt":"2026-11-17T00:00:00Z","endedAt":"2026-11-17T00:01:00Z","detail":"Tests","activity":"Running","toolUses":1,"totalTokens":2,"blockId":"block"}]});
        let event: NativeEvent = serde_json::from_value(value.clone()).expect("tasks");
        assert!(matches!(event, NativeEvent::Tasks { .. }));
        assert_eq!(serde_json::to_value(event).expect("serialize"), value);
        let mut invalid = value;
        invalid["tasks"][0]["unknown"] = json!(true);
        assert!(serde_json::from_value::<NativeEvent>(invalid).is_err());
        let snapshot: NativeSnapshot = serde_json::from_value(json!({"nativeId":"private","title":"title","status":"idle","blocks":[],"approvals":[],"capabilities":capabilities(),"models":[]})).expect("snapshot");
        assert!(snapshot.tasks.is_empty());
    }

    #[test]
    fn history_page_event_parses_and_rejects_unknown_fields() {
        let value = json!({"type":"historyPage","blocks":[
            {"id":"older-user","kind":"user","label":"You","status":"complete","text":"Question"},
            {"id":"older-answer","kind":"assistant","label":"Codex","status":"complete","text":"Answer","truncated":true}
        ]});
        let event: NativeEvent = serde_json::from_value(value.clone()).expect("history page");
        let NativeEvent::HistoryPage { blocks } = &event else {
            panic!("expected a history page");
        };
        assert_eq!(blocks.len(), 2);
        assert_eq!(serde_json::to_value(&event).expect("serialize"), value);
        let mut invalid = value;
        invalid["blocks"][0]["unknown"] = json!(true);
        assert!(serde_json::from_value::<NativeEvent>(invalid).is_err());
    }

    #[test]
    fn board_request_and_notice_events_parse() {
        let event: NativeEvent = serde_json::from_value(json!({
            "type": "boardRequest",
            "requestId": "piui-board-1",
            "operation": {"op": "context"}
        }))
        .expect("board request");
        assert_eq!(
            event,
            NativeEvent::BoardRequest {
                request_id: "piui-board-1".into(),
                operation: BoardToolOperation::Context { query: None }
            }
        );
        for (code, expected) in [
            (
                "unsupported-board-tool",
                NativeNoticeCode::UnsupportedBoardTool,
            ),
            (
                "unsupported-board-tool-resume",
                NativeNoticeCode::UnsupportedBoardToolResume,
            ),
            (
                "unsupported-sidekick-tool",
                NativeNoticeCode::UnsupportedSidekickTool,
            ),
            (
                "unsupported-sidekick-tool-resume",
                NativeNoticeCode::UnsupportedSidekickToolResume,
            ),
            (
                "settings-not-restored",
                NativeNoticeCode::SettingsNotRestored,
            ),
            (
                "settings-not-remembered",
                NativeNoticeCode::SettingsNotRemembered,
            ),
        ] {
            let notice: NativeEvent =
                serde_json::from_value(json!({"type": "notice", "code": code})).expect("notice");
            assert_eq!(notice, NativeEvent::Notice { code: expected });
        }
        assert!(
            serde_json::from_value::<NativeEvent>(
                json!({"type": "notice", "code": "anything-else"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<NativeEvent>(json!({
                "type": "boardRequest",
                "requestId": "piui-board-2",
                "operation": {"op": "roster", "workspaceId": "other"}
            }))
            .is_err(),
            "scope never comes from the operation"
        );
    }

    #[test]
    fn sidekick_request_events_carry_the_bridge_identity() {
        let event: NativeEvent = serde_json::from_value(json!({
            "type": "sidekickRequest",
            "requestId": "piui-sidekick-e1-1",
            "operation": {"op": "status"},
            "identity": {"epoch": "e1", "seq": 1, "callRef": "toolu_1", "opHash": "ab"}
        }))
        .expect("sidekick request");
        let NativeEvent::SidekickRequest {
            request_id,
            operation,
            identity,
        } = event
        else {
            panic!("not a sidekick request");
        };
        assert_eq!(request_id, "piui-sidekick-e1-1");
        assert_eq!(operation.get("op"), Some(&json!("status")));
        assert_eq!(identity.call_ref.as_deref(), Some("toolu_1"));
        for missing in [
            json!({"type": "sidekickRequest", "requestId": "r", "operation": {"op": "status"}}),
            json!({"type": "sidekickRequest", "requestId": "r", "operation": {"op": "status"},
                "identity": {"epoch": "e", "seq": 1, "opHash": "h", "leadSessionId": "other"}}),
        ] {
            assert!(serde_json::from_value::<NativeEvent>(missing).is_err());
        }
        assert!(HarnessKind::ClaudeCode.supports_sidekick_tool());
        assert!(HarnessKind::Codex.supports_sidekick_tool());
        assert!(!HarnessKind::Pi.supports_sidekick_tool());
        assert!(!HarnessKind::Hermes.supports_sidekick_tool());
        assert!(!HarnessKind::PrimeAgent.supports_sidekick_tool());
    }

    #[test]
    fn sessions_notice_codes_match_bridge_spellings() {
        for (code, expected) in [
            (
                "unsupported-sessions-tool",
                NativeNoticeCode::UnsupportedSessionsTool,
            ),
            (
                "unsupported-sessions-tool-resume",
                NativeNoticeCode::UnsupportedSessionsToolResume,
            ),
        ] {
            assert_eq!(
                serde_json::to_value(expected).expect("notice code"),
                json!(code)
            );
            let event: NativeEvent =
                serde_json::from_value(json!({"type": "notice", "code": code}))
                    .expect("sessions tool notice");
            assert_eq!(event, NativeEvent::Notice { code: expected });
        }
    }

    #[test]
    fn sessions_request_events_keep_the_caller_out_of_the_payload() {
        let operation = json!({"op": "message", "sessionId": "child", "text": "Review this."});
        let value = json!({
            "type": "sessionsRequest", "requestId": "piui-sessions-1",
            "operation": operation
        });
        let event: NativeEvent = serde_json::from_value(value.clone()).expect("sessions request");
        assert!(matches!(
            &event,
            NativeEvent::SessionsRequest { request_id, operation }
                if request_id == "piui-sessions-1" && operation.get("op") == Some(&json!("message"))
        ));
        assert_eq!(serde_json::to_value(event).expect("sessions event"), value);
        for invalid in [
            json!({"type": "sessionsRequest", "operation": {"op": "list"}}),
            json!({"type": "sessionsRequest", "requestId": "r", "operation": []}),
            json!({"type": "sessionsRequest", "requestId": "r", "operation": {"op": "list"}, "sessionId": "other"}),
        ] {
            assert!(serde_json::from_value::<NativeEvent>(invalid).is_err());
        }
    }

    #[test]
    fn sessions_host_tool_is_independent_of_coordination_and_other_tools() {
        assert_eq!(
            serde_json::to_value(HostTool::Sessions).expect("sessions tool"),
            json!("sessions")
        );
        let mut config = test_config();
        config.harness = HarnessKind::ClaudeCode;
        config.host_tools = vec![HostTool::Board, HostTool::Sessions];
        let value = serde_json::to_value(InitializeConfig {
            config: &config,
            runtime_program: "claude".into(),
            runtime_args: Vec::new(),
            pool_host: false,
            catalog_only: false,
            acp: None,
        })
        .expect("initialize with sessions");
        assert_eq!(value["hostTools"], json!(["board", "sessions"]));
        assert_eq!(value["coordination"], json!(false));
        assert!(value.get("nativeSubagents").is_none());
    }

    #[test]
    fn sessions_tool_support_matches_the_board_transports() {
        let acp = HarnessKind::Acp(AcpAgentId::new("opencode").expect("agent id"));
        for harness in [
            HarnessKind::ClaudeCode,
            HarnessKind::Codex,
            HarnessKind::PrimeAgent,
            HarnessKind::Hermes,
            acp,
        ] {
            assert!(harness.supports_sessions_tool(), "{harness}");
            assert_eq!(
                harness.supports_sessions_tool(),
                harness.supports_board_tool()
            );
        }
        assert!(!HarnessKind::Pi.supports_sessions_tool());
        assert!(!HarnessKind::Nano.supports_sessions_tool());
    }

    #[test]
    fn sessions_prime_nano_admission_requires_the_explicit_host_tool() {
        let mut config = test_config();
        config.harness = HarnessKind::PrimeAgent;
        config.allowed_tools = Some(vec!["sessions".to_owned()]);
        assert!(!valid_prime_nano_options(&config));
        config.host_tools = vec![HostTool::Sessions];
        assert!(valid_prime_nano_options(&config));
        config.host_tools.push(HostTool::Board);
        assert!(valid_prime_nano_options(&config));
        config.host_tools.push(HostTool::Sidekick);
        assert!(!valid_prime_nano_options(&config));
    }

    #[test]
    fn sessions_embedded_factories_preserve_adapter_test_seams() {
        for (harness, expected) in [
            (
                HarnessKind::ClaudeCode,
                "globalThis.__PIUI_BRIDGE_FACTORY__=createClaudeAdapter;",
            ),
            (
                HarnessKind::Codex,
                "createCodexAdapter(config,emit,coordinator,undefined,board,sidekick,{},sessions)",
            ),
            (
                HarnessKind::Hermes,
                "createHermesAdapter(config,emit,coordinator,board,sidekick,undefined,sessions)",
            ),
            (
                HarnessKind::PrimeAgent,
                "createPrimeAdapter(config,emit,coordinator,board,sessions)",
            ),
            (
                HarnessKind::Acp(AcpAgentId::new("opencode").expect("agent id")),
                "createAcpAdapter(config,emit,coordinator,board,sessions)",
            ),
        ] {
            let source = String::from_utf8(bridge_source(harness).expect("bridge source"))
                .expect("UTF-8 bridge source");
            assert!(source.contains(expected), "{harness}");
        }
    }

    #[tokio::test]
    async fn sessions_response_validates_and_round_trips_through_the_runner() {
        let mut config = test_config();
        config.harness = HarnessKind::ClaudeCode;
        config.host_tools = vec![HostTool::Sessions];
        let factory = r#"return {
            prompt() {
                sessionsRequest({op:'list'}).then(result => emit({type:'block',block:{
                    id:'sessions-answer',kind:'assistant',label:'Sessions',status:'complete',
                    text:JSON.stringify(result)
                }}));
                return {accepted:true};
            },
            dispose() {}
        }"#;
        let (runtime, mut events) = NativeRuntime::spawn_test_adapter(config, factory)
            .await
            .expect("synthetic sessions bridge");
        for result in [
            json!({"ok": true, "chats": []}),
            json!({"ok": false, "code": "not-allowed", "message": "This operation is not allowed."}),
        ] {
            runtime
                .prompt("list linked chats".into(), PromptMode::Prompt)
                .await
                .expect("synthetic prompt");
            let request = timeout(REQUEST_TIMEOUT, events.recv())
                .await
                .expect("sessions request arrived")
                .expect("sessions request event");
            let NativeEvent::SessionsRequest {
                request_id,
                operation,
            } = request
            else {
                panic!("expected the sessions request");
            };
            assert_eq!(operation.get("op"), Some(&json!("list")));
            for invalid in [Value::Null, json!({}), json!({"ok": "true"})] {
                assert_eq!(
                    runtime.sessions_response(request_id.clone(), invalid).await,
                    Err(NativeRuntimeError::InvalidConfiguration)
                );
            }
            runtime
                .sessions_response(request_id, result.clone())
                .await
                .expect("sessions result");
            let answer = timeout(REQUEST_TIMEOUT, events.recv())
                .await
                .expect("sessions result arrived")
                .expect("sessions answer event");
            assert!(matches!(
                answer,
                NativeEvent::Block { block }
                    if block.text.as_deref() == Some(result.to_string().as_str())
            ));
        }
        runtime.dispose().await.expect("dispose synthetic bridge");
    }

    #[cfg(windows)] // Verbatim paths and the temp-dir crate exist only there.
    #[test]
    fn native_launch_paths_are_never_verbatim() {
        let verbatim = |text: &str| text.starts_with(r"\\?\");
        let root = tempfile::tempdir().expect("temp root");
        let project = root.path().join("project");
        let sessions = root.path().join("sessions");
        std::fs::create_dir_all(&project).expect("project");
        std::fs::create_dir_all(&sessions).expect("sessions");
        let mut config = test_config();
        // `canonicalize` is where the Windows verbatim spelling comes from.
        config.cwd = std::fs::canonicalize(&project).expect("canonical project");
        config.session_dir = std::fs::canonicalize(&sessions).expect("canonical sessions");
        config.native_path = Some(config.session_dir.join("native.jsonl"));
        config.agent_dir = Some(config.session_dir.join("agent"));
        config.fork = Some(NativeFork {
            native_id: "source".into(),
            native_path: Some(config.session_dir.join("source.jsonl")),
            before_block_id: None,
        });
        assert_eq!(
            verbatim(&config.cwd.to_string_lossy()),
            cfg!(windows),
            "the fixture must carry the spelling that broke the tools"
        );

        // The bridge process itself starts in the plain folder, even when a
        // caller hands over the canonical spelling.
        let command = bridge_command(Path::new("node"), &config, None);
        let started_in = command.get_current_dir().expect("working directory");
        assert!(!verbatim(&started_in.to_string_lossy()));
        assert!(started_in.is_dir());

        // Every path of the `initialize` frame, which the bridge hands to the
        // agent and its tools, is plain too, and still names the same folders.
        let config = config.with_process_paths();
        let frame = serde_json::to_value(InitializeConfig {
            config: &config,
            runtime_program: "pi".into(),
            runtime_args: Vec::new(),
            pool_host: false,
            catalog_only: false,
            acp: None,
        })
        .expect("initialize");
        for pointer in [
            "/cwd",
            "/sessionDir",
            "/nativePath",
            "/agentDir",
            "/fork/nativePath",
        ] {
            let value = frame.pointer(pointer).and_then(Value::as_str);
            let value = value.unwrap_or_else(|| panic!("{pointer} is missing"));
            assert!(!verbatim(value), "{pointer}: {value}");
        }
        assert_eq!(
            std::fs::canonicalize(frame["cwd"].as_str().expect("cwd")).expect("same folder"),
            std::fs::canonicalize(&project).expect("project")
        );
        assert!(Path::new(frame["sessionDir"].as_str().expect("sessions")).is_dir());
    }

    #[test]
    fn board_host_tool_is_independent_of_coordination() {
        let mut config = test_config();
        config.harness = HarnessKind::ClaudeCode;
        let plain = serde_json::to_value(&config).expect("config");
        assert!(plain.get("hostTools").is_none(), "omitted when empty");
        config.host_tools = vec![HostTool::Board];
        let value = serde_json::to_value(InitializeConfig {
            config: &config,
            runtime_program: "claude".into(),
            runtime_args: Vec::new(),
            pool_host: false,
            catalog_only: false,
            acp: None,
        })
        .expect("initialize");
        assert_eq!(value["hostTools"], json!(["board"]));
        assert_eq!(value["coordination"], json!(false));
        assert!(
            value.get("nativeSubagents").is_none(),
            "the board never changes native subagent policy"
        );
    }

    #[test]
    fn board_tool_support_per_harness() {
        assert!(HarnessKind::ClaudeCode.supports_board_tool());
        assert!(HarnessKind::Hermes.supports_board_tool());
        assert!(HarnessKind::PrimeAgent.supports_board_tool());
        assert!(HarnessKind::Codex.supports_board_tool());
        assert!(!HarnessKind::Pi.supports_board_tool());
        assert!(!HarnessKind::Nano.supports_board_tool());
    }

    #[test]
    fn only_pi_and_nano_restore_their_settings_from_native_history() {
        assert!(HarnessKind::Pi.restores_session_settings());
        assert!(HarnessKind::Nano.restores_session_settings());
        assert!(!HarnessKind::Codex.restores_session_settings());
        assert!(!HarnessKind::ClaudeCode.restores_session_settings());
        assert!(!HarnessKind::Hermes.restores_session_settings());
        assert!(!HarnessKind::PrimeAgent.restores_session_settings());
        assert!(
            !HarnessKind::Acp(AcpAgentId::new("opencode").expect("agent id"))
                .restores_session_settings()
        );
    }

    #[test]
    fn nano_supports_fusion_lead_without_mcp_or_native_subagents() {
        assert!(HarnessKind::Nano.supports_sidekick_tool());
        assert!(!HarnessKind::Nano.accepts_session_mcp());
        let verified = verified_harness_capabilities(HarnessKind::Nano);
        assert!(verified.prompt.supported && verified.resume.supported);
        assert!(verified.approvals.supported && verified.tool_policy.supported);
        assert!(!verified.native_subagents.supported);
        assert_eq!(
            bridge_source(HarnessKind::Nano).expect("source"),
            bridge_source(HarnessKind::Pi).expect("source"),
            "the Pi bridge serves the nano lane"
        );
        let source =
            String::from_utf8(bridge_source(HarnessKind::Nano).expect("source")).expect("utf-8");
        assert!(source.contains("globalThis.__PIUI_BRIDGE_FACTORY__=createPiAdapter;"));
    }

    #[test]
    fn nano_start_without_host_launch_data_is_refused_before_spawning() {
        let mut config = test_config();
        config.harness = HarnessKind::Nano;
        assert_eq!(
            validate_config(&config),
            Err(NativeRuntimeError::NanoNotReady)
        );
        // Even a path that does not exist never gets as far as a process.
        config.cwd = std::path::PathBuf::from("missing");
        assert_eq!(
            validate_config(&config),
            Err(NativeRuntimeError::NanoNotReady)
        );
        config = nano_config();
        assert_eq!(validate_config(&config), Ok(()));
    }

    #[tokio::test]
    async fn nano_spawn_and_catalog_never_start_pi_without_the_host() {
        let mut config = test_config();
        config.harness = HarnessKind::Nano;
        assert!(matches!(
            NativeRuntime::spawn(config.clone()).await,
            Err(NativeRuntimeError::NanoNotReady)
        ));
        // The catalog is served by the host, with or without launch data.
        assert!(matches!(
            NativeRuntime::spawn_catalog(config).await,
            Err(NativeRuntimeError::NanoCatalogHostServed)
        ));
        assert!(matches!(
            NativeRuntime::spawn_catalog(nano_config()).await,
            Err(NativeRuntimeError::NanoCatalogHostServed)
        ));
    }

    #[test]
    fn nano_refuses_workspace_write_coordination_and_unguarded_native_mode() {
        let mut config = nano_config();
        for mode in [PermissionMode::Native, PermissionMode::ReadOnly] {
            config.permission_mode = mode;
            assert_eq!(validate_config(&config), Ok(()), "{mode:?}");
        }
        config.permission_mode = PermissionMode::WorkspaceWrite;
        assert_eq!(
            validate_config(&config),
            Err(NativeRuntimeError::InvalidConfiguration)
        );
        config.permission_mode = PermissionMode::Native;
        config.coordination = true;
        assert!(validate_config(&config).is_err(), "no coordinator");
        config.coordination = false;
        config.native_subagents = Some(true);
        assert!(validate_config(&config).is_err(), "no native subagents");
        config.native_subagents = None;
        config.service_tier = Some("fast".into());
        assert!(validate_config(&config).is_err(), "no speed setting");
        config.service_tier = None;
        // The guard asks before bash, write and edit: native mode needs it,
        // full access runs without it.
        config.nano = Some(nano_launch(false));
        assert!(validate_config(&config).is_err(), "native without a guard");
        config.permission_mode = PermissionMode::FullAccess;
        assert_eq!(validate_config(&config), Ok(()));
        // No plugin MCP servers reach Nano.
        config.plugin_mcp_servers = vec![SessionMcpServer {
            name: "example-tool".into(),
            command: std::env::current_exe().expect("exe"),
            args: Vec::new(),
        }];
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn nano_accepts_only_the_single_fusion_tool_as_a_host_grant() {
        let mut config = nano_config();
        config.host_tools = vec![HostTool::Sidekick];
        assert_eq!(validate_config(&config), Ok(()));
        for rejected in [
            vec![HostTool::Board],
            vec![HostTool::Sessions],
            vec![HostTool::BrowserForm],
            vec![HostTool::Sidekick, HostTool::Sidekick],
            vec![HostTool::Sidekick, HostTool::Board],
        ] {
            config.host_tools = rejected;
            assert_eq!(
                validate_config(&config),
                Err(NativeRuntimeError::InvalidConfiguration)
            );
        }
    }

    #[test]
    fn nano_launch_data_is_validated_and_never_reaches_another_harness() {
        let mut config = nano_config();
        let mut launch = nano_launch(true);
        launch.agent_dir = std::path::PathBuf::from("relative");
        config.nano = Some(launch);
        assert!(validate_config(&config).is_err(), "agent dir is absolute");
        let mut launch = nano_launch(true);
        launch.guard_extension = Some(std::path::PathBuf::from("guard.ts"));
        config.nano = Some(launch);
        assert!(validate_config(&config).is_err(), "guard path is absolute");
        for bad in ["", "has space", "line\nbreak"] {
            let mut launch = nano_launch(true);
            launch.relay_key = NanoRelayKey::new(bad);
            config.nano = Some(launch);
            assert!(validate_config(&config).is_err(), "{bad:?}");
        }
        // The key is for the Nano lane only.
        for harness in [
            HarnessKind::Pi,
            HarnessKind::Codex,
            HarnessKind::ClaudeCode,
            HarnessKind::Hermes,
            HarnessKind::PrimeAgent,
        ] {
            let mut other = test_config();
            other.harness = harness;
            other.nano = Some(nano_launch(true));
            assert_eq!(
                validate_config(&other),
                Err(NativeRuntimeError::InvalidConfiguration),
                "{harness:?}"
            );
        }
    }

    #[test]
    fn a_nano_bridge_starts_from_the_allowlist_with_its_key_and_others_are_unchanged() {
        let config = nano_config();
        let command = bridge_command(Path::new("node"), &config, None);
        let set = command
            .get_envs()
            .filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), value?)))
            .collect::<Vec<_>>();
        let key = set
            .iter()
            .find(|(name, _)| name == crate::nano::NANO_RELAY_KEY_BRIDGE_ENV)
            .map(|(_, value)| value.to_string_lossy().into_owned());
        assert_eq!(key.as_deref(), Some("rk-test-secret"));
        let allowed = if cfg!(windows) {
            crate::nano::NANO_WINDOWS_ENVIRONMENT
        } else {
            crate::nano::NANO_POSIX_ENVIRONMENT
        };
        for (name, _) in &set {
            let canonical = if cfg!(windows) {
                name.to_ascii_uppercase()
            } else {
                name.clone()
            };
            assert!(
                canonical == crate::nano::NANO_RELAY_KEY_BRIDGE_ENV
                    || canonical.starts_with("LC_")
                    || allowed.contains(&canonical.as_str()),
                "unexpected bridge variable {name}"
            );
        }
        // `env_clear` drops the operator removals recorded before it: a
        // removal entry left over would mean the environment was inherited.
        assert!(
            command.get_envs().all(|(_, value)| value.is_some()),
            "the nano bridge starts from a cleared environment"
        );

        // Every other harness keeps the old launcher and never gets the key.
        for harness in [HarnessKind::Pi, HarnessKind::Codex, HarnessKind::Hermes] {
            let mut other = test_config();
            other.harness = harness;
            let command = bridge_command(Path::new("node"), &other, None);
            // Unix also hands the child the effective search path (`PATH`).
            assert!(
                command
                    .get_envs()
                    .filter(|(name, _)| *name != "PATH")
                    .all(|(name, value)| value.is_none()
                        && name != crate::nano::NANO_RELAY_KEY_BRIDGE_ENV),
                "{harness:?}"
            );
        }
    }

    #[test]
    fn nano_relay_key_never_reaches_the_bridge_frame_or_debug_output() {
        let config = nano_config();
        let value = serde_json::to_value(InitializeConfig {
            config: &config,
            runtime_program: "node".into(),
            runtime_args: Vec::new(),
            pool_host: false,
            catalog_only: false,
            acp: None,
        })
        .expect("initialize");
        assert_eq!(value["harness"], json!("nano"));
        assert!(value["nano"].get("relayKey").is_none());
        assert!(!value.to_string().contains("rk-test-secret"));
        assert!(value["nano"]["agentDir"].is_string());
        assert!(value["nano"]["guardExtension"].is_string());
        let full = nano_launch(false);
        let value = serde_json::to_value(&full).expect("launch");
        assert_eq!(value["guardExtension"], Value::Null, "null in full access");
        // Debug and pretty Debug of the config, the launch and the key.
        for text in [
            format!("{config:?}"),
            format!("{config:#?}"),
            format!("{:?}", config.nano),
            format!("{:#?}", config.nano),
        ] {
            assert!(!text.contains("rk-test-secret"), "{text}");
            assert!(!text.contains("nano-agent"), "{text}");
        }
        assert!(format!("{config:?}").contains("has_nano: true"));
        // Another harness serializes no `nano` object at all.
        let plain = serde_json::to_value(test_config()).expect("config");
        assert!(plain.get("nano").is_none());
        assert!(!NativeRuntimeError::NanoNotReady.to_string().contains("rk-"));
    }

    #[test]
    fn discovery_cache_reuses_a_result_within_the_ttl_only() {
        let cache: DiscoveryCache<&str, u32> = DiscoveryCache::new();
        let ttl = Duration::from_secs(30);
        let start = std::time::Instant::now();
        let mut runs = 0;
        let mut probe = |at: std::time::Instant| {
            cache.get_or_probe("env", at, ttl, || {
                runs += 1;
                runs
            })
        };
        assert_eq!(probe(start), 1);
        assert_eq!(
            probe(start + Duration::from_secs(29)),
            1,
            "hit inside the TTL"
        );
        assert_eq!(probe(start + Duration::from_secs(30)), 2, "miss at the TTL");
        assert_eq!(
            probe(start + Duration::from_secs(31)),
            2,
            "the new entry is fresh"
        );
    }

    #[test]
    fn discovery_cache_misses_when_the_key_differs() {
        let cache: DiscoveryCache<&str, u32> = DiscoveryCache::new();
        let ttl = Duration::from_secs(30);
        let now = std::time::Instant::now();
        assert_eq!(cache.get_or_probe("a", now, ttl, || 1), 1);
        assert_eq!(cache.get_or_probe("b", now, ttl, || 2), 2);
        // Only the latest key is kept.
        assert_eq!(cache.get_or_probe("a", now, ttl, || 3), 3);
        assert_eq!(cache.get_or_probe("a", now, ttl, || 4), 3);
    }

    #[test]
    fn discovery_key_changes_with_the_search_path() {
        let key = DiscoveryKey::current();
        let moved = DiscoveryKey {
            search_path: Some(OsString::from("/piui-test-search-path")),
            ..key.clone()
        };
        assert_ne!(key, moved);
    }

    #[cfg(unix)]
    #[test]
    fn node_unavailable_reason_names_the_fix_on_unix() {
        assert!(NODE_UNAVAILABLE_REASON.contains("PIUI_NODE"));
        assert!(NODE_UNAVAILABLE_REASON.contains("Check again"));
    }

    #[cfg(windows)]
    #[test]
    fn node_unavailable_reason_is_unchanged_on_windows() {
        assert_eq!(NODE_UNAVAILABLE_REASON, "Node is unavailable.");
    }

    #[cfg(unix)]
    #[test]
    fn resolve_node_in_finds_node_on_a_later_path_entry_and_honours_the_override() {
        let root = std::env::temp_dir().join(format!("piui-resolve-node-{}", std::process::id()));
        let empty = root.join("empty");
        let tools = root.join("tools");
        std::fs::create_dir_all(&empty).expect("creates empty folder");
        std::fs::create_dir_all(&tools).expect("creates tools folder");
        let node = tools.join("node");
        std::fs::write(&node, "").expect("writes node fixture");
        let path = std::env::join_paths([&empty, &tools]).expect("PATH");

        assert_eq!(
            resolve_node_in(None, Some(path.clone())).expect("node on PATH"),
            node
        );
        // An existing absolute override wins; a missing one falls back to PATH.
        assert_eq!(
            resolve_node_in(Some(node.clone().into()), Some(empty.clone().into()))
                .expect("override"),
            node
        );
        assert_eq!(
            resolve_node_in(Some(root.join("missing").into_os_string()), Some(path))
                .expect("fallback"),
            node
        );
        assert!(matches!(
            resolve_node_in(None, Some(empty.into_os_string())),
            Err(NativeRuntimeError::NodeUnavailable)
        ));
        assert!(matches!(
            resolve_node_in(None, None),
            Err(NativeRuntimeError::NodeUnavailable)
        ));
        std::fs::remove_dir_all(root).expect("removes node fixture");
    }

    /// A package under `<root>/prefix/lib/node_modules`, outside every fixed
    /// global root, with its npm launcher symlink in `<root>/prefix/bin`.
    #[cfg(unix)]
    fn launcher_fixture(
        name: &str,
        launcher: &str,
        package: &str,
        entry: &str,
        manifest: &str,
    ) -> (PathBuf, OsString) {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("piui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let package_root = root.join("prefix/lib/node_modules").join(package);
        let entry_file = package_root.join(entry);
        std::fs::create_dir_all(entry_file.parent().expect("entry parent")).expect("package");
        std::fs::create_dir_all(root.join("prefix/bin")).expect("bin");
        std::fs::write(&entry_file, "// fixture").expect("entry");
        std::fs::write(package_root.join("package.json"), manifest).expect("manifest");
        symlink(&entry_file, root.join("prefix/bin").join(launcher)).expect("launcher");
        let root = std::fs::canonicalize(&root).expect("canonical root");
        let path = std::env::join_paths([root.join("prefix/bin")]).expect("PATH");
        (root, path)
    }

    #[cfg(unix)]
    #[test]
    fn discovery_catalog_and_launch_find_a_prime_package_through_its_launcher() {
        let (root, path) = launcher_fixture(
            "prime-launcher",
            "prime-agent",
            "prime-agent",
            "dist/bundle/cli.js",
            r#"{"name":"prime-agent","version":"0.9.3"}"#,
        );
        let package_root = root.join("prefix/lib/node_modules/prime-agent");
        // The catalog and the launch resolve the package root ...
        assert_eq!(
            find_prime_package_root_in(Some(path.clone())),
            Some(package_root.clone())
        );
        // ... and discovery resolves the entry, from the same folders.
        assert_eq!(
            find_package_entry_in(
                "prime-agent",
                "prime-agent",
                "dist/bundle/cli.js",
                Some(path.clone())
            ),
            Some(package_root.join("dist/bundle/cli.js"))
        );
        assert_eq!(
            package_search_roots_in(
                "prime-agent",
                "prime-agent",
                "dist/bundle/cli.js",
                Some(path)
            )
            .first(),
            Some(&root.join("prefix/lib/node_modules"))
        );
        // Without the launcher the same package is not found.
        assert_eq!(
            find_package_entry_in(
                "prime-agent",
                "prime-agent",
                "dist/bundle/cli.js",
                Some("/piui-no-such-folder".into())
            ),
            None
        );
        std::fs::remove_dir_all(root).expect("removes fixture");
    }

    #[cfg(unix)]
    #[test]
    fn a_package_runs_on_piui_node_then_its_prefix_node_then_the_path_node() {
        let (root, _) = launcher_fixture(
            "package-node",
            "codex",
            "@openai/codex",
            "bin/codex.js",
            r#"{"name":"@openai/codex","version":"1.0.0"}"#,
        );
        let entry = root.join("prefix/lib/node_modules/@openai/codex/bin/codex.js");
        let prefix_node = root.join("prefix/bin/node");
        let explicit = root.join("explicit-node");
        let on_path = root.join("path/node");
        std::fs::create_dir_all(on_path.parent().expect("path folder")).expect("path folder");
        for file in [&prefix_node, &explicit, &on_path] {
            std::fs::write(file, "").expect("node fixture");
        }
        let path: OsString = on_path.parent().expect("path folder").into();

        // A valid PIUI_NODE wins over the prefix's own Node.js ...
        assert_eq!(
            package_node_in(&entry, Some(explicit.clone().into()), Some(path.clone()))
                .expect("override"),
            explicit
        );
        // ... an invalid one is ignored, and the prefix's Node.js wins over PATH.
        for invalid in [Some(root.join("missing").into_os_string()), None] {
            assert_eq!(
                package_node_in(&entry, invalid, Some(path.clone())).expect("prefix node"),
                prefix_node
            );
        }
        // A package outside an npm prefix runs on the Node.js on the path.
        let elsewhere = root.join("project/node_modules/pkg/index.js");
        assert_eq!(
            package_node_in(&elsewhere, None, Some(path)).expect("path node"),
            on_path
        );
        assert!(matches!(
            package_node_in(&elsewhere, None, None),
            Err(NativeRuntimeError::NodeUnavailable)
        ));
        std::fs::remove_dir_all(root).expect("removes fixture");
    }

    #[test]
    fn discovery_cache_misses_after_invalidation() {
        let cache: DiscoveryCache<&str, u32> = DiscoveryCache::new();
        let ttl = Duration::from_secs(30);
        let now = std::time::Instant::now();
        assert_eq!(cache.get_or_probe("a", now, ttl, || 1), 1);
        cache.invalidate();
        assert_eq!(cache.get_or_probe("a", now, ttl, || 2), 2);
        assert_eq!(cache.get_or_probe("a", now, ttl, || 3), 2);
    }

    #[test]
    fn discovery_cache_drops_a_probe_that_raced_an_invalidation() {
        let cache: DiscoveryCache<&str, u32> = DiscoveryCache::new();
        let ttl = Duration::from_secs(30);
        let now = std::time::Instant::now();
        // The invalidation lands while the probe runs: its result is returned
        // but not stored, so the next call probes again.
        let stale = cache.get_or_probe("a", now, ttl, || {
            cache.invalidate();
            1
        });
        assert_eq!(stale, 1);
        assert_eq!(cache.get_or_probe("a", now, ttl, || 2), 2);
    }

    #[test]
    fn discovery_cache_recovers_from_a_poisoned_lock() {
        let cache: DiscoveryCache<&str, u32> = DiscoveryCache::new();
        let ttl = Duration::from_secs(30);
        let now = std::time::Instant::now();
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.lock();
            panic!("poison the discovery lock");
        }));
        assert!(poisoned.is_err());
        assert_eq!(cache.get_or_probe("a", now, ttl, || 1), 1);
        assert_eq!(cache.get_or_probe("a", now, ttl, || 2), 1);
    }
}

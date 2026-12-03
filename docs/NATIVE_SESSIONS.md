# Opening existing native sessions

In a trusted local project, open its menu and choose **Open existing session…**.
Choose the harness and then a saved conversation. Close the conversation in its
original app before continuing. The harness supplies the native history and
runs subsequent messages with the original conversation ID and working directory.

| Source | Discovery and continuation |
| --- | --- |
| Claude Code CLI | Effective `CLAUDE_CONFIG_DIR` (or the installed CLI's default) and a native transcript for the exact folder. The installed Claude Code must report a Claude subscription. Continuation uses its native `--resume` option. |
| Claude Desktop Code | Local Desktop Code conversations that share the CLI's native transcript, with its original CLI UUID and folder. Rows say **Local Claude Code** because the shared transcript does not reliably identify its creating app. |
| Codex CLI | Local Codex app-server `thread/list`, metadata-only `thread/read` and `thread/resume`. The listing uses the current account and all of its model providers. |
| Codex Desktop | The same app-server API, including Desktop originators stored under the `vscode` or app-server source kinds. The working directory comes from the native thread, including a registered Git worktree. |
| Antigravity CLI | The built-in ACP agent must advertise `session/list` and `session/load`. The CLI goes through its native `antigravity-cli` store. |
| Antigravity Desktop | The same ACP methods against the local native `antigravity` store, selected with the native app-data option. The agent supplies the original ID from that store. |

Cloud-only and detached vendor sandboxes are outside the local scope. A Claude
Desktop Chat conversation belongs to a different product surface. The Codex
picker lists unarchived top-level materialized sessions. Google Antigravity may
omit conversations that have yet to record a message.

The original app can hold a conversation open at the same time as Nano Desktop.
Nano Desktop deduplicates its own binding and respects native busy errors.
Antigravity's ACP listing supplies no active-writer status. Claude Code uses the
existing Pi session-adoption quiet period for recent transcript writes.

## Host protocol

`workspace_native_sessions_v1` takes a trusted project ID and a provider.
`workspace_bind_native_session_v1` takes the same scope and an opaque candidate
from the first call. Both use the main app window and app origin. Safe mode
refuses both before any adapter executes. Discovery sends only read-only metadata
requests. The WebView sees the title, update time, source label and worktree
branch. The host retains the actual native ID, path and account information.
An unavailable Antigravity store is reported beside the sessions it could list.
If every store fails and an adapter requires sign-in, the picker shows the
sign-in instructions.

Before adding the binding, the host verifies the project, the provider's
current view of the candidate, its native reference, and the canonical working
folder. For a worktree, Git must register the exact folder to the project's
repository and the folder must occupy the project's same repo-relative prefix.
Worktrees owned by external apps remain outside Nano Desktop's worktree removal
flow. The operation then records a closed chat using its ordinary native
resume fields. The normal open command supplies the existing ID to the native
harness, and errors if it cannot establish that native conversation.

- [Codex app-server protocol](https://developers.openai.com/codex/app-server)
- [Codex Desktop source metadata](https://github.com/openai/codex/issues/13951)
- [Claude Code configuration directories](https://code.claude.com/docs/en/settings)
- [Local Claude Desktop Code binding](https://github.com/anthropics/claude-code/issues/74662)
- [Antigravity ACP sessions](https://antigravity.google/docs/ide/extensions/acp/#sessions)
- [Antigravity native configuration directory](https://antigravity.google/docs/mcp)

# PiUI contracts

- `orchestration-v2.ts` and `orchestration-host-v2.ts` — current orchestration DTOs, `_v2` commands and invalidations (`protocol: 2`). Adds explicit Codex base instructions, dynamic tasks with an original launch snapshot, and opt-in spawned-peer messaging. Missing base instructions retain the native base; an empty string replaces it. Missing peer permission means parent-only. Run schema v1 migrates on read. The existing `orchestration-v1` storage directory and store envelope remain to preserve saved data; this is not the public API version.

- `piui-extension-manifest.schema.json` — normative JSON Schema for manifest v1.
- `piui-host-api.d.ts` — author-facing API for declarative workers and rich views.
- `runtime-protocol.ts` — internal typed IPC between the Rust host and core Svelte UI; v3 introduced the local live-runtime surface, v4 added Pi thinking-level discovery, v5 added host-owned personal Chats, v6 versioned semantic timeline projection v2, v7 added cache-first catalogs and watcher hints, v8 versioned PiUI-only appearance preferences, v9 added bounded extension UI/runtime commands, and v10 adds an explicit `pi | prime-agent` project kind, separate session discovery, runtime-scoped global extension commands, and a bounded non-authorizing Prime activity contract. A project has one kind; Pi and Prime roots, inventories, and opaque IDs remain separate. Prime 0.8.1 live start/continue/prompt/stop is fail-closed because its shared detached daemon is not contained by the current supervisor. Catalog freshness never authorizes a JSONL mutation.

The classic views were removed after parity (docs/CLASSIC_PARITY.md). Their
host commands (the classic live and fake runtimes, `get_tree`,
`get_personal_tree`, `list_sessions`, `list_personal_sessions`, `get_timeline`,
`probe_system_runtime` and the unversioned `bootstrap`, `update_preferences`,
`list_extensions`, `set_extension_enabled`, `add_project`,
`pick_and_add_project`) are gone; `runtime-protocol.ts` stays frozen because
the surviving v6-v10 commands, the workspace contracts and the agent API use
its shapes.

## Rules

1. These files are versioned and undergo compatibility tests.
2. Raw Pi RPC types must not leak into the public PiUI Extension API.
3. Changing a required field or union value requires a protocol/schema major bump.
4. A new optional field within a major version must be safely ignored by an older consumer where specified.
5. Rust DTOs are generated from the same schema source or verified by golden JSON fixtures.
6. The example manifest must validate against this schema in CI; negative fixtures must prove incompatible permission/entrypoint combinations are rejected.
7. JSON Schema validates structural and some security invariants: `ui.shell` ↔ shell entrypoint, `network` ↔ allowlist origin, `ui.richView` ↔ views entrypoint, rich contribution → `ui.richView`.
8. The host performs a second, semantic pass: namespace uniqueness and ownership, existence of `viewId`/command/handler targets, dependency cycles, slot conflicts, trust level, actual Host API calls conforming to granted permissions, and prohibition of `ui.shell` for project-local/untrusted packages.
9. The API described here is the target implementation contract; it does not claim that the SDK already exists.

Orchestration v3 adds optional profile `reasoning`, `serviceTier`, `resourceRules`
and the atomic `orchestration_save_graph_v3` command. v1/v2 declarations remain
historical contracts; the active desktop uses v3. Recorded v1/v2 runs migrate
without native history mutation. Missing profile fields retain native defaults.
# Portable system files

`system-file-v1.schema.json` is the versioned JSON exchange contract for the
unified graph. It is not a native session format or a store generation dump.
Unknown fields and versions are rejected. The UI and `pnpm system:check` share
schema/semantic checks; the existing typed host remains authoritative for
save and execution. See `docs/SYSTEM_FILES.md`.

Workspace runtime settings use the additive `workspace_settings_v12` route and `workspace-settings-v12.ts`. The v11 command/event route remains frozen. Get/set are live trusted-session actions, blocked in safe mode. See `docs/RUNTIME_SETTINGS.md`.

# Step executors (orchestration v6.2)

`PipelineStep.executor` is additive within orchestration v6 and portable system
files v4: absent (or `{type:"agent"}`) keeps the native agent step, `llm` is one
read-only native turn without tools, collaboration or delegation, and `script`
(`runtime`, `source` up to 64 KiB, `timeoutSeconds` 1-3600) runs trusted user
code on the host in the project folder under process containment. A script is
not a sandbox. `TaskRecord.output`, `FailureRecord.detail` and
`LaunchRequest.dependencyOutputs` are additive record fields written by the
host. Older builds reject a document with an executor instead of running it as
an agent. See `crates/piui-orchestration/src/executors.rs`.

# Triggers (orchestration host v7.2, orchestration v6.3, background v1)

All additive. `orchestration-host-v7.ts` adds `ScheduleTrigger` `{type:"event"}`
with `run-finished` (`launchCommandId`, `outcomes`) and `files-changed`
(`include`, optional `exclude`, `debounceSeconds` 2-3600) rules, the skip
outcomes `skippedChainLimit`, `skippedCooldown` and `skippedPaused`, optional
`sourceRunId`/`chainDepth` on occurrences, `StartRunRequestV7.trigger`
(`{kind:"chat"}` only; hosts reject any other claimed origin), and the global
pause switch as a separate command set (`orchestration_automations_v7`,
`orchestration_set_automations_paused_v7`) with the scalar event
`piui://orchestration-automations-event`. `orchestration-v6.ts` adds
`OrchestrationRunV6.trigger` (`schedule` | `event` | `chat`, written by the host
at creation). `background-v1.ts` is the host-applied tray and sign-in contract.
Stored v7.0/v7.1 schedules, v6.0-v6.2 runs and journals without the pause field
decode unchanged and are re-encoded without the new fields; older builds refuse
an event trigger or a run trigger instead of misreading it. Golden JSON in
`fixtures/triggers-v7-2.json` and the pattern fixtures in
`fixtures/trigger-patterns-v7.json` are checked by the Rust host and the
TypeScript contract tests. See `docs/SCHEDULED_RUNS.md`.

# Harness identities (ADR-028)

A harness value is an open registry identity, not a protocol revision. Rule 3
above applies to command, event and field shapes; adding a harness identity is
additive within the current versions: `claude-code` extends workspace v15
(`HarnessKind`, and so settings v16, lifecycle v17 and catalogs v18),
orchestration v6 (`Harness`) and portable system files v4. No command, event or
field changed, earlier documents keep their exact meaning, and v1-v3 system
files stay closed (their schemas never accept it). Older builds reject the new
value with an explicit validation error instead of misreading it. Round-trip and
compatibility tests cover every extended contract.

# Pinned data (orchestration v6.4) and run debugging v1

`PipelineStep.pinnedOutput` (`text` up to 256 KiB with `truncated`, `data` a
JSON object up to 256 KiB, `pinnedAt`, `sourceRunId`; at most 1 MiB of pins per
pipeline; refused on callable roles, program routers and reviewing steps),
`StartRunRequest.usePinnedData`, `OrchestrationRunV6.usePinnedData`,
`TaskRecord.pinned` and `RunSummary.archived` are additive within orchestration
v6 (v6.4). A run started with pinned data admits ready pinned steps as
succeeded with their pinned output (checked against their result fields; no
session or process) and hands it downstream like a recorded script result; a
run without it freezes no pins, and asking for it without pins is `conflict`.
The review code `review-retry-pinned` holds a rejection whose correction step
is pinned. Older runs and definitions decode and re-encode unchanged; older
builds reject a document with the new fields instead of misreading it.
Portable system files (v4) never carry pinned data.

`orchestration-run-debugging-v1.ts` is an independently versioned set of four
commands with opaque ids only: `orchestration_run_outputs_v1` (recorded outputs
of succeeded steps, native text verified by hash, read-only),
`orchestration_pin_step_output_v1` (the host reads the output and pins it into
the saved pipeline at an expected revision), `orchestration_set_run_archived_v1`
(UI metadata beside the runs) and `orchestration_delete_run_v1` (a finished
run's PiUI journal entry and verified script working copies; never native
sessions or project files; running and uncertain runs are `run-active`).
Writes are refused in safe mode. Refusals are typed `{code}` values; requests
reject unknown fields. `fixtures/orchestration-run-debugging-v1.json` is checked
by the Rust host and the TypeScript client. See `docs/RUN_DEBUGGING.md`.

# Script step test v1

`orchestration-script-test-v1.ts` is an independently versioned pair of
commands for the editor's "Test script": `orchestration_script_test_v1` runs
one script step's draft (`runtime`, `source`, `timeoutSeconds`, `resultFields`)
once with a caller-supplied sample stdin object (at most 256 KiB) and resolves
when it ended, timed out or was cancelled; `orchestration_cancel_script_test_v1`
stops it by the caller's `testId`. The host uses the run's script runner,
admission (trusted, live project outside safe mode, re-checked while it runs),
process-tree containment, environment allowlist, bounds and result checks, and
reports exactly what a run would record (`failure`), the parsed JSON object and
per-field issues. Nothing is written to a run; the request can only name a
script runtime, so a test never starts an agent or a model call. Refusals are
typed `{code}` values (`safe-mode`, `not-trusted`, `script-runtime-unavailable`,
…). Orchestration v6/v7 commands and records are unchanged. Both DTOs reject
unknown fields; `fixtures/orchestration-script-test-v1.json` is checked by the
Rust host and the TypeScript client.

# Workspace extension UI surface (v1) and editor prefill

`workspace-extension-ui-v1.ts` is an additive, ephemeral event channel
(`piui://workspace-extension-ui`, `protocol: 1`). It carries the host's
bounded plain-text projection of a native session's fire-and-forget
extension UI (Pi RPC `notify`, `setStatus`, `setWidget`, `setTitle`,
`set_editor_text`) for one opaque workspace session. Events are not
persisted, replayed or counted in the v15 session revision; the v15 command
and event shapes are unchanged. The golden fixture
`fixtures/workspace-extension-ui-v1.json` pins the raw request → projected
event mapping on both sides (opaque ids, path redaction, unsupported methods).
Dialog methods stay v15 approvals; `WorkspaceApproval.prefill` (an editor
dialog's initial text) and `WorkspaceApproval.timeoutMs` (the harness resolves
the request itself afterwards) are additive optional v15 fields, absent
otherwise, so older readers ignore them.

# MCP form requests (additive workspace v15)

`WorkspaceApproval.form` is an optional field like `options` before it: a native
form request, today a Codex MCP elicitation (`mcpServer/elicitation/request`).
It carries the MCP server's display name, typed primitive fields (`text`,
`number`, `boolean`, single `choice`) with opaque adapter ids, and an optional
`limitation`. `approve-once` answers with `respond.text` set to a JSON object of
field id -> value, `deny` declines and `cancel` dismisses; the command shape is
unchanged. No JSON schema, native property name or choice value crosses the
boundary: the adapter maps ids back and validates every value, and an invalid
answer keeps the request pending. Approvals without a form keep their exact
shape, so an older consumer that ignores the field still sees a valid approval
(a form it cannot show is only answerable with deny/cancel there). The golden
fixture carries one form approval for the Rust/TypeScript round trip.

# Harness sign-in failures (orchestration v6, additive)

`FailureRecord.code` gains `harness-sign-in-required`: the harness refused the
native login at its start handshake (Claude Code signed out or not on a Claude
subscription) before PiUI wrote any task text, so the step fails certainly
instead of becoming uncertain. A step spawned by an agent returns to ready and
its caller receives the same code. Commands keep their established
`runtime-unavailable` error code. A cached signed-out verdict is not a
capability: running the step again after signing in starts it normally.

# ACP agent descriptors (v1)

`acp-agent-descriptor-v1.schema.json` describes one Agent Client Protocol agent
(ADR-034): `id`, `displayName`, `command` (`program` on PATH or absolute, fixed
`args`; never a shell string), `version` (`args`, optional `pattern`, optional
`verified` range `minimum <= v < ceiling`: the minimum is enforced, the ceiling
is advisory, so a newer agent starts and is reported as newer than tested; the
ACP `initialize` handshake is the compatibility gate, ADR-045), `environment` (names passed through
from the user's environment; values are never stored), `authHint`, `docsUrl`
and `capabilities` (restrictions only). Unknown fields are rejected, never
dropped. The host validator (`crates/piui-runtime/src/acp.rs`) and the TS
contract test share `fixtures/acp-descriptors`: `valid-*` pass both,
`invalid-*` fail both and `invalid-semantic-*` have a valid shape that only
the host rules reject. `valid-builtin-<id>.json` are the shipped descriptors
(Gemini CLI, Antigravity, OpenCode, Qwen Code, GitHub Copilot, Goose, Kimi Code, Cursor): the
host embeds these files, so they are the exact JSON values it serializes.

`harness-registry-v1.ts` is the Settings → Harnesses protocol (command
`harness_registry_v1`, event `piui://harness-registry-v1`): harness readiness,
detected location, version and verified range for built-in adapters and ACP
agents, plus add / trust (the exact command line) / allow secret-like
environment names / remove for ACP descriptors, each with an
`expectedRevision`. Versions are advisory (ADR-045, additive within protocol 1):
`confirmVersion` and the state `unverified-version` stay in the types but are
never produced (the host answers `NOTHING_TO_CONFIRM`), `versionStatus` reports
`newer` for a version above the tested range, and the optional
`HarnessSummary.versionStatus` (workspace v15) carries the same badge into the
catalog. Listing never runs an agent; checks and changes are refused
in safe mode. `fixtures/harness-registry-v1.{json,ts}` is the shared golden
fixture. `workspace-session-mode-v1.ts` adds `workspace_session_mode_v1` and the
optional v15 `SessionSnapshot.modes` field for agent-advertised session modes;
no other workspace shape changed.

`harness-identity-v2.ts` versions the identity grammar itself (ADR-034): v1 was
the closed built-in set; v2 keeps every v1 value and adds `acp:<descriptor id>`
(a lowercase slug of 1-32 letters, digits and inner hyphens) for Agent Client
Protocol agents from the host descriptor registry. It stays as the frozen
historical grammar. `harness-identity-v3.ts` is the current one (ADR-048): it
keeps every v2 value and adds the built-in `nano` (Pi-based, Pi JSONL history).
Workspace v15 `HarnessKind`, orchestration v6 `Harness` and portable system
files v5 accept v3 additively with the same compatibility rules as
`claude-code`; an older reader rejects `nano` explicitly, and v1-v4 system
files stay closed. Stored workspace registries and orchestration definitions
decode unchanged (`piui_contracts::harness_identity`, Rust and TS tests).

# Nano account v1 / Nano server v1

`nano-account-v1.ts` is the WebView <-> host IPC of the optional Nano account
(sign-in, limits, entitled modes, the `nano` model catalog; ADR-047). The
account is optional and no other harness depends on it.
`nano-server-v1.ts` is the host <-> Nano server HTTP contract (only the Rust
host talks to it; the WebView never does). Golden fixtures:
`fixtures/nano-account-v1.json` and `fixtures/nano-server-v1.json`.
A signed-out `nano` session fails before launch with `NANO_SIGN_IN_REQUIRED`.

# Dictation v1

`dictation-v1.ts` is the WebView <-> host IPC of dictation sources (ADR-061):
`dictation_settings_v1`, `dictation_transcribe_v1` and
`dictation_save_recording_v1` (writes an unsent recording to a file picked in the
native save dialog, ADR-066; additive, protocol stays 1). The host owns the
settings, every API key (typed only in the native dialog, kept in the OS
credential store bound to the exact transcription address) and the upload; no
key and no address for a request crosses it. The Nano source keeps using
`nano_dictation_v1`.

# Attention v1

`attention-v1.ts` is the WebView <-> host IPC of the taskbar badge and flash (ADR-065):
`attention_set_v1` takes `{ count, flash }`. The WebView decides what needs a person; the host draws a
numbered overlay icon (Windows) or sets the badge count (macOS, Linux) and flashes the taskbar button only
while the window is not focused. Local only, works in safe mode.

# App update v1

`app-update-v1.ts` is an independently versioned set of commands and one event
channel (`piui://app-update`) for signed application updates. Every build
answers `app_update_status_v1`, but only a build whose Tauri configuration
carries `plugins.updater` (a minisign public key and HTTPS endpoints, added by
`scripts/release-config.mjs` at release time) registers the Tauri updater;
otherwise `configured` is false and nothing contacts the network. Automatic
checks follow the host-saved `autoCheck` preference (off by default) and never
install. `app_update_install_v1` names the exact version the last check found;
the updater verifies the minisign signature before anything is written or run.
Refusals are typed `{code}` values (`not-configured`, `signature-invalid`, …);
requests reject unknown fields. `fixtures/app-update-v1.json` is checked by the
Rust host and the TypeScript client.

# Composer inputs v1 and composer v19 attachments

`workspace-composer-inputs-v1.ts` is an independently versioned route
(`workspace_composer_inputs_v1`, `protocol: 1`) and event
(`piui://composer-drop-v1`) for the chat composers. `pick` opens the native
file dialog in the project folder; `paste` takes clipboard image bytes
(base64); `drop` redeems, once and within a minute, the opaque id of an OS
drop the host observed on the window (the paths stay in the host; the event
carries only a count and the id). Images are sniffed from their bytes (PNG,
JPEG, GIF, WebP; at most 5,000,000 bytes, 10 files per batch, 6 per message)
and kept in PiUI's app data (`composer-attachments-v1`) until their message is
delivered or removed; unsent ones are deleted at startup. Nothing is written
into a project. Other files are never read: they come back as a path
reference (`@relative/path` inside the project, else the absolute path) that
the UI inserts only after a visible confirmation. `preview` returns a pending
image's bytes for its thumbnail; `discard` deletes pending images. `files`
lists names (no contents) of a trusted project's regular files for `@`:
`.gitignore`/`.ignore`/git excludes, hidden and dependency folders skipped,
links never followed or listed, at most 2,000 results, bounded walk; `query`
only narrows by a case-insensitive subsequence. `catalog` returns the native
`/` commands (`source`: `command` | `extension` | `prompt` | `skill`) and `$`
skill mentions a live session reports; PiUI inserts their text and never
executes them. Every command refuses safe mode (`SAFE_MODE`); project
commands need a trusted project (`NOT_TRUSTED`). New codes:
`IMAGES_UNSUPPORTED`, `ATTACHMENT_UNAVAILABLE`, `FILES_UNAVAILABLE`,
`DROP_EXPIRED`. Unknown fields are rejected.

Composer v19 is extended additively: `send.attachments` (pending image ids),
`QueuedMessage.attachments` (`{id,name,mimeType,size}`, absent without
images) and `capabilities.images`. A host that cannot deliver the images of a
send refuses it (`IMAGES_UNSUPPORTED`, `ATTACHMENT_UNAVAILABLE`) before
anything is queued, and re-checks before a queued message is sent; an older
host rejects the unknown field instead of dropping images. Queue files and
snapshots without images keep their exact v19 shape. User blocks list the
images a message carried as trailing `[image]` lines (live bridges and the
closed-session projection); image bytes never cross into blocks.
`fixtures/workspace-composer-inputs-v1.json` is checked by the Rust host and
the TypeScript client.

# Session tools: review v1, placement v1, adopt v1

Three new, independently versioned commands (`protocol: 1`); workspace v15
commands, events and catalog and the v11 session registry format are
unchanged. See `docs/SESSION_TOOLS.md`.

- `workspace-review-v1.ts` (`workspace_review_v1`): `status`, `diff`, `stage`,
  `unstage`, `revert` for the git folder a chat works in (trusted project
  folder or its verified worktree, limited to the project's part of the
  repository). A diff carries the SHA-256 `fingerprint` of the exact change;
  every action repeats it (and optionally a `hunk` index) and is refused with
  `STALE` when the change is no longer the reviewed one. Reads work in safe
  mode (`readOnly: true`); actions are refused there. Reverting an untracked
  file moves it to the system trash; nothing is deleted permanently. Paths are
  repository-relative with `/` and must be in the current status.
- `workspace-placement-v1.ts` (`workspace_placement_v1`): `list` (safe mode,
  no trust needed), `previewWorktree`, `createChat` (a worktree `new` exactly as
  previewed — branch, folder and `expectedBase` — or `shared` with another
  chat, and/or `continuedFrom`) and `removeWorktree` (answers `dirty` with a
  count and fingerprint until `discardChanges: true` repeats that
  fingerprint). Worktree paths cross the boundary only as home-relative
  display text. Branches are never deleted.
- `workspace-adopt-v1.ts` (`workspace_adopt_v1`): `{ projectId?, sessionId }`
  (index session id; no `projectId` = personal chats) returns the workspace
  chat bound to that Pi session file, `created` when it was registered now.
  Open it with v15 `openSession`. Refusals include `NOT_SUPPORTED` (Prime Agent
  folder) and `SESSION_ALREADY_ACTIVE`.

All requests reject unknown fields. Refusals are `{ code, message,
recoverable }`; clients show fixed copy per code. The golden fixture
`fixtures/workspace-session-tools-v1.json` is decoded by the host DTOs
(`session_tools_contract_tests.rs`) and by the TypeScript clients
(`sessionTools.test.ts`). Placement is stored host-side in per-session sidecar
files, so an older build ignores it (a worktree chat would then open in the
project folder; see the rollback note in `docs/SESSION_TOOLS.md`).

# Pipeline library v1 (ADR-040)

- `pipeline-library-v1.ts` (`pipeline_library_v1`, argument `command`):
  pipeline templates (`piui-system` documents stored as data, `global` or
  scoped to one workspace; the host checks only `format` and the 256 KiB size,
  never evaluates or saves them as definitions) and chat pipelines (a chat
  bound to one launch command of its project, plus the runs started from it,
  at most 200, idempotent on `runId`). `list` and `chat` work in safe mode;
  every change is refused with `SAFE_MODE`. `setChatDefault` answers the
  project's `library`; a chat left with no binding and no runs answers
  `chat: null`. Chat changes require the chat to belong to `workspaceId` and
  not to be a run's chat (`NOT_FOUND`). Other refusals: `INVALID_ARGUMENT`,
  `LIMIT` (200 templates), `IO_ERROR`. The host stores one document as
  create-only generations in `pipeline-library-v1/`; a damaged generation is
  skipped, never partially applied. Orchestration v6, workspace v15 and the
  system file format are unchanged.

# Plugins v1 (ADR-032)

`piui-plugin-v1.schema.json` (with the generated standalone validator
`piui-plugin-v1-validator.mjs`) and `piui-plugin-v1.ts` define the plugin
package manifest `piui-plugin.json`: identity, `engines.piui`, permissions,
an optional Node backend and panel entry, and the contributions commands,
settings, panels, themes, templates, node types and ACP agents. Unknown
fields and permissions are rejected, never dropped. `crates/piui-plugins` is
the authority; `apps/desktop/src/host-api/pluginManifest.ts` and
`pnpm plugin:check` mirror its semantic rules, and all share
`fixtures/plugins/` (`valid-*` pass, `invalid-*` fail the schema,
`invalid-semantic-*` only the semantic rules, with the host's first problem
code in `expected.json`).

Manifest v3 (`piui-plugin-v3.schema.json`, generated validator and TypeScript
types) retains v1/v2 imports unchanged and adds optional `themes[].style`.
It is a nonempty, unknown-field-rejecting object of enumerated corners
(`square/soft/round`), ornaments (`plain/slanted`) and font (`system/mono`).
The renderer maps these to existing tokens; the manifest supplies no CSS or
numeric values. Shared v3 and invalid-style fixtures exercise both Rust and
TypeScript; all three accepted versions round-trip in the host.

`plugin-style-v1.ts` defines the separate read-only
`plugin_style_v1({request:{}})` command. Its protocol, registry revision,
optional active theme identity and optional declarative style come from one
host snapshot. Safe mode and inactive/missing plugins return neither theme
nor style; active v1/v2 palettes return the identity without a style. The
request refuses unknown fields. Selection still uses `plugins_v1.setTheme`,
so existing registry/event payloads and stored palette selections do not
change. The UI applies a response only to its matching revision/identity and
removes overrides on owner or appearance changes.

`plugins-v1.ts` is the host protocol of Settings → Plugins and every surface
plugins contribute to: `plugins_v1` (list, pick — the host opens the native
picker, the WebView never sends a path —, install the reviewed staging id and
code hash, discard, enable/disable, remove, reload, restart a backend,
settings, the active theme; every change names `expectedRevision`),
`plugin_command_v1`, `plugin_template_v1` and the event `piui://plugins-v1`.
Messages are fixed English locale keys; a plugin's own error text only
arrives as the bounded `detail` of `BACKEND_FAILED`. `fixtures/plugins-v1.json`
is written by the host's tests and mirrored by `fixtures/plugins-v1.ts`.

`plugin-backend-v1.ts` is JSON-RPC 2.0 between the host and a plugin's
contained Node backend (LF-only framing, 1 MiB frames; `initialize`,
`command/execute`, `node/run`, `settings/changed`, `shutdown`). A backend
never sends requests in v1.

`plugin-panel-v1.ts` is the `postMessage` bridge of a sandboxed panel frame
(`ready`/`init` with a per-mount channel, `request`/`response`, `event`), each
method gated by one permission. `fixtures/plugin-panel-csp.json` pins the
panel document policy for `crates/piui-plugins/src/csp.rs`, the UI Lab and
the E2E stand-ins.

Additive changes elsewhere: `harness-registry-v1.ts` gains
`source: 'plugin'` agents with a `plugin` origin, the harness source
`acp-plugin` and the error `PLUGIN_OWNED`; older consumers only ever saw
built-in and user agents, and a plugin agent still needs command-line trust.

# Plugin node steps (orchestration v6.5)

`StepExecutor` gains `{type:"plugin", pluginId, nodeType, config}` (a flat
object of at most 30 string/number/boolean values, 64 KiB encoded) in
orchestration v6 and portable system files v4. Like a script it is host work
outside the team and takes no input bindings; the host admits it only while
the plugin is active with `node.run` and the configuration passes the node
type's declared fields. `FailureRecord.code` gains `plugin-unavailable`,
`plugin-config-invalid`, `plugin-input-unavailable`, `plugin-start-failed`,
`plugin-node-failed` and `plugin-node-timeout`. Stored v6.0-v6.4 definitions
and runs decode unchanged; older builds reject a document with a plugin
executor instead of running it as an agent. See
`crates/piui-orchestration/src/plugin_steps.rs`.

# Shared conversation and composer presentation

`conversation-presentation-v1.ts` is an ephemeral UI projection. Native histories,
cloud APIs, execution, credentials and file authorization remain with explicit
owners. Additive capabilities include message actions, media, paging and trusted
content/header decorators with owner-bound disposal. Header decorators receive
an empty slot; they do not move owner-managed DOM into a Svelte-owned subtree.
Setting the slot's `data-active="true"` hides the generic author fallback only
after the owner's existing presentation has mounted.

The optional `mode: 'print'` displays every supplied block without interactive
search, approval, attachment or message controls. The owner collects a complete
immutable snapshot, supplies inert decorators and approved resources, and owns
the print frame. `ready()` flushes Svelte DOM work; it is not evidence that the
owner's media/font/header I/O has completed. Printing never changes live history
or the active renderer.

`composer-presentation-v1.ts` attaches shared keyboard/geometry behavior to an
existing textarea. It does not store or assign draft text, transfer files or
send requests. Owner menus get priority; composition/IME, Shift/Alt+Enter and
touch newline behavior are preserved, while Ctrl/Meta+Enter sends an intention
to the owner. Row bounds are explicit owner policy; omission uses existing CSS
height bounds. Replacing or disposing a handle retires its listeners. Shared
CSS uses semantic `data-nano-composer` attributes and the same token source as
the transcript, scoped independently from transcript scrolling/layout.

These browser-local contracts introduce no IPC command, persisted history
format or new native capability. Missing optional capabilities keep the generic
presentation and existing owner behavior.

# Session tasks (ADR-072)

`workspace-session-tasks-v1.ts` adds `workspace_task_stop_v1` and the additive v15 `SessionSnapshot.tasks` field and `tasks` event: the subagents and shell commands a live agent runs, including background ones, at most 32 one-line entries. A harness that reports none sends neither.

# Chat files v1

`chat-files-v1.ts` is an independently versioned route (`workspace_chat_files_v1`,
`protocol: 1`) for files the agent writes, reads, generates or returns (ADR-074).
The WebView never names a path: it sends a session id and an opaque file id. The
host keeps a per-session registry (at most 200 files, filled only from that
session's native events and history) and serves a file only while its final path
is inside the chat's working directory (its worktree when it has one), the host's
inline store, a harness's known output folder the host resolves itself (Codex
generated images) or it was written or generated by that chat's own agent; a
file the agent only read elsewhere is never kept or served. Every call opens the
file first, verifies the final path of that handle against the scope, and reads,
saves, opens and reveals through the verified handle; regular files only,
symlinks refused. `list` returns `ChatFileV1` entries
(kind, size, `openable`, `previewable`, `revealable`; one entry per reporting
block, the same `id` for the same file); `preview` returns base64 bytes sniffed
from their magic bytes (image up to 20 MB, audio and video up to 64 MB, SVG and
documents are cards); `save` opens the native Save as dialog and copies
(`saved: false` on cancel); `reveal` shows the file in its folder; `open` uses the
system default application and only for an allowlist of images, audio, video,
PDF and plain text whose bytes match the extension (`openable` says so); every
other type (programs, scripts, installers and packages such as `.msix`, Office
files, SVG, HTML) is refused with `CHAT_FILE_OPEN_REFUSED`; `resolve` finds a file by name or workspace-
relative path (absolute paths, drive letters, UNC and `..` refused). Every command
refuses safe mode. Inline bytes (a read image, an MCP result) are stored by the
host under its app data (`chat-files-v1`, capped per session, cleared at startup).
New codes: `CHAT_FILE_UNAVAILABLE`, `CHAT_FILE_NOT_PREVIEWABLE`,
`CHAT_FILE_OPEN_REFUSED`, `CHAT_FILE_FAILED`. `fixtures/chat-files-v1.json` is
checked by the Rust host and the TypeScript client. The desktop CSP gains `blob:`
in `img-src` and `media-src 'self' blob:`. The host also emits the additive event
`piui://chat-files-v1` (`{ protocol: 1, type: 'changed', sessionId }`, at most one
per 250 ms per chat) when a chat's registry changes; it carries no file or path and
is not part of the workspace event stream, so the chat lists again.

# Chat links v1

`chat-link-v1.ts` is the route `chat_open_link_v1` with arguments `{ request: { url, language? } }` and the result `{ opened }` (ADR-075). The WebView supplies the address, so the host never opens it on that say-so: it parses it again, accepts only `http` and `https` with a host, no user name or password, at most 2048 bytes and no whitespace or control character, refuses safe mode, and asks the person in a native dialog that shows the exact address. Only Yes opens it (`opened: true`); No answers `opened: false`. One dialog is open at a time. `language` (`en` or `ru`) only picks the wording of the dialog. Errors are `{ code }` with `INVALID_LINK`, `SAFE_MODE`, `BUSY` and `OPEN_FAILED`; unknown request fields are rejected. `OPEN_FAILED` also covers a launcher that exits with a failure (checked off the UI thread, on Linux `xdg-open`), so the page copies the address; `opened: false` only ever means the person answered No.

# Graph compiler and kernel protocol 2 (ADR-059)

`nano-graph-kernel-v2.ts` defines the pure portable-document compiler and the
opt-in protocol 2 dispatcher over the existing coordinator. Versions 1-4
continue through the editor importer into v5; the Rust compiler reads v5 only.
Compilation grants no authority. `validate` and `create` share the definition
refusal matrix; a trusted host freezes the owner/capability binding and persists
typed intents before executing effects. The binary's default protocol 1 remains
compatible; a protocol 2 host explicitly passes `--with-protocol-2`. Desktop
delegates agent-request admission to the shared pure function with its existing
error mapping. Server execution support is a separate integration stage. See
ADR-059 and `fixtures/unified-shell/graph/kernel-v2/` for the boundary and proof.

## Embedded site browser (ADR-081)

`site-browser-v1.ts` defines the local window launch, tab actions, snapshots,
and change notifications. The main window can open the browser. Only the
packaged toolbar can issue tab commands. External pages and remote viewers
have no browser commands.

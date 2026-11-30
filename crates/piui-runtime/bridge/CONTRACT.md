# Internal native bridge contract (v1)

This is HOST-PRIVATE, not WebView IPC. Runtime-owned session paths/native ids are legal only here. Rust maps them to opaque workspace session IDs. No provider clients/model loop may be implemented in bridge code.

## Embedding and ownership
Rust embeds factory source bytes and common runner, concatenates them into one ESM source, and launches a fixed small `node --input-type=module -e <bootstrap>` inside a Windows Job assigned before resume or Unix process group. To avoid Windows' command-line limit, Rust writes an exact checked 4-byte little-endian source length followed by those trusted source bytes to stdin; the bootstrap reads exactly that prefix and imports it as an in-memory data module, leaving subsequent LF JSON untouched. No writable temp JavaScript files. Each adapter file exports ONLY its unique top-level function; put imports/constants/helpers inside the factory to avoid collisions in concatenation. Native children inherit containment. Script modules must not print to stdout except common runner protocol. Do not expose raw errors, environment, auth or raw native protocol to UI/logs.

Factories: `export async function createPrimeAdapter(config, emit)`, `createCodexAdapter`, `createPiAdapter`, `createClaudeAdapter` (see Claude Code below), `createHermesAdapter`, `createAcpAdapter` (see ACP agents below). Config: `{cwd: absolute trusted workspace, sessionDir: host-owned native storage directory, nativeId?: string, nativePath?: string, fork?: {nativeId:string,nativePath?:string,beforeBlockId?:string}, title?: string, model?: {id,provider?,name}, thinkingLevel?:string, instructions?:string, permissionMode:'native'|'read-only'|'workspace-write'|'full-access', networkAccess?:boolean, allowedTools?:string[], nativeSubagents?:boolean, daemonSocket:explicit nondefault reserved endpoint}`. `networkAccess` is an explicit Codex-only native capability for `read-only` or `workspace-write`; omission is network-denied and child admission cannot widen it. Runtime resolution is host-side/system install; no arbitrary executable/path from frontend. Prime must avoid default daemon. Do not silently accept unsupported mandatory instructions/tools/permissions.

Factory returns adapter:
- `snapshot()` -> NativeSnapshot
- `prompt({text,mode:'prompt'|'steer'|'follow-up'})` -> acceptance only (do not await full turn); reject concurrent unsupported prompt. Native adapter owns underlying turn promise, emits failures and final idle status.
- `interrupt()` -> native turn interrupt
- `models()` -> WorkspaceModel[]
- `setModel({model,thinkingLevel?})`
- `respond({requestId,decision:'approve-once'|'approve-session'|'deny'|'cancel',text?})`
- `rename({title})`
- `dispose()` -> gracefully end own session/process. Rust containment remains authoritative fallback.
Optional `listSessions({cwd})` -> native references for read-only discovery; do not invent persistent history if upstream temporary.

`NativeSnapshot`: `{nativeId:string,nativePath?:string,title:string,status:'starting'|'idle'|'running'|'stopping'|'closed'|'failed',model?:WorkspaceModel,blocks:NativeBlock[],approvals:NativeApproval[],capabilities:HarnessCapabilities,models:WorkspaceModel[]}`.
`WorkspaceModel`: `{id:string,provider?:string,name:string,thinkingLevels?:string[]}`.
`NativeBlock` matches frozen `DesktopTimelineBlock` in contracts/runtime-protocol.ts: `{id,kind:'user'|'assistant'|'thinking'|'tool'|'custom'|'error'|'compaction'|'unknown',label,status:'complete'|'streaming'|'failed'|'interrupted',text?,createdAt?,parentId?,safeSummary?,title?,toolName?,collapsible?,truncated?,fallback?}`. Generic unknown content has safe text, no raw JSON/native private ids. Delta text belongs to a previously emitted block.
Pi tool blocks and Codex MCP/dynamic tool blocks are built from arbitrary native arguments/results. They carry a one-line `title` and at most ~16 KiB of `text`: longer output keeps its head and tail around an explicit `… N characters omitted …` marker and sets `truncated:true`. Cuts never split a UTF-16 surrogate pair. Arguments appear only as a compact bounded summary; nested values, binary content and tool `details` are never forwarded.
`NativeApproval`: `{id,kind:'command'|'file-change'|'permission'|'input',title,description,decisions:ApprovalDecision[],inputLabel?,options?:Array<{id,label}>,form?:ApprovalForm}`. Internal native request maps stay adapter-owned; do not auto-approve. Validate supported decisions and exact origin. Superseded/resolved requests reject duplicate reply. `options` lists select-style choices with opaque adapter ids and bounded one-line labels; `respond({decision:'approve-once',text})` names one option id (an exact label is also accepted), the adapter maps it back to the exact native value, and any other value is rejected while the request stays pending.
`ApprovalForm` (a native form request, today a Codex MCP elicitation): `{server:string,fields:ApprovalField[],limitation?:'optional-fields-omitted'|'input-unsupported'}` where `ApprovalField` is one of `{type:'text',id,label,description?,required,default?,minLength?,maxLength?,format?:'email'|'uri'|'date'|'date-time'}`, `{type:'number',id,label,description?,required,integer,default?,minimum?,maximum?}`, `{type:'boolean',id,label,description?,required,default?}` or `{type:'choice',id,label,description?,required,default?:optionId,options:Array<{id,label}>}`. Field and option ids are opaque adapter ids; native property names, schemas and choice values never leave the adapter. `approve-once` carries `text` = a JSON object of field id -> value (string, finite number, boolean or option id); the adapter validates every value (required, length, format, bounds, integer, known option) and maps it back, and any other answer is rejected with `invalid-response` while the request stays pending. With `limitation:'input-unsupported'` there are no fields and only deny/cancel.
`HarnessCapabilities`: keys `prompt,resume,models,approvals,instructions,toolPolicy,nativeSubagents`; each `{supported:boolean,enforcement:'native'|'coordinator'|'advisory'|'unsupported',reason?:string}`. A supported boolean means tested implementation; no silent fallback for mandatory policy.

`emit(event)` events:
- `{type:'block',block:NativeBlock}` (insert/update full block by id)
- `{type:'textDelta',blockId,text}`
- `{type:'status',status}`
- `{type:'approval',approval:NativeApproval}`
- `{type:'approvalResolved',requestId}`
- `{type:'binding',nativeId,nativePath?}` (host-private only)
- `{type:'error',message:safeFixedSummary}`
- `{type:'file',blockId,origin,path?|inline?}` (additive; see File events)
- `{type:'historyPage',blocks:NativeBlock[]}` (additive; see History pages): older blocks, oldest first, that go before every block already shown
- `{type:'notice',code:'unsupported-board-tool'|'unsupported-board-tool-resume'|'unsupported-sidekick-tool'|'unsupported-sidekick-tool-resume'}` (non-fatal; see hostTools)
- `{type:'boardRequest',requestId,operation}` / `{type:'sidekickRequest',requestId,operation,identity}` / `{type:'sessionsRequest',requestId,operation}` / `{type:'coordinatorRequest',requestId,operation}` (runner-emitted, host-private)

Runner request LF JSON: `{id:string,method:'initialize'|'snapshot'|'prompt'|'interrupt'|'models'|'setModel'|'setMode'|'respond'|'rename'|'dispose',params:object}`. Initialize params add `harness:'pi'|'nano'|'prime-agent'|'codex'|'hermes'|'claude-code'|'acp:<descriptor id>'` to config; exactly once. Return `{id,ok:true,result}` or `{id,ok:false,error:{code,message,details?}}` (`details`: optional bounded plain data an adapter sets as `safeDetails`, today only an ACP sign-in refusal's method names); event `{event:NativeEvent}`. An error code is a refusal (nothing was carried out) except `native-outcome-unknown`: the request reached the native harness but its outcome is unknown (the harness exited before answering a written turn request, or answered without the started turn), so it may be running; Rust maps it to `BridgeFailureCode::OutcomeUnknown` and never treats it as refused or resends it (ADR-076). Buffer raw bytes, split only LF. Pending native operations must not serialize interruption/approval behind an active turn. EOF closes admission, calls dispose, then exits; Rust handles hung descendants. No generic evaluate/exec/file method.

Fixtures may inject fake adapters/transport only via separate test module imports; never production env switches. Runtime proofs use native installed harness with synthetic provider where supported, not a replacement agent loop. Missing package/auth/platform behavior is explicit.

## Native branches (Claude Code, Codex and Pi)

The host-private `fork` reference is distinct from resuming an existing child.
It accepts only `nativeId`, optional string `nativePath`, and optional
`beforeBlockId` (1..256 characters). A top-level `nativeId` cannot accompany it,
and a managed coordinator cannot fork. The common runner forwards initialize
configuration unchanged. Neither adapter writes the source history or converts
it into another format; native branching was verified with Claude Code 2.1.325
and Codex 0.165.0 on 2026-11-16.

Claude Code requires a UUID source ID and its existing transcript in the native
project directory. When supplied, `nativePath` must name that same transcript.
The adapter allocates a new UUID and launches `--resume <source> --fork-session
--session-id <child>`. A cut finds the selected user block in the active native
UUID chain and adds `--resume-session-at <parentUuid>` (falling back to
`logicalParentUuid`). The shared history reader starts from that parent,
including system hook entries in traversal, so inherited block UUIDs stay
stable. Cutting before the first user entry starts with `--session-id <child>`
and no inherited history. Claude Code materializes the child transcript on its
first prompt. A settings restart repeats the fork arguments while that file
does not exist; once it exists, the child is reopened with `--resume <child>`.

Codex accepts a nonempty source ID of at most 200 characters. For a cut the
adapter reads `thread/turns/list` in ascending order with `itemsView:'full'`,
following at most 200 pages. It finds the turn containing the selected
`userMessage` item and uses the preceding turn's ID as `lastTurnId` on
`thread/fork`; it never sends `beforeTurnId`. Cutting before the first turn
uses a fresh `thread/start`. A full fork omits `lastTurnId`. Fork requests send
`threadId`, `excludeTurns:true`, and only these requested settings:
`cwd`, `serviceTier`, `model`, `modelProvider`, `baseInstructions`,
`developerInstructions`, `config`, `approvalPolicy`, `sandbox`, `permissions`.
They send no `dynamicTools`, `initialTurnsPage`, `personality`, `path`,
`ephemeral`, `attachToSource`, or `prediction`.

A fork that cuts at a `userMessage` is exact only when that message opens its
turn (only `hookPrompt` and `contextCompaction` items may precede it). A steer
message sent inside a running turn sits after the agent's own items in that
turn; Codex can only cut between turns, so such a fork is refused with
`branch-unsupported` ("This chat cannot be branched natively.") instead of
silently keeping or dropping the steer's turn.

After a Codex fork, descending `thread/turns/list` pages with
`itemsView:'full'` supply the child's initial history through the same
projection used by resume. Only the first page comes with the response
(`initialTurnsPage`) and is part of opening the chat: `initialize` returns once
it is applied and the snapshot holds it (see History pages below). Resume uses
the same paging. Effective cwd and permission checks still apply.
The returned child ID and rollout path become its binding. Native forks are
materialized; a first-turn cut remains a draft until its first prompt. A fork
never registers board, sidekick or sessions dynamic tools, including on a
fresh first-turn cut. Their availability is checked from the child's own
rollout, with the same optional-tool resume notices as `thread/resume`.

An unknown cut point, an exhausted source-page bound, or a native error whose
message starts with `turn not found` yields `branch-point-not-found` with
`That message is no longer in the chat this one branches from.` Missing Claude
source history and unsupported native fork operations yield
`branch-unsupported` with `This chat cannot be branched natively.` Malformed
references fail with `invalid-session` before launching a native child. Native
error details never reach the host-facing error message.


### Pi

Pi copies its own session (ADR-079, Pi 1.4.0). The fork reference must carry an
absolute `nativePath` (a missing one, a missing file or the Nano lane yields
`branch-unsupported`; a malformed reference, a top-level `nativeId` or
`nativePath`, a catalog or coordinator start yields `invalid-session`). A whole
chat launches `--fork <nativePath> --session-id <new UUID>` with the child's own
`--session-dir`; the first snapshot already holds the copy. A cut launches
`--session <nativePath>` with no `--name`, `--provider`, `--model` or
`--thinking` (nothing may write to the source), reads `get_entries`, finds the
user entry of the active branch whose block id (`pi-entry-` + the entry id's
opaque hash) equals `beforeBlockId`, and sends `fork {entryId}`. Pi writes the
copy into the child directory and switches to it; `binding` then reports the
copy's id and file, and the title is set with `set_session_name`. A cut that is
not found or not a user message yields `branch-point-not-found`; an unreadable
entry list, a rejected or cancelled fork yield `branch-unsupported`, and the
process opened on the source is killed. A cut before the first message leaves
the copy unwritten until its first answer (`materialized: false`).

## History pages (Codex resume and fork)

- After `initialize` has answered, the bridge follows `nextCursor` for at most 49
  further pages (`MAX_HISTORY_PAGES`, 50 pages in total), one request at a time,
  each bounded to 20 s. A page that cannot be read (error, timeout, a malformed
  answer) ends the walk silently: the chat is already open and usable, the newer
  turns stay, there is never a hole in the middle, and nothing waits on it.
- Each page becomes `{type:'historyPage',blocks}` events. The blocks are oldest
  first and go before every block already shown; a block whose id is already
  shown (from the newest page, or updated live) is never replaced by its older
  copy and is not repeated. A page larger than 4 MiB is split into several events,
  sent newest part first so each lands before the others. A block whose text is
  over 512 K characters keeps its head and tail around an explicit omission
  marker and sets `truncated:true`. No frame comes near the 32 MiB frame cap.
- Chat files of older turns (`file` events, within the shared 200 per session)
  follow the blocks of their page.
- `snapshot()` holds at most about 12 MiB of the newest blocks. When older ones do
  not fit, one custom block (`codex-history-omitted`, "Earlier Codex history is
  not shown.") comes first, so a snapshot read after pages arrived never meets a
  frame over the cap.
- Thread notifications that arrive while the thread opens (before the first page
  is applied) are held and replayed after it, so a live `item/completed` or
  `turn/completed` always wins over the history snapshot it raced with. A turn
  that completed live is never restored as the active turn from a stale
  `inProgress` page, and does not make an `active` thread status fail to resolve.
- Host and WebView: `NativeEvent::HistoryPage` becomes the additive workspace v15
  event `{type:'historyPage',blocks}` (ADR-075). The transcript state puts the
  blocks it does not show yet before the shown ones and changes only the
  revision when nothing is new.

## Authenticated coordinator tool (optional)
A managed run may enable `coordination: true` in host-private config. Ordinary sessions omit it. Factories receive optional third callback `coordinatorRequest(operation, {toolCallId, signal?})`; register a native `workspace` tool only when enabled and the callback exists. This does not replace a native model/tool loop or claim native daemon messaging support.

Strict operation union (reject unknown fields):
- `{type:'roster'}`
- `{type:'send',recipientMemberId:string,body:string}`
- `{type:'observe',targetMemberId:string}`
- `{type:'spawn',stepId:string}`

Spawn leases a ready predefined pipeline step, resolves its exact snapshotted assigned profile, and checks the authenticated caller's allowed spawn templates. It cannot add members or override policy/model/instructions. It is not unrestricted dynamic delegation. Roster and observation are ACL-filtered; observation returns authorized history references, never native filesystem locations.

Runner emits `{type:'coordinatorRequest',requestId:string,operation:CoordinatorOperation}` as a host-private NativeEvent. The host derives workspace/run/member/session from the emitting runtime binding, NEVER caller text or fields. `requestId` is an opaque origin-bound pending ID (native tool call IDs stay adapter-private); it also provides durable send/spawn deduplication. Its form is `piui-coordinator-<epoch>-<N>` (board: `piui-board-<epoch>-<N>`): `epoch` is 12 random hex digits per bridge process and `N` counts from 1 within it, so a restarted bridge of the same session never reissues an earlier id and its first call is not taken for a replay. Hosts treat the id as opaque. A Rust-only runtime method writes `coordinatorResponse` with `{requestId,response:{ok:true,result:JSON}|{ok:false,error:{code:string,message:safeFixedSummary}}}`. This method is NOT part of workspace WebView IPC. Reject duplicate, unknown, cross-origin or retired replies. On interrupt/EOF/dispose, settle pending tool calls as failures; do not leave a native turn waiting forever. Read/approval/interrupt/dispose must remain independently serviceable while a tool awaits its host response.

Codex implementation uses negotiated experimental dynamic tools and `item/tool/call` requests bound to native thread/turn/call/namespace/tool; no MCP server or global config changes. Prime/Pi use native SDK custom tool registration when supported; retain their generic tool-call timeline projection. If a runtime cannot implement this seam, reject mandatory coordinator-tool launches, not silent prompt-only fallback.

## hostTools / board tool (optional)
A session may carry `hostTools: ["board"]` in host-private config (`NativeRuntimeConfig.host_tools`, omitted when empty). It is independent of `coordination`: it never disables native subagents, never adds `--disallowed-tools Agent` / `multi_agent` switches and never enables the `workspace` tool. Factories receive an optional fourth callback `boardRequest(operation, {toolCallId?, signal?})` (Codex: fifth, after `openChild`). The board is optional: an adapter that cannot register it starts the session anyway and emits `{type:'notice',code}`; it never fails the start for the board.

The runner validates `BoardToolOperationV1` (contracts/board-v1.ts) with `validateBoardOperation`: `op` is one of `context|search|list|get|create|update|move|comment|claim|release|link|roster|assign|handoff`; every other key must belong to that op (no scope, actor or workspace field exists); `card` is a positive safe integer; statuses/priorities are the contract enums (`create.status` only `backlog|todo`); caps: title 200 chars, query 500 chars, handle 64, reason 2000, labels ≤12 × 64 chars, comment body 16 KiB and description 64 KiB (UTF-8 bytes). An invalid call is refused in the bridge (`invalid-board-operation`) and never reaches the host; `board-disabled` when the session has no board.

Runner emits `{type:'boardRequest',requestId:'piui-board-<epoch>-<N>',operation}`. The host derives workspace/session/run/member/teammate from the emitting runtime binding, never from the operation, and answers once through the Rust-only `NativeRuntime::board_response(request_id, result)`, which writes `boardResponse` with `{requestId,result:BoardToolResultV1}` (`result` is an object with a boolean `ok`; `{ok:false,code,message}` is a normal result the agent reads). Unknown, duplicate or retired ids fail with `stale-board-request`; a malformed result with `invalid-board-response`. Like coordinator calls, pending board calls settle as failures (`board-cancelled`) on turn completion, interrupt, EOF and dispose; there is no separate timeout. The `coordinatorResponse` wire is unchanged.

The agent sees one tool `board` with a compact JSON schema (`op` enum plus the optional fields) and a short description (call `context` before `create`; do not retry `ALREADY_CLAIMED`/`FORBIDDEN`; done/cancelled only become a proposal). The tool result is the host result as JSON text (`isError` when `ok:false`).

| Harness | Mechanism | Native tool name |
|---|---|---|
| Claude Code | the session-scoped HTTP MCP server `piui-workspace` (started for coordination or the board), pre-approved with `--allowed-tools` exactly the enabled host tools | `mcp__piui-workspace__board` |
| Hermes | the same loopback HTTP MCP server in `session/new`/`session/load` `mcpServers` | `board` on server `piui-workspace` |
| ACP | as Hermes; an agent without `mcpCapabilities.http` (or descriptor `mcpHttp:false`) gets notice `unsupported-board-tool` | `board` on server `piui-workspace` |
| Prime Agent | second SDK custom tool (TypeBox union); an enforced allowlist gains exactly `board` | `board` |
| Codex | dynamic tool namespace `piui`, function `board`, registered on `thread/start` only. Codex persists it with the thread (rollout `session_meta.dynamic_tools`, verified on 0.163) and restores it on `thread/resume`, so a resumed thread whose rollout lists `piui`/`board` keeps the tool and its calls are answered; a resumed thread without it (or with an unreadable rollout) gets notice `unsupported-board-tool-resume`. A persisted `piui`/`board` call while the board is off answers `{ok:false,code:'board-disabled'}` | `piui` / `board` |
| Pi, Nano | none; notice `unsupported-board-tool` | — |

Notice codes (`NativeNoticeCode`): `unsupported-board-tool`, `unsupported-board-tool-resume`, and the host-decided `settings-not-restored` (a reopened chat's remembered model, reasoning or speed could not be re-applied) and `settings-not-remembered` (a confirmed choice could not be saved); adapters never emit either. `HarnessKind::supports_board_tool()` gives the static answer (false only for Pi); ACP HTTP MCP support and whether a resumed Codex thread was started with the board are known only after the adapter starts.

With a Claude Code tool allowlist (`--tools … --strict-mcp-config`) the board keeps `mcp__*` undenied, as the coordinator does: strict MCP config already limits MCP to this session's own server. `board` in `allowedTools` names this host tool and is accepted only when the board is enabled.

## hostTools / sidekick tool (Fusion lead, ADR-043)
A Fusion lead carries `hostTools: ["sidekick"]` (with or without `board`). Only Claude Code and Codex register it (`HarnessKind::supports_sidekick_tool()`); every other adapter ignores the entry. Factories receive an optional fifth callback `sidekickRequest(operation, {toolCallId?, signal?})` (Codex: sixth, after `boardRequest`). Like the board it is optional: an adapter that cannot register it starts anyway and emits `unsupported-sidekick-tool` (Codex resume of a thread whose rollout lacks `piui`/`sidekick`: `unsupported-sidekick-tool-resume`).

The runner validates `SidekickToolOperationV1` (contracts/fusion-v1.ts) with `validateSidekickOperation`: `op` is one of `brief|wait|status|message|steer|stop|diff|report|close|reset`; every other key must belong to that op; `brief` needs `title`, `goal` and a non-empty `doneWhen`; ids are short tokens, texts and lists are capped (`SIDEKICK_LIMITS`); `wait`, `steer`, `stop` and `report` take an optional `roundId` or `briefId`, never both. An invalid call is refused in the bridge (`invalid-sidekick-operation`) and never reaches the host; `sidekickOperationProblem` words the refusal for the model (the unknown or missing field and the op's fields, never a field value). The Claude Code adapter lists the `sidekick` and `sessions` tools with `_meta["anthropic/alwaysLoad"]: true` and gives the session's `piui-workspace` server a per-server `timeout` of 600000 ms when either is enabled, which lifts Claude Code's 300 s idle abort for silent waits (evidence/fusion-lead-delegation-20261116). Claude and Codex leads share one tool description (a bridge test compares them).

Runner emits `{type:'sidekickRequest',requestId:'piui-sidekick-<epoch>-<N>',operation,identity:{epoch,seq,callRef?,opHash}}`. `callRef` is the native tool call id (Claude Code `_meta["claudecode/toolUseId"]`, Codex `callId`; ≤128 chars) and is omitted when the native call carries none (the adapter never derives one from a JSON-RPC id, which repeats across MCP connections and bridge restarts), so the host falls back to the unique `{epoch,seq}` and `opHash` the SHA-256 of the canonical operation JSON, so the host answers a retried call once and refuses a reused id with another operation (`identity-conflict`). The host derives the lead, pair and sidekick from the emitting runtime binding, never from the operation, and answers once through the Rust-only `NativeRuntime::sidekick_response(request_id, result)`, which writes `sidekickResponse` with `{requestId,result:SidekickToolResultV1}`. The adapter returns `result.text` as the tool result text (`isError` when `ok:false`). Pending sidekick calls settle as failures (`sidekick-cancelled`) on turn completion, interrupt, EOF and dispose, like board calls, and when `metadata.signal` aborts (an already-aborted signal is refused before anything is emitted). The Claude Code adapter aborts that signal when the MCP HTTP connection closes before its reply is written (client timeout, interrupt, restart): the pending request is retired, so a late `sidekickResponse` fails with `stale-sidekick-request` instead of being acknowledged and the host can requeue the report (`delivery_failed`). The host is acknowledged only after the native reply is written: the adapter passes `metadata.deliver(result)`, which performs and confirms the write (Claude Code: the HTTP reply is flushed to the still-open MCP connection; Codex: the JSON-RPC response reached the app server's stdin), and the runner answers `sidekickResponse` after it settles. A rejected or unconfirmed (30 s) write fails the response with the distinct code `sidekick-delivery-failed` (the result was NOT handed to the agent; the host keeps the report for redelivery) and rejects the adapter's call with the same code, and the adapter then sends nothing further. `stale-sidekick-request` keeps meaning a retired or unknown request. A caller that passes no `deliver` (an adapter written before this rule) is acknowledged as soon as the result is handed over. A wait portion may take up to 540 s: when the sidekick tool is enabled the Claude Code adapter sets `MCP_TOOL_TIMEOUT=600000` for its child (an inherited value is replaced), since Claude Code otherwise abandons an MCP call after about 64 s (spike S1).

| Harness | Mechanism | Native tool name |
|---|---|---|
| Claude Code | the session HTTP MCP server `piui-workspace`, pre-approved with `--allowed-tools` | `mcp__piui-workspace__sidekick` |
| Codex | dynamic tool namespace `piui`, function `sidekick`, registered on `thread/start` only (a Fusion lead starts a fresh thread) | `piui` / `sidekick` |
| others | none; notice `unsupported-sidekick-tool` | — |

## hostTools / sessions tool (linked chats, ADR-069)

A qualifying direct chat carries `hostTools: ["sessions"]`, independently of
board and Fusion. Claude Code exposes `mcp__piui-workspace__sessions` on its
session-scoped HTTP MCP server; Codex exposes `piui/sessions` beside its other
dynamic tools. Prime registers a native custom tool, and Hermes and ACP expose
it on the same per-session HTTP MCP server as board. ACP requires its advertised
MCP HTTP capability. Pi and Nano receive no sessions tool.

The literal description is:

> Work with chats linked to this one. start: begin a new linked chat for a separable piece of work and give it a complete prompt. list: the linked chats and their state. message: send a linked chat a message. read: the last answer of a linked chat. wait: wait for a linked chat to finish its turn. stop: stop a linked chat you started. With wait:true (waitSeconds up to 240) start and message return the answer. A linked chat on another harness needs permissionMode, and is refused when this chat runs in its harness's own permission mode.

The runner appends `sessionsRequest(operation, {toolCallId?, signal?})` as its
sixth factory argument, after sidekickRequest. Embedded wrappers preserve adapter
test seams: Claude receives it sixth; Codex eighth, after openChild, board,
sidekick and probeHooks; Hermes seventh, after its spawnChild seam; ACP and Prime
fifth, after board. Adapter files still export only their factory.

`SessionsToolOperationV1` from `contracts/session-links-v1.ts` is an exact op
union: start, list, message, read, wait and stop. Every operation rejects unknown
keys. Start requires title and prompt and optionally takes harness, model,
permissionMode, wait and waitSeconds; model has exactly provider and id.
Message requires sessionId and text, with optional wait and waitSeconds. Read
requires sessionId and optionally page; wait requires sessionId and optionally
waitSeconds; stop requires sessionId; list has no other fields. Prompt and text
contain 1–16000 Unicode scalar characters. Title is nonblank and the host
sanitizes and cuts it to 80 characters when framing it. Session IDs use the
existing nonempty ASCII ID syntax. Harnesses follow harness-identity-v3,
including its ACP slug grammar. Wait seconds are integers 0–240; pages are
positive integers. The runner validates before emitting anything; the host
parses and checks authority again. Schemas advertise the same exact union.

Runner emits `{type:"sessionsRequest",requestId:"piui-sessions-<epoch>-<N>",operation}`.
The emitting session binding is the caller; no caller ID is accepted in an
operation. The host answers with Rust-only
`NativeRuntime::sessions_response(request_id, result)`, writing
`sessionsResponse` with exactly `{requestId,result}`. The result is an object
with boolean ok: an `{ok:false,code,message}` refusal is still JSON the agent
reads. A malformed response fails with invalid-sessions-response; a retired,
unknown or reused request ID fails with stale-sessions-request. Interrupt,
turn completion, EOF, dispose or signal abort cancel pending requests with
unavailable. Cancellation does not stop a linked chat's already admitted work.

Missing host callbacks or optional native support leave the chat usable without
the tool and emit `unsupported-sessions-tool`, like board. ACP disables the
tool when HTTP MCP is absent or disabled. Claude uses the
existing 600000 ms host-tool MCP wait allowance when sessions is enabled, which
covers the contract's 240-second wait. Codex can add dynamic tools only on
thread/start: a resumed thread retains sessions only when its first rollout
session_meta frame proves that piui/sessions was registered. A missing or
unprovable saved tool does not fail the chat's start: after opening the thread
the adapter emits `unsupported-sessions-tool-resume`, registers no new tool,
and refuses sessions calls without invoking the host. A saved sessions tool
continues to work normally. Board and Fusion resume behavior is unchanged.

## Site form handoff (v1)

A Windows desktop host can opt an ordinary Claude Code session into the
`browserForm` host tool. The seventh adapter factory argument is
`browserFormRequest(operation, {signal?})`. Claude exposes it as
`mcp__piui-workspace__browser_form` through the existing per-session server.

`open` takes exactly `{op:"open",url,field,value}`. The field is
`given-name`, `family-name`, or `organization`. The host shows those
details to the person before opening a new site tab. The local composer
advances that same session's approved step on delivery of a plain `Готово`
or `Ready` message. `fill` takes exactly `{op:"fill"}` and applies the
single approved value to the same field in the same document.

The runner emits `browserFormRequest` with `requestId` and `operation`.
The host derives the owning session from the emitting runtime and replies
with `browserFormResponse` and `{requestId,result}`. Replies are
`{ok:true}` or `{ok:false,code}`. A disconnected, interrupted or retired
request emits `browserFormCancel` and its `requestId` before the pending
bridge request is retired. A successful open ends its tool request while the
session retains its pending handoff.

## File events (chat files)

An additive event tells the host that a tool block touched a file, so the chat
can show it. It carries only a location or the bytes; the path is never added to
block text beyond what the block already shows.

- `{type:'file',blockId,path,origin,mimeType?}`: `path` is absolute (a relative
  native path is resolved against the session `cwd`; no `..` normalisation beyond
  that). `mimeType` is set only for a known image extension (png, jpeg, gif, webp).
- `{type:'file',blockId,origin,inline:{mimeType,base64}}`: bytes the agent
  returned. `base64` is strict base64 of at most 20 MiB (27,962,028 characters);
  `mimeType` is one of the image types above or an audio type (wav, mpeg, mp3,
  ogg, webm, mp4, aac, flac). Larger, malformed or other media is dropped.
- `blockId` is the id of the tool block the file belongs to. `origin` is
  `written` (an edit tool changed or created it), `read` (a read tool opened an
  image), `generated` (an image generation tool saved it) or `returned` (the
  agent handed it back as media or a `file:` link).
- An adapter emits at most 200 file events per session and never the same
  block and path (or payload) twice. A tool that is still running reports its
  files only when it completes, so a changed path is not announced early. A
  malformed native value never fails the turn.
- Consumers must ignore an unknown `origin` or a frame they cannot use; the host
  treats a path as untrusted input and a `file` event as display metadata, not
  authority to read anything outside what its own policy allows.

Sources: Claude Code `Write`/`Edit`/`MultiEdit`/`NotebookEdit` (`file_path`,
`notebook_path`; written) and `Read` of an image (read), live and from a reopened
transcript. Codex `fileChange` item paths (written), `imageView.path` (read) and
`imageGeneration` (`savedPath`, else an inline `result`; generated). ACP and
Hermes: completed `edit` tool `locations` and `diff` content paths (written),
completed `read` tool `locations` with an image extension (read), `image` and
`audio` content (inline, returned) and `resource_link` `file:` URIs (path,
returned). The Hermes adapter remembers what a call announced (kind, locations,
content) only while the call is in flight: it forgets it when the call completes
or fails and clears every call still open when the turn ends; only calls in
flight (at most 256) count against the cap, however long the chat is. Pi (and the Nano lane): `write`/`edit` `args.path` (written), `read`
of an image path (read) and image result parts (inline; `read` for the `read`
tool, otherwise returned). The host's read-only Pi projection restores the path
files of a reopened chat by the same rules (`write`/`edit`, and a successful
`read` of a png, jpg, jpeg, gif or webp path; a leading `@` is dropped), on the
active branch only. Inline result images are not restored.

The Rust side parses the frame into `piui_runtime::chat_file::ChatFileEvent`
(`session_id`, `block_id`, source `Path` or `Inline{mime, bytes}`, `origin`);
a malformed `file` frame is dropped and never ends the runtime.

## Terminal turn outcome
`idle` is a session readiness state, NOT proof of task success. Native providers may end failed/interrupted turns by returning to idle. Each adapter MUST emit `{type:'turnCompleted',outcome:'succeeded'|'failed'|'interrupted'}` exactly once after an admitted turn reaches its native terminal outcome, before final idle. Native stop reasons/turn status determine outcome, not absence of transport errors. A failed command that was never admitted rejects normally; a transport loss with no terminal proof stays uncertain. Host tracks outcome with turn generation; initial idle or later idle cannot overwrite it. Scheduler success requires explicit succeeded, never status-only idle. Pi: `agent_end` fires once per low-level run and may be followed by an automatic retry (`willRetry:true`), a compaction retry or a queued follow-up run, so the turn completes on `agent_settled` (Pi >= 0.80.4); the last assistant `stopReason` of the whole turn decides the outcome. Settlement support is decided when the adapter starts, before any work is admitted, from the `@earendil-works/pi-coding-agent` package of the entry script (walking up from it) or of a launcher's global install (`node_modules` beside it, or `../lib/node_modules`), and is otherwise learned from the first `agent_settled`. There are three modes. Version known and >= 0.80.4: only `agent_settled` completes a turn. Version known and < 0.80.4 (a positively identified legacy runtime): the first `agent_end` whose `willRetry` is not `true` completes it. Version unknown (a launcher or wrapper with no discoverable package): a bare `agent_end(willRetry:false)` never completes the turn, because compaction recovery or a queued continuation may follow it. The adapter waits for `agent_settled`, and otherwise arms a 250 ms quiet timer that any `agent_start`, `auto_retry_start` or compaction event cancels; when it fires the adapter reads `get_state`, and only a runtime that is not streaming, not compacting and holds no queued messages completes the turn (a busy answer re-arms the timer; a failed probe counts as quiet). The first `agent_settled` seen switches the adapter to the settled mode. A failed assistant message does not emit its `error` event when it ends: Pi may retry it, and the host pauses its composer queue on an `error`. The adapter holds the safe summary and emits it, immediately before `turnCompleted:"failed"`, only if the settled turn's last assistant message still failed; a retried failure that succeeds emits no `error`. This is host-private metadata, not a persisted replacement transcript.

### Assistant block identity
An assistant answer must have the same block `id` while it streams and when the conversation is read back after a restart, so a host that persisted the id of a finished answer can find it again. Ids are opaque and derived from the native message identity, never from a live counter, and unique within a session.

| Harness | Id | Live source | Resumed source |
|---|---|---|---|
| Claude Code | `claude-assistant-<hash>` / `claude-thinking-<hash>` of `<message id>:<rank>` | `stream_event` `message_start` `message.id`; `rank` = order of the text (or thinking) `content_block_start` within that message; the whole `assistant` message repeats the id | transcript `message.id` of each entry; `rank` = order of the text (or thinking) parts of that message id along the active branch (Claude Code writes one entry per content block, so entry uuids and content indexes cannot name a block) |
| Pi | `pi-assistant-<hash>` / `pi-thinking-<hash>` of `<message timestamp>:<rank>` | `message_start` / `message_update` `message.timestamp`; `rank` = order of the text (or thinking) content block within that message | session entry `message.timestamp` (the same value, persisted unchanged); history shows one block per text (or thinking) content block with the same rank, so every live id has a history counterpart |
| Codex | the native `ThreadItem.id` | `item/agentMessage/delta` `itemId`, `item/started`, `item/completed` | `thread/resume` turn items |

Pi cannot use the session entry id: Pi allocates it in `appendMessage` after it has notified listeners of `message_end`, so no RPC event carries it. The assistant message `timestamp` is set once when streaming starts and is stored unchanged. A message that lacks a usable id or timestamp, or whose derived id is already taken, falls back to a unique live id (`claude-<kind>-<instance>-<n>`, `pi-stream-<n>`) or, in history, to the previous uuid/entry-derived id (`claude-history-*`, `pi-entry-*`). The Pi bridge hashes `<entryId>:<kind>:<rank>` (`<entryId>:tool:<callId>` for a tool call) for that fallback and the host's read-only projection uses the same formula, so a chat shows the same ids before and after it is reopened; the bare-entry hash an earlier release gave an answer still resolves to that answer's text. User and tool blocks keep their existing ids. A Pi assistant message that carries several text blocks streams one block per content block and is read back the same way. History follows the active branch only (`get_entries` `leafId`, walking `parentId`; the host's read-only projection takes the newest entry as the leaf and walks `parentId` the same way for blocks, full answer text and chat files, and shows every entry in file order only for a file without a tree); a thinking block, a tool call (linked to its result by `toolCallId`, shown after the message's text blocks, id `pi-tool-<hash of toolCallId>`) and a compaction entry are blocks as they are live. `message_update` events are classified by family: `text_*` stream the answer, `thinking_*` stream reasoning, `toolcall_*` never become prose (the tool block is built from `tool_execution_*`), and an unknown update type is one generic fallback per name.


## Composer operations

`composerCapabilities()` returns `{steer:boolean,compact:boolean}`. `compact()`
accepts an idle native context compaction and never emits a literal `/compact`
user prompt. Unsupported methods reject before execution. Native completion or
error updates the session state. `prompt({mode:"steer"})` requires an active
native turn and must not create a new turn when it races completion.

The workspace host owns the durable user Follow up outbox. Native adapters do
not add a second persistent message format or model loop. Pi and Codex expose
compact and steer, Prime reports actual SDK methods, Hermes ACP reports neither.

Hermes ACP has no native follow-up queue. `prompt({mode:"follow-up"})` starts a
turn while idle; during a turn the adapter keeps an in-memory FIFO and sends each
item as the next native prompt once the running turn reaches any terminal
outcome, without an intermediate idle. Dispose or native exit reports undelivered
items with a safe `error` event. A failed native prompt emits
`turnCompleted:"failed"`, keeps an `error` block visible and returns to idle.

### Composer inputs: images, native commands and skills

- `composerCapabilities()` adds `images:boolean`: the harness protocol and the
  *current* model accept image input. Absent means `false` (older adapters).
- `prompt({text,mode,images?})`: `images` is at most 6 `{mimeType,data}` with
  `mimeType` one of `image/png|image/jpeg|image/gif|image/webp` and base64
  `data` the host sniffed and bounded (5,000,000 bytes each). Malformed images
  reject with `invalid-request`; images the harness or model cannot take reject
  the whole prompt with `unsupported-input` before anything is written, so an
  image is never dropped silently. The host re-checks `images` before it sends
  a queued message (the model may have changed) and keeps the message queued.
- User blocks list every image a message carried as one `[image]` line after
  its text (live prompts, echoes and resumed history alike). Image bytes, data
  URLs and local paths never reach a block, event or log.
- `composerCatalog()` returns `{commands:[{name,description?,hint?,source}],
  skills:[{name,description?,mention}]}`. `commands` are slash commands the
  harness runs itself when a prompt starts with `/<name>`; `source` is
  `command|extension|prompt|skill`. `skills` are mentions the harness resolves
  from its own syntax (`mention` is the exact text). No native path, location
  or id is included; the host bounds, sanitizes and drops ambiguous names.
  An adapter without discovery returns empty lists. PiUI never executes them.
- Per harness:
  - Pi: `images` from `get_state` `model.input` (`image`); RPC `prompt` and
    `steer` carry `images:[{type:"image",data,mimeType}]`. Both `prompt` and
    `follow-up` modes send RPC `prompt` with `streamingBehavior:"followUp"`:
    Pi queues it during a run and starts a run when idle. RPC `follow_up` only
    queues, so an idle follow-up through it would be admitted and never run.
    Commands from `get_commands` (`extension`, `prompt`, `skill` — skills are
    `/skill:<name>`); `skills` is empty.
  - Claude Code: `images:true`; the user message content is
    `[{type:"text"},{type:"image",source:{type:"base64",media_type,data}}…]`.
    Commands from the `initialize` `commands` (name, description,
    `argumentHint`) and `commands_changed`; Claude has no `$` syntax.
  - Codex: `images` from `model/list` `inputModalities` of the current model;
    `turn/start` and `turn/steer` input adds `{type:"image",url:"data:<mime>;base64,<data>"}`.
    No slash-command catalog (the TUI expands custom prompts itself). Skills
    from `skills/list` (enabled) with `mention:"$<name>"`; a prompt that
    mentions `$<name>` of exactly one enabled skill also gets the documented
    `{type:"skill",name,path}` input item.
  - Hermes (ACP): `images` from `initialize` `agentCapabilities.promptCapabilities.image`;
    `session/prompt` adds `{type:"image",mimeType,data}` blocks (queued
    follow-ups keep theirs). Commands from `available_commands_update`
    (`input.hint` → `hint`). A generic ACP adapter follows the same mapping.
  - Prime: `images:false` (the SDK connection takes text), empty catalog.


## Version policy and protocol tolerance (ADR-045)

One rule for every native harness. A tested range is `minimum <= version <
ceiling` (`crates/piui-runtime/src/native_version.rs`): Codex `0.147.0`-`0.166.0`,
Claude Code `2.1.0`-`3.0.0`, Prime Agent `0.9.2`-`0.9.4`, Hermes `0.21.0`-`0.22.0`;
Pi has no version gate and an ACP descriptor has a range only when it declares one.

- The **minimum is enforced**: an older release fails with `unsupported-native-version`
  (host discovery: "Older than the oldest version supported by Nano Desktop.").
- The **ceiling is advisory**: a newer release is admitted. Discovery reports it
  `available` with `versionStatus: "newer"` (`HarnessSummary.versionStatus`,
  `"verified" | "newer"`, optional; Settings shows "Newer than tested") and it
  launches. `VersionCheck::admits()` is `Verified | Newer`.
- The **real gate is identity, protocol and effective state**, always fail-closed:
  not installed or shell-only launcher; unrecognized identity (Claude `--version`
  without `(Claude Code)`, Prime manifest name or SDK exports, Codex `initialize`
  without `codexHome` or the product token); older than the minimum; ACP or Hermes
  `protocolVersion` other than 1; a startup request the harness rejects or answers
  without the required fields; malformed or oversized frames; a mandatory setting
  that cannot be applied; a runtime policy breach (Claude non-subscription auth,
  fast mode, extra usage, permission-mode drift). A rejected startup request or
  missing required field fails with the typed bridge code `native-protocol-mismatch`.
  The host maps `native-protocol-mismatch`, `unsupported-native-version`,
  `unsupported-version` and `unsupported-protocol` to `BridgeFailureCode::Incompatible`.
  Native history is never touched by such a failure.
- Unrecognized version text with an established identity: Codex and Claude Code keep
  refusing (the version line is part of their identity proof). ACP launches
  (`Unrecognized`, `ProbeFailed`, `NoVerifiedRange` and `Newer` all carry an advisory
  status) and its `initialize` decides; only `Older` refuses.
- A bridge that enforces a minimum declares it as a literal the Rust tests parse:
  `VERIFIED_CODEX_VERSIONS = { minimum, ceiling }` in `codex.mjs`,
  `MINIMUM_PRIME_VERSION` in `prime.mjs`, `MINIMUM_HERMES_VERSION` in `hermes.mjs`.

Tolerance rule (extends the generic fallback of every adapter; PiUI's own IPC schemas
stay strict):

- A **malformed frame is fatal** (bad JSON, oversized, wrong framing).
- A **well-formed unknown notification, item or content block** becomes one
  sanitized fallback block per type, deduplicated within the session; no raw payload,
  credentials or provider-private fields.
- **Housekeeping notifications are ignored**: Codex `configWarning` (shown as the fixed
  `resources().warnings` text), `remoteControl/status/changed`, `account/updated`, and the
  other control-plane notifications listed below.
- An **unknown server request is answered with an error** (method not found or a
  defined denial) and never approved, accepted or left pending.
- An **exception raised while handling a well-formed frame means "unknown"**, not a
  transport failure: the frame is treated as unrecognized, the session continues.
  Unknown terminal outcomes still fail the affected operation.

## Codex (`codex.mjs`, harness `codex`)

Drives the user's installed `@openai/codex` (`node bin/codex.js app-server --stdio
-c analytics.enabled=false --disable apps --disable plugins --disable remote_plugin
--disable recommended_plugins --disable shell_snapshot`, plus `--disable multi_agent
--disable multi_agent_v2` for managed runs and `nativeSubagents:false`) or a
standalone `codex` executable, with the inherited `CODEX_HOME`. Frames are LF JSON
without a `jsonrpc` member; `initialize` negotiates `experimentalApi:true,
requestAttestation:false`.

**Feature switches follow the installed CLI.** An unknown `--disable` name is a hard
CLI error before `initialize`, so the bridge first reads `codex features list` and
drops only the names the CLI no longer registers (an obsolete restriction). If a name
that enforces a requested policy (for example the `multi_agent` switches behind
`nativeSubagents:false`) is absent, the start fails closed before
anything is sent to the model; a requested restriction is never removed to make a start
succeed, and a failed start is never retried with a different set of switches.

### Tested version range (ceiling advisory)

- One range, `minimum <= version < ceiling`, currently `0.147.0 <= v < 0.166.0`.
  Only the minimum blocks a launch; the ceiling marks the newest audited line:
  `CODEX_APP_SERVER` in `crates/piui-runtime/src/native_version.rs`, mirrored by
  `VERIFIED_CODEX_VERSIONS` in `codex.mjs`; the Rust test
  `bridge_mirrors_the_codex_range` keeps the two equal. Only the minimum is
  enforced (see Version policy above); a newer app-server (0.166.0 or later) starts.
- Grammar: `MAJOR.MINOR.PATCH[-pre][+build]` (leading `v` tolerated). A pre-release
  precedes its release (`0.147.0-alpha.1` is older than the minimum); a
  pre-release at or above the ceiling previews an untested line
  (`0.166.0-alpha.2` is newer than tested). Anything else is unrecognized.
- Host discovery reads `@openai/codex/package.json` (or, for a standalone
  executable, the identity the CLI reports) and the found `version`. Inside the
  range it is `available` with `versionStatus: "verified"`; above it `available`
  with `versionStatus: "newer"` ("Newer than tested", launch enabled); below it
  "Older than the oldest version supported by Nano Desktop." (`HarnessUnavailable`);
  unparseable "The installed version could not be recognized." (also refused: the
  version line is part of the identity proof).
- The bridge checks the running app-server itself: the product of the
  `initialize` `userAgent` (`<originator>/<version> (<os>; <arch>) <terminal>
  (<client name>; <client version>)`, originator = our `clientInfo.name`) is the
  text before the OS group ` (`, which may contain spaces when the environment
  overrides the originator (observed: `Codex Desktop/0.165.0 (...)`); without an
  OS group the first token stands in. Its version must
  parse and be at or above the minimum, else `unsupported-native-version` before
  `initialized`; a newer version passes. The trailing client version is never
  read. The `userAgent` carries our own originator, so it is not identity proof by
  itself: the `initialize` answer must also carry `codexHome` (and the product
  token), else `native-protocol-mismatch`. A rejected `initialize` or a missing
  required field is `native-protocol-mismatch` as well.
- Verified on the installed codex-cli 0.165.0: `initialize` returns
  `{userAgent:"<originator>/0.165.0 (...)", codexHome, platformFamily, platformOs}`,
  then unsolicited `configWarning`, `remoteControl/status/changed` and
  `account/updated` (with `emittedAtMs`) notifications, all handled as housekeeping
  (tolerance rule above); all seven `--disable` names still exist.
- Why the range ends at 0.166.0: 0.147.0, 0.153.4, 0.157.1, 0.163.0 and 0.165.0
  were audited (tables below). Patch releases do not change the protocol:
  `codex-rs/app-server` and `codex-rs/app-server-protocol` are identical at
  0.157.0 and 0.157.1 (and at 0.156.0 and 0.156.1), so "tested" covers whole
  lines. 0.158.0-0.162.1 and 0.164.x were not run one by one: the schema diffs
  are additive for every surface the bridge uses. Later releases are admitted as
  newer than tested; if the protocol drifts the bridge fails closed on the first
  frame it cannot validate, and auditing a release only moves the ceiling.
- Raising the ceiling (documentation of what was tested, not a launch gate):
  generate the new version's bindings
  (`codex app-server generate-ts --experimental --out <dir>` and
  `codex app-server generate-json-schema --experimental --out <schema-dir>`),
  re-check every row below, run
  `node apps/desktop/scripts/codex-protocol-audit.mjs <schema-dir>` (every frame
  the bridge sends in the fixture flows must validate, with no undeclared
  fields), check that `codex features list` still registers each `--disable`
  flag (the bridge probes it at every start, but a rename should be noticed
  here), extend the fixture
  (`--codex-version=`) and tests for any change, run the live handshake
  (`PIUI_CODEX_LIVE_HANDSHAKE=<abs path to bin/codex.js> node --test
  --test-name-pattern live: crates/piui-runtime/bridge/codex.test.mjs`; it
  forwards only `initialize`), then raise both constants.

### Protocol compatibility 0.163.0 -> 0.165.0

Evidence (2026-10-30): bindings generated by the installed 0.165.0 CLI;
`codex-protocol-audit.mjs` (every frame the bridge sends validates, no
findings); the live initialize-only handshake; and a real session with
`gpt-6-luna` at low effort: `model/list` (gpt-6.1-sol, gpt-6-astra,
gpt-6.1-terra, gpt-6-sol, gpt-6-luna and gpt-5.6-*; reasoning `low..max`, plus
`ultra` on the larger models), `thread/start` in each permission mode, a plain
turn, a shell-tool turn and `thread/resume`. Two incompatibilities were fixed:

| Surface | 0.165.0 | Bridge |
|---|---|---|
| Service tier | The Fast tier is reported as `priority` (`model/list` `serviceTiers`, `thread/start` and `thread/settings/updated` `serviceTier`); `fast` is still accepted as an alias, `default` is standard | **Fixed**: `fast` and `priority` both read as Fast (a default thread showed Standard while running Fast); still sends `fast` / `default` |
| Control-plane notifications | `account/updated`, `thread/queue/changed`, hook, project, skills and attachment changes arrive during ordinary turns | **Fixed**: dropped (`QUIET_NOTIFICATIONS`) instead of "Unsupported Codex event" blocks; `warning` renders its bounded user-facing message and `guardianWarning` and `model/rerouted` keep the generic fallback |

### Protocol compatibility 0.157.1 -> 0.163.0

Evidence (2026-10-21): bindings generated by the installed 0.163.0 CLI and by
0.157.1 (official npm package in a scratch directory), diffed structurally
(methods, definitions, properties, required flags, enums, union variants);
`codex-protocol-audit.mjs` against both schema sets (no findings); the live
initialize-only handshake against the installed 0.163.0 (`piui/0.163.0`); the
synthetic `scripts/codex-prompt-probe.mjs` (all five variants) and the Codex leg
of `scripts/native-settings-matrix.mjs` against the real 0.163.0 binary and a
local deterministic Responses provider (no paid model turn); upstream source and
release notes at `rust-v0.163.0` for behavior the schema does not show.
Requests 167 -> 172, notifications 83 -> 85, server requests unchanged (11).

| Surface the bridge uses | Change 0.157.1 -> 0.163.0 | Bridge |
|---|---|---|
| `initialize`, `userAgent`, `--disable` flags | Unchanged; all seven flags registered with the same stage/default | Unchanged |
| `thread/start`, `thread/resume`, thread responses, `thread/settings/*`, `turn/start` / `steer` / `interrupt`, `model/list`, `skills/list`, `config/read`, `mcpServerStatus/list` | Additive only (`TurnStartParams.parentTurnId/rootTurnId`, `Turn.rootTurnId`, `ListMcpServerStatusParams.serverName`; `SkillMetadata.path` is now a `LegacyAppPathString`, still a string); `thread/resume` still has no `dynamicTools` (tools registered at `thread/start` persist into the resumed thread) | Unchanged; managed resume stays `unsupported-coordinator-resume` |
| Approvals, `item/tool/call` (with `namespace`), `currentTime/read`, `mcpServer/elicitation/request` | Unchanged | Unchanged |
| `write_stdin_approval` feature | Stable and on by default since 0.158 (terminal input to an elevated command asks first) | Already handled as "Send input to a running command" |
| `thread/readState/changed` | New in 0.163: Codex's read receipt, sent to experimental clients with every visible turn result of a durable user thread, before `turn/completed` | **Fixed**: ignored as control plane; it showed an "Unsupported Codex event" block after every turn |
| `thread/prediction/updated` | New; only after `thread/prediction/request` | Never triggered (generic fallback) |
| `CodexErrorInfo` | Open since 0.161 (any string or object); 0.163 adds `flexUnavailable` and `tooManyDenials` (Guardian strict circuit breaker: the turn is *interrupted* with this error) | **Added**: fixed summaries for both; an interrupted turn with an error reports it |
| `MessagePhase` | Adds `partial_answer` | Phase is not read |
| `ThreadItem` | `subAgentActivity` adds `model`, `reasoningEffort` | `Agent` / `subagent` tool blocks with the agent path, model and reasoning; interrupted activity stays interrupted |
| `ThreadItem` | Existing `collabAgentToolCall` | `Agent` / `subagent` tool blocks with action titles, bounded prompt/model/reasoning text and the first eight agent states; thread ids are omitted |
| `ThreadItem` | Existing `imageView` | `Image` / `read` tool blocks with the image path; other unprojected item types keep the generic fallback |
| Base instructions (behavior) | 0.162 (openai/codex#51156) sends `baseInstructions` as the first developer input message and leaves the Responses `instructions` empty | Unchanged: Codex's default prompt is still replaced; `codex-prompt-probe.mjs` accepts either channel and reports `baseChannel` |
| Resume (behavior) | 0.163 restores a saved thread's permissions and network approvals unless overridden | Unchanged: the bridge sends explicit permissions and still verifies the effective ones |
| Windows `workspace-write` (behavior) | Every command is rejected unless the user's `config.toml` sets `[windows] sandbox`; with `"unelevated"` commands run and writes outside the project fail | Not changed by PiUI (global config is the user's); a known limitation |

### Protocol compatibility (0.147.0 / 0.153.4 / 0.157.1)

Evidence: 0.157.1 from bindings generated by the installed CLI (every frame the
bridge sends in the fixture suite validates against its JSON Schema with no
unknown fields) and a real initialize-only handshake; 0.147.0 and 0.153.4 from
the protocol source at tags `rust-v0.147.0` and `rust-v0.153.4` plus the
`--codex-version` fixtures (their binaries were not rerun for this audit). The
notification set grew 72 → 83 → 85 with nothing removed; the server-request set
is identical.

| Surface the bridge uses | Changes 0.147.0 → 0.153.4 → 0.157.1 | Bridge |
|---|---|---|
| `initialize` / `initialized`, `userAgent` | Unchanged for every field the bridge sends or reads | Version gate above |
| `--disable` feature flags | All seven registered with the same stage/default at every version | Unchanged |
| `thread/start` (`model`, `modelProvider`, `serviceTier`, `cwd` omitted, `baseInstructions`, `developerInstructions`, `config`, `permissions`, `approvalPolicy`, `ephemeral`, `dynamicTools`) | Additive only (`projectId`; `daybreakEnabled`; `personality` deprecated) | Unchanged |
| Concurrent `thread/resume` | Another Codex process owns the native writer lock | The exact -32600 active-writer error for the requested thread maps to `native-thread-busy`, allowing the host to show saved history. |
| `thread/resume` (`excludeTurns`, `initialTurnsPage{sortDirection,itemsView}`) | `excludeTurns` stable from 0.153.4; still no `dynamicTools` | Unchanged; managed resume stays `unsupported-coordinator-resume` |
| Thread responses (`thread`, `model`, `modelProvider`, `serviceTier`, `cwd`, `sandbox`, `activePermissionProfile.id` `:read-only`/`:workspace`/`:danger-full-access`, `approvalPolicy`, `reasoningEffort`, `initialTurnsPage`) | Additive (`disabledPluginIds`, resume `collaborationMode`) | Unchanged; still verifies cwd and effective permissions |
| `turn/start` (`input` text with snake_case `text_elements`, `model`, `serviceTier`, `effort`, `sandboxPolicy`), `turn/steer{expectedTurnId}`, `turn/interrupt`, `thread/compact/start`, `thread/name/set`, `thread/unsubscribe`, `thread/settings/update` | Additive only (`turnTrigger`, `toolOutput`, `serviceTierForTurn`; `disabledPluginIds`) | Unchanged |
| `model/list{cursor,includeHidden}`, `skills/list`, `config/read`, `mcpServerStatus/list` | Params unchanged; additive response fields only (`Model.multiAgentVersion`; `Model.availableAccessPrograms`, …) | Unchanged |
| `thread/settings/updated` | `{threadId, threadSettings{model, modelProvider, serviceTier, effort, …}}` at every version | **Fixed**: the bridge read flat fields and `reasoningEffort`, so settings changed outside `setModel` were ignored on every version |
| Turn/item stream (`turn/*`, `item/*`, deltas, `turn/diff\|plan/updated`, `thread/tokenUsage/updated`, `thread/status/changed`, `serverRequest/resolved`, `error`) | Unchanged | Unchanged |
| `warning` | Codex 0.169.0 declares an optional thread target and a user-facing message | A matching-thread or global warning produces a plain-text timeline summary at the existing native text limit. Other payload fields are omitted. Malformed warnings retain the generic fallback. |
| `configWarning`, `deprecationNotice` | Present at every version; 0.157.1 sends startup `configWarning`s right after `initialize` (the real handshake emitted one for an unrecognized key in the user's config) | **Fixed**: fixed `resources().warnings` text instead of an "Unsupported Codex event" block; native text and paths dropped |
| `account/gatewayOAuth/changed` | New in 0.157.1 (gateway sign-in state, no thread) | Ignored as control plane, like `account/rateLimits/updated` |
| `thread/attachment/updated` | New in 0.157.1, only after client attachment calls | Never triggered (generic fallback) |
| `remoteControl/status/changed` | 0.157.1 sends it right after `initialize` | Ignored (unchanged) |
| `mcpServer/startupStatus/updated` | `{threadId\|null, name, status: starting\|ready\|failed\|cancelled, …}` at every version | **Fixed**: `cancelled` clears a failure; deferred until the thread is known |
| `item/commandExecution/requestApproval` | 0.153.4 adds `kind: command\|writeStdin`; `writeStdin` needs the off-by-default `write_stdin_approval` feature (0.157.1: `command` is the shell-joined `write_stdin --session-id <id> <input>`, decisions accept/cancel) | **Added**: `writeStdin` is titled "Send input to a running command" with a "Terminal input:" line; decisions unchanged |
| File-change, permissions, user-input approvals, `item/tool/call` | Unchanged | Unchanged |
| `currentTime/read` | Present at every version; 0.157.1 sends it only when the user config selects `features.current_time_reminder.clock_source = "external"` and treats an error reply as a fatal native error | **Fixed**: answered with `{currentTimeAt}` (Unix seconds) instead of `-32601` |
| `mcpServer/elicitation/request` | Present at every version; MCP tool-call approvals use it (`mode:"form"`, `_meta.codex_approval_kind:"mcp_tool_call"`, `tool_call_mcp_elicitation` on by default); 0.157.1 modes `form`, `url`, `openai/userVerification`, `openai/form`, `openaiForm`; reply `{action:"accept"\|"decline"\|"cancel",content}` | **Added**: form requests become approvals with typed fields (below); every other shape is declined at once. All 11 reply frames of the audit flows validate against the 0.157.1 schema |
| `attestation/generate` | Sent only when `requestAttestation` is true | Never negotiated; rejected if received |
| `ThreadItem` types | 0.153.4 adds `functionCallOutput`, `agentMessage.delivery/questions`; 0.157.1 adds `mcpToolCall.mcpAppUi` | Projections unchanged; unprojected types use the generic fallback |
| `CodexErrorInfo` | 0.153.4 adds `rateLimitExceeded`, `misalignmentPolicyViolation` | **Fixed**: mapped to the usage-limit and provider-policy summaries |
| Not used | `thread/rollback` removed in 0.157.1; `turn/settings/update` added in 0.153.4; `item/fileChange/outputDelta` and `thread/compacted` are never emitted | — |

### MCP elicitations (`mcpServer/elicitation/request`)

Codex forwards an MCP server's `elicitation/create` and asks MCP tool-call
approvals through the same request. Shape (0.157.1 bindings from
`generate-json-schema`/`generate-ts`): `{threadId, turnId|null, serverName,
mode, message, requestedSchema, _meta}`; a request without `mode` (MCP before
2025-11-25) is treated as a form.

- Form requests (`mode:"form"`) become an approval with `form`. Primitive
  properties become fields: `string` (with `minLength`, `maxLength`, `format`
  email/uri/date/date-time), `number`/`integer` (`minimum`, `maximum`),
  `boolean` and single-select `choice` (`enum`, `enum`+`enumNames` or `oneOf`
  of `{const,title}`), at most 24 fields and 100 choices, with bounded one-line
  labels. Arrays, objects, unknown formats and other shapes are not shown: an
  optional one is left empty (`limitation:"optional-fields-omitted"`), a
  required one allows only deny/cancel (`limitation:"input-unsupported"`).
  Accept never sends content that violates the requested schema.
- `_meta.codex_approval_kind:"mcp_tool_call"` is an MCP tool approval: title
  "Allow an MCP tool", kind `permission`, the message plus `tool_title` and a
  compact argument summary of `tool_params` (nested values are `{…}`).
  Read-only and workspace-write sessions offer only deny/cancel. `persist`
  (always/session scopes) is never offered: accept is for this call only.
- Decisions map exactly: approve-once -> `{action:"accept",content}` (the
  validated values under their native names, `{}` without fields), deny ->
  `{action:"decline",content:null}`, cancel -> `{action:"cancel",content:null}`.
- Declined at once with a fixed `error` event, never left waiting: `url` mode
  (PiUI does not open pages), `openai/userVerification`, `openai/form` and
  `openaiForm` (never negotiated), any other `codex_approval_kind`, and
  malformed params or schemas. A descendant thread's request is answered
  `cancel` like its approvals.
- Interrupt answers every pending elicitation `cancel` before `turn/interrupt`;
  `turn/completed` dismisses the elicitations correlated with that turn;
  `serverRequest/resolved` and dispose clear the card. Managed runs follow the
  same path (the request reaches the Inbox like any native approval); nothing
  is accepted automatically.


### Reasoning parts and image generation

Reasoning is accumulated per part, not per item: `item/reasoning/summaryTextDelta`
parts are keyed by `summaryIndex`, `item/reasoning/textDelta` parts by
`contentIndex`, and the two channels are kept apart. `item/reasoning/summaryPartAdded`
opens a new summary part. The shown text is the summary parts, then the
content parts, non-empty parts joined with a blank line (`\n\n`); what streamed equals the text of the completed `reasoning` item, so
a completed item never rewrites the shown text. The Rust history projection joins
reasoning with a single newline; hosts must not rely on the two being identical.

An `imageGeneration` item is a tool block (label "Image generation", tool name
`image-generation`) and, when it carries `savedPath` (or an inline `result`
image), a `generated` file event.

## ACP agents (`acp.mjs`, harness `acp:<descriptor id>`)

One generic adapter drives every Agent Client Protocol v1 agent described by a
registry descriptor (ADR-034, `contracts/acp-agent-descriptor-v1.schema.json`).
The host resolves the descriptor (PATH or absolute program, Windows `.exe`, or an
npm/pnpm `.cmd` shim started as `node <script>` or, when the shim points at a
native package-bin executable such as `opencode.cmd` ->
`node_modules\opencode-ai\bin\opencode.exe`, as that validated `.exe`; never a
shell or `cmd.exe`, and any other batch or PowerShell launcher is refused),
checks command-line trust and secret consent, and starts the bridge with
`NativeRuntime::spawn_acp`: the bridge
process starts from a cleared environment (the base locations in
`acp::ACP_BASE_ENVIRONMENT` plus the descriptor's allowlisted names; secret-like
names only after an explicit confirmation), and the agent inherits exactly that
environment inside the same Job / process group. `initialize` params add
`acp: {id, displayName, disable: {loadSession, models, modes, mcpHttp}}`; the
command line itself arrives as `runtimeProgram`/`runtimeArgs`.

**OpenCode Nano model source (ADR-050).** A session whose model is a
Nano mode (`model.provider: "nano"`, the same provider the Nano lane uses) runs on
a second, explicit model source. `acp` then also carries
`nano: {provider: "nano", modes: [{id, name}]}` (the entitled modes; never a URL or
key) and the bridge fails with `invalid-configuration` unless the source and the
model agree in both directions and the agent id is `opencode`. The runtime starts
that bridge from the same cleared environment plus *exactly* the variables of
`acp_nano::AcpNanoSource::environment()` and none of the descriptor's pass-through
names: `OPENCODE_CONFIG_CONTENT` (an inline OpenCode configuration that enables only
the `nano` provider at the host relay's `/c/<lease>/v1` with the per-session lease
key and the entitled modes), fixed `OPENCODE_*` switches (pure mode, no default
plugins, no external skills, no downloads, no update check, no model-list fetch),
`DO_NOT_TRACK` and four `XDG_*` directories below a host-owned private folder. The
key is therefore only in that bridge process's environment: the bridge removes
`OPENCODE_CONFIG_CONTENT` from its own `process.env` right after spawning the
agent, which keeps its copy (its shell commands, MCP servers and plugins inherit
it; see ADR-050). The adapter exposes only the `nano/<mode>` rows of the modes the
host listed, as `{id: <mode>, provider: "nano", name}` (no reasoning levels), and
maps the id back when selecting; `setModel` and the start refuse (`invalid-model`)
any model of the other source, an unlisted mode or the agent default, so a source
or mode never changes silently. A native provider named `nano` remains native
when the host did not choose the Nano source.

**Goose Nano model source.** The host verifies the Windows x64 executable and
sends `acp.nano: {provider: "nano-goose-subscription", modes: [{id, name}]}`.
The single mode is configured on Goose's OpenAI-compatible provider. The
relay URL and lease key enter the bridge environment through `OPENAI_BASE_URL`
and `OPENAI_API_KEY`. The bridge drops its copy of the key after spawning
Goose, which starts in a fresh private directory. ACP keeps the actual project
directory for tools and history. New sessions explicitly select only the
built-in Developer extension, and native resume reuses that session's private
history. The host-owned `GOOSE_SHELL` entry runs PowerShell after clearing
the key from the child environment. The bridge requires Goose 1.59.0 and the
approval mode, refuses MCP, host tools and slash commands, and exposes only
the selected Nano model. A mismatched source or mode fails before inference.

- Versions and trust (ADR-045): there is no per-version confirmation. A user or
  plugin descriptor runs (even `--version`) only after the user trusts the exact
  resolved command line, and secret-like environment names pass only with a
  per-name consent; built-in descriptors are trusted by shipping, their secret
  names still need consent. A version never invalidates trust, only a changed
  command line or descriptor does. The probed version is advisory: `Older` than a
  declared minimum refuses; `Newer`, `Unrecognized`, `ProbeFailed` and
  `NoVerifiedRange` launch. The host keeps `confirm_version` as a no-op
  (`NothingToConfirm`), ignores a stored `confirmedVersion` and never produces
  `AcpRefusal::VersionUnconfirmed` or the `unverified-version` state. `initialize`
  is the gate: any `protocolVersion` other than 1, a rejected `initialize` or an
  answer without `protocolVersion` fails with `unsupported-protocol` or
  `native-protocol-mismatch`.
- Built-in descriptors (each probes `--version`; no tested range yet): `gemini-cli`
  `gemini --acp`, `antigravity` `agy acp`, `opencode` `opencode acp`, `qwen-code` `qwen --acp`,
  `github-copilot` `copilot --acp`, `goose` `goose acp`, `kimi` `kimi acp`,
  `cursor` `cursor-agent acp`. An id of a built-in cannot be reused by a user or
  plugin descriptor. Not bundled: `codex-acp` and `claude-agent-acp` (native
  adapters exist; `claude-agent-acp` would bypass the ADR-029 subscription checks),
  Aider (no ACP interface; separate adapter spike), and Droid, Cline,
  Auggie, Kilo and Vibe (user or plugin descriptors).
- Tolerance (see Version policy): an unknown well-formed `session/update` kind or
  content block is one deduplicated generic fallback block per type; an unknown
  notification method is ignored without a block only when it is documented
  housekeeping, else it yields the same fallback; an unknown agent request (any
  method but `session/request_permission`) is answered `-32601`.
- Transport: JSON-RPC 2.0 over the agent's stdio, one JSON object per LF; split
  on LF bytes only (U+2028 stays inside a frame), a trailing CR is dropped, a
  partial frame above 32 MiB or an unparseable frame stops the agent (status
  `failed`, no turn outcome). Up to 64 stray non-JSON log lines are ignored.
  Stderr is drained and discarded.
- Start: `initialize {protocolVersion: 1, clientCapabilities: {fs: {readTextFile:
  false, writeTextFile: false}, terminal: false}}`; any other negotiated version
  fails with `unsupported-protocol`. The agent uses its own tools, so `fs/*`,
  `terminal/*` and every other client method answer `-32601`. A new chat sends
  `session/new {cwd, mcpServers}` (the plain, non-verbatim project path). An
  `auth_required` error (`-32000`) from `session/new` or `session/load` fails with
  `acp-sign-in-required`; the failure's `details.authMethods` carries the agent's
  advertised method names (bounded text) and the host maps it to
  `NativeRuntimeError::AgentSignInRequired`. PiUI never calls `authenticate` and
  never handles credentials; the user signs in with the agent's own flow.
- Resume: a stored binding reopens with `session/load` only when the agent
  advertises `loadSession` (and the descriptor does not switch it off), else
  `resume-unsupported`; a failed load is `invalid-session`, never a new
  conversation. The replayed history arrives as whole `block` events (never text
  deltas) before the load response. A new conversation is bound (`binding`
  event) when its first prompt is admitted.
- Settings: models, modes and reasoning come from `configOptions` (categories
  `model`, `mode`, `thought_level`; set with `session/set_config_option`), else
  from the legacy `models`/`modes` states (`session/set_model`,
  `session/set_mode`). A requested model or reasoning level that the agent does
  not advertise fails before the first prompt (`invalid-model`,
  `unsupported-settings`); the model id `default` keeps the agent's own model.
  Reasoning levels belong to the model that was current when the agent listed
  them: a full option list without `thought_level` means the current model has
  none, and a model not selected yet shows levels only while every model seen
  so far had the same ones. The value `default` is never offered as a level.
  `setMode({modeId})` selects an advertised mode; the snapshot reports
  `modes: {current, available}`. Only `permissionMode: 'native'` exists; tool
  allowlists, resource rules, base instructions, speed, network and subagent
  settings fail before the agent starts. Instructions are sent once, prefixed to
  the first prompt of a new conversation.
- Turns: `session/prompt` with one text block. `end_turn` succeeds, `cancelled`
  is interrupted; `max_tokens`, `max_turn_requests`, `refusal`, an error response
  or an unknown stop reason fail the turn with a fixed error block (the session
  stays usable). `usage` maps to a usage receipt. A crash or protocol failure
  mid-turn emits no outcome (uncertain). Follow-ups queue like Hermes; steer and
  compaction are unsupported.
- Updates: `agent_message_chunk`/`agent_thought_chunk` stream as blocks plus text
  deltas, one text stream per `messageId` (an update without one continues the
  current stream); `user_message_chunk` only during a replay; `tool_call` and
  `tool_call_update` become one tool block per call (text content, a unified
  diff built from `diff` content, a scalar summary of `rawInput`; at most ~16
  KiB). A new tool call ends the text stream before it; an update of a tool
  that is already shown does not. When the turn ends, the stop reason decides
  how still-open blocks end (`cancelled` is interrupted, a refusal or other
  failure is failed, `end_turn` is complete); `plan` is one checklist block per turn; `available_commands_update`
  feeds `resources()` (as skills); `current_mode_update` and
  `config_option_update` update the settings; `usage_update` and
  `session_info_update` are ignored; anything else is a generic fallback block.
  Non-text content is a fallback block.
- Approvals: `session/request_permission` becomes an approval whose `options`
  are the agent's options (native ids stay adapter-private) with decisions
  `approve-once` (answered with one option id or exact label) and `cancel`
  (the `cancelled` outcome). An interrupt sends `session/cancel` and answers every
  pending request `cancelled`; requests still open when a turn ends are
  cancelled too.
- Managed runs: the workspace tool is a session-scoped HTTP MCP server
  (`piui-workspace`, bearer token, loopback) in `mcpServers`. An agent that does
  not advertise `mcpCapabilities.http` (or a descriptor with `mcpHttp: false`)
  fails the managed start with `unsupported-coordinator`.

## Claude Code (`claude.mjs`, harness `claude-code`)

Drives the user's own installed, unmodified `claude` executable (`runtimeProgram`,
resolved by the host; `shell:false`, never `--bare`) as
`-p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --replay-user-messages --permission-prompt-tool stdio [--permission-mode <mode>]`
plus `--session-id <uuid>` (new) or `--resume <uuid>` (open) and
`--settings {"fastMode":false}`. Protocol verified against Claude Code 2.1.232
(2.1.318 installed here); the tested range is `>=2.1.0 <3.0.0` from `claude
--version`, whose line must carry `(Claude Code)` (identity proof, else refused).
The minimum is enforced; a 3.x release is admitted as "newer than tested" and the
bridge's `initialize` and `system/init` checks (subscription login, applied
permission mode, fast mode) stay authoritative. No provider client or model loop.

- Subscription only. The child environment drops API keys, bearer, identity and
  federation tokens (`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`,
  `ANTHROPIC_IDENTITY_TOKEN*`, `AWS_BEARER_TOKEN_BEDROCK`, ...), every provider
  switch (`CLAUDE_CODE_USE_{BEDROCK,VERTEX,FOUNDRY,MANTLE,ANTHROPIC_AWS,ANTHROPIC_GOOGLE_CLOUD,GATEWAY}`
  and their `SKIP_*_AUTH`), API routing (`ANTHROPIC_BASE_URL`, `ANTHROPIC_*_BASE_URL`,
  `ANTHROPIC_UNIX_SOCKET`, `ANTHROPIC_CUSTOM_HEADERS`, `CLAUDE_CODE_API_BASE_URL`),
  billing/account overrides (`CLAUDE_CODE_EXTRA_BODY`, `CLAUDE_CODE_SUBSCRIPTION_TYPE`,
  `CLAUDE_CODE_RATE_LIMIT_TIER`, account ids), `PIUI_AGENT_API_*`, and the coupling
  a parent Claude Code host injects into its children (`CLAUDECODE`,
  `CLAUDE_CODE_ENTRYPOINT`, `CLAUDE_CODE_SSE_PORT`, session ids, messaging
  socket/token, host auth refresh, host proxies). The Rust launcher removes the
  same list before the bridge starts (a host test keeps both lists identical).
  The `initialize` `account` must report `apiProvider:"firstParty"`, no
  `apiKeySource`, no bearer/`apiKeyHelper` token source, and either
  `subscriptionType` (claude.ai login) or a `CLAUDE_CODE_OAUTH_TOKEN*` token
  source (`tokenSource:"none"` means signed out). Every `system/init` must report
  `apiKeySource:"none"`. Violations fail with `claude-subscription-required` and
  the fixed sign-in message (the host maps it to a typed `SIGN_IN_REQUIRED`
  status); a breach during a turn kills the CLI before its model request and
  fails the turn and the session. Credentials are never read, copied or logged;
  stderr is discarded. The refusal comes before any user message is written,
  so a managed pipeline step refused this way fails with the task code
  `harness-sign-in-required` instead of an uncertain outcome. The host's cached
  verdict (the catalog `reason`) is shown in the UI but never blocks a start:
  every start and every "Check again" (a catalog-only `initialize`) verifies
  the login anew.
- No paid extra usage. Fast mode is unsupported: `serviceTier:"fast"` fails with
  `unsupported-settings` before anything spawns (`standard` is accepted and is
  what every launch pins), the child runs with `CLAUDE_CODE_DISABLE_FAST_MODE=1`
  and `--settings {"fastMode":false}` (an inline per-session layer, never a file
  edit), the catalog reports `supportsFast:false`, and an `initialize`
  `fast_mode_state` other than `off` refuses a session start. A
  `rate_limit_event` with `isUsingOverage:true` stops the CLI, fails the turn and
  the session; the request that reported it may already have been billed.
- Permission modes: native passes no `--permission-mode` (the user's own
  configured default applies and is not verified); read-only→`plan`,
  workspace-write→`acceptEdits`, full-access→`bypassPermissions` are verified
  from `current_permission_mode` and every `system/init`. This is Claude Code's
  permission engine, not an OS sandbox. Read-only and workspace-write approvals
  offer only deny/cancel, so such a session can never approve a Bash command or
  any other prompted tool.
- Tool policy: `allowedTools` → `--tools` + `--strict-mcp-config` (and
  `--disallowed-tools mcp__*` without coordination or the board tool). `--allowedTools` is only
  pre-approval and never expresses a restriction. `nativeSubagents:false` and
  managed runs add `--disallowed-tools Agent`. Resource rules, network policy,
  base-instruction replacement and unknown effort/speed values are rejected
  before spawning. An `llm` pipeline step (orchestration v6.2) passes an empty
  allowlist, so it runs as `--tools "" --strict-mcp-config` in `plan` mode: no
  built-in tool and no MCP server can run.
- Instructions use `--append-system-prompt-file`; the coordinator is a
  session-scoped HTTP MCP server (`piui-workspace`, bearer token) passed with
  `--mcp-config <file>` and pre-approved by `--allowed-tools
  mcp__piui-workspace__workspace`. Both files live in a 0600 directory under
  `sessionDir` (removed on dispose), so neither the token nor the instructions
  appear on the process command line.
- Turns: each written user message carries a uuid. Claude Code acknowledges
  consumption with `command_lifecycle` `started` or a replayed user message; an
  admitted turn completes once its messages are consumed or cancelled and the
  native run returned `result`, which yields exactly one `turnCompleted`. Steer
  uses the default queue priority, so Claude Code folds it into the running turn
  at the next tool boundary; if the turn ends first, the steer runs as the next
  native turn inside the same admitted turn. A follow-up during a turn uses
  `priority:"later"`. `interrupt` sends `{subtype:"interrupt",cancel_queued:true}`.
  `composerCapabilities` is `{steer:true,compact:false}` (compaction is only a
  literal `/compact` prompt headlessly).
- Current model: without a configured model the adapter asks `get_settings`
  for the applied model (a resumed conversation continues on its own model, a
  new one starts on the user's default) and falls back to the `default` row
  when an older CLI refuses the request. A resumed conversation lists its
  model under the full name, so `setModel` with a name the list lacks lets
  Claude Code resolve it (`set_model`, then `get_settings`): a name that
  resolves to a listed model is accepted and an exactly named row goes by it;
  anything else is undone and refused as `model-unavailable`.
- Settings: `set_model`; effort uses `apply_flag_settings {effortLevel}`. If the
  CLI rejects that request (older CLIs) while idle, the adapter restarts it
  transparently on the same conversation (`--resume`, or `--session-id` for an
  unmaterialized draft) with the new `--effort`. An explicit PiUI effort drops an
  inherited `CLAUDE_CODE_EFFORT_LEVEL` override, which would otherwise win; a
  later effort change with that override present restarts the CLI without it.
- Approvals map `can_use_tool` (Bash/PowerShell → command, Edit/Write/
  MultiEdit/NotebookEdit → file-change, AskUserQuestion → input, others →
  permission). approve-once → `allow` with the original input; approve-session →
  `allow` with the native suggestions rewritten to `destination:"session"` (never
  persisted to settings files); deny → `deny`; cancel → `deny` with `interrupt`
  plus the interrupt control. AskUserQuestion supports one question: options
  answer with the native label, multi-select takes comma-separated text, and
  several questions are declined with guidance. `control_cancel_request`
  retires the approval.
- History: the CLI does not replay on resume, so the adapter reads
  `<CLAUDE_CONFIG_DIR or ~/.claude>/projects/<cwd, non-alphanumerics → '-'>/<id>.jsonl`
  read-only and best-effort (active branch, compaction via `logicalParentUuid`;
  results of parallel tool calls, which Claude Code hangs off each call beside
  the branch, are matched by call id; meta, sidechain and internal entries
  skipped; newest 2000 blocks within 8 MiB). There is no file-size refusal:
  a first pass streams the file (LF framing) and keeps only each entry's ids,
  parents, type and tool-result ids; a second pass parses just the newest
  32 MiB of the active chain by offset, so memory stays bounded for
  transcripts of hundreds of MB (a real 38.5 MB lead history opened in under
  0.5 s); older history is replaced by one "Earlier Claude Code history is not
  shown." block, and a branch point is still found anywhere in the chain. A missing transcript fails with
  `invalid-session`; a new conversation is never substituted. `rename` is PiUI
  metadata only. Closed sessions use the host's own read-only projection
  (`WorkspaceHistoryFormat::ClaudeCode`) with the same branch rules. It streams
  the transcript (LF framing, no 128 MiB refusal, a 1 GiB safety cap, a line
  over 64 MiB shown as one unreadable entry) and, when the active chain holds
  more than 32 MiB of text, projects only its newest part behind one custom
  "Earlier Claude Code history is not shown." block.
- Internal user text: only Claude Code's own native markers are hidden, matched
  as the whole entry: an element named `command-name`, `command-message`,
  `command-args`, `local-command-caveat`, `local-command-stdout`,
  `local-command-stderr`, `system-reminder`, `task-notification`, `bash-input`,
  `bash-stdout`, `bash-stderr`, `ide_opened_file` or `ide_selection` that closes
  itself at the end, and a bare `[Request interrupted by user ...]` line. A
  person's message that starts with another XML-like tag (`<task>`, `<div>`) is
  shown. The host's read-only projection (`workspace_history.rs`) uses the same list.
- Edit diffs: for `Edit`, `MultiEdit` and `Write` the native result's
  `structuredPatch` (`tool_use_result`, transcript `toolUseResult`) becomes the
  tool block text in the diff form the transcript renders: an `update: <path>`
  header (`add: <path>` for a created file) followed by unified hunks (`@@ -a,b +c,d @@` and ` `/`-`/`+` lines), bounded
  like other tool text; a failed or patch-less result keeps the plain output.
- Catalog: models map `value`/`displayName`/`supportedEffortLevels` (disabled
  rows dropped, provider `anthropic`, `supportsFast` always `false`); commands
  map to `skill` resources. Subagent types are omitted (no matching resource kind).

## Prime Agent and Hermes versions (`prime.mjs`, `hermes.mjs`)

Both follow the Version policy above; the exact pins are gone.

- Prime Agent (`createPrimeAdapter`): minimum `0.9.2`, declared as
  `const MINIMUM_PRIME_VERSION = "0.9.2";` (the tested range is `0.9.2`-`0.9.4`;
  0.9.5 is installed here and admitted). The package manifest is identity, not
  protocol negotiation: its name and the SDK exports the bridge imports must
  resolve, and the bridge checks the SDK methods it needs before use (session
  construction, `getState()`, `getMessages()`, subscription, cancellation and
  the policy controls). A missing name, export or method fails with
  `native-protocol-mismatch`. An unknown session event reaches the generic
  fallback block instead of being dropped. The shared daemon is still never used.
- Hermes (`createHermesAdapter`): minimum `0.21.0`, declared as
  `const MINIMUM_HERMES_VERSION = "0.21.0";` (tested range `0.21.0`-`0.22.0`). The
  ACP `initialize` must negotiate `protocolVersion` 1 and the advertised
  capabilities the adapter uses, else `unsupported-protocol` or
  `native-protocol-mismatch`; `agentInfo.version` is no longer compared for
  equality. The history and provenance checks are unchanged: resume still
  rejects a missing or wrong-workspace session.
- Pi has no version gate (the Nano lane refuses a positively identified Pi older than 1.4.0). The bridge validates the RPC answers it relies on and the
  requested tools and settings; optional feature discovery never becomes a version
  allow-list.

## Session MCP servers (`pi.mjs`, harness `pi`)

`pluginMcpServers` (plugin servers, Computer Use) are validated like the Claude
Code lane; Pi treats `-` and `_` in server names as equal, so names that differ
only there are refused. With an explicit tool allowlist, coordination or the
Nano lane they yield `unsupported-settings`. Otherwise the adapter writes
`session-mcp.ts` into its private `instructions-*` directory and passes
`-e <path>`; the extension calls `pi.registerMcpServer(<name with "-" as
"_">_<16 random hex>, {command, args, exposure: "direct"})` for each server,
and throws on a Pi without that API (older than 1.4.0). The suffix is new for
every launch, so a `mcp.json` server, which Pi prefers over a registered one
of the same name, cannot replace it. Pi names the tools
`mcp__<server>__<tool>` with `-` replaced by `_`; tool blocks show the
registered servers' calls as `mcp__<host name>__<tool>`, dashes kept, and any
other tool spelled that way with its dashes replaced, so a dashed host name
(`nano-computer-use`) identifies only the host's server. `read-only` keeps its
read-only tool list and registers no servers. The directory is removed when
the child exits.

## Nano lane (`pi.mjs`, harness `nano`, ADR-048)

`createPiAdapter` also serves `harness: "nano"`: upstream Pi
(`@earendil-works/pi-coding-agent`, at least 1.4.0), bundled in Windows releases,
driven through the same RPC code against a host-owned agent directory and a local
relay. Everything below is
gated on the harness; the `pi` lane's command line, environment and behaviour are
unchanged. Any other harness is refused with `wrong-harness`.

`initialize` params add `nano: {agentDir: string, guardExtension: string | null}`
(host-private, never shown to the WebView, logs or events):

- `agentDir`: absolute path of the Pi agent directory the host wrote
  (`models.json` with the one provider `nano`); becomes `PI_CODING_AGENT_DIR`.
- `guardExtension`: absolute path of the approval-guard extension
  (`bridge/nano-guard.ts`, embedded by the host and written next to `models.json`),
  or `null`. The `native` permission mode refuses `null` with `unsupported-policy`
  (it would run shell commands and file writes unasked); `read-only` and `full-access`
  accept it.
The per-session relay key is **not** part of the frame (a `nano.relayKey` field is
refused with `invalid-request`). The host runs one bridge process per Nano
session and starts it from a cleared environment: the OS allowlist below plus
`PIUI_NANO_RELAY_KEY`. The adapter reads that variable once at startup, deletes it
from its own `process.env` at once (also when the start is refused) and passes the
key only to the Pi child's initial environment as `NANO_RELAY_KEY`. The Node
preload removes it before Pi runs and keeps it in memory. The always-loaded
extension binds it to Pi's `nano` provider at startup and on extension reload.
The key never reaches a tool subprocess, argument, event, error, log or file.
`models.json` contains the `$NANO_RELAY_KEY` placeholder. The `pi` lane neither
reads nor removes the variable.

A missing or mistyped `nano` object, a relative path, an empty value or a missing
or empty `PIUI_NANO_RELAY_KEY` fails before any process starts with
`invalid-request`. `model` is either absent/`null` or `{provider:"nano", id}`, and
`thinkingLevel` must be absent (`unsupported-settings` otherwise; models carry no
thinking levels in v1, `setModel` applies the same rules and the model lists show
only provider `nano`). Without a model (a reopened or resumed session) neither
`--provider` nor `--model` is passed (Pi 1.4.0 exits on `--provider` without
`--model`): Pi restores the session's recorded model, or the private
directory's default (`settings.json`). After start the adapter checks
`get_state.model.provider`; anything but `nano` ends the child and fails the start
with `unsupported-settings` (no `failed` status is emitted for it). Resource rules, plugin MCP
servers, native subagents, coordination and `workspace-write` are refused exactly
as for Pi; a requested board tool starts without it and emits
`unsupported-board-tool`. A runtime positively identified as older than Pi 1.4.0
fails with `unsupported-native-version`; an unidentified launcher is admitted.

Command line, in this order:

```
--require <agentDir>/bundled/relay-auth.cjs <runtimeArgs>
  --mode rpc --no-approve --offline --session-dir <sessionDir>
  [--session <path> | --session-id <id>] [--name <title>]
  [--provider nano --model <model.id>]
  [--tools <list> | --no-tools]
  --no-skills --skill <agentDir>/bundled/bes-deep-mode/SKILL.md
  --no-extensions -e <agentDir>/bundled/skill-paths.ts [-e <guardExtension>]
  [-e <agentDir>/bundled/windows-powershell.ts]
```

`--approve` is never passed, so project `.pi` resources stay untrusted. The tool
list follows the Pi lane (`read-only` gives `read,grep,find,ls`; an allowlist is
intersected with it). On Windows Nano excludes the built-in shell and, when
the tool policy allows shell commands, explicitly loads the PowerShell tool.
The tool uses Pi's own shell operations with the system PowerShell executable's
absolute path. `--no-skills` and `--no-extensions` disable discovery.
Explicit `--skill` and `-e` paths load the host's built-in resources. The
`/skill-paths` command reports the loaded BES skill and registers no tools.
`--tools` and `--no-tools` select tools and keep the explicitly loaded extensions.

The child starts from a **cleared environment**: only the allowlist plus
`PI_CODING_AGENT_DIR`, `PI_OFFLINE=1`, `PI_SKIP_VERSION_CHECK=1`, `PI_TELEMETRY=0`
and `NANO_RELAY_KEY` (they override anything inherited). The preload removes
`NANO_RELAY_KEY`, leaving the allowlist and non-secret settings for tool
subprocesses. Names match
case-insensitively on Windows. The host starts the Nano bridge itself from the
same allowlist (`crates/piui-runtime/src/nano.rs`, kept identical by a test), so
the bridge process inherits nothing else of the user's environment either.

- Windows: `SystemRoot`, `SystemDrive`, `windir`, `ComSpec`, `PATHEXT`, `PATH`,
  `TEMP`, `TMP`, `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`, `APPDATA`, `LOCALAPPDATA`,
  `ProgramData`, `ProgramFiles`, `ProgramFiles(x86)`, `ProgramW6432`,
  `CommonProgramFiles`, `CommonProgramFiles(x86)`, `CommonProgramW6432`,
  `ALLUSERSPROFILE`, `NUMBER_OF_PROCESSORS`, `PROCESSOR_ARCHITECTURE`, `OS`,
  `USERNAME`, `USERDOMAIN`, `COMPUTERNAME`, `PSModulePath`, `LANG`, `LC_*`, `TZ`,
  `TERM`. Windows may itself add a few non-secret names (for example
  `LOGONSERVER`) to any child.
- POSIX: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `TMPDIR`, `LANG`, `LC_*`, `TZ`,
  `TERM`, `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`,
  `XDG_STATE_HOME`.
- Left out on purpose: every provider key and token (`OPENAI_API_KEY`,
  `ANTHROPIC_API_KEY`, ...), `PI_*`, `NANO_*` of the user, `NODE_*` and the proxy
  variables (they can embed credentials, and the relay is on loopback). A command
  that needs one must be given it by the user inside the command.

Approvals: the guard asks through `ctx.ui.select`, which Pi RPC sends as an
`extension_ui_request` (`select`); the bridge shows it as an approval card
(`kind:"input"`, options "Allow once" and "Deny", decisions `approve-once` and
`cancel`). The answer "Allow once" runs the call; "Deny", a cancel, an
interrupt, a timeout or a closed session block it. See `nano-guard.ts`: an
approval prompt, not a sandbox.

Turn errors: a failed assistant message whose Pi `errorMessage` contains a relay
code is reported as one fixed summary (the `error` event has only `message`, so
there is no code field; the native text stays private). Other failures keep the
Pi lane's classification.

| Relay code | Summary |
|---|---|
| `nano_sign_in_required` | Sign in to Nano to continue. |
| `nano_credits_exhausted` | Your Nano credits are used up. |
| `nano_mode_locked` | This Nano mode is not available on your plan. |
| `nano_rate_limited` | Nano is receiving too many requests. Try again shortly. |
| `nano_offline` | Nano cannot be reached. Check your connection. |
| `nano_client_too_old` | This version of Nano Desktop is too old. Update to continue. |
| `nano_request_too_large` | The request is too large for Nano. Shorten the conversation or attachments. |
| `nano_upstream_error` | The Nano model provider is unavailable. Try again shortly. |

Pi (1.4.0) turns a relay error into `<status>: <error object as JSON>`, for example
`402: {"message":"...","type":"nano","code":"nano_credits_exhausted"}`, so the code
is visible to the bridge whenever the relay sends its OpenAI-shaped body.

### Native tasks

Adapters may implement `stopTask({taskId})` (runner method `stopTask`). An
adapter without it returns the same unsupported-method error as `setMode`.
`NativeSnapshot` adds optional `tasks?: NativeTask[]`; the event
`{type:'tasks',tasks:NativeTask[]}` replaces the whole list, at most 32 entries,
running first. Each text is one line of at most 200 characters.

`NativeTask` has `id: string` (adapter-opaque), `kind: 'agent'|'command'|'task'`,
`title: string`, `status: 'running'|'completed'|'failed'|'stopped'`,
`background: boolean`, `startedAt: string` (ISO instant), and optional
`endedAt: string`, `detail: string`, `activity: string`, `toolUses: number`,
`totalTokens: number`, `blockId: string` (timeline tool block).

Claude Code 2.1.325 verified stream-json system frames are `task_started`
(task type, description, background flag and ownership), `task_progress`
(current description, summary and usage), `task_updated` (status/end/background
patch), `task_notification` (terminal status, summary and usage), and
`background_tasks_changed` (background list, possibly before task_started).
Tasks owned by a subagent are not listed. A foreground task is dropped when
it ends; a background task keeps status, end and summary. Prompt, output file
and native task/run/tool-use ids never leave the bridge in task reports. The
list is cleared when the native process ends. Native control `stop_task`
succeeds even for unknown ids, so the bridge checks a running opaque id first.

A text that names the native task or is Claude Code's hand-back notice is dropped.

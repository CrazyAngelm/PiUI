# Connected Nano Harness on a server

## Receiving native conversations

The host can receive a Claude Code, Codex, or Antigravity conversation and
send it back with the existing `pair-return` and `return` commands. The
provider opens the same native ID with the signed Git checkpoint and approved
files.

- Claude Code uses the service account's local Claude subscription.
- For Codex and Antigravity, before starting the service run the installed
  `nano-harness-host native-login codex` or
  `nano-harness-host native-login antigravity` as the service account. The
  native terminal signs into the receiving profile on this machine.
- Add `--accept-antigravity-native` to `host serve` to receive Antigravity
  in native default review mode. The host declines approval requests it
  cannot route to an operator.
- Add `--accept-codex-workspace-write` to `host serve` to retain workspace
  writes for a Codex session whose signed checkpoint requests that mode.

Close the same conversation in other clients before moving it. Nano enforces
ownership for its own runtime. Each provider retains control over its other
clients and histories.

The `host` subcommand uses the same Nano Harness package as Nano Desktop. The
`serve` process opens outbound connections to the enabled Nano issuer. The
device identity and refresh token use the operating system credential store.
Linux needs an unlocked Secret Service available over the server account's
session bus. Run under that same OS account when signing in and serving. The
application directory `~/.nano-harness-host` contains pairing records, the
ownership journal and the transferred work. On Windows it is under the user
profile and inherits that account's directory permissions.

```sh
nano-harness host login --email owner@example.com
```

Use an interactive terminal. The process prints an authorization URL and the
chosen loopback port. When signing in over SSH, open a second SSH connection
from the computer with the browser using the printed forwarding command,
then open the authorization URL on that computer. The Nano callback binds
`127.0.0.1` on the server. The local end of the forwarding connection must
use the same port. The server's callback consumes the authorization code using
PKCE. Use the account email and a workspace ID printed after sign-in.

```sh
nano-harness host serve --email owner@example.com --workspace WORKSPACE_ID --mode auto --interactive
```

Type `pair`, select the server device from Nano Desktop and initiate pairing. Enter the
code shown on Desktop in the server terminal, then confirm the match on
Desktop. `cancel-pair` closes pairing before an attempt starts. For a known
controller `--pair CONTROLLER_DEVICE_ID` lets you open pairing on startup.
Later starts use the same persisted pairing. The selected Nano model mode
must be available in the workspace.

Select work to transfer from the paired device. The server shows the transfer
ID and asks whether to restore and start it (read-only unless you raise the
`--permission` ceiling, see below). An unattended
process can receive a specific transfer selected in advance with
`--accept-transfer UUID`. For repeated transfers from one trusted laptop,
start the server with `--accept-controller CONTROLLER_DEVICE_ID`. This admits
work only after the local active grant and TLS pin for that controller have
been verified. Both paths require the exact manifest. The restored project,
attachments and native history stay in the private application directory. Nano waits for the source to
release the work durably, checks ownership and confirms the exact native
session binding before replying that the transfer is active. The server opens
the session at its checkpoint with the owner's selected Nano model mode.
The runtime uses the server account's OS permissions and, by default, Nano's
read-only tool policy. A failed or ambiguous native start leaves the checkpoint and
ownership record for recovery and emits an error in the terminal.
To reopen a previously accepted checkpoint after restarting the server,
start `host serve` with the same email and workspace and add `--resume UUID`.
Repeat `--resume` with different IDs to reopen more than one accepted transfer.
The host rechecks the stored admission, manifest and exact ownership before
starting the process. Stop `host serve` before running `host logout --email
owner@example.com` to revoke that installation's sign-in.

Add `--interactive` with a local terminal to send a new prompt after a transfer
starts or a session is resumed. Use `prompt UUID Summarize the report` with the
transfer ID printed by the host. Nano identifies each answer by its transfer
ID. The session accepts a new prompt when it is idle and still owns that exact
generation. Use `accept UUID` when the same terminal asks you to admit a new
transfer. The session uses the permission chosen below. A temporary relay outage
keeps owned sessions alive while the host reconnects.

The installed npm command supplies the canonical paths to Node and its own
package to the helper. When verifying a checkout directly, build and invoke
the same helper with those paths:

```sh
cargo build -p piui-nano-headless
target/debug/nano-harness-host serve --email owner@example.com --workspace WORKSPACE_ID --mode auto --node /absolute/path/to/node --package /absolute/path/to/nano-harness
```

## Permission of received work

`--permission read-only|native|full-access` is the highest permission this
installation allows; the default is `read-only`. A transfer runs with the
lowest of the mode its sender signed into the manifest (version 1 is
read-only) and that ceiling. A restart never raises the mode the admission
recorded.

`native` asks a person before each `bash`, `write` and `edit` call. This host
does not carry those approval dialogs to its terminal, so `--permission
native` is refused with that reason, and native-signed work under a `native`
ceiling runs read-only. `full-access` needs both the signature and the flag. The
interactive prompt asks again and expects `full-access TRANSFER_UUID`;
`--accept-transfer` and `--accept-controller` are themselves that decision.

## Handing work back

With `--interactive` the host accepts three local commands for a transfer.

- `pair-return UUID` pairs this host as a controller of the Desktop that sent
  the transfer, through the existing pairing protocol. Start receiving work on
  Desktop first. The host prints its one-time code; enter it on Desktop, then
  type `pair` after Desktop confirms the match. The Desktop key must be the one
  that sent the transfer. This is separate from the `--pair` pairing, in which
  this host stays the target.
- `return UUID` hands the work back through that pinned grant. The checkpoint
  carries the permission the session actually ran with. A repeat after a
  committed release only asks the Desktop to confirm the work is active.
- `cancel-return UUID` cancels a fenced return that was never released, tells
  the Desktop and reopens the session here. After the release it only reports
  status and starts nothing. At startup the host lists any return left in
  progress.

## Continuing a Nano Web dialog

A dialog handed to this device in Nano Web continues in the same
`host serve --interactive` terminal, with no manual ZIP. Use the same email,
workspace and Nano model mode as for work transfers. There are three commands
for coming in; `web-send` (see "Sending a session to Nano Web" below) goes the
other way.

```text
web-inbox
web-accept ctr_XXXXXXXXXXXXXXXXXXXXXX
web-prompt ctr_XXXXXXXXXXXXXXXXXXXXXX Summarise the open questions
```

1. `web-inbox` asks the server for the offers of **this account and this
   workspace** only and prints id, creation and expiry time. It downloads
   nothing and writes nothing. A transfer this host already restored is marked.
2. `web-accept <id>` takes exactly one listed offer. The archive streams into a
   private temporary file limited to the **real free space** of that volume (the
   importer's own size rule; no other limit is invented). If the volume cannot
   be measured, nothing is downloaded. The shipped Nano Harness importer
   verifies the ZIP and every file; this host then reads the copy back against
   its manifest (size and SHA-256 of every file), flushes it, and writes
   `~/.nano-harness-host/web-dialogs/<id>/receipt.json` durably. **Only after
   that receipt** is the offer acknowledged to the server. It prints the
   private local carrier, the exact directory
   `~/.nano-harness-host/web-dialogs/<id>/nano-web-dialog-*` that
   `nano-harness serve --web-dialog` would open, and starts no model.
3. `web-prompt <id> <text>` is your explicit authorization of the first prompt.
   It starts a new Nano session in the verified copy, with its own private
   agent directory and history below `web-dialogs/<id>/session/`, and sends the
   reference block (file list and recent messages, marked as historical data)
   followed by your text. Answers print in the terminal. The next
   `web-prompt <id> <text>` continues the same session; after a restart of the
   host it reopens the same history file and sends your text alone.

   Whether the block is still owed is read from the history the session
   reports, not from the size of its file. A history that holds only Pi
   metadata (a header, model or thinking-level entries) and no user message is
   still a new dialog and gets the block. A history that already holds the
   request that carried the block is reopened as it is, with its earlier
   prompts untouched, and gets your text alone. A prompt that was not sent
   leaves the block owed for the next one. When the answer to a prompt that
   carried it is unknown, the host reads the history again before it would send
   the block a second time.

Replay and crash safety. If the acknowledgement is lost, `web-accept <id>`
again finds the receipt, verifies the copy and repeats **only** the
acknowledgement: no download and no second import. A crash between import and
receipt leaves a complete copy in the transfer's own folder, which the next
attempt adopts after verification instead of importing again. A copy that no
longer matches its manifest is never used and never deleted; it is replaced by
a new import only while the server still offers the transfer. A receipt of
another account or workspace is refused.

Permissions and keys. The session runs with the `--permission` ceiling (read-only
by default; `native` is unavailable on this host and runs read-only) and never
above it. A Web dialog has no signed mode, and its saved messages and files come
from outside this host, so `--permission full-access` alone does not lift it above
read-only. Each time a session of the dialog starts, the host asks at the
terminal and expects exactly `full-access ctr_XXXXXXXXXXXXXXXXXXXXXX` (the mode
and the dialog id); any other answer, or no terminal answer, refuses and starts
nothing. The answer is not stored, so a restart of the host asks again. The
default `read-only` asks nothing. The model relay
key uses the existing per-session scoped lease path and is never printed,
stored in a file or added to a new process variable. The folders are private to
the server user. Safe mode and a signed-out host make no call.

A failure message does not mean the model did nothing. "Cannot accept a prompt
right now" means the prompt was not sent. "Did not confirm the prompt" and
"the turn ended with a failure" mean the model may already have read, run or
changed things in the project: check the project and the answers before you
repeat the prompt.

## Sending a session to Nano Web

```text
web-send <transfer-uuid | ctr_id> [--file <relative-path>]... [--attachment <id>]...
```

`web-send` sends a **copy** of one live session of this host to the signed-in
account's **active workspace** (the `--workspace` of this `host serve`) as a
**new** Nano Web dialog. It uses the same authenticated client call as Nano
Desktop's "Continue in Nano Web" (`ContextTransferClient::import_archive`), the
same idempotency key (`ImportKey::for_snapshot`) and the same archive writer
(`piui_runtime::web_dialog_export`, shared with Desktop). The Nano server is
unchanged. It needs `--interactive` and a local terminal.

Sources:

- a **live transfer**, by its UUID: work this host admitted, still owns at the
  admitted generation, and runs (after `--resume`, if the host restarted);
- a restored **Web dialog**, by its `ctr_` id, whose first typed `web-prompt`
  already started a session in this process.

What is sent and what is not:

- The conversation text (complete user and assistant turns, split at Nano
  Web's 20 000-unit message limit) comes from a **typed native snapshot** the
  session's own task takes while it is idle. A running or unconfirmed session
  refuses ("not idle"); repeat the command when it answers. Nothing reads or
  writes a history JSONL file, nothing is stopped, moved or deleted, and the
  local session is unchanged whatever the outcome. Tool steps and reasoning are
  not sent.
- Files go only if you name them. `--file <relative-path>` is a regular file
  below the session's approved workspace (a transfer's project; a Web dialog's
  verified copy). The path must be relative and made of plain names: no
  absolute path, no `.`/`..`, no backslash or `:`, no `.git` part, and no link or
  reparse point at any step. Nothing is fetched from anywhere else. The files
  the saved dialog itself carries (`messages.jsonl`, `manifest.json`,
  `attachments/`) are not workspace files; use `--attachment`.
  `--attachment <id>` is one file the receipt of the session names, by its exact
  recorded id: a transfer checkpoint's attachment id, or the number `<n>` of
  `attachments/<n>/file-<name>` in a Web dialog's verified manifest (its bytes
  must still match the size and SHA-256 the manifest recorded). Quote a value
  with blanks: `--file "my docs/a b.txt"`.
- Nano Web takes files only from **user** messages, at most **10** per message,
  and never the same file name twice in one message (compared ignoring case),
  and only types it supports with their matching content (PDF, Office and
  OpenDocument, ZIP, text/code, JSON/CSV/Markdown, PNG/JPEG/WebP/GIF, common
  audio and video). A headless history does not say which turn a file
  belongs to, so every file goes in an **empty-text user message** after the
  text, packed to those limits. An unsupported type, a name without an
  extension, an empty file or content that does not match its type is refused
  here, **before any server call**.
- The total must fit the plan's request limit and the free space of the private
  volume (measured, never assumed).

Consent. Before anything is archived or uploaded, the terminal names the
destination (the workspace and the Nano account) and lists every file with its
**exact byte size**. Only the exact line `send <id> to <workspace>` approves
it; anything else, a closed terminal or no terminal sends nothing and leaves
nothing behind. Immediately before the upload the signed-in generation and
workspace are checked again, and so is the local ownership of the source (a
transfer's admitted generation; a Web dialog's receipt for this account and
workspace). The upload then runs in the background; its result prints in the
terminal (Nano Web's dialog id is not shown).

Retry after a lost answer. Before the upload, the exact archive is written once
to `~/.nano-harness-host/web-send/<scope>/archive.zip` with a `state.json`
(private, flushed). The scope is a hash of the account, workspace, source and
native session identity, so it can never serve another one. If the answer is lost
(offline, rate limit, "still running", a timeout), the archive is **kept**:
repeat the same `web-send` command and it asks again, describes the frozen
bytes, and sends the same bytes with the same `Idempotency-Key`, so the server
answers "replayed" instead of creating a second dialog. A retry never reads the
session again and never regenerates the archive; a different request is refused
while one is frozen. A damaged frozen archive (wrong size or SHA-256, another
scope) is refused and left untouched: remove its folder yourself if you want to
start over. A finished upload, or a final refusal (files or archive refused,
a key reused for another archive, too large), removes it; Nano says so.

Safe messages. Failures print fixed text: never a token, the server's wording,
an address or an absolute path. Safe mode and a signed-out host make no call.
Nothing here adds an environment variable, a credential or a way around the
signed-in account.

Known limits of `web-send`: only a live idle session is a source (a Web dialog
whose history exists but was not reopened with `web-prompt` is not); every file
is attached to an extra empty-text user message, never to the turn that
produced it; only one inbox/accept/send runs at a time; the importer's
reserved note lines in a user message are not screened before the server does.

Known limits of the Web import: free space is measured by `piui_platform::available_space`, the
same helper Nano Desktop uses (`statvfs` on Unix, `GetDiskFreeSpaceExW` on
Windows); a volume it cannot measure refuses to download; an attachment dialog is limited by whatever the importer accepts;
only one inbox/accept operation runs at a time; a Web dialog session is not
handed back to Desktop; the reference block is built here from the verified
copy in the same format as Nano Desktop (two implementations until a shared
module exists).

## Local Fusion pair

```sh
nano-harness host fusion --email owner@example.com --workspace WORKSPACE_ID --mode auto --project /absolute/project
```

`host serve --fusion` is the same command. It is a separate, local, opt-in mode
over the shared `piui_runtime::fusion` broker; this crate only supplies the
`FusionHost` adapter (`src/fusion_local.rs`) over `NativeRuntime` and a
console. It uses the current account's signed Nano relay and no other
credential, and it never pairs, receives, resumes or hands work back:
`--pair`, `--accept-controller`, `--accept-transfer` and `--resume` fail
closed, and the `return` family is refused at the Fusion console.

- Needs a local terminal, an absolute `--project` directory without links that
  neither contains nor sits inside the application directory, and the typed
  answer `fusion <mode>` after the host names the folder.
- A lead and a sidekick each run the verified installed Nano runtime with their
  own agent directory and native history, privately below
  `~/.nano-harness-host/fusion/pairs/<lead>/<session>/`. Only the lead gets the
  `sidekick` host tool, answered through the bridge's `SidekickRequest` and
  `sidekick_response`; the delivery of a claimed report is then recorded as
  sent, failed (the bridge refused it) or uncertain, as in Desktop. The
  sidekick has no host tool, coordinator, native subagents or background work.
- Both roles run `--permission` (default `read-only`) and never higher.
  `native` is refused, and any approval request is denied.
- Console: `prompt <text>`, `state`, `stop`, `resume`, `reconcile <round>`,
  `abandon <round>`, `check-delivery <round>`, `deliver-again <round>`,
  `dismiss-report <round>`, `quit`. An unproven outcome stays `uncertain`.

Known limits of this first version: no working-tree diff or file facts (the
broker reports them as unavailable), no read of the persisted history (so
`history_contains` stays unknown), no change of a running pair's models, and a
pair of an earlier process is not reopened (its journal, below
`fusion/fusion-v1`, keeps any `uncertain` round).

## Receiving and handing back a Fusion pair

An active Nano Fusion pair (one Nano lead and its current Nano sidekick) is
transferred as **one piece of work**: one WorkId, one Git worktree, one shared
journal and the two native histories, in one signed version 3 checkpoint. It
arrives through the same `host serve` path and the same admission as any other
work (`--accept-transfer`, `--accept-controller`, the interactive question,
`--resume`); it is not a separate command and the local `host fusion` pair is
still never transferred. The role lives in `src/fusion_local.rs` (`Inner`) with
`src/fusion_handoff.rs` and `src/handback.rs`; it adds no broker, credential or
provider client.

What this host accepts. It is checked on the staged checkpoint **before** the
release is accepted, so a refusal leaves the work with its sender:

- Both roles must be read-only in the journal and in the signed manifest. This
  host has no terminal for the approvals of `native`, and the shared rules turn
  a received `full-access` into the receiving device's `native`, so those pairs
  are refused with the reason instead of being quietly lowered.
- Nano on both roles, no thinking level, no service tier, no native subagents,
  and each role's model still offered by the workspace.
- A settled journal (no open, stopping or uncertain round, no sending or
  uncertain report, no approval), whose sidekick is exactly the one the
  signed manifest names.

What happens on receipt:

1. The signed journal is handed to the broker (`import_transferred`) **before
   either session can run**. Local session ids are derived from the transfer
   ID, so a replay or a restart binds the same rows; an acknowledgement that
   was lost changes nothing.
2. Both native sessions open at the exact history files the checkpoint
   supplied, each with its own private agent directory below
   `~/.nano-harness-host/work/<transfer>/fusion-live/`. Active is
   acknowledged to the sender only after both native bindings are confirmed.
3. The pair starts **paused**: no round starts and no follow-up is sent until
   you type `fusion <transfer UUID> resume` or send the lead a prompt yourself
   (a message you write is the one thing that lifts the pause, as in
   Desktop). After a restart the pair keeps the pause state its journal has.

Every mutable operation is tied to the durable ownership of that exact
generation: a prompt to either model, a `sidekick` tool call, a queued
follow-up and each decision below. They re-read the ownership record (the
accepted offer, no outgoing fence, the generation the acceptance advanced
to). A running pair re-reads it every two seconds and stops itself when the
work is no longer owned here.

Console (needs `--interactive`; `<id>` is the transfer UUID):

```text
fusion <id> state | stop | resume
fusion <id> prompt <text>            # same as: prompt <id> <text>
fusion <id> reconcile|abandon|check-delivery|deliver-again|dismiss-report <round>
return <id>                          # hand the whole pair back
cancel-return <id>                   # keep it here after a return that was not released
```

`return <id>` rejects, **before anything stops**, a pair this host cannot
carry back (an unresolved round or report that needs your decision, a mode
that is not read-only, a sidekick without a history) and the usual missing
destination. Then the broker freezes the pair (durably paused, no new
round or follow-up), waits up to two minutes for what is already in flight
without interrupting anything, and both sessions are checked idle and closed,
the sidekick first. The journal is exported at that exact revision, captured
with both histories as one checkpoint, and checked unchanged after the
capture. The same atomic fence as a plain return decides the owner: a failure
before the durable release cancels the offer and reopens both sessions
(paused); after the release the pair is fenced in the journal and never runs
here again. Repeating `return <id>` after a lost acknowledgement only
reconciles it; nothing of unknown outcome is retried or sent twice.

# Nano Harness

Nano Harness is the CLI executor for Nano Desktop and headless hosts. This
repository keeps the Pi source and its Git history. The first Nano package uses
Pi 1.5.2, the engine version already verified in Nano Desktop. The package has
its own version and CLI entry point. Engine changes can be made on this fork.

## Install from this checkout

Use Node.js 22.19 or later. From the repository root:

```sh
cd nano
npm ci --ignore-scripts
node cli.js --version
node cli.js serve --project /path/to/project
```

`serve` runs one native JSONL RPC process over stdin/stdout. It uses a private
Nano state directory and disables discovery of project extensions and tools.
The `--state-dir` option accepts a directory whose parent is already present.
The process has the permissions of its operating-system account. Its raw RPC
stream is for a trusted local controller.

## Build the package

`package.json` declares `"nano": { "engine": "fork" }`. The Pi engine that
ships is built from this repository's `packages/*`, so edits there reach Nano
Desktop and the installed package. Package versions and the
`@earendil-works` names stay those of Pi 1.5.2. Only third-party dependencies
come from npm, at the versions `npm-shrinkwrap.json` locks.

Release inputs are one artifact set of the built packages, from a clean checkout
of the commit being released. From the repository root:

```sh
npm run build
node scripts/pack-packages.mjs --out .artifacts/nano --skip-build
```

Both consumers verify `manifest.json` from that set against the commit and
install exactly the engine's packages from its tarballs (`fork-engine.mjs`):

- Nano Desktop staging reads the absolute path in `PIUI_NANO_FORK_ARTIFACTS`.
- `npm run pack:connected` takes it as its third argument (below).

Without a matching set a build stops; it never installs the published Pi in its
place. A plain `npm pack` also stops, because its package would install the
published engine from the registry. The installed package carries
`fork-engine.json` next to `cli.js`, and `serve` and `embedded` refuse an
engine found anywhere else.

Nano Desktop uses the same `embedded` entry point with a host-managed state
directory, model relay and permission policy. The packaged runner can start
without an installation of Pi on the user's PATH.

The package also supplies the native `sidekick` tool adapter for Fusion.
Desktop loads this adapter when it has admitted the Nano session as a
Fusion lead and provides the broker through the trusted RPC connection.

## Prepare a transferred workspace

A local, trusted controller places the incoming manifest and objects below
its private root. `prepare` consumes these files without opening a listener.

```text
<root>/inbox/<transfer-uuid>/manifest.json
<root>/inbox/<transfer-uuid>/objects/<lowercase-sha256>
```

```sh
nano-harness transfer prepare --root /private/nano --id <transfer-uuid> --manifest-sha256 <offered-sha256>
```

The explicit root must already exist and be private to the Nano host account.
On Windows the controller must provide a directory with restricted ACLs. On
Unix the CLI checks owner UID and mode on the root. The controller also keeps
inbox files immutable during a preparation attempt.

The manifest is compact UTF-8 JSON with an exact-byte hash. The handover ID is
a UUIDv4, and the native ID uses the engine's session ID grammar. Version 2
also records the session permission. Version 3 records the Fusion journal and,
if the sidekick has started, its native history and permission. The same signed
digest covers both roles and their shared workspace.

- `checkpoint` identifies the native Nano JSONL snapshot by `sha256` and `size`.
- `files` contains relative paths and object descriptors for the selected
  complete working file set. Each descriptor also accepts an `executable` flag.
- `attachments` contains an `id`, relative `path`, `sha256` and byte `size`
  for every attachment. The receipt maps each ID to its restored path.
- Optional `git` contains the full commit `head`, `branch` as a full
  `refs/heads/...` name or null, the `bundle` object descriptor and a nullable
  `indexPatch` object descriptor. The required `indexSha256` is the SHA-256
  of raw `git ls-files --stage -z` output. Git initializes a local repository,
  verifies reachable objects and the index, then writes the working files.

The command returns one JSON receipt on stdout with `transferId`,
`manifestSha256`, `nativeId`, `nativePath`, `projectPath` and `attachments`.
A retry with the same ID and digest returns the same prepared paths after a
process restart. The workspace stays at its prepared path because Nano's
native history records it as the working directory. A failed preparation
produces no receipt. A retry after an interrupted preparation uses a new stage
and can publish only one receipt per transfer. The controller separately checks ownership and grants
before starting `embedded` with the receipt's project and native session paths.

## Run a connected host

Install the Nano Harness archive for your OS and architecture to enable
`nano-harness host login`, `host serve` and `host logout`. The platform
archive includes the checked native helper and the verified engine, so
installing it needs no private registry or remote.

On a machine that builds Nano Desktop, build the shared
`piui-nano-headless` Cargo target and copy the executable to the platform
where the archive is built. From this package directory run:

```sh
npm run pack:connected -- /absolute/path/to/nano-harness-host /absolute/output/directory /absolute/path/to/.artifacts/nano/manifest.json
```

Commit this package first: the artifact set names a commit. The build installs
the engine and the locked third-party packages, bundles them into the archive
(npm needs no registry to install it) and emits the archive and its SHA-256 file.
Install it with `npm install --global --ignore-scripts ./nano-harness-<version>-<platform>-<arch>.tgz`. Connected
hosting uses the local operating-system credential store. Run
`nano-harness host --help` for the account, pairing and transfer options.

### Receive Claude Code, Codex and Antigravity conversations

Use the service account that runs `nano-harness host serve`. Claude Code uses
that account's existing Claude subscription sign-in. Run
`nano-harness host native-login codex` or
`nano-harness host native-login antigravity` to sign into a receiving profile on
the server. For Antigravity, start the host with `--accept-antigravity-native`
to accept its native review mode. Use `--accept-codex-workspace-write` to
preserve workspace write access when the Codex conversation requests it.

In Nano Desktop, open the existing conversation under its own harness and
choose **Move work to another device**. Once the server confirms the move, type
`prompt <uuid> <text>` in its interactive host to continue the same native
conversation. To return it, use `pair-return <uuid>` and `return <uuid>`.
Close the conversation in the provider's other clients before moving it.

### Continue a Nano Web dialog on the host

Start `nano-harness host serve --interactive` with your account, workspace and
model. In Nano Web, choose this host under **Continue on a device**. At the host
terminal, use `web-inbox` to list offers, then `web-accept <id>` to restore the
selected dialog and its attachments. Type `web-prompt <id> <text>` to start or
reopen its native session. Sessions start read-only by default. Using full
access requires a separate confirmation at the terminal. The original Web
dialog remains available.

### Copy a CLI chat to Nano Web

In the same interactive terminal, type `web-send <uuid or ctr_id>` for an idle
chat. Repeat `--file <relative-path>` for files in the current workspace and
`--attachment <id>` for selected attachments. Review the workspace and files
shown on the terminal and confirm the send. Nano Web creates a new dialog with
the chat as context, including the selected files if the workspace runtime
supports attachment import. The original session stays on this host.

### Receive a Nano Fusion pair

Accept the work from a compatible Nano Desktop using the same terminal pairing
and admission as for a single session. A received pair is paused and keeps both
native histories and its broker state. `fusion <uuid> state` shows the pair and
`fusion <uuid> resume` enables Fusion again. Use `pair-return <uuid>` and
`return <uuid>` to hand ownership back to the sending Desktop. The terminal
currently admits read-only Nano pairs.

### Permission of received work

`host serve --permission <read-only|native|full-access>` sets the highest
permission this installation allows. The default is `read-only`. A transfer
runs with the lowest of the mode its sender signed into the manifest (version 1
is read-only, version 2 names one mode) and this ceiling. Nothing raises it: a
restart cannot exceed the mode the admission recorded, and a `full-access`
ceiling does not raise read-only or native work.

- `read-only` runs Nano's read-only tool policy.
- `native` asks a person before each `bash`, `write` and `edit` call. This host
  has no terminal that answers those requests, so `--permission native` is
  refused with that reason. Work signed `native` or `full-access` under a
  `native` ceiling would run read-only, and the host prints the same reason.
- `full-access` runs without the approval guard. It needs both a
  `full-access` signature and `--permission full-access`. With the terminal
  prompt, the host asks again for each such transfer and expects the typed
  text `full-access <transfer UUID>`. `--accept-transfer` and
  `--accept-controller` count as that decision, so use them with a
  `full-access` ceiling only for a controller you fully trust.

The host prints the mode a transfer runs with, and the cause whenever it is
lower than the signed mode.

### Return work to its sender

With `--interactive`, the host accepts these local commands. The transfer UUID
is the one printed when the work was accepted.

```text
pair-return <uuid>     pair with the Desktop that sent the work
return <uuid>          hand the work back, or reconcile a return
cancel-return <uuid>   abandon a return that was not released
```

Receiving work makes the Desktop the controller and this host the target.
Returning needs the opposite pair, so `pair-return` makes this host a
controller of that same Desktop through the normal pairing protocol. In Nano
Desktop, start receiving work and wait. The host prints a one-time code; enter
it on Desktop. The host then shows the Desktop key fingerprint and expects the
text `pair` after Desktop confirms the match. The key must be the one that sent
the transfer. Any other device is refused, and pairing never uses the
environment or a command-line secret.

`return` needs a session that is idle after a completed turn. It checks that
the project can be captured and that the sender is an online, paired
destination, then stops the session, seals a checkpoint and fences execution
with an exact offer. The release follows once Desktop has staged the checkpoint,
and the return is complete when Desktop confirms the work is active. The
checkpoint carries the permission the session actually ran with here, not the
signed one: a session that ran read-only comes back as a version 1
(read-only) manifest. If the sender is not paired for return, the command
says so and points at `pair-return`.

Until the release is durable, a failure cancels the offer and reopens the
session here. If the process stopped between the fence and the release, the
work runs nowhere. The host lists it at startup. Type `cancel-return <uuid>`
to cancel the offer and reopen the session on this device, or `return <uuid>`
to continue. `cancel-return` also delivers a cancellation the Desktop has not
yet acknowledged. After the release has committed, `cancel-return` can only
report whether the Desktop confirmed the work, and `return` only repeats the
confirmation request. Neither starts the handed-away runtime.

### Local Fusion pair

```sh
nano-harness host fusion --email owner@example.com --workspace WORKSPACE_ID --mode auto --project /absolute/project
```

`host serve --fusion` with the same options is the same command. Fusion is a
separate, local, opt-in mode: it connects to nothing but the signed Nano relay
of the signed-in account and never pairs, receives, resumes or returns work.
`--pair`, `--accept-controller`, `--accept-transfer` and `--resume` are refused
with it, and a Fusion pair cannot be handed to Desktop or any other device.

It needs a local terminal and an absolute `--project` directory that exists, is
not a link and neither contains nor sits inside `~/.nano-harness-host`. After
the host shows the folder, type `fusion read-only` (or `fusion full-access`) to
start. A lead and a sidekick then run on the installed Nano runtime in that
folder, each with its own private native history and agent directory below
`~/.nano-harness-host/fusion`. Only the lead has the `sidekick` tool; the
sidekick has no host tool, coordinator, native subagents or background work.
`--permission` is the highest mode and defaults to `read-only`: both roles run
that mode and never a higher one. `--permission native` is refused (no
terminal answers its approvals), and any approval a session does raise is
denied, never left waiting.

```text
prompt <text>             send a message to the lead (only while it is idle)
state                     show the pair, its rounds and any uncertain result
stop / resume             stop the pair (interrupts the lead and the sidekick) / resume it
reconcile <round>         check an uncertain round; abandon <round> gives it up
check-delivery <round>    check an uncertain report; deliver-again / dismiss-report decide it
quit                      stop both sessions and exit
```

Answers print as they complete. A round or report whose outcome is not proven
(an unconfirmed send, an unproven stop, an unconfirmed delivery) stays
`uncertain` until you decide; nothing retries it. A pair of an earlier process
is not reopened. The first version shows no working-tree diff and does not read
the persisted history, so those facts stay unknown rather than "clean".

## Continue a copied Nano Web dialog

```sh
nano-harness import-web-dialog ./dialog.zip --output /path/to/existing/private/directory
nano-harness serve --web-dialog /path/to/returned/directory --state-dir /private/nano
```

The import command verifies and unpacks the export, then prints the new private
directory, source dialog ID, message count and attachment count as JSON. It
starts no model request. On Windows, put the copied dialog and its state under
directories with ACLs restricted to the local Nano operator.

`serve --web-dialog` opens native RPC with the copied directory as its workspace.
Add `--project <directory>` to use an explicitly chosen existing project. Use a
separate state directory with a configured native Nano model. The trusted local
caller sends the first RPC `prompt` to continue work. The new native session
records the source dialog ID and places the recent archive context before the
current user prompt. Archived dialogue and tool output remain historical data,
including in branches cloned by this process. The source Web dialog continues
independently.

The model can use `nano_web_read` with `manifest.json`, `messages.jsonl`, or an
exact `attachments/...` path from the archive. The tool reads verified text
and supported images identified by their filename extensions. Use `byteOffset`
to page through long text lines. Every attachment is also present byte for byte
under the returned directory. Reuse the same copied directory, project and
state to resume the existing native session. The local controller keeps one
`serve` process open at a time for that session. Archive file access stays with
the original native continuation session.

The runner stops background cache warming while the current branch contains the
copied context. Trusted RPC callers can explicitly request native compaction or
branch summaries. Those commands can send the session context, including the
historical archive, to the configured provider.

Run `npm run check` in this package to verify the CLI and its native RPC path.

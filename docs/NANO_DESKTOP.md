# Nano Desktop

How the optional Nano account, the Nano harness and the Nano Cloud window work,
and what each of them may and may not do. Written for engineers working on this
repository. Decisions: ADR-046 (rebrand, frozen identifiers), ADR-047 (the
account and its privacy model), ADR-048 (the Nano harness and the relay),
ADR-049 (the cloud window), ADR-062 (remote access from Nano Web). Contracts:
`contracts/nano-account-v1.ts` (WebView and host), `contracts/nano-server-v1.ts`
(host and server), `contracts/nano-remote-v1.ts` (remote access). The server
side is specified in [NANO_DESKTOP_API.md](NANO_DESKTOP_API.md); a synthetic
server for development lives in `tools/nano-dev-server/`.

Nano Desktop is PiUI under a new name. It is still a workbench over native
harnesses (Codex, Claude Code, Pi, Hermes, Prime Agent, ACP agents). It does
not become a model client: Nano adds one more native harness whose models and
limits come from a Nano account.

## 1. Modes of use

| Mode | What is true | Network to Nano |
|---|---|---|
| No account (default) | Exactly the workbench of 0.2.x. The `nano` harness is listed as "sign in required" and blocks nothing else. | None. Not even discovery. |
| Signed in, local Nano | Upstream Pi runs on this computer against the Nano modes available to the workspace. The Windows release supplies its own Pi and Node.js. History is Pi JSONL on this disk. | Account, entitlement and usage requests; the prompts of Nano sessions through the relay; audio the user dictates. |
| Nano Cloud window | The user's server agent in the Nano web app, in a separate isolated window. | Whatever the web app does, in its own window and profile. |

Local and cloud sessions never merge: no file, history or credential moves
between them, and there is no second chat format. The pet avatar is available
in the first two modes; it is a feature of the account, not of the harness.
Dictation works in every mode with the source chosen in Settings (section 10).
Local projects can also [open existing native sessions](NATIVE_SESSIONS.md)
from the installed harnesses without signing into Nano.

When the account offers a mode, a project without its own agent choice starts with
Nano. An automatic local fallback yields to Nano once the account is ready.
An explicit agent and model selected for the project remain in place.
A provider error in an existing Pi chat identifies its selected provider when
known. A signed-in user can open a fresh Nano chat in the same project without
transferring the failed conversation or retrying its messages.

## 2. Components

```
WebView (main window, app origin, CSP connect-src 'self', unchanged)
  Svelte UI: Account settings, sidebar account chip, usage meter, model picker,
  Nano chats. Knows: display name, plan, credits, modes, device names, error
  codes. Never knows: any token, code, key or URL it could open.
        | typed, versioned commands and one event (nano-account-v1)
        v
Rust host (the only holder of Nano credentials, the only caller of Nano)
  account manager   OAuth client, loopback listener, discovery, refresh, state
  credential store  OS credential store (refresh token); memory (access token)
  desktop API client  HTTPS to /api/desktop/v1, issuer-pinned
  relay             127.0.0.1:<ephemeral>, per-session key, injects the token
  existing          scheduler, Fusion broker, harness registry, containment
        | spawn: cleared environment, relay URL + session key
        v
Node bridge  crates/piui-runtime/bridge/pi.mjs in the "nano lane"
        | stdio JSON-RPC, LF framing (unchanged)
        v
Pi (upstream, >= 1.4.0) + nano-guard extension
  provider "nano" -> http://127.0.0.1:<port>/s/<session>/v1
  agent dir: host-owned, private (PI_CODING_AGENT_DIR)

        HTTPS, origins pinned to the issuer's site
        v
Nano server: /connect/* (authorization server), /api/desktop/v1/* (desktop API
and gateway facade), then the existing gateway and providers.

Cloud window (label nano-cloud): separate WebView, no IPC, own profile.
```

Responsibilities. The WebView presents. The host holds credentials, makes every
Nano request, runs the relay and contains processes. The bridge and Pi own the
agent loop, tools, compaction and history, as for every Pi session. The server
owns identity, entitlements, metering and routing. The host runs no agent loop
and builds no prompt: the relay forwards bytes and enforces policy, which is
what separates it from a provider client (ADR-048).

Code map: account state and flows `crates/piui-nano` and
`apps/desktop/src-tauri/src/nano/`; WebView contract `nano-account-v1.ts` and
`apps/desktop/src/host-api/nanoAccountClient.ts` (Lab fake
`host-api/lab/nanoAccountFake.ts`); the lane in `crates/piui-runtime`
(`bridge/pi.mjs`, `bridge/nano-guard.ts`, `src/nano.rs`); presentation metadata
`apps/desktop/src/harness-adapters/nano.ts`; remote access (section 15)
`crates/piui-nano/src/remote/` (link, pairing proof, grant store) and
`apps/desktop/src-tauri/src/nano/remote*.rs`, the WebView contract
`nano-remote-v1.ts` and `apps/desktop/src/host-api/nanoRemoteClient.ts`.

## 3. Sign-in

```
UI            host                         system browser           Nano server
 | signIn      |                                  |                        |
 |------------>| safe mode or busy? -> refuse     |                        |
 |             | GET /.well-known/..., GET meta ---------------------->    |
 |             | endpoints on the issuer's site? client version ok?        |
 |<- signing-in| verifier + state (32 random bytes each); bind 127.0.0.1:0 |
 |             | open authorize URL (built here) ->|                       |
 |             |                                   | sign in, consent ---->|
 |             |<----- 302 http://127.0.0.1:<port>/callback?code&state&iss-|
 |             | one GET /callback; state (constant time), iss; static page|
 |             | POST /connect/token (code + verifier + device name) ----->|
 |             |<------------------------ access + refresh token ----------|
 |             | refresh token -> credential store; access token -> memory |
 |             | GET me, entitlements, usage                               |
 |<- status    |                                                           |
```

- No password field, no custom URL scheme (on Windows any application can
  claim one), no embedded browser. The authorize URL is assembled by the host;
  the WebView can only ask for `billing`, `devices` or `signup` by name.
- The listener accepts one `GET /callback` with a matching `state` and `iss`,
  answers a static page and closes. Anything else is 400. `iss` is required
  (RFC 9207): a callback without it fails like a wrong one. It gives up after
  five minutes (`sign-in-timeout`); `cancelSignIn` closes it at once. Tokens a
  cancelled (or otherwise superseded) sign-in still receives from a pending
  code exchange are revoked in the background and never stored.
- Issuer: `https://nanoagents.ru` compiled in. `PIUI_NANO_ISSUER` overrides it
  only in debug builds and builds with the `e2e-webview-automation` feature,
  and plain `http` only for a loopback issuer. Release builds never read the
  variable. Every endpoint the discovery document advertises must be `https`
  and on the issuer's site (or loopback in development).
- A server without the desktop API answers 404 to discovery: state
  `unsupported`, error `unsupported-server`. A server whose `minClientVersion`
  is newer than the app: `unsupported`, `client-too-old`. The server applies the
  same minimum to every authenticated call from the `X-Nano-Client` header, so
  an old client is refused with `426` there too. There is no fake success path;
  the only stand-in is the clearly labelled synthetic server.
- Account state machine (`NanoAccountStateV1`): `signed-out`, `signing-in`,
  `signed-in`, `expired` (revoked device or dead refresh token; sign in again,
  local data stays), `unsupported`, `offline` (credential stored, server not
  reachable). The status command reads local data and never touches the
  network; first paint never waits for Nano.

## 4. Token lifecycle

| Token | Lives in | Lifetime | Notes |
|---|---|---|---|
| Authorization code | redirect to host | at most 60 s, once | bound to the PKCE challenge and redirect URI |
| Access token | host memory only | about 10 minutes | sent only as `Authorization` to `/api/desktop/v1` |
| Refresh token | OS credential store (Windows Credential Manager, macOS Keychain, Linux Secret Service), entry `dev.piui.desktop.nano` keyed by issuer origin | about 30 days sliding | rotated on every use; one family per device |
| Relay session key | host memory, the environment of that session's own Nano bridge process until the bridge deletes it at startup, and that session's Pi child environment | one native session and account generation | worthless off this machine; never in a bridge frame |

- Refresh at 80 percent of the access lifetime and on a 401, single-flight:
  the single-instance plugin guarantees one process, so no cross-process
  rotation race exists. Order: receive the new pair, write the new refresh
  token to the store, then swap memory.
- `invalid_grant` ends the session: state `expired`, relay sessions closed, one
  notice. No retry loop and no fallback credential. A `401 device_revoked` does
  the same.
- Account generations: every sign-out, expiry, new sign-in and cancelled
  sign-in starts a new generation. A request, refresh, retry, relay session or
  Nano launch carries the generation it started under and is refused
  (`sign-in-required`) once it ended, so nothing started for one account ever
  runs with the credentials of the next. A new sign-in from `offline` also ends
  the sessions of the offline generation.
- If the OS store fails the session is memory-only (`credentialStore:
  "memory"`, the UI says so); there is never a plaintext fallback. E2E-isolated
  hosts always use the memory store.
- Sign-out revokes the refresh token on the server on a best-effort basis,
  deletes the stored credential, closes relay sessions and clears the cloud
  window's profile. The local part works offline and in safe mode.
- No token appears in IPC payloads, events, logs, files, exported system files,
  the Lab, a bridge, Pi or any environment. Token types redact `Debug` and are
  zeroized on drop; a test asserts that no token reaches any `Debug` or log
  output.

## 5. The Nano harness and the relay

`nano` is a built-in harness identity (grammar v3, additive over v2). Windows
x64 release builds include the Nano Harness CLI, its pinned Pi engine, Node.js,
ripgrep and fd. Desktop uses the CLI's `embedded` mode through the Pi bridge.
The CLI lives in [NanoAgents/NanoHarness](https://github.com/NanoAgents/NanoHarness).
The release recipe pins the Nano source commit and verifies the artifact set
built from that same commit. The host extracts and verifies the runtime under
the app data directory on first use. The Windows release needs no runtime
download. Development builds and other Desktop platforms can still use an
installed Pi of at least 1.4.0. Pi JSONL in the host session directory remains
the authoritative history.

Update the CLI snapshot in `scripts/nano-runtime/nano-harness/` with
`node scripts/nano-runtime/sync-harness.mjs <NanoHarness checkout> <full commit>`.
For a Windows release, build the engine in the pinned Nano Harness checkout
and pass its artifact manifest through `PIUI_NANO_FORK_ARTIFACTS`. The Desktop
release and `pack:connected` use the same verified source archives for the
engine and the same lock for third-party packages. The platform CLI archive
includes the engine and the `nano-harness host` executable. The CLI and
Desktop share the native protocol and history format.

Lane launch (everything below is enforced by the host before a native start):

- A private agent directory under the app data (`PI_CODING_AGENT_DIR`) with a
  host-written `models.json`: one provider `nano`, `api: "openai-completions"`,
  `baseUrl` the relay, `apiKey: "$NANO_RELAY_KEY"`, models `auto|free|fast|smart`
  that the account is entitled to. The user's own `~/.pi`, credentials and
  extensions are never read or changed.
- Pi runs with `--mode rpc --no-approve --offline`, so project-local `.pi`
  resources never load, telemetry and version checks are off, and the child
  environment is cleared to an OS allowlist plus `PI_CODING_AGENT_DIR`,
  `PI_OFFLINE=1`, `PI_SKIP_VERSION_CHECK=1`, `PI_TELEMETRY=0` and
  `NANO_RELAY_KEY`. No Nano credential and no user secret is in that
  environment. `--provider nano --model <mode>` is passed when the start names
  a mode; a reopened or resumed session without one passes neither, and the
  bridge refuses it unless Pi restored a `nano` model.
- The relay key path: the host starts that session's own Nano bridge process
  from the same OS allowlist plus `PIUI_NANO_RELAY_KEY`; the bridge reads the
  variable once, deletes it from its environment and gives the key only to the
  Pi child as `NANO_RELAY_KEY`. The key is never in the `initialize` frame,
  an argument, an event or a log.
- Permission modes: `native` (default; the `nano-guard` extension asks before
  shell commands, `write` and `edit`, shown as approval cards), `read-only` (`--tools
  read,grep,find,ls`), `full-access` (no guard). `workspace-write` is refused
  before launch because Pi has no OS boundary. All of this is an approval
  prompt and a tool list, not a sandbox; the UI says so wherever a mode is
  chosen.
- Nano explicitly loads the bundled BES Deep Mode skill and the
  `/skill-paths` command. On Windows, Nano registers a PowerShell tool using
  Pi's shell operations and the absolute path to the system PowerShell. It
  works on machines without Git Bash. A preload holds the relay key in the
  Pi process so tool subprocesses do not inherit it.
- Unsupported and refused before native execution: thinking levels, speed tiers,
  base-prompt replacement, per-agent tools, skills and MCP servers, the board
  tool, plugin MCP servers, native subagents, the coordinator role, and network
  restriction. See `src/harness-adapters/nano.ts`.
- A session using Nano subscription models needs sign-in, a selected workspace, `capabilities.gateway`
  and `entitlements.features.localAgent`. Otherwise it fails before launch with
  `NANO_SIGN_IN_REQUIRED` or a typed refusal; there is no fallback to another
  harness. Signed out, existing Nano chats stay readable from their local JSONL.
- Nano subscription models in catalogs are the account's available modes
  (`WorkspaceModel { id: <mode>, provider: "nano", name }`), host-served from
  entitlements, not native discovery; signed out the list is empty and nothing
  is spawned. Tier, cost hint and lock reason are joined by mode id in the
  picker.
- OpenCode and Prime Agent on their verified Windows releases offer a **Nano
  subscription** group alongside the native catalog. Goose uses the same
  picker and starts a separate native ACP process on the selected mode. Codex
  uses a separate native app-server on Windows and adds only modes that the
  signed-in workspace gateway advertises for the Responses dialect. Reopening
  a Nano connector session uses its saved source and native history.
- On Windows, **Settings → Harnesses → Nano → Connect** can add a
  model from an HTTPS OpenAI Chat Completions endpoint. Enter the model ID and
  select the endpoint's request format. The native dialog confirms the exact
  destination and accepts the API key, which the host stores in Credential
  Manager. Choose the model in the Nano harness under **External model providers**.
  The connection works while signed out of Nano and has its own session history.
  Disconnecting revokes its requests and removes it from the picker.
- The same Windows settings section offers **Continue with ChatGPT**. The
  system browser asks for permission to use the account's ChatGPT plan. After
  sign-in, choose a model in the Nano harness under **ChatGPT**. The picker
  uses the account's model catalog and shows where to manage ChatGPT usage.
  The connection supports one ChatGPT account per Nano Desktop profile and
  works independently of a Nano account. Connecting sends sign-in and catalog
  requests to OpenAI. Selected chats send inference to its public Responses
  API. Disconnect ends local requests and reports if OpenAI did not confirm
  remote revocation. [OpenAI's sign-in and plan usage guide](https://developers.openai.com/siwc/token-sharing-open-source).

Relay request path: Pi sends `POST /s/<session>/v1/chat/completions` (or
`GET .../v1/models`) to `127.0.0.1:<ephemeral>` with `Authorization: Bearer
<relay key>`. The relay checks, in order and before the body is parsed: method
and path allowlist; `Host` equals `127.0.0.1:<port>`; no `Origin` and no
`Sec-Fetch-Site` header (rejects browsers and DNS rebinding); bearer equal to
that session's key in constant time; the session's account generation is still
current (else `nano_sign_in_required`); the plan is loaded; a declared
`Content-Length` within the plan's `maxRequestBytes` (8 MiB when the plan names
none, never more than 64 MiB); a concurrency slot (`maxConcurrentRequests`, 4
by default), taken **before** any body byte is read so parked uploads count
against it; the body read within that size and a 60 s upload deadline (`408`
otherwise, freeing the slot); `model` is an entitled mode; the generation once
more. It then builds the upstream URL from the pinned API base and a fixed
path (never from request content), drops every inbound header except content
type and accept, adds the host's `Authorization`, `X-Nano-Device` and
`X-Nano-Session` (an opaque random per-session id, not a secret), with
`X-Nano-Client` on every Nano request of the host, and streams the answer back
without buffering. A 401 before the first streamed byte triggers one refresh
and one retry, both only within the same account generation, so a sign-out
(or another sign-in) during the retry never replays the request with other
credentials. The session's end (sign-out, expiry, device revocation, a new
sign-in, or its runtime being dropped or failing) cuts its upload, upstream
request and stream at once. Server errors
become OpenAI-shaped bodies with stable codes (`nano_sign_in_required`,
`nano_credits_exhausted`, `nano_mode_locked`, `nano_rate_limited`,
`nano_offline`, `nano_client_too_old`, `nano_request_too_large`,
`nano_upstream_error`) so the bridge classifies by code. Logs hold status and
byte counts only. Sign-out, device revocation, session end and app exit remove
sessions.

## 6. What leaves the machine

The privacy model of ADR-047, as a list:

1. While signed in: account, entitlement and usage requests to the Nano server.
2. Prompts, tool output and attachments inside the model requests of Nano
   sessions, through the relay to the gateway facade. This includes file
   contents the agent reads and sends as context, so the permission mode and
   the project matter.
3. Audio that the user dictates (one request per recording). With a dictation
   source other than Nano (ADR-061) the recording goes to that provider
   instead, with the model name and the optional language hint, and Nano
   receives nothing.
4. Devices: the server learns a device name, platform and app version at
   sign-in.
5. While remote access is on and a paired browser is connected, the chat list
   and the content of all open chats, including tool output shown in them (not
   only the chats that browser opens), pass through the Nano server to that
   browser and are not stored there (section 15).

What does not leave: local Nano histories (never uploaded or synced), other
harnesses' traffic, credentials of other products, telemetry (there is none).
A signed-out application, and any application in safe mode, makes no request to
Nano servers; safe mode sends no dictation audio to any provider either. The
cloud window is a browser in its own right and talks to the
Nano web app as the website does.

## 7. Modes, credits and locks

Modes: `auto` (the server picks a tier per request), `free`, `fast`, `smart`.
They are promises of a tier, not of a model: the concrete provider model is the
server's decision and the client never names or promises one. Entitlements
(`GET .../entitlements`) give per mode `available`, `lockedReason` (`plan`,
`credits`, `disabled`), a server-localized `costHint`, context window, maximum
output and input kinds; plus the plan, the credit balance and per-device limits.

- A locked mode is visible and disabled in the picker with its reason. The
  client never downgrades a mode by itself.
- A paid workspace at zero credits locks the paid modes with `credits`; `free`
  keeps working. A zero balance is `credits-exhausted` and shows a typed block
  in the chat with Top up (opens the billing link in the system browser;
  payment is never in-app) and, when entitled, "Switch this chat to Nano
  Free".
- Balance and cost: the sidebar account chip shows the workspace and a meter
  (low at 10 percent or less). Per-turn cost is the usage delta after the turn
  settles and is labelled approximate. Credits are whole numbers; their money
  value is a server matter.
- A Nano chat composer says "This computer, billed to <workspace>".
- Rate limits: `429` maps to `rate-limited` and `nano_rate_limited`; the
  concurrency cap of the plan applies per device.

## 8. Fusion and pipelines

- Fusion: Nano can lead or execute within the existing pair permission policy.
  A locally registered Nano lead loads the bundled `sidekick` tool. It uses the
  private native RPC pipe with the standard Fusion broker, and its account lease
  stays on the existing host path. Only the lead has this tool. A pair with Nano
  on both roles can use the native approval policy.
- Pipelines and delegation: a Nano node is a native session on this computer;
  the scheduler has no Nano branch. `authorize_spawn` rules are unchanged:
  Nano-to-Nano with `native` permissions is comparable; any cross-harness
  spawn needs explicit modes on both sides, otherwise it is refused. A node
  with `coordination: true` is refused before launch. Result edges work as for
  Pi, including Codex to Nano and back through verified native history
  references.
- A schedule that contains a Nano node has no spending cap of its own: it runs
  unattended and spends the account's credits, bounded only by the plan's
  limits on the server. A Nano node whose account cannot start a Nano session
  (signed out, no local agent in the plan, no available mode) fails before
  launch with its typed code; a locked mode is refused by the relay on the
  request. The run's `uncertain` semantics are unchanged.
- Portable system files carry only `harness: "nano"`, `modelProvider: "nano"`
  and the mode id: no account, workspace, token or limit.

## 9. Nano Cloud window

`nano_cloud_open_v1` opens or focuses a separate window labelled `nano-cloud`
on the Nano web app (`meta.links.cloud`, default `https://hermes.nanoagents.ru/`).

- No IPC. No capability lists the window; the command guard is an allowlist
  that accepts only the main window label on the app origin.
- Opens only for a signed-in account whose plan includes the cloud
  (`sign-in-required` otherwise, `feature-unavailable` when the plan lacks it),
  checked before focusing, after the server call and once more after the
  window exists.
- Its own WebView2 data directory under app local data. The window closes and
  the directory is cleared on every entry into `signed-out` or `expired` and on
  every account generation change (sign-out, expiry, a new sign-in); `signed-in`
  and `offline` keep it. Cookies are session-only.
- Navigation allowlist: https Nano hosts (the issuer's site and workspace
  hosts; the dev issuer host in development). Every other link opens in the
  system browser; no new windows; downloads are disabled for now (the host
  cancels every one).
- Sign-in still happens in the system browser (RFC 8252). When the server offers
  `cloud/launch`, the host asks for a one-time, device-bound URL and navigates
  the window to it, so the web app starts a session without a second sign-in; a
  revoked device ends that session. Until then the user signs in on the web page
  itself.
- A separate window, not an iframe: the server forbids framing and an iframe
  would share the app origin.
- Realtime voice and the talking portrait are features of this window; local
  Nano has neither.

## 10. Pet avatar and dictation

- Pet avatar: optional decoration for chats using any harness, gated by both
  `capabilities.avatars` and `features.avatars`. The server selects the avatar
  from the person's own profile; no selection means no decoration. The host
  fetches the catalog, versioned animation descriptor and WebP media through its
  authenticated account client. No sprite library ships with Desktop and no
  avatar is cached on disk. The host checks identity, MIME type, hash, byte count
  and atlas geometry before returning media through `nano-avatars-v1`.
  The WebView decodes in memory and paints a Canvas; reduced motion uses a still
  frame. The bitmap is released when the last visible chat releases it or its
  account/workspace/entitlement context ends. Pending requests and late decodes
  cannot publish media into a new context. Failed media leaves chat readable.
  Signed-out and safe-mode screens make no avatar request and have no empty
  avatar slot or unavailable avatar preference.
- Dictation: a composer feature that works for every harness. The WebView
  records with `MediaRecorder` (push-to-talk, at most ten minutes, visible
  recording state) and sends the bytes to the host. With the Nano source the
  host posts them to `media/dictation` (`nano_dictation_v1`, only when
  `capabilities.dictation` and `features.dictation` are both true). With
  OpenAI, Groq or a custom endpoint the host posts one multipart form to
  `<base>/audio/transcriptions` (`dictation_transcribe_v1`, ADR-061) using its
  own settings and the key from the OS credential store. The host returns text
  for the composer. The WebView makes no network request, so the CSP is
  unchanged. The recording stays in memory while it runs. A clip that could not be
  sent (failed or empty transcription, too large, cut short) is kept in the
  WebView's own storage for at most 24 hours, one per composer, until the person
  retries it, saves it as a file or deletes it (ADR-066). Windows uses the
  WebView2 microphone prompt. On Linux the app grants audio capture only in its
  own WebView. The AppImage includes GStreamer plugins for microphone capture.
  Where MediaRecorder has no supported format, the app records WAV through
  Web Audio.

## 11. Safe mode

Safe mode makes no Nano network call: no discovery, no refresh, no relay, no
remote link, no dictation, no cloud window; the `nano` harness refuses with
`SAFE_MODE`. No dictation audio is sent to any provider in safe mode; dictation
settings can be read but not changed. The account status is read from local
data and local sign-out is allowed (it forgets the credential without a network
call). Every other command of `nano-account-v1` answers `safe-mode`, and so does
switching remote access on (`nano-remote-v1`); its status and switching it off
still work. The generic fallback for Nano chats
(Pi's projection) is unchanged.

## 12. Threat model

The Nano agent runs as the user; this is not a sandbox and the UI never says
otherwise.

| Threat | Mitigation | Residual |
|---|---|---|
| Local malware running as the user | Credential store, not a file; short access tokens; rotation with reuse detection; device revocation; no secret in any environment the agent sees | Malware as the user can read user files and use the host's open session or steal a refresh token until the genuine client next refreshes; the credential store stops other users and offline theft, not same-user code |
| Other local processes hitting the relay | 256-bit per-session key checked in constant time before parsing; `Host` and `Origin` checks; loopback only; fixed paths; request size, concurrency and upload-time limits | A same-user process that reads the agent's environment can use the relay, and spend the account's credits, until the session ends |
| Browser drive-by to the relay or the loopback callback | Relay refuses any `Origin` or `Sec-Fetch-Site` and any non-loopback `Host`; no CORS; the callback accepts one request with a matching `state` and `iss`, then closes | None practical; a hostile page cannot read the answers |
| Prompt-injected agent exfiltrates credentials | Nothing exfiltratable: the relay key is local and per session, the environment is cleared, the agent directory is private | It can read the user files it is allowed to reach and approved commands do what they say |
| Authorization code interception | Loopback redirect on an ephemeral port, PKCE S256, `state`, `iss`, one-shot listener, no custom scheme | None practical |
| Stolen refresh token | Rotation with reuse detection revokes the whole device; new-device e-mail; device list | Use until the genuine client refreshes |
| Revoked device | Server revokes the family and access tokens within seconds; the client turns `device_revoked` into state `expired`, closes relay sessions and clears the cloud profile | A running agent loses its model on the next request |
| Server compromise or hostile server response | TLS, issuer pin, same-site endpoint check, bounded bodies and time, `minClientVersion` kill switch, local histories never uploaded | A compromised Nano server sees the prompts the user sends to it |
| Script in the WebView (model output, plugin panel) | No token in the WebView; CSP blocks network; typed commands; guard allowlist | UI spoofing inside the app |
| A changed settings file or a hostile custom endpoint tries to obtain a provider API key | The key is stored under a hash of the provider and the exact address and is read only for that address; https or loopback http only; redirects are never followed; the WebView cannot supply an address for a request | A custom endpoint the person entered receives the recordings and the key they gave it |
| Cost exhaustion (unattended schedules, farming) | The server's plan limits: credit balance, locked modes, per-device limits. The relay's own limits are the entitled-mode check, request size, concurrency, an upload deadline and the account generation | The relay has no spending budget per session or per schedule. Spending is bounded only by the account's plan limits on the server, and a scheduled Nano step spends unattended |
| A stolen Nano account, password or web cookie used from another browser (remote access) | Off by default; the desktop verifies a per-browser key; an unknown key needs approval at the computer with a code both screens show; three refusals in ten minutes lock unknown keys for ten minutes | An attacker can make a prompt appear while the owner is at the computer; a code that differs and the browser label are the defence |
| Script on the Nano Web origin, or a compromised Nano server (remote access) | Allowlist without shell, filesystem, credentials, settings or plugins; a visible indicator and a disconnect button; the toggle closes the channel; the server lever and `minClientVersion` | Such code can drive a paired browser's session: read the content of all open chats and send prompts and approvals. Frames are not end-to-end encrypted in version 1 |
| The server relays a browser to the wrong account (remote access) | The desktop refuses any browser without a valid signature bound to its own device id and the browser's relay session | None practical for an unpaired browser |
| Revoked device, sign-out or expiry while remote access is on | The link closes on any account generation change; the server closes it within a request of a revocation | A running agent keeps running locally |
| Flooding and oversized frames (remote access) | 256 KiB frames, two browsers per device, eight requests in flight per browser, a 64 MiB result cap, 600 messages a minute on the server | A paired browser can still spend the account's credits by prompting, as at the keyboard |

Non-goals: OS isolation of the agent (Pi has none and Windows containment only
ends process trees), protection against malware running as the user, hiding
file contents the agent legitimately reads from the model request, a spending
budget in the relay or the scheduler, an independent proof of Nano's
server-side limits.

## 13. Limitations and follow-ups

- The Windows x64 build embeds the runtime archive and its file manifest.
  Verification rejects incomplete or changed contents before starting Nano.
  Other platforms still resolve a separately installed Pi and Node.js.
- `nano-harness host fusion` runs a local pair through the shared Fusion broker.
  Work transfer currently moves a single Nano session. Board, coordinator and
  native subagent grants remain unavailable to Nano.
- An image generation tool (a Nano package tool through the relay to a
  `media/images` endpoint) needs the server endpoint.
- A native cloud chat client (chat only, over a versioned `/api/desktop/v1`
  session API) may follow; until then Cloud is the web app in its window.
- Device-code sign-in (RFC 8628) when the loopback cannot complete; offered only
  if `meta` advertises it.
- Local realtime voice and the talking portrait are cloud-only; DPoP-bound
  tokens and a non-exportable device key are a later hardening step.
- Releases are unsigned previews until a signing certificate exists; signing
  becomes mandatory before the installer is offered on a website.
- Windows has verified process containment and OS credential storage. Linux
  contains agents in a process group (a descendant that calls `setsid` leaves
  it). Linux saves the Nano sign-in in the desktop keyring when Secret Service
  is available. If the keyring fails, sign-in lasts for the current process.
- Downloads in the cloud window are cancelled; a host save dialog is a later
  step.
- Provider API keys for dictation can be entered on Windows only (the native key
  dialog).
- Evidence so far is synthetic (the dev server and fixtures). Real-provider
  behavior is reported separately once the production server ships the API.
- Remote access (section 15) follow-ups: end-to-end encryption of frames between
  the browser and the desktop, image attachments and file mentions, and more
  channels and commands (advertised in `welcome`,
  additive within `nano-remote.v1`). Presence lives in one server process, so a
  server restart ends every link until the desktop reconnects.

## 14. Development and testing

- `pnpm nano:dev-server` starts the synthetic server (see its README); start a
  debug build with `PIUI_NANO_ISSUER=http://127.0.0.1:8787`. The UI Lab fakes
  the host with `?nano=signed-out|signed-in|low|empty|offline|unsupported|revoked`.
- Contract fixtures (`contracts/fixtures/nano-*.json`) are read by the TS
  tests, the Rust tests and the dev server; change a contract only with a
  version bump and a compatibility test.
- Identifiers that stay as they were are listed in ADR-046 and AGENTS.md; the
  `piui` prefix in code is historical.

## 15. Remote access

Decision: ADR-062. Protocol and limits: [NANO_DESKTOP_API.md](NANO_DESKTOP_API.md)
section 4.9. Contract: `contracts/nano-remote-v1.ts` with its fixture
`contracts/fixtures/nano-remote-v1.json`.

Remote access lets a browser the person approved continue chats and open project workbenches from Nano Web.
It is off by default and the person switches it on in Settings. It is remote
control of agents that run as the user, with the powers the keyboard has in
chats; it is not a sandbox and no screen says it is.

**Lifecycle.** The host opens one outbound WebSocket to the Nano server only
while all of these hold: the application is not in safe mode, the account is
signed in, the server's `meta.capabilities.remoteAccess` is `true`, and the
person's toggle for this device is on. Any of them stopping to hold closes the
link, after a `bye` to every browser (`disabled`, or `signed-out`). Backoff 1 s
to 60 s with jitter; HTTP 403, 404 and 426 end the attempts until the person
toggles again or signs in again. The toggle and the remembered browsers are in
`nano-remote-v1.json` in the application data folder, bound to the issuer and
the device id; another sign-in is another device and starts disabled. There is
no listener on this computer: the loopback relay stays the only one.

**Pairing.** A browser sends its public key and signs a challenge that names
this device and its relay session. The host verifies the signature itself. A
remembered key with workbench approval is welcomed without a prompt. A browser
remembered by the chat-only host needs a new decision on the computer. An unknown key brings the main
window forward with a 6-digit code that the browser shows too, the browser's
label and a short fingerprint of its key; the person chooses Deny, Allow once or
Always allow this browser. One prompt at a time, 120 seconds; three denials or
timeouts in ten minutes refuse unknown keys for ten minutes (`busy`). At most
eight browsers are remembered, as public keys only, and each can be forgotten in
Settings. A browser that fails the signature or sends a message out of order is
dropped.

**What a paired browser may do.** The `welcome` command list exposes the
features supported by this computer. Chats support native history, prompting,
steering, cancellation, approvals and model selection. The workbench shows
project pipelines, runs and their outputs, teams, boards and schedules. In a
trusted project an approved browser can create and edit agent graphs, start a
  saved launch command, and control runs started from a paired browser. Scheduled
  systems and commands used by teammates or nested pipelines are edited locally.
  The host admits agent and
LLM steps with read-only profiles, with network, extra resources and spawn
grants disabled. Executable steps, editing the board or schedules, installing
plugins, device administration, file selection and native settings stay on the
computer. Older desktops continue to offer chats. See ADR-062 for the graph
rules and the typed command list in `contracts/nano-remote-v1.ts`.

**Indicator and kick.** While a browser is connected the shell shows who and
how (once or always) and a button that disconnects it at once. Settings lists
the remembered browsers with their last use and lets the person forget them.

**Limits.** 262144-byte frames (larger results are split in `part` frames and
refused above 64 MiB; an event over one frame is replaced by a small `gap` frame
that makes the browser read that session again), two browsers per device, eight requests in flight per
browser, 75 s of silence ends the link, one pairing prompt at a time.

**Disclosure.** The Nano server relays the frames in memory and keeps none; it
sees the requested project definitions and run results as well as the chat list
and the content of all open chats, in transit, over TLS
on both legs: the shell loads the snapshots of every open session and the host
forwards the events of every session to each connected browser, not only the
chats that browser opens. Frames are not end-to-end encrypted in version 1.

**Development.** `tools/nano-dev-server` implements the relay (README, "Remote
access") and can host the remote shell with `--remote-ui`. Its evidence is
synthetic and is reported separately from a real server.

### Manage Linux remote access from a terminal

The Linux Desktop exposes terminal commands to the same OS user that runs the
app. Start Desktop normally, or use a virtual X display on a server without a
desktop session. The terminal controls the existing Desktop process and shares
its account and chats. The user session needs a working Secret Service for Nano
sign-in to persist after Desktop restarts.

- Run `nano-desktop login` to print the normal Nano sign-in URL. When
  connecting over SSH, forward a loopback port to the same loopback port on the
  server, then pass that port to `nano-desktop login <port>` before opening the
  URL in a browser. For example, with `ssh -L 1456:127.0.0.1:1456 user@host`,
  run `nano-desktop login 1456` as the Desktop user. Run
  `nano-desktop status` to check the result, or `nano-desktop logout` to sign out.
- Run `nano-desktop remote on` to enable discovery from Nano Web. Start a
  browser connection, then check `nano-desktop remote status`. After comparing the
  code shown in both places, use `nano-desktop remote allow <code>` to approve
  once or `nano-desktop remote remember <code>` to remember the browser.
  Use `nano-desktop remote deny <code>` to refuse it or
  `nano-desktop remote off` to disconnect remote access.

The terminal channel uses a Linux abstract Unix socket named
`dev.piui.desktop.terminal-v1.<uid>`. Both ends verify the peer UID before
exchanging one UTF-8 JSON request and one JSON result. It is available only
while Desktop runs, and uses the same account and remote-access handlers as
the window. Remote access and sign-in retain their safe-mode checks.


## Move work between connected devices

In Settings → Nano account, select **Sign in for connected work** while signed out. On the receiving desktop, open **Receive work…**. The receiver is available while that dialog is open and the signed-in server advertises connected execution hosts.

In a trusted project, open the menu for a Nano chat or the lead chat of a Nano Fusion pair and select **Move work to another device…**. Choose an online destination. To connect it for the first time, enter the displayed code on the receiver, then confirm on the sender that the receiver showed a match. If a turn is running, Desktop waits for it to finish. Cancel the wait to keep the turn running here. The transfer carries the current branch, unpushed commits, staged and unstaged changes, non-ignored untracked files, chat history and the available chat files you approve. Destination permissions apply.

On the receiver, accept the incoming work and review the exact local folder shown by the trust prompt. Confirm the folder to open the received chat. The source chat shows the saved transfer state when it is reopened. If the sender reports that work is paused, **Check destination** retries the same transfer. Close the source device after the sender confirms that the destination is active.

A pair with two Nano roles moves as one signed checkpoint with both existing native histories and the Fusion journal. Nano pauses the pair at a point where no round or delivery needs a decision, then confirms ownership for the whole pair. In Nano Harness, start `host serve --interactive` and type `pair` for the first connection. A received pair uses read-only tools there. `fusion <uuid> state` shows the pair. `fusion <uuid> resume` lets it take new work, and `pair-return <uuid>` followed by `return <uuid>` sends it back to the original Desktop while that device is receiving work.

## Continue a chat in Nano Web

In the same dialog, select **Continue in Nano Web**. This is separate from moving work: no agent is stopped, and no Git state or project files are sent. Choose one of your Nano workspaces (none is preselected unless the account has exactly one), tick the chat files to send (none are sent unless you tick them) and confirm the consent line that names the workspace. Hermes then opens a new dialog in Nano Web with this chat as context. The local chat stays unchanged.

Desktop reads the saved history of the verified local chat and the approved chat-file IDs, builds a `nano-web-dialog-transfer-v1` archive (`continuation-copy`) in a private spool folder, and sends it from Rust with the signed-in account to `POST /api/desktop/v1/workspaces/{workspaceId}/context-imports`. The key derives from the workspace and the archive bytes. A retry during the server's recorded import lifetime returns the original dialog. Tokens stay in Rust. If a send fails, Desktop removes its spool and preserves the local chat. A compatible Hermes runtime restores approved user-message attachments byte for byte. When the destination lacks attachment import, the UI shows the refusal and allows a new send with the chat alone.

In Nano Web, **Continue on a device** sends a snapshot of the dialog and its ready attachments to the selected online Desktop or connected Nano Harness. Desktop shows offers in **From Nano Web…**. In the CLI's `host serve --interactive`, use `web-inbox` to list offers and `web-accept <id>` to restore one. The CLI starts a native session when you type `web-prompt <id> <text>`. Start it again with the same ID to reopen its private native history. Any CLI session above read-only requires explicit approval at the receiving terminal.

To copy an idle CLI chat to Nano Web, type `web-send <transfer UUID or ctr_id>` in `host serve --interactive`. Add `--file <relative-path>` for each file in the current workspace or `--attachment <id>` for an existing attachment. The terminal shows the destination workspace and the selected files before asking for consent. The agent continues to belong to the CLI host. The new Web dialog receives the chat as context and restores the selected files when the workspace runtime supports attachment import.

## Краткое содержание (RU)

Аккаунт Nano необязателен. Без входа приложение работает как раньше и не
обращается к серверам Nano; в безопасном режиме сетевых вызовов Nano тоже нет.
Вход: OAuth 2.0 с PKCE S256 в системном браузере и loopback-редиректом на
`127.0.0.1`, без поля пароля и без собственной URL-схемы. Токены хранит только
Rust-хост: refresh-токен в хранилище учётных данных ОС, access-токен в памяти;
WebView, мост и Pi их не видят.

В сборке Nano Desktop для Windows x64 локальный агент работает через
Nano Harness с закреплённым движком Pi. Харнесс запускается с приватной
директорией агента, очищенным окружением и нативной историей Pi JSONL. Модели
(Auto, Free, Fast, Smart) и лимиты берутся из тарифа аккаунта. Pi обращается не
к серверу, а к локальному relay на `127.0.0.1` с ключом на одну сессию; relay
пересылает байты и проверяет политику, но не строит промпты. Режимы прав:
`native` (подтверждение перед bash/write/edit), `read-only`, `full-access`;
`workspace-write` отклоняется. Это не песочница.

Из машины уходят: запросы аккаунта и лимитов, промпты и вывод инструментов в
сессиях Nano, надиктованное аудио. При явно запущенном переносе два
сопряжённых устройства передают снимок проекта, нативную историю и
подтверждённые файлы через зашифрованный канал. Облачный режим использует
отдельное изолированное окно без IPC с
белым списком навигации. Nano может быть ведущим или напарником Fusion.
Ведущий получает инструмент `sidekick` только после регистрации пары на этом
устройстве. Открытые задачи включают инструмент генерации изображений, нативный облачный чат,
вход по коду устройства, локальный голос.

Диктовку можно направить не только в Nano: в настройках выбирается OpenAI, Groq
или свой OpenAI-совместимый адрес; запрос делает хост, ключ API вводится в
системном окне и хранится в хранилище учётных данных ОС, в безопасном режиме
аудио никуда не отправляется.

Удалённый доступ (ADR-062) выключен по умолчанию. Включённый, он держит одно
исходящее соединение с сервером Нано. При первом подключении браузер доказывает
владение ключом, а владелец сверяет шестизначный код и подтверждает доступ на
компьютере. После обновления с версии, в которой были доступны только чаты,
компьютер снова запрашивает согласие на доступ к рабочему пространству.
Из браузера можно работать с чатами, просматривать конвейеры, запуски, доску,
команду и расписания. В доверенном проекте можно редактировать и запускать
совместимые конвейеры. Раздел 15 описывает разрешённые шаги и операции. Сервер
Нано пересылает содержимое открытых чатов, запрошенные данные проекта и результаты
запусков в памяти без записи на диск.


## Computer Use in a local chat

In the actions menu of a trusted, ordinary Claude Code or Pi chat, choose **Allow
Computer Use in this chat**. When the chat is idle, use **Stop agent process**
in the actions menu and continue the conversation to load its per-session MCP
server. **Turn off Computer Use** revokes access immediately. Interrupting a
turn or closing Nano Desktop also revokes access. Safe mode, connected devices,
managed profiles, runs and restricted chats cannot grant this capability.

**Full access** lets the agent list windows, capture a window and act without
interactive approvals. **Native permissions** use Claude Code's approval
settings. Computer Use is unavailable in **Read-only** and **Workspace write**.
Pi connects the same helper through its built-in MCP support, so the menu item
appears only for an installed Pi 1.4.0 or newer. A host-written extension
registers the per-session server with `direct` exposure under a name with a
fresh random suffix, which no `mcp.json` entry can take over; the chat shows
its calls as `mcp__nano-computer-use__computer_use`, a name Pi never gives a
configured server. The tool description asks the model to use it instead of
its own screen capture or input scripts.

The agent gets one click, scroll, key press or text entry per screenshot. The
helper requests focus for the selected window and checks that focus before
sending input. Pointer actions also check which window is under the point.
Screenshots of individual windows go to the chat and its chosen model.

While the agent is handling a Computer Use request, the local chat shows a
highlighted border and a status message. The status also covers requests
waiting for native approval and disappears when the call returns, fails or is
interrupted. On Windows, a short outline highlights the real pointer position
after an agent click or scroll. The outline neither takes focus nor changes the
system cursor.

Windows uses Windows Graphics Capture via XCap. Linux uses the X Composite and
XTEST extensions in an X11 session. A compositor using Wayland has a different
capture and input permission model and this integration keeps the tool
unavailable there.

References: [XCap](https://github.com/nashaofu/xcap), [Enigo](https://github.com/enigo-rs/enigo),
[Windows-MCP](https://github.com/CursorTouch/Windows-MCP),
[Trope CUA](https://github.com/tropeai/trope-cua), [Cua](https://github.com/trycua/cua).

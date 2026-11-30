# Frozen evidence packet

Captured 2026-11-12T09:32:07.092Z. Only local source inspection; no deployment or runtime tests. All six researchers receive this same file. References retain original paths and line numbers.

## Checkout D:/Projects/PIUI

HEAD: bb3c8202689899adaae69527ea8be09d5ac3f812

Working tree at capture (existing changes, not this research):
```text
 M AGENTS.md
 M Cargo.lock
 M apps/desktop/src-tauri/src/acp_agents.rs
 M apps/desktop/src-tauri/src/nano/launch.rs
 M apps/desktop/src-tauri/src/workspace_api.rs
 M apps/desktop/src-tauri/src/workspace_placement.rs
 M apps/desktop/src-tauri/src/workspace_store.rs
 M apps/desktop/src/app/chat/RuntimeChip.svelte
 M apps/desktop/src/app/nano/nanoAccount.svelte.ts
 M apps/desktop/src/app/nano/nanoAccount.test.ts
 M apps/desktop/src/app/nano/nanoView.ts
 M apps/desktop/src/app/shell/ModelPicker.svelte
 M apps/desktop/src/app/shell/NewChatComposer.svelte
 M apps/desktop/src/features/locale/shellRu.ts
 M apps/desktop/src/host-api/harnessModels.test.ts
 M apps/desktop/src/host-api/harnessModels.ts
 M apps/desktop/src/host-api/lab/catalogFake.ts
 M apps/desktop/src/host-api/lab/sessionProjection.ts
 M apps/desktop/src/host-api/lab/workspaceFake.test.ts
 M apps/desktop/src/host-api/lab/workspaceFake.ts
 M crates/piui-nano/src/account.rs
 M crates/piui-nano/src/account/tests.rs
 M crates/piui-nano/src/agent_dir.rs
 M crates/piui-nano/src/relay.rs
 M crates/piui-nano/src/relay/tests.rs
 M crates/piui-runtime/Cargo.toml
 M crates/piui-runtime/bridge/CONTRACT.md
 M crates/piui-runtime/bridge/acp.mjs
 M crates/piui-runtime/bridge/acp.test-fixture.mjs
 M crates/piui-runtime/bridge/acp.test.mjs
 M crates/piui-runtime/bridge/nano-guard.ts
 M crates/piui-runtime/bridge/pi.mjs
 M crates/piui-runtime/bridge/pi.test.mjs
 M crates/piui-runtime/bridge/prime.mjs
 M crates/piui-runtime/src/acp.rs
 M crates/piui-runtime/src/lib.rs
 M crates/piui-runtime/src/nano.rs
 M crates/piui-runtime/src/workspace_runtime.rs
 M docs/10_ADR.md
 M docs/NANO_DESKTOP.md
 M docs/RELEASING.md
 M scripts/release-build.mjs
 M scripts/release-config.test.mjs
 M scripts/release-feed.mjs
?? crates/piui-runtime/bridge/bundled/
?? crates/piui-runtime/build.rs
?? crates/piui-runtime/src/acp_nano.rs
?? crates/piui-runtime/src/bundled_nano.rs
?? crates/piui-runtime/src/prime_nano.rs
?? docs/research/
?? evidence/nano-runtime-windows-20261112.json
?? scripts/nano-runtime/
```

## Checkout D:/Projects/NanoAgentProject

HEAD: d64dc7247239fe7142f73dcbd2daacb02970ef37

Working tree at capture (existing changes, not this research):
```text
M  NanoAgentProject.HermesWebApp/wwwroot/js/hermes-agent-mood.js
M  NanoAgentProject.HermesWebApp/wwwroot/js/hermes-chat.js
A  NanoAgentProject.HermesWebApp/wwwroot/js/hermes-voice-affect-worklet.js
A  NanoAgentProject.HermesWebApp/wwwroot/js/hermes-voice-affect.js
M  NanoAgentProject.HermesWebApp/wwwroot/js/hermes-voice-portrait.js
M  NanoAgentProject/Controllers/HermesSubdomainController.Voice.cs
A  NanoAgentProject/Controllers/HermesSubdomainController.VoiceEmotion.cs
M  NanoAgentProject/Controllers/HermesSubdomainController.cs
M  NanoAgentProject/Services/AgentTests/regression-areas.json
M  NanoAgentProject/Services/Hermes/HermesBrowserSessionRevocation.cs
M  NanoAgentProject/Services/Hermes/Voice/HermesAgentMood.cs
M  NanoAgentProject/Services/Hermes/Voice/HermesAgentMoodQuestions.cs
A  NanoAgentProject/Services/Hermes/Voice/HermesVoiceAccessRevocation.cs
A  NanoAgentProject/Services/Hermes/Voice/HermesVoiceAffect.cs
A  NanoAgentProject/Services/Hermes/Voice/HermesVoiceEmotionStream.cs
M  NanoAgentProject/Services/Hermes/Voice/HermesVoiceOptions.cs
A  NanoAgentProject/Services/Hermes/Voice/HermesVoiceRevocationGuard.cs
M  NanoAgentProject/Services/Hermes/Voice/HermesVoiceSession.cs
M  NanoAgentProject/Services/Hermes/Voice/HermesVoiceSessions.cs
M  NanoAgentProject/Services/JwtTokens/JwtBlacklistService.cs
M  NanoAgentProject/Startup/BackendPipeline.cs
M  NanoAgentProject/Startup/HermesStartup.cs
A  docs/hermes/voice-affect-design.md
A  ops/emotion/.dockerignore
A  ops/emotion/.gitattributes
A  ops/emotion/.gitignore
A  ops/emotion/Dockerfile
A  ops/emotion/README.md
A  ops/emotion/compose.yml
A  ops/emotion/emotion.env.example
A  ops/emotion/install.sh
A  ops/emotion/requirements-gigaam.txt
A  ops/emotion/requirements.txt
A  ops/emotion/service/__init__.py
A  ops/emotion/service/__main__.py
A  ops/emotion/service/app.py
A  ops/emotion/service/auth.py
A  ops/emotion/service/buffer.py
A  ops/emotion/service/config.py
A  ops/emotion/service/engine.py
A  ops/emotion/service/protocol.py
A  ops/emotion/service/scheduler.py
A  ops/emotion/service/stream.py
A  ops/emotion/service/vad.py
?? NanoAgentPython/experiments/
```

## D:/Projects/PIUI/apps/desktop/package.json:1–56

```text
1 | {
2 |   "name": "@piui/desktop",
3 |   "version": "0.3.0",
4 |   "private": true,
5 |   "description": "Nano Desktop Tauri and Svelte desktop application",
6 |   "license": "MIT",
7 |   "type": "module",
8 |   "scripts": {
9 |     "dev": "vite",
10 |     "build": "vite build",
11 |     "check": "svelte-check --tsconfig ./tsconfig.json",
12 |     "test": "vitest run",
13 |     "test:watch": "vitest",
14 |     "test:lab": "playwright test",
15 |     "test:lab:prod": "playwright test --project=prod-csp",
16 |     "check:e2e": "tsc -p e2e/tsconfig.json",
17 |     "test:smoke": "node scripts/e2e-smoke.mjs",
18 |     "test:e2e": "node scripts/e2e-platform.mjs",
19 |     "test:e2e:tauri:windows": "cargo build --quiet --target-dir ../../target -p piui-platform --features e2e-harness --bin piui-e2e-job && node scripts/tauri-webview2-e2e-controller.mjs",
20 |     "contract:test": "vitest run src/host-api/composerClient.test.ts src/host-api/types.test.ts src/host-api/workspaceContracts.test.ts src/host-api/runtimeSettings.test.ts src/host-api/workspaceLifecycle.test.ts src/host-api/workspaceClient.test.ts src/host-api/orchestrationClient.test.ts src/features/orchestration/systemFile.test.ts src/host-api/scriptTestClient.test.ts src/host-api/runDebuggingClient.test.ts src/host-api/extensionUiClient.test.ts src/host-api/appUpdateClient.test.ts src/host-api/composerInputsClient.test.ts src/host-api/pluginManifest.test.ts src/host-api/pluginsClient.test.ts src/host-api/pluginBridge.test.ts src/host-api/triggersContracts.test.ts src/host-api/triggerPatterns.test.ts src/host-api/sessionTools.test.ts src/host-api/fusionClient.test.ts",
21 |     "perf:smoke": "node scripts/perf-smoke.mjs",
22 |     "tauri": "tauri"
23 |   },
24 |   "dependencies": {
25 |     "@codemirror/commands": "6.11.1",
26 |     "@codemirror/lang-javascript": "6.2.5",
27 |     "@codemirror/lang-python": "6.2.1",
28 |     "@codemirror/language": "6.12.4",
29 |     "@codemirror/legacy-modes": "6.5.4",
30 |     "@codemirror/state": "6.7.6",
31 |     "@codemirror/view": "6.43.13",
32 |     "@dagrejs/dagre": "3.1.1",
33 |     "@internationalized/date": "^3.12.4",
34 |     "@lezer/highlight": "1.2.4",
35 |     "@lucide/svelte": "1.48.0",
36 |     "@tauri-apps/api": "2.11.1",
37 |     "@xyflow/svelte": "1.7.0",
38 |     "bits-ui": "2.19.3",
39 |     "svelte": "5.57.1"
40 |   },
41 |   "devDependencies": {
42 |     "@axe-core/playwright": "4.13.0",
43 |     "@playwright/test": "1.63.0",
44 |     "@sveltejs/vite-plugin-svelte": "5.1.1",
45 |     "@tauri-apps/cli": "2.11.4",
46 |     "@types/node": "22.15.21",
47 |     "ajv": "^8.20.0",
48 |     "prettier": "3.9.9",
49 |     "prettier-plugin-svelte": "4.1.1",
50 |     "svelte-check": "4.3.1",
51 |     "typescript": "5.9.2",
52 |     "vite": "6.3.5",
53 |     "vitest": "3.2.4"
54 |   }
55 | }
56 | 
```

## D:/Projects/PIUI/Cargo.toml:1–52

```text
1 | [workspace]
2 | members = [
3 |   "apps/desktop/src-tauri",
4 |   "crates/piui-contracts",
5 |   "crates/piui-extensions",
6 |   "crates/piui-index",
7 |   "crates/piui-platform",
8 |   "crates/piui-runtime",
9 |   "crates/piui-orchestration",
10 |   "crates/piui-plugins",
11 |   "crates/piui-nano",
12 | ]
13 | exclude = ["spikes/webview-baseline/src-tauri"]
14 | resolver = "2"
15 | 
16 | [workspace.package]
17 | version = "0.3.0"
18 | edition = "2024"
19 | rust-version = "1.88"
20 | license = "MIT"
21 | authors = ["Nano Desktop contributors"]
22 | description = "A desktop workbench for native agent harnesses and multi-agent pipelines"
23 | keywords = ["pi", "tauri", "desktop", "agent"]
24 | categories = ["development-tools", "gui"]
25 | 
26 | [workspace.dependencies]
27 | chrono = { version = "0.4.42", default-features = false, features = ["clock", "serde", "std"] }
28 | chrono-tz = { version = "0.10.4", default-features = false, features = ["std"] }
29 | ed25519-dalek = { version = "2.1.1", default-features = false, features = ["std"] }
30 | libc = "0.2.189"
31 | serde = { version = "1.0.219", features = ["derive"] }
32 | serde_json = "1.0.143"
33 | sha2 = "0.10.9"
34 | thiserror = "2.0.16"
35 | tokio = { version = "1.47.1", features = ["io-util", "macros", "process", "rt", "sync", "time"] }
36 | uuid = { version = "1.18.1", features = ["v4", "serde"] }
37 | 
38 | # Sixteen units compile the large desktop crate on every core. One unit made
39 | # its code generation a single thread, the longest step of a release build.
40 | [profile.release]
41 | codegen-units = 16
42 | lto = "thin"
43 | strip = "symbols"
44 | 
45 | # Tests and the dev app need line numbers in backtraces, not full debug info:
46 | # it only inflates target/ and slows every link.
47 | [profile.dev]
48 | debug = "line-tables-only"
49 | 
50 | [profile.dev.package."*"]
51 | debug = false
52 | 
```

## D:/Projects/PIUI/apps/desktop/src/host-api/transport.ts:1–37

```text
1 | import { invoke } from '@tauri-apps/api/core';
2 | import { listen } from '@tauri-apps/api/event';
3 | 
4 | /**
5 |  * Single boundary between the WebView and the host. Every typed client calls
6 |  * these two functions instead of importing Tauri directly, so the whole UI can
7 |  * run in a plain browser against the in-memory UI Lab host during development.
8 |  * The UI Lab host is loaded lazily and never reaches the desktop bundle's
9 |  * initial chunk; inside Tauri it is never imported.
10 |  */
11 | export type HostInvoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
12 | export type HostListen = <T>(channel: string, handler: (payload: T) => void) => Promise<() => void>;
13 | 
14 | export interface HostTransport {
15 |   invoke: HostInvoke;
16 |   listen: HostListen;
17 | }
18 | 
19 | export const desktopAvailable = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
20 | 
21 | const desktopTransport: HostTransport = {
22 |   invoke: (command, args) => invoke(command, args),
23 |   listen: async (channel, handler) => listen(channel, (event) => handler(event.payload as never)),
24 | };
25 | 
26 | let labTransport: Promise<HostTransport> | undefined;
27 | function lab(): Promise<HostTransport> {
28 |   labTransport ??= import('./lab/labHost').then((module) => module.createLabHost());
29 |   return labTransport;
30 | }
31 | 
32 | export const hostInvoke: HostInvoke = async (command, args) =>
33 |   desktopAvailable ? desktopTransport.invoke(command, args) : (await lab()).invoke(command, args);
34 | 
35 | export const hostListen: HostListen = async (channel, handler) =>
36 |   desktopAvailable ? desktopTransport.listen(channel, handler) : (await lab()).listen(channel, handler);
37 | 
```

## D:/Projects/PIUI/docs/NANO_DESKTOP.md:1–75

```text
1 | # Nano Desktop
2 | 
3 | How the optional Nano account, the Nano harness and the Nano Cloud window work,
4 | and what each of them may and may not do. Written for engineers working on this
5 | repository. Decisions: ADR-046 (rebrand, frozen identifiers), ADR-047 (the
6 | account and its privacy model), ADR-048 (the Nano harness and the relay),
7 | ADR-049 (the cloud window). Contracts: `contracts/nano-account-v1.ts` (WebView
8 | and host), `contracts/nano-server-v1.ts` (host and server). The server side is
9 | specified in NANO_DESKTOP_API.md (`NANO_DESKTOP_API.md`); a synthetic server for
10 | development lives in `tools/nano-dev-server/`.
11 | 
12 | Nano Desktop is PiUI under a new name. It is still a workbench over native
13 | harnesses (Codex, Claude Code, Pi, Hermes, Prime Agent, ACP agents). It does
14 | not become a model client: Nano adds one more native harness whose models and
15 | limits come from a Nano account.
16 | 
17 | ## 1. Modes of use
18 | 
19 | | Mode | What is true | Network to Nano |
20 | |---|---|---|
21 | | No account (default) | Exactly the workbench of 0.2.x. The `nano` harness is listed as "sign in required" and blocks nothing else. | None. Not even discovery. |
22 | | Signed in, local Nano | Upstream Pi runs on this computer against the Nano modes available to the workspace. The Windows release supplies its own Pi and Node.js. History is Pi JSONL on this disk. | Account, entitlement and usage requests; the prompts of Nano sessions through the relay; audio the user dictates. |
23 | | Nano Cloud window | The user's server agent in the Nano web app, in a separate isolated window. | Whatever the web app does, in its own window and profile. |
24 | 
25 | Local and cloud sessions never merge: no file, history or credential moves
26 | between them, and there is no second chat format. Dictation and the pet avatar
27 | are available in the first two modes; they are features of the account, not of
28 | the harness.
29 | 
30 | ## 2. Components
31 | 
32 | ```
33 | WebView (main window, app origin, CSP connect-src 'self', unchanged)
34 |   Svelte UI: Account settings, sidebar account chip, usage meter, model picker,
35 |   Nano chats. Knows: display name, plan, credits, modes, device names, error
36 |   codes. Never knows: any token, code, key or URL it could open.
37 |         | typed, versioned commands and one event (nano-account-v1)
38 |         v
39 | Rust host (the only holder of Nano credentials, the only caller of Nano)
40 |   account manager   OAuth client, loopback listener, discovery, refresh, state
41 |   credential store  OS credential store (refresh token); memory (access token)
42 |   desktop API client  HTTPS to /api/desktop/v1, issuer-pinned
43 |   relay             127.0.0.1:<ephemeral>, per-session key, injects the token
44 |   existing          scheduler, Fusion broker, harness registry, containment
45 |         | spawn: cleared environment, relay URL + session key
46 |         v
47 | Node bridge  crates/piui-runtime/bridge/pi.mjs in the "nano lane"
48 |         | stdio JSON-RPC, LF framing (unchanged)
49 |         v
50 | Pi (upstream, >= 1.4.0) + nano-guard extension
51 |   provider "nano" -> http://127.0.0.1:<port>/s/<session>/v1
52 |   agent dir: host-owned, private (PI_CODING_AGENT_DIR)
53 | 
54 |         HTTPS, origins pinned to the issuer's site
55 |         v
56 | Nano server: /connect/* (authorization server), /api/desktop/v1/* (desktop API
57 | and gateway facade), then the existing gateway and providers.
58 | 
59 | Cloud window (label nano-cloud): separate WebView, no IPC, own profile.
60 | ```
61 | 
62 | Responsibilities. The WebView presents. The host holds credentials, makes every
63 | Nano request, runs the relay and contains processes. The bridge and Pi own the
64 | agent loop, tools, compaction and history, as for every Pi session. The server
65 | owns identity, entitlements, metering and routing. The host runs no agent loop
66 | and builds no prompt: the relay forwards bytes and enforces policy, which is
67 | what separates it from a provider client (ADR-048).
68 | 
69 | Code map: account state and flows `crates/piui-nano` and
70 | `apps/desktop/src-tauri/src/nano/`; WebView contract `nano-account-v1.ts` and
71 | `apps/desktop/src/host-api/nanoAccountClient.ts` (Lab fake
72 | `host-api/lab/nanoAccountFake.ts`); the lane in `crates/piui-runtime`
73 | (`bridge/pi.mjs`, `bridge/nano-guard.ts`, `src/nano.rs`); presentation metadata
74 | `apps/desktop/src/harness-adapters/nano.ts`.
75 | 
```

## D:/Projects/PIUI/docs/NANO_DESKTOP.md:155–239

```text
155 | ## 5. The Nano harness and the relay
156 | 
157 | `nano` is a built-in harness identity (grammar v3, additive over v2). Its native
158 | runtime is upstream Pi, driven by the Pi bridge in a Nano lane. Windows x64
159 | release builds include a pinned Pi and Node.js, plus ripgrep and fd. The host
160 | extracts and verifies that runtime on first use under the app data directory,
161 | without a download at install or session start. Development builds and other
162 | platforms use an installed upstream Pi at least 1.4.0. Pi JSONL in the host
163 | session directory remains the authoritative history.
164 | 
165 | Lane launch (everything below is enforced by the host before a native start):
166 | 
167 | - A private agent directory under the app data (`PI_CODING_AGENT_DIR`) with a
168 |   host-written `models.json`: one provider `nano`, `api: "openai-completions"`,
169 |   `baseUrl` the relay, `apiKey: "$NANO_RELAY_KEY"`, models `auto|free|fast|smart`
170 |   that the account is entitled to. The user's own `~/.pi`, credentials and
171 |   extensions are never read or changed.
172 | - Pi runs with `--mode rpc --no-approve --offline`, so project-local `.pi`
173 |   resources never load, telemetry and version checks are off, and the child
174 |   environment is cleared to an OS allowlist plus `PI_CODING_AGENT_DIR`,
175 |   `PI_OFFLINE=1`, `PI_SKIP_VERSION_CHECK=1`, `PI_TELEMETRY=0` and
176 |   `NANO_RELAY_KEY`. No Nano credential and no user secret is in that
177 |   environment. `--provider nano --model <mode>` is passed when the start names
178 |   a mode; a reopened or resumed session without one passes neither, and the
179 |   bridge refuses it unless Pi restored a `nano` model.
180 | - The relay key path: the host starts that session's own Nano bridge process
181 |   from the same OS allowlist plus `PIUI_NANO_RELAY_KEY`; the bridge reads the
182 |   variable once, deletes it from its environment and gives the key only to the
183 |   Pi child as `NANO_RELAY_KEY`. The key is never in the `initialize` frame,
184 |   an argument, an event or a log.
185 | - Permission modes: `native` (default; the `nano-guard` extension asks before
186 |   shell commands, `write` and `edit`, shown as approval cards), `read-only` (`--tools
187 |   read,grep,find,ls`), `full-access` (no guard). `workspace-write` is refused
188 |   before launch because Pi has no OS boundary. All of this is an approval
189 |   prompt and a tool list, not a sandbox; the UI says so wherever a mode is
190 |   chosen.
191 | - Nano explicitly loads the bundled BES Deep Mode skill and the
192 |   `/skill-paths` command. On Windows, Nano registers a PowerShell tool using
193 |   Pi's shell operations and the absolute path to the system PowerShell. It
194 |   works on machines without Git Bash. A preload holds the relay key in the
195 |   Pi process so tool subprocesses do not inherit it.
196 | - Unsupported and refused before native execution: thinking levels, speed tiers,
197 |   base-prompt replacement, per-agent tools, skills and MCP servers, the board
198 |   tool, plugin MCP servers, native subagents, the coordinator role, and network
199 |   restriction. See `src/harness-adapters/nano.ts`.
200 | - A Nano session needs: signed in, a selected workspace, `capabilities.gateway`
201 |   and `entitlements.features.localAgent`. Otherwise it fails before launch with
202 |   `NANO_SIGN_IN_REQUIRED` or a typed refusal; there is no fallback to another
203 |   harness. Signed out, existing Nano chats stay readable from their local JSONL.
204 | - Models in catalogs are the account's available modes
205 |   (`WorkspaceModel { id: <mode>, provider: "nano", name }`), host-served from
206 |   entitlements, not native discovery; signed out the list is empty and nothing
207 |   is spawned. Tier, cost hint and lock reason are joined by mode id in the
208 |   picker.
209 | 
210 | Relay request path: Pi sends `POST /s/<session>/v1/chat/completions` (or
211 | `GET .../v1/models`) to `127.0.0.1:<ephemeral>` with `Authorization: Bearer
212 | <relay key>`. The relay checks, in order and before the body is parsed: method
213 | and path allowlist; `Host` equals `127.0.0.1:<port>`; no `Origin` and no
214 | `Sec-Fetch-Site` header (rejects browsers and DNS rebinding); bearer equal to
215 | that session's key in constant time; the session's account generation is still
216 | current (else `nano_sign_in_required`); the plan is loaded; a declared
217 | `Content-Length` within the plan's `maxRequestBytes` (8 MiB when the plan names
218 | none, never more than 64 MiB); a concurrency slot (`maxConcurrentRequests`, 4
219 | by default), taken **before** any body byte is read so parked uploads count
220 | against it; the body read within that size and a 60 s upload deadline (`408`
221 | otherwise, freeing the slot); `model` is an entitled mode; the generation once
222 | more. It then builds the upstream URL from the pinned API base and a fixed
223 | path (never from request content), drops every inbound header except content
224 | type and accept, adds the host's `Authorization`, `X-Nano-Device` and
225 | `X-Nano-Session` (an opaque random per-session id, not a secret), with
226 | `X-Nano-Client` on every Nano request of the host, and streams the answer back
227 | without buffering. A 401 before the first streamed byte triggers one refresh
228 | and one retry, both only within the same account generation, so a sign-out
229 | (or another sign-in) during the retry never replays the request with other
230 | credentials. The session's end (sign-out, expiry, device revocation, a new
231 | sign-in, or its runtime being dropped or failing) cuts its upload, upstream
232 | request and stream at once. Server errors
233 | become OpenAI-shaped bodies with stable codes (`nano_sign_in_required`,
234 | `nano_credits_exhausted`, `nano_mode_locked`, `nano_rate_limited`,
235 | `nano_offline`, `nano_client_too_old`, `nano_request_too_large`,
236 | `nano_upstream_error`) so the bridge classifies by code. Logs hold status and
237 | byte counts only. Sign-out, device revocation, session end and app exit remove
238 | sessions.
239 | 
```

## D:/Projects/PIUI/docs/NANO_DESKTOP.md:259–409

```text
259 | ## 7. Modes, credits and locks
260 | 
261 | Modes: `auto` (the server picks a tier per request), `free`, `fast`, `smart`.
262 | They are promises of a tier, not of a model: the concrete provider model is the
263 | server's decision and the client never names or promises one. Entitlements
264 | (`GET .../entitlements`) give per mode `available`, `lockedReason` (`plan`,
265 | `credits`, `disabled`), a server-localized `costHint`, context window, maximum
266 | output and input kinds; plus the plan, the credit balance and per-device limits.
267 | 
268 | - A locked mode is visible and disabled in the picker with its reason. The
269 |   client never downgrades a mode by itself.
270 | - A paid workspace at zero credits locks the paid modes with `credits`; `free`
271 |   keeps working. A zero balance is `credits-exhausted` and shows a typed block
272 |   in the chat with Top up (opens the billing link in the system browser;
273 |   payment is never in-app) and, when entitled, "Switch this chat to Nano
274 |   Free".
275 | - Balance and cost: the sidebar account chip shows the workspace and a meter
276 |   (low at 10 percent or less). Per-turn cost is the usage delta after the turn
277 |   settles and is labelled approximate. Credits are whole numbers; their money
278 |   value is a server matter.
279 | - A Nano chat composer says "This computer, billed to <workspace>".
280 | - Rate limits: `429` maps to `rate-limited` and `nano_rate_limited`; the
281 |   concurrency cap of the plan applies per device.
282 | 
283 | ## 8. Fusion and pipelines
284 | 
285 | - Fusion: Nano may be the sidekick (executor) of a Claude Code or Codex lead
286 |   under the same rule as Pi (both roles full access). Nano as lead is refused
287 |   (`LeadHarnessUnsupported`): the stock Pi lane has no host tools, and the
288 |   sidekick, board and coordinator tools need native custom tools. See
289 |   follow-ups.
290 | - Pipelines and delegation: a Nano node is a native session on this computer;
291 |   the scheduler has no Nano branch. `authorize_spawn` rules are unchanged:
292 |   Nano-to-Nano with `native` permissions is comparable; any cross-harness
293 |   spawn needs explicit modes on both sides, otherwise it is refused. A node
294 |   with `coordination: true` is refused before launch. Result edges work as for
295 |   Pi, including Codex to Nano and back through verified native history
296 |   references.
297 | - A schedule that contains a Nano node has no spending cap of its own: it runs
298 |   unattended and spends the account's credits, bounded only by the plan's
299 |   limits on the server. A Nano node whose account cannot start a Nano session
300 |   (signed out, no local agent in the plan, no available mode) fails before
301 |   launch with its typed code; a locked mode is refused by the relay on the
302 |   request. The run's `uncertain` semantics are unchanged.
303 | - Portable system files carry only `harness: "nano"`, `modelProvider: "nano"`
304 |   and the mode id: no account, workspace, token or limit.
305 | 
306 | ## 9. Nano Cloud window
307 | 
308 | `nano_cloud_open_v1` opens or focuses a separate window labelled `nano-cloud`
309 | on the Nano web app (`meta.links.cloud`, default `https://hermes.nanoagents.ru/`).
310 | 
311 | - No IPC. No capability lists the window; the command guard is an allowlist
312 |   that accepts only the main window label on the app origin.
313 | - Opens only for a signed-in account whose plan includes the cloud
314 |   (`sign-in-required` otherwise, `feature-unavailable` when the plan lacks it),
315 |   checked before focusing, after the server call and once more after the
316 |   window exists.
317 | - Its own WebView2 data directory under app local data. The window closes and
318 |   the directory is cleared on every entry into `signed-out` or `expired` and on
319 |   every account generation change (sign-out, expiry, a new sign-in); `signed-in`
320 |   and `offline` keep it. Cookies are session-only.
321 | - Navigation allowlist: https Nano hosts (the issuer's site and workspace
322 |   hosts; the dev issuer host in development). Every other link opens in the
323 |   system browser; no new windows; downloads are disabled for now (the host
324 |   cancels every one).
325 | - Sign-in still happens in the system browser (RFC 8252). When the server offers
326 |   `cloud/launch`, the host asks for a one-time, device-bound URL and navigates
327 |   the window to it, so the web app starts a session without a second sign-in; a
328 |   revoked device ends that session. Until then the user signs in on the web page
329 |   itself.
330 | - A separate window, not an iframe: the server forbids framing and an iframe
331 |   would share the app origin.
332 | - Realtime voice and the talking portrait are features of this window; local
333 |   Nano has neither.
334 | 
335 | ## 10. Pet avatar and dictation
336 | 
337 | - Pet avatar: a Svelte component that steps a WebP sprite atlas by session
338 |   state (idle, think, work, wait, done, error). A `nano` look is bundled;
339 |   further looks, when the server offers them, are downloaded by the host, with
340 |   hash, size and type checked, and cached. Reduced motion shows a still frame.
341 |   It is decoration: nothing depends on it, and it makes no request while signed
342 |   out.
343 | - Dictation: a composer feature that works for every harness. The WebView
344 |   records with `MediaRecorder` (push-to-talk, at most five minutes, visible
345 |   recording state) and sends the bytes to the host (`nano_dictation_v1`); the
346 |   host posts them to `media/dictation` and returns text for the composer. The
347 |   WebView makes no network request, so the CSP is unchanged. The recording
348 |   stays in memory for one retry and is never written to disk. Available only
349 |   when `capabilities.dictation` and `features.dictation` are both true.
350 |   WebView2's own microphone prompt applies; whether the host can answer it is
351 |   unverified.
352 | 
353 | ## 11. Safe mode
354 | 
355 | Safe mode makes no Nano network call: no discovery, no refresh, no relay, no
356 | dictation, no cloud window; the `nano` harness refuses with `SAFE_MODE`. The
357 | account status is read from local data and local sign-out is allowed (it
358 | forgets the credential without a network call). Every other command of
359 | `nano-account-v1` answers `safe-mode`. The generic fallback for Nano chats
360 | (Pi's projection) is unchanged.
361 | 
362 | ## 12. Threat model
363 | 
364 | The Nano agent runs as the user; this is not a sandbox and the UI never says
365 | otherwise.
366 | 
367 | | Threat | Mitigation | Residual |
368 | |---|---|---|
369 | | Local malware running as the user | Credential store, not a file; short access tokens; rotation with reuse detection; device revocation; no secret in any environment the agent sees | Malware as the user can read user files and use the host's open session or steal a refresh token until the genuine client next refreshes; the credential store stops other users and offline theft, not same-user code |
370 | | Other local processes hitting the relay | 256-bit per-session key checked in constant time before parsing; `Host` and `Origin` checks; loopback only; fixed paths; request size, concurrency and upload-time limits | A same-user process that reads the agent's environment can use the relay, and spend the account's credits, until the session ends |
371 | | Browser drive-by to the relay or the loopback callback | Relay refuses any `Origin` or `Sec-Fetch-Site` and any non-loopback `Host`; no CORS; the callback accepts one request with a matching `state` and `iss`, then closes | None practical; a hostile page cannot read the answers |
372 | | Prompt-injected agent exfiltrates credentials | Nothing exfiltratable: the relay key is local and per session, the environment is cleared, the agent directory is private | It can read the user files it is allowed to reach and approved commands do what they say |
373 | | Authorization code interception | Loopback redirect on an ephemeral port, PKCE S256, `state`, `iss`, one-shot listener, no custom scheme | None practical |
374 | | Stolen refresh token | Rotation with reuse detection revokes the whole device; new-device e-mail; device list | Use until the genuine client refreshes |
375 | | Revoked device | Server revokes the family and access tokens within seconds; the client turns `device_revoked` into state `expired`, closes relay sessions and clears the cloud profile | A running agent loses its model on the next request |
376 | | Server compromise or hostile server response | TLS, issuer pin, same-site endpoint check, bounded bodies and time, `minClientVersion` kill switch, local histories never uploaded | A compromised Nano server sees the prompts the user sends to it |
377 | | Script in the WebView (model output, plugin panel) | No token in the WebView; CSP blocks network; typed commands; guard allowlist | UI spoofing inside the app |
378 | | Cost exhaustion (unattended schedules, farming) | The server's plan limits: credit balance, locked modes, per-device limits. The relay's own limits are the entitled-mode check, request size, concurrency, an upload deadline and the account generation | The relay has no spending budget per session or per schedule. Spending is bounded only by the account's plan limits on the server, and a scheduled Nano step spends unattended |
379 | 
380 | Non-goals: OS isolation of the agent (Pi has none and Windows containment only
381 | ends process trees), protection against malware running as the user, hiding
382 | file contents the agent legitimately reads from the model request, a spending
383 | budget in the relay or the scheduler, an independent proof of Nano's
384 | server-side limits.
385 | 
386 | ## 13. Limitations and follow-ups
387 | 
388 | - The Windows x64 build embeds the runtime archive and its file manifest.
389 |   Verification rejects incomplete or changed contents before starting Nano.
390 |   Other platforms still resolve a separately installed Pi and Node.js.
391 | - Nano as the lead of Fusion, as a coordinator and with the board tool needs
392 |   host tools in the Pi lane (native custom tool registration calling a
393 |   bridge-owned loopback endpoint). Refused until then.
394 | - An image generation tool (a Nano package tool through the relay to a
395 |   `media/images` endpoint) needs the server endpoint.
396 | - A native cloud chat client (chat only, over a versioned `/api/desktop/v1`
397 |   session API) may follow; until then Cloud is the web app in its window.
398 | - Device-code sign-in (RFC 8628) when the loopback cannot complete; offered only
399 |   if `meta` advertises it.
400 | - Local realtime voice and the talking portrait are cloud-only; DPoP-bound
401 |   tokens and a non-exportable device key are a later hardening step.
402 | - Releases are unsigned previews until a signing certificate exists; signing
403 |   becomes mandatory before the installer is offered on a website.
404 | - Only Windows has verified process containment and credential storage; no
405 |   claim is made for macOS or Linux.
406 | - Downloads in the cloud window are cancelled; a host save dialog is a later
407 |   step.
408 | - Evidence so far is synthetic (the dev server and fixtures). Real-provider
409 |   behavior is reported separately once the production server ships the API.
```

## D:/Projects/PIUI/docs/10_ADR.md:1596–1715

```text
1596 | ## ADR-050 — Nano connector leases: the Nano account as a model group in other harnesses
1597 | 
1598 | **Status:** Proposed 2026-11-12. Additive to ADR-048: the Pi-lane relay
1599 | session, its `/v1` and `/s/<id>/v1` paths and the `PIUI_NANO_RELAY_KEY` ->
1600 | `NANO_RELAY_KEY` key path are unchanged. Pilot scope: the OpenCode ACP
1601 | harness, one lease per harness session.
1602 | 
1603 | **Context:** a signed-in user wants the Nano modes offered as a separate model
1604 | group inside each compatible harness, not only in the Nano lane. OpenCode
1605 | over ACP can use an OpenAI Chat Completions provider at a configurable base
1606 | URL with a bearer key. Handing it the Pi-lane relay key would widen the one
1607 | documented exception for that key (AGENTS.md) and let one key serve two
1608 | paths; handing it the access token or a gateway key is the token export that
1609 | ADR-047 and ADR-048 reject.
1610 | 
1611 | **Decision:**
1612 | - The relay gains a second, separate key kind, the *connector lease*
1613 |   (`ConnectorLease`, key type `ConnectorKey`). The host issues it with
1614 |   `Relay::register_connector(harness, session_id, dialect, generation)`. It is
1615 |   bound to a typed harness (`ConnectorHarness::OpenCodeAcp`, the only value),
1616 |   the harness session id (one live lease per harness session), a typed
1617 |   dialect (`ConnectorDialect::ChatCompletions`, the only value) and the
1618 |   account generation the launch was gated on. An ended generation, a session
1619 |   that already holds a live lease or an empty session id (or one with a
1620 |   control character) registers nothing, with a typed `ConnectorLeaseError`.
1621 | - Same listener, separate namespace: `POST /c/<id>/v1/chat/completions` and
1622 |   `GET /c/<id>/v1/models`, the fixed allowlist of the Chat Completions dialect.
1623 |   The relay adds no other route, dialect or protocol translation.
1624 | - The namespaces share no key. A lease key is refused (a bare 401) on the
1625 |   shared `/v1`, on every `/s/<id>/v1` and on every other lease's
1626 |   `/c/<id>/v1`; a relay-session key is refused on every `/c/<id>/v1`. The key
1627 |   is compared in constant time with the one lease of the requested namespace
1628 |   before the body is read. A retired lease key answers
1629 |   `nano_sign_in_required` only on its own `/c/<id>/v1`.
1630 | - After the key check a lease request takes the existing relay path
1631 |   unchanged: `Host`, `Origin` and `Sec-Fetch-*` checks, account
1632 |   availability, entitled modes (`/models` lists only available modes; any
1633 |   other model, including a provider model name, answers `nano_mode_locked`
1634 |   before anything goes upstream), the entitlement size and concurrency caps
1635 |   shared with relay sessions (no new caps), the upload deadline, the upstream
1636 |   URL built only from the pinned issuer (`.../gateway/v1/chat/completions`)
1637 |   with the host's access token and the existing diagnostics headers (the
1638 |   device id and an opaque per-lease `ses_` tag), and the unbuffered native
1639 |   SSE answer.
1640 | - Revocation: dropping the lease or calling `revoke()` removes its key and
1641 |   cuts its upload, upstream request and stream. The end of its generation
1642 |   (sign-out, expiry, device revocation, a new sign-in) and
1643 |   `Relay::close_all_sessions` retire it the same way. A relay session and a
1644 |   lease end independently, and a later generation can lease the same harness
1645 |   session again under a new number and key.
1646 | - Secrets: the lease gives the host only its base URL
1647 |   (`http://127.0.0.1:<port>/c/<id>/v1`) and a typed `ConnectorKey` (redacted
1648 |   `Debug`, no `Display`, `Clone` or serialization). No new upstream credential
1649 |   exists; the access and refresh tokens never leave the host. The key has no
1650 |   value off this machine and no authority beyond its namespace of the relay.
1651 | - Delivery is fixed only by the amendment below (the OpenCode pilot) and by
1652 |   AGENTS.md beside the relay-key exception. No other code may pass a
1653 |   `ConnectorKey` anywhere. It never reaches the WebView, an IPC payload or
1654 |   event, a bridge frame, a file, a log, a test snapshot, the Lab or an
1655 |   exported system file.
1656 | 
1657 | **Rejected:** reusing the relay-session key (it widens the Pi-only key path
1658 | and its namespaces); accepting lease keys on the shared `/v1` (a key would
1659 | then serve every session); a second listener (another port to police, for no
1660 | gain); giving the harness an access token or gateway key (exportable and
1661 | spendable elsewhere); translating other protocols (Responses, Anthropic
1662 | Messages) in the relay (that is prompt shaping, not forwarding); caps per
1663 | connector (the account's entitlement caps already bound the relay).
1664 | 
1665 | **Consequences:** the first part of this ADR is the foundational capability:
1666 | `crates/piui-nano/src/relay.rs` and its synthetic tests (cross-namespace use,
1667 | model scope, revoke/drop/sign-out/new generation, the shared cap, the fixed
1668 | upstream request and streaming). The evidence is synthetic (`FakeNano`), not
1669 | real-provider evidence.
1670 | 
1671 | ### Amendment 2026-11-12: host wiring for OpenCode (still Proposed)
1672 | 
1673 | **Source and identity.** The model source is part of a model's identity and
1674 | reuses the existing `WorkspaceModel.provider` field with the Nano lane's value
1675 | `nano`; no contract version changes (`PersistedSession.model`, `WorkspaceModel`,
1676 | `harness_models_v19`). An ACP agent's own models never carry that provider
1677 | (the bridge drops a native group named `nano`), so a session is on the Nano
1678 | source exactly when its requested or recorded model has provider `nano`. Only
1679 | the shipped, trusted `opencode` entry has a Nano source
1680 | (`AcpAgents::supports_nano_source`: its id and `AgentSource::BuiltIn`); a stored
1681 | or plugin descriptor with that id is refused (`NanoSourceUnavailable`) and never
1682 | receives a key. There is no custom descriptor.
1683 | 
1684 | **Delivery path (the exception recorded in AGENTS.md).** host
1685 | (`NanoHost::launch_acp_source`: one connector lease per PiUI session, gated on
1686 | the account generation and the Nano launch gate) -> `OPENCODE_CONFIG_CONTENT` in
1687 | the environment of that session's own ACP bridge process -> the OpenCode child
1688 | (the bridge removes the variable from its own environment after spawning). It is
1689 | never in the `initialize` frame or another bridge frame, argv, a file, an IPC
1690 | payload, a log or a catalog cache. The descriptor's pass-through names (API
1691 | keys, proxies, a configuration path) are not passed on this source, and the
1692 | agent's `XDG_*` folders are a host-owned private folder, so the user's own
1693 | OpenCode configuration, credentials and history are neither read nor written
1694 | and no global file is modified. The configuration enables only the `nano`
1695 | provider with the entitled modes at read time, keeps OpenCode asking before
1696 | shell commands and edits, and the bridge exposes only those modes.
1697 | 
1698 | **Reach of the key.** The pilot requires the verified Windows OpenCode 1.19.4
1699 | shell hook. The host supplies one bundled plugin and checks its startup
1700 | marker before the session can accept a prompt. Its `shell.env` hook clears the
1701 | provider configuration variable for shell subprocesses. The host disables
1702 | project configuration, other plugins, MCP, LSP and formatters on this source.
1703 | The local lease is scoped to its namespace and the account's entitled modes.
1704 | It ends when the session ends, the account signs out, or a new sign-in starts.
1705 | 
1706 | **Lifecycle.** A start or reopen on the Nano source passes the Nano launch gate
1707 | or fails with `NANO_SIGN_IN_REQUIRED`; it never starts natively. A reopened
1708 | session is started with its recorded Nano mode and fails if OpenCode does not
1709 | report it (`invalid-model`). Changing between the sources inside a session is
1710 | refused (`INVALID_ARGUMENT`); the other source needs a new session. Sign-out
1711 | retires the lease, which cuts its streams, and drops the group from the next
1712 | catalog. The catalog adds the account's current modes as a group only while a
1713 | Nano session could start; those rows are never kept in the agent's remembered
1714 | models or in the WebView's catalog snapshots.
1715 | 
```

## D:/Projects/PIUI/docs/PLUGINS.md:1–30

```text
1 | # PiUI plugins
2 | 
3 | Plugins add commands, chat panels, settings, themes, pipeline templates,
4 | pipeline node types, ACP agents, status-bar items, keyboard shortcuts, chat
5 | renderers and MCP tool servers to PiUI. This guide is for plugin authors;
6 | the design and its limits are ADR-032 (`docs/10_ADR.md`), and the normative
7 | contracts are in `contracts/`:
8 | 
9 | | Contract | What it defines |
10 | |---|---|
11 | | `piui-plugin-v2.schema.json`, `piui-plugin-v2.ts` | The `piui-plugin.json` manifest, version 2 (current) |
12 | | `piui-plugin-v1.schema.json`, `piui-plugin-v1.ts` | Manifest version 1, still accepted unchanged |
13 | | `plugin-backend-v1.ts` | JSON-RPC between PiUI and a plugin backend |
14 | | `plugin-panel-v1.ts` | `postMessage` bridge between PiUI and a panel |
15 | | `plugins-v1.ts` | What Settings → Plugins and the other screens receive from the host |
16 | 
17 | **A plugin is not a sandbox.** A backend runs on your computer as trusted
18 | code. PiUI shows every permission before install, starts only the exact
19 | command line it shows, contains the whole process tree, passes no API keys or
20 | tokens, stops the backend when the plugin is disabled, removed or PiUI quits,
21 | and starts it under Node's permission model so it reaches only its own files,
22 | its data folder and — when it asks — the project folder it works in (see
23 | [Backend limits](#backend-limits)). Node documents that model as a guard
24 | against mistakes, not against deliberately malicious code. Panels are
25 | different: they run isolated (see [Panels](#panels)).
26 | 
27 | ## Quick start
28 | 
29 | ```bash
30 | pnpm create-plugin ../my-plugin --id acme.my-plugin --panel   # a manifest, a backend and a panel
```

## D:/Projects/PIUI/docs/PLUGINS.md:94–137

```text
94 | | Field | Rules |
95 | |---|---|
96 | | `schemaVersion` | `2` (current) or `1`. Version 1 manifests keep working unchanged but cannot use `ui.status`, `ui.renderer`, `mcp.tools`, `statusItems`, `keybindings`, `renderers` or `mcpServers`. |
97 | | `id` | Lowercase segments of letters, digits and inner hyphens joined by dots (`acme.word-count`), at most 100 characters. It never changes between versions. |
98 | | `name`, `publisher` | 1–64 characters, no control characters |
99 | | `version` | `MAJOR.MINOR.PATCH` with an optional pre-release |
100 | | `engines.piui` | Space-separated comparators that must all match: `>=`, `>`, `<=`, `<`, `=`, `^`, `~` |
101 | | `permissions` | See below. A contribution without its permission is an error. |
102 | | `backend.entry`, `ui.entry` | A file inside the package, forward slashes, no `.` or `..` |
103 | | `contributes` | `commands`, `settings`, `panels`, `themes`, `templates`, `nodeTypes`, `acpAgents`; version 2 adds `statusItems`, `keybindings`, `renderers`, `mcpServers` |
104 | 
105 | Unknown fields are errors, never ignored. The `$schema` field may point at
106 | `piui-plugin-v2.schema.json` (or `piui-plugin-v1.schema.json`) for editor
107 | completion.
108 | 
109 | ### Permissions
110 | 
111 | | Permission | Allows | Enforced by PiUI |
112 | |---|---|---|
113 | | `commands` | Commands in Ctrl+K and above the message box | Yes |
114 | | `ui.panel` | Panels in the chat details | Yes (panels without it are not shown) |
115 | | `ui.settings` | A settings form; panels may read and store the values | Yes |
116 | | `ui.status` | Status-bar items (version 2) | Yes (items without it are not shown and cannot run commands) |
117 | | `ui.renderer` | Chat renderers (version 2); the renderer sees the output of the tools it names | Yes |
118 | | `node.run` | Pipeline node types | Yes |
119 | | `acp.agents` | ACP agents in Settings → Harnesses | Yes |
120 | | `mcp.tools` | MCP tool servers (version 2), offered to new chats once the person turns them on | Yes |
121 | | `chat.read` | The open chat's id and title (never its messages) | Yes |
122 | | `notifications` | Short notices from a panel | Yes |
123 | | `project.read` | The backend receives the chat's or run's project path and may read that folder | Yes, by Node's permission model |
124 | | `project.write` | The same path; the backend may also change files in it | Yes, by Node's permission model |
125 | | `network` | The backend may use the network | When the Node.js in use has `--allow-net` |
126 | 
127 | Without `project.read`/`project.write` a backend cannot open project
128 | folders; without `network` its network access is blocked when Node.js can
129 | block it, and the review says so when it cannot. Ask only for what you need.
130 | 
131 | ## Contributions
132 | 
133 | ### Commands
134 | 
135 | ```json
136 | { "id": "count", "title": "Count words", "description": "…", "surfaces": ["palette", "composer"] }
137 | { "id": "thanks", "title": "Thank the agent", "surfaces": ["composer"], "insertText": "Thanks!" }
```

## D:/Projects/PIUI/docs/PLUGINS.md:256–271

```text
256 | ### Themes
257 | 
258 | ```json
259 | { "id": "midnight", "label": "Midnight", "appearance": "dark", "tokens": { "bg": "#0f1420", "text": "#e6ecf5" } }
260 | ```
261 | 
262 | Only the color tokens listed in `PLUGIN_THEME_TOKENS`
263 | (`contracts/piui-plugin-v1.ts`) can be set, with `#rgb`, `#rgba`,
264 | `#rrggbb`, `#rrggbbaa`, `rgb()` or `rgba()` values. When a theme sets both colors of
265 | one of the pairs text/bg, text/surface-1, text-muted/bg, action-ink/action
266 | or accent-ink/accent, they must keep a contrast of at least 4.5:1. A theme
267 | is chosen in Settings → General and applies only while PiUI shows its
268 | appearance; Light, Dark and System always win.
269 | 
270 | ### Pipeline templates
271 | 
```

## D:/Projects/PIUI/apps/desktop/src/app/plugins/pluginTheme.svelte.ts:1–52

```text
1 | import { PLUGIN_THEME_TOKENS } from '../../../../../contracts/piui-plugin-v1';
2 | import type { PluginThemeV1 } from '../../../../../contracts/plugins-v1';
3 | import { currentAppearance } from '../../host-api/pluginBridge';
4 | import { parseColor } from '../../host-api/pluginColor';
5 | import { pluginRegistry } from './pluginRegistry.svelte';
6 | 
7 | /**
8 |  * Plugin themes (ADR-032): validated color tokens applied as `--piui-*`
9 |  * custom properties on the root element (CSSOM, allowed by the app CSP).
10 |  * A theme applies only while PiUI shows its appearance, so choosing Light,
11 |  * Dark or System always wins, and safe mode (no active plugin) applies none.
12 |  * Started after first paint.
13 |  */
14 | const applied = new Set<string>();
15 | 
16 | export function applyPluginTheme(theme: PluginThemeV1 | undefined, root: HTMLElement): void {
17 |   for (const name of applied) root.style.removeProperty(name);
18 |   applied.clear();
19 |   delete root.dataset.pluginTheme;
20 |   if (theme === undefined) return;
21 |   for (const [token, value] of Object.entries(theme.tokens)) {
22 |     // The host validated the theme; check again before touching the document.
23 |     if (!(PLUGIN_THEME_TOKENS as readonly string[]).includes(token) || parseColor(value) === undefined) continue;
24 |     const name = `--piui-${token}`;
25 |     root.style.setProperty(name, value);
26 |     applied.add(name);
27 |   }
28 |   root.dataset.pluginTheme = theme.id;
29 | }
30 | 
31 | let started = false;
32 | 
33 | export function startPluginTheme(): void {
34 |   if (started || typeof document === 'undefined' || typeof window === 'undefined') return;
35 |   started = true;
36 |   const root = document.documentElement;
37 |   const media = window.matchMedia('(prefers-color-scheme: dark)');
38 |   let appearance = $state(currentAppearance(root, media.matches));
39 |   const update = () => {
40 |     appearance = currentAppearance(root, media.matches);
41 |   };
42 |   new MutationObserver(update).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
43 |   media.addEventListener('change', update);
44 |   $effect.root(() => {
45 |     $effect(() => {
46 |       const theme = pluginRegistry.activeTheme();
47 |       applyPluginTheme(theme !== undefined && theme.appearance === appearance ? theme : undefined, root);
48 |     });
49 |   });
50 |   void pluginRegistry.start();
51 | }
52 | 
```

## D:/Projects/PIUI/apps/desktop/src/app/nano/NanoPet.svelte:1–66

```text
1 | <script lang="ts">
2 |   import { clipFor, NANO_PET_ATLAS, type NanoPetState } from './nanoPet';
3 | 
4 |   interface Props {
5 |     state?: NanoPetState;
6 |     /** Width of one cell in pixels; the height follows the atlas cell (96x104). */
7 |     size?: number;
8 |   }
9 |   let { state = 'idle', size = 32 }: Props = $props();
10 | 
11 |   const clip = $derived(clipFor(state));
12 | </script>
13 | 
14 | <!--
15 |   The pet is decoration: the chat's status already says what the agent does.
16 |   Pure CSS sprite: the row is the state, steps() walks its frames, and
17 |   reduced motion keeps the first frame. Custom properties are set through the
18 |   CSSOM (style: directives), which the desktop CSP allows.
19 | -->
20 | <span
21 |   class="pet"
22 |   class:pet--idle={state === 'idle'}
23 |   aria-hidden="true"
24 |   data-state={state}
25 |   style:--pet-size={size}
26 |   style:--pet-row={clip.row}
27 |   style:--pet-frames={clip.frames}
28 |   style:--pet-ms={clip.ms}
29 |   style:--pet-repeat={clip.repeat ?? 'infinite'}
30 |   style:--pet-columns={NANO_PET_ATLAS.columns}
31 |   style:--pet-rows={NANO_PET_ATLAS.rows}
32 | ></span>
33 | 
34 | <style>
35 |   .pet {
36 |     --cell-w: calc(var(--pet-size) * 1px);
37 |     --cell-h: calc(var(--pet-size) * 1px * 104 / 96);
38 |     display: inline-block;
39 |     flex: none;
40 |     width: var(--cell-w);
41 |     height: var(--cell-h);
42 |     background-image: url('../../assets/nano/atlas.small.webp');
43 |     background-repeat: no-repeat;
44 |     background-size: calc(var(--cell-w) * var(--pet-columns)) calc(var(--cell-h) * var(--pet-rows));
45 |     background-position: 0 calc(var(--cell-h) * var(--pet-row) * -1);
46 |     pointer-events: none;
47 |     user-select: none;
48 |     animation: pet-run calc(var(--pet-frames) * var(--pet-ms) * 1ms) steps(var(--pet-frames)) var(--pet-repeat);
49 |   }
50 |   @keyframes pet-run {
51 |     from {
52 |       background-position-x: 0;
53 |     }
54 |     to {
55 |       background-position-x: calc(var(--cell-w) * var(--pet-frames) * -1);
56 |     }
57 |   }
58 |   /*
59 |     Rest breathes on the open-eyed frames (0 1 3 4 5) and blinks once (frame 2)
60 |     every six seconds; walking the row would blink on every lap.
61 |   */
62 |   .pet--idle {
63 |     animation: pet-rest 6s steps(1, end) infinite;
64 |   }
65 |   @keyframes pet-rest {
66 |     0% {
```

## D:/Projects/PIUI/apps/desktop/src/app/nano/nanoPet.ts:1–55

```text
1 | import type { SessionStatus } from '../../../../../contracts/workspace-v15';
2 | 
3 | /**
4 |  * The Nano pet's small sprite atlas (`assets/nano/atlas.small.webp`, 768x936):
5 |  * 8 columns by 9 rows of 96x104 cells. Every row is one state; a row holds
6 |  * that many frames. Copied from the NanoAgent web app's `pets/nano/atlas.small.webp`
7 |  * together with the clip table of its `hermes-pets.js` (frame counts, frame
8 |  * durations, repeats), which is the atlas descriptor: the atlas has no JSON of its own.
9 |  */
10 | export const NANO_PET_ATLAS = { columns: 8, rows: 9, cellWidth: 96, cellHeight: 104 } as const;
11 | 
12 | export const NANO_PET_STATES = ['idle', 'think', 'work', 'wait', 'done', 'error', 'wave', 'sleep', 'talk'] as const;
13 | export type NanoPetState = (typeof NANO_PET_STATES)[number];
14 | 
15 | export interface NanoPetClip {
16 |   /** Row of the atlas. */
17 |   readonly row: number;
18 |   /** Frames in the row (from column 0). */
19 |   readonly frames: number;
20 |   /** Milliseconds per frame. */
21 |   readonly ms: number;
22 |   /** Times a one-shot plays before the pet returns to its first frame; absent loops. */
23 |   readonly repeat?: number;
24 | }
25 | 
26 | export const NANO_PET_CLIPS: Readonly<Record<NanoPetState, NanoPetClip>> = {
27 |   idle: { row: 0, frames: 6, ms: 180 },
28 |   think: { row: 1, frames: 6, ms: 150 },
29 |   work: { row: 2, frames: 6, ms: 120 },
30 |   wait: { row: 3, frames: 6, ms: 150 },
31 |   done: { row: 4, frames: 5, ms: 140, repeat: 2 },
32 |   error: { row: 5, frames: 8, ms: 140, repeat: 1 },
33 |   wave: { row: 6, frames: 4, ms: 140, repeat: 3 },
34 |   sleep: { row: 7, frames: 6, ms: 400 },
35 |   talk: { row: 8, frames: 4, ms: 110 },
36 | };
37 | 
38 | /** An unknown state is a calm pet. */
39 | export function clipFor(state: string): NanoPetClip {
40 |   return Object.hasOwn(NANO_PET_CLIPS, state) ? NANO_PET_CLIPS[state as NanoPetState] : NANO_PET_CLIPS.idle;
41 | }
42 | 
43 | /** Atlas row of a state, 0-based. */
44 | export function rowFor(state: string): number {
45 |   return clipFor(state).row;
46 | }
47 | 
48 | /** The block facts the pet reads; a subset of the desktop timeline block. */
49 | export interface PetBlock {
50 |   readonly kind: string;
51 |   readonly status: string;
52 | }
53 | 
54 | export interface PetActivity {
55 |   readonly status: SessionStatus;
```

## D:/Projects/PIUI/apps/desktop/src/app/shell/ChatView.svelte:170–184

```text
170 |         {#if boardProject}
171 |           <ActiveCardChip workspaceId={boardProject} sessionId={session.id} harness={session.harness} {notices} />
172 |         {/if}
173 |         {#if fusion?.role === 'lead'}
174 |           {#key session.id}<FusionBadge leadSessionId={session.id} />{/key}
175 |         {:else if fusion?.role === 'sidekick'}
176 |           <SidekickOfBadge leadSessionId={fusion.leadSessionId} />
177 |         {/if}
178 |         <div class="chat__actions">
179 |           {#if session.harness === 'nano' && snapshot}
180 |             <NanoPetStatus status={session.status} approvals={snapshot.approvals.length} blocks={snapshot.blocks} />
181 |           {/if}
182 |           {#if running && !composerStops}
183 |             <!-- Fusion stops through the broker: a lead stops the pair, a sidekick stops its round (the store routes it). -->
184 |             <Button
```

## D:/Projects/PIUI/apps/desktop/src/app/nano/nanoView.ts:1–13

```text
1 | import type { NanoAccountStatusV1, NanoCreditsV1, NanoModeLockV1, NanoModeTierV1, NanoModeV1 } from '../../host-api/nanoAccountClient';
2 | 
3 | /**
4 |  * Harnesses other than `nano` whose model catalog carries the account's Nano modes as
5 |  * a separate group (provider `nano`): the agents with a Nano model source. The host
6 |  * builds that group from the entitlements on every request, so it follows the account
7 |  * like the Nano catalog does and is never remembered across sessions.
8 |  */
9 | export const NANO_SOURCE_HARNESSES: readonly string[] = ['acp:opencode'];
10 | 
11 | /** English source strings; the views translate them through the locale catalog. */
12 | export const NANO_LOCK_COPY: Readonly<Record<NanoModeLockV1, string>> = {
13 |   plan: 'Not in your plan',
```

## D:/Projects/PIUI/docs/UI_STYLE.md:1–52

```text
1 | # PiUI interface rules
2 | 
3 | PiUI is a focused desktop workbench. Use charcoal surfaces, restrained burgundy
4 | actions and warm neutral text. Keep the graph and conversation as the main
5 | content. These rules apply to chat, systems, library, settings and dialogs.
6 | 
7 | Visual direction (2026-09-28): "Chaos", inspired by Shadow the Hedgehog. Black
8 | and graphite bodies, crimson energy streaks, inhibitor-ring gold, a rare emerald
9 | spark; sharp slanted shapes (parallelogram bars, blade markers, speed streaks)
10 | instead of soft pills. Use the `--piui-chaos-*` tokens for emphasis only:
11 | gauges, the current selection, a popover's top streak. Text surfaces stay calm
12 | and readable; one energetic accent per surface, never a screen of glow.
13 | 
14 | - Use `styles/tokens.css` for colors, typography, spacing and radii. The existing
15 |   13px UI base, 4px spacing unit, 6px control radius and 10/16px surface radii are
16 |   the shared scale. Larger text is for conversation reading and page titles.
17 |   Do not add another font, palette or component framework per screen.
18 | - Reserve solid burgundy for the primary action. Use a quiet tinted surface for
19 |   selection; hover, selection and keyboard focus remain distinguishable.
20 |   Gradients and glow belong to chaos accents (a lit gauge, the current item),
21 |   not to backgrounds of whole panels. Avoid oversized cards and heavy outlines.
22 | - Keep controls compact and labels close to fields. Grow writing areas, not
23 |   every control. Task editing has a large area and a focused modal. Panels
24 |   resize with pointer or keyboard and remember widths.
25 | - Show one contextual inspector. Chat details belong to chats; agent settings
26 |   belong to the selected graph node. Do not stack unrelated inspectors.
27 | - Projects have folder icons, consistent rows, hover and selection. Chats use
28 |   a conversation icon. Remove duplicate captions and status noise.
29 | - Use explicit labels: Library, Instructions, Input, Permissions, Resources.
30 |   Do not hide the only configuration path behind Advanced. Secondary details
31 |   can use named sections in the same editor.
32 | - Options come from native catalogs. Select model is a placeholder, not a valid
33 |   choice. Set both text and background for native options in every theme.
34 | - Unsupported resources are visibly read-only. Errors are local and preserve
35 |   drafts. Do not render internal transport events as repeated chat messages.
36 | - Visible UI copy belongs in the locale catalog, English by default with Russian
37 |   support. Do not translate model IDs, prompts, history or user names.
38 | - Keep visible focus, labels, keyboard access and modal focus return. Respect
39 |   reduced motion. Hover cannot be the only way to discover an action.
40 | 
41 | Verify flows in the native WebView at the user's scale: dropdown contrast,
42 | scrolling, resizing, keyboard access and saved-state restoration. A screenshot
43 | does not prove that a setting reaches the harness.
44 | 
45 | ## Execution workbench
46 | 
47 | Use dependency levels for graph layout and group parallel work in the same column.
48 | Selection never follows streaming events automatically. Show details only for the
49 | selected agent; native history is loaded on selection without reopening execution.
50 | Keep the inspector resizable by pointer and keyboard, with persisted width.
51 | Attempts are explicitly selectable; old inputs remain in their native conversation.
52 | Use native token counters with an unavailable dash, including for incomplete totals.
```

## D:/Projects/PIUI/crates/piui-orchestration/Cargo.toml:1–18

```text
1 | [package]
2 | name = "piui-orchestration"
3 | version.workspace = true
4 | edition.workspace = true
5 | rust-version.workspace = true
6 | license.workspace = true
7 | authors.workspace = true
8 | description = "Harness-neutral orchestration policy and deterministic run coordination for PiUI"
9 | 
10 | [dependencies]
11 | piui-contracts = { path = "../piui-contracts" }
12 | serde.workspace = true
13 | serde_json.workspace = true
14 | thiserror.workspace = true
15 | 
16 | [lints.rust]
17 | unsafe_code = "forbid"
18 | 
```

## D:/Projects/NanoAgentProject/NanoAgentProject.HermesWebApp/NanoAgentProject.HermesWebApp.csproj:1–41

```text
1 | <Project Sdk="Microsoft.NET.Sdk.BlazorWebAssembly">
2 | 
3 |   <PropertyGroup>
4 |     <TargetFramework>net10.0</TargetFramework>
5 |     <Nullable>enable</Nullable>
6 |     <ImplicitUsings>enable</ImplicitUsings>
7 |     <OverrideHtmlAssetPlaceholders>true</OverrideHtmlAssetPlaceholders>
8 |   </PropertyGroup>
9 | 
10 |   <ItemGroup>
11 |     <PackageReference Include="Markdig" Version="1.3.2" />
12 |     <PackageReference Include="Microsoft.AspNetCore.Components.WebAssembly" Version="10.0.14" />
13 |     <PackageReference Include="Microsoft.AspNetCore.Components.WebAssembly.DevServer" Version="10.0.14" PrivateAssets="all" />
14 |   </ItemGroup>
15 | 
16 |   <ItemGroup>
17 |     <Content Include="..\NanoAgentProject.Shared\wwwroot\js\nanoagent-maintenance-notice.js"
18 |              Link="wwwroot\js\nanoagent-maintenance-notice.js"
19 |              CopyToOutputDirectory="PreserveNewest"
20 |              CopyToPublishDirectory="PreserveNewest" />
21 |   </ItemGroup>
22 | 
23 |   <ItemGroup>
24 |     <Content Include="..\NanoAgentProject.Shared\Components\HermesPaymentPanel.razor" Link="Components\HermesPaymentPanel.razor" />
25 |     <Content Include="..\NanoAgentProject.Shared\wwwroot\css\hermes-payments.css" Link="wwwroot\css\hermes-payments.css" CopyToOutputDirectory="PreserveNewest" CopyToPublishDirectory="PreserveNewest" />
26 |     <Content Include="..\NanoAgentProject.Shared\wwwroot\js\hermes-payments.js" Link="wwwroot\js\hermes-payments.js" CopyToOutputDirectory="PreserveNewest" CopyToPublishDirectory="PreserveNewest" />
27 |   </ItemGroup>
28 |   <ItemGroup>
29 |     <ProjectReference Include="..\NanoAgentProject.Shared\NanoAgentProject.Shared.csproj" />
30 |   </ItemGroup>
31 | 
32 |   <!-- Linked payment assets are served from their physical shared directory in development. -->
33 |   <Target Name="ResolveHermesPaymentContentRoot" AfterTargets="ResolveProjectStaticWebAssets">
34 |     <ItemGroup>
35 |       <StaticWebAsset Condition="'%(StaticWebAsset.Filename)%(StaticWebAsset.Extension)' == 'hermes-payments.js' Or '%(StaticWebAsset.Filename)%(StaticWebAsset.Extension)' == 'hermes-payments.css'">
36 |         <ContentRoot>$([System.IO.Path]::GetFullPath('$(MSBuildProjectDirectory)/../NanoAgentProject.Shared/wwwroot/'))</ContentRoot>
37 |       </StaticWebAsset>
38 |     </ItemGroup>
39 |   </Target>
40 | </Project>
41 | 
```

## D:/Projects/NanoAgentProject/NanoAgentProject.HermesWebApp/Program.cs:1–22

```text
1 | using Microsoft.AspNetCore.Components.Web;
2 | using Microsoft.AspNetCore.Components.WebAssembly.Hosting;
3 | using NanoAgentProject.HermesWebApp;
4 | using NanoAgentProject.HermesWebApp.Services;
5 | 
6 | var builder = WebAssemblyHostBuilder.CreateDefault(args);
7 | builder.RootComponents.Add<App>("#app");
8 | builder.RootComponents.Add<HeadOutlet>("head::after");
9 | 
10 | builder.Services.AddScoped<HermesSessionWatch>();
11 | builder.Services.AddScoped(sp => new HttpClient(new HermesSessionWatchHandler(sp.GetRequiredService<HermesSessionWatch>()))
12 | {
13 |     BaseAddress = new Uri(builder.HostEnvironment.BaseAddress),
14 |     Timeout = Timeout.InfiniteTimeSpan
15 | });
16 | builder.Services.AddScoped<IHermesWorkspaceApiClient, HermesWorkspaceApiClient>();
17 | builder.Services.AddScoped<HermesBackBrowser>();
18 | builder.Services.AddScoped(sp => new HermesBackStack(sp.GetRequiredService<HermesBackBrowser>(), TimeProvider.System));
19 | builder.Services.AddScoped(sp => new HermesComposerDraftStore(sp.GetRequiredService<Microsoft.JSInterop.IJSRuntime>(), TimeProvider.System));
20 | 
21 | await builder.Build().RunAsync();
22 | 
```

## D:/Projects/NanoAgentProject/NanoAgentProject.HermesWebApp/Services/HermesWorkspaceApiClient.cs:14–75

```text
14 | 
15 | public partial interface IHermesWorkspaceApiClient
16 | {
17 |     Task<HermesFileListing?> BrowseFilesAsync(string scope, string path, CancellationToken cancellationToken = default);
18 |     Task<HermesBootstrapResponse?> GetBootstrapAsync(string? workspaceSlug = null, CancellationToken cancellationToken = default);
19 |     Task<HermesMeResponse?> GetMeAsync(CancellationToken cancellationToken = default);
20 |     Task<HermesCreditUsageResponse?> GetCreditUsageAsync(bool fresh, CancellationToken cancellationToken = default);
21 |     Task<HermesActiveProfile?> GetProfileAsync(CancellationToken cancellationToken = default);
22 |     Task<HermesActiveProfile?> SwitchSupportProfileAsync(int profileId, CancellationToken cancellationToken = default);
23 |     Task SendProfileSettingsAsync(HermesProfileSettingsRequest request, CancellationToken cancellationToken = default);
24 |     Task<HermesChatResponse?> SendChatAsync(HermesChatMessageRequest request, CancellationToken cancellationToken = default);
25 |     Task<HermesChatResponse?> StreamChatAsync(HermesChatMessageRequest request, Func<HermesChatStreamEvent, Task> onEvent, CancellationToken cancellationToken = default);
26 |     Task<HermesChatResponse?> StreamChatWithAttachmentsAsync(HermesChatMessageRequest request, IReadOnlyList<IBrowserFile> files, Func<HermesChatStreamEvent, Task> onEvent, CancellationToken cancellationToken = default, IReadOnlyList<NanoAgentProject.Shared.Hermes.HermesChatUploadResult>? uploads = null);
27 |     Task<HermesChatResponse?> SendChatWithAttachmentsAsync(HermesChatMessageRequest request, IReadOnlyList<IBrowserFile> files, CancellationToken cancellationToken = default);
28 |     Task<HermesVoiceTranscriptionResponse?> TranscribeVoiceAsync(IBrowserFile audio, CancellationToken cancellationToken = default);
29 |     Task<IReadOnlyList<HermesSessionSummary>> GetSessionsAsync(CancellationToken cancellationToken = default);
30 |     Task<NanoAgentProject.Shared.Hermes.HermesSessionSearchResponse?> SearchSessionsAsync(string query, IReadOnlyList<string>? onlySessionIds, CancellationToken cancellationToken = default);
31 |     Task<HermesSessionMessagesResponse?> GetSessionMessagesAsync(string sessionId, int? offset = null, CancellationToken cancellationToken = default);
32 |     Task<HermesSessionSummary?> RenameSessionAsync(string sessionId, string? title, CancellationToken cancellationToken = default);
33 |     Task DeleteSessionAsync(string sessionId, CancellationToken cancellationToken = default);
34 |     Task<HermesSessionSummary?> SetSessionPinnedAsync(string sessionId, bool pinned, CancellationToken cancellationToken = default);
35 |     Task<IReadOnlyList<HermesWorkspaceChannelState>> GetChannelsAsync(CancellationToken cancellationToken = default);
36 |     Task<HermesChannelLinkCodeResponse?> GenerateLinkCodeAsync(string channelType, CancellationToken cancellationToken = default);
37 |     Task<HermesTelegramOnboardingStartResponse?> StartTelegramOnboardingAsync(string channelType, CancellationToken cancellationToken = default);
38 |     Task<HermesTelegramOnboardingStatusResponse?> GetTelegramOnboardingStatusAsync(string channelType, int sessionId, CancellationToken cancellationToken = default);
39 |     Task<bool> UnlinkChannelAsync(string channelType, CancellationToken cancellationToken = default);
40 |     Task<IReadOnlyList<HermesWorkspaceChannelConfiguration>> GetWorkspaceChannelsAsync(int workspaceId, CancellationToken cancellationToken = default);
41 |     Task<HermesWorkspaceChannelConfiguration?> UpdateWorkspaceChannelAsync(int workspaceId, string channelType, HermesWorkspaceChannelUpdateRequest request, CancellationToken cancellationToken = default);
42 |     Task<HermesMaxTokenValidationResponse?> ValidateMaxTokenAsync(int workspaceId, HermesValidateMaxTokenRequest request, CancellationToken cancellationToken = default);
43 |     Task<HermesVkTokenValidationResponse?> ValidateVkTokenAsync(int workspaceId, HermesValidateVkTokenRequest request, CancellationToken cancellationToken = default);
44 |     Task<HermesWorkspaceSkillsResponse?> GetSkillsAsync(CancellationToken cancellationToken = default);
45 |     Task<HermesSkillTaskResponse?> RefreshSkillsAsync(CancellationToken cancellationToken = default);
46 |     Task<HermesSkillTaskResponse?> DisableSkillAsync(string skillPath, CancellationToken cancellationToken = default);
47 |     Task<HermesSkillTaskResponse?> DeleteSkillAsync(string skillPath, CancellationToken cancellationToken = default);
48 |     Task<IReadOnlyList<HermesPublishedSiteSummary>> GetSitesAsync(CancellationToken cancellationToken = default);
49 |     Task<HermesIntegrationsResponse?> GetIntegrationsAsync(CancellationToken cancellationToken = default);
50 |     Task<HermesGoogleConnectResponse?> StartGoogleConnectAsync(HermesGoogleConnectRequest request, CancellationToken cancellationToken = default);
51 |     Task<HermesIntegrationsResponse?> DisconnectGoogleAsync(CancellationToken cancellationToken = default);
52 |     Task<HermesVkConnectResponse?> StartVkConnectAsync(HermesVkConnectRequest request, CancellationToken cancellationToken = default);
53 |     Task<HermesIntegrationsResponse?> DisconnectVkAsync(CancellationToken cancellationToken = default);
54 |     Task<HermesPublishedSiteSummary?> SetSiteVisibilityAsync(int siteId, string visibility, CancellationToken cancellationToken = default);
55 |     Task<HermesPublishedSiteSummary?> DisableSiteAsync(int siteId, CancellationToken cancellationToken = default);
56 |     Task<HermesPublishedSiteSummary?> RestoreSiteAsync(int siteId, CancellationToken cancellationToken = default);
57 |     Task<HermesWorkspaceSwitchLaunchResponse?> LaunchWorkspaceSwitchAsync(int workspaceId, string returnUrl, CancellationToken cancellationToken = default);
58 |     Task<HermesControlPanelLaunchResponse?> LaunchControlPanelAsync(int workspaceId, CancellationToken cancellationToken = default);
59 |     Task<HermesWorkTeamResponse?> GetWorkTeamAsync(CancellationToken cancellationToken = default);
60 |     Task<HermesWorkOrchestration?> EnableWorkTeamAsync(bool createCoordinator, CancellationToken cancellationToken = default);
61 |     Task<HermesWorkOrchestration?> DisableWorkTeamAsync(CancellationToken cancellationToken = default);
62 |     Task<HermesWorkAgent?> SaveWorkAgentAsync(HermesWorkAgentRequest request, CancellationToken cancellationToken = default);
63 |     Task ArchiveWorkAgentAsync(int agentId, CancellationToken cancellationToken = default);
64 |     Task<IReadOnlyList<HermesWorkItem>> GetWorkItemsAsync(CancellationToken cancellationToken = default);
65 |     Task<IReadOnlyList<HermesWorkEvent>> GetWorkItemEventsAsync(int itemId, CancellationToken cancellationToken = default);
66 |     Task<HermesWorkItem?> CreateWorkItemAsync(HermesWorkItemRequest request, CancellationToken cancellationToken = default);
67 |     Task<HermesWorkItem?> StopWorkItemAsync(int itemId, CancellationToken cancellationToken = default);
68 |     Task<HermesWorkItem?> RerunWorkItemAsync(int itemId, string? reworkNote, CancellationToken cancellationToken = default);
69 |     Task<HermesWorkItem?> ReassignWorkItemAsync(int itemId, int assignedAgentId, int version, CancellationToken cancellationToken = default);
70 |     Task StreamWorkEventsAsync(string? cursor, Func<HermesWorkStreamEvent, Task> onEvent, CancellationToken cancellationToken = default);
71 |     Task<HermesPaymentCheckoutContext?> GetPaymentCheckoutAsync(int workspaceId, CancellationToken cancellationToken = default);
72 |     Task<IReadOnlyList<HermesPaymentOrderView>> GetPaymentOrdersAsync(int workspaceId, CancellationToken cancellationToken = default);
73 |     Task<HermesPaymentOrderView?> GetPaymentOrderAsync(int workspaceId, Guid orderId, CancellationToken cancellationToken = default);
74 |     Task<HermesPaymentOrderView?> CreatePaymentOrderAsync(int workspaceId, CreateHermesPaymentOrderRequest request, string key, CancellationToken cancellationToken = default);
75 |     Task LogoutAsync(CancellationToken cancellationToken = default);
```

## D:/Projects/NanoAgentProject/NanoAgentProject.HermesWebApp/Pages/Home.razor:1–145

```text
1 | @page "/"
2 | @page "/w/{WorkspaceSlug}"
3 | @using NanoAgentProject.HermesWebApp.Models
4 | @using NanoAgentProject.Shared.Components
5 | 
6 | 
7 | <PageTitle>@GetPageTitle()</PageTitle>
8 | <div class="hermes-dashboard @(IsAuthenticated && CurrentWorkspace is not null && IsWorkspaceTabActive(HermesWorkspaceTab.Chat) ? "hermes-dashboard--chat" : string.Empty)">
9 |     @if (_loading)
10 |     {
11 |         @* Разметка совпадает с экраном из wwwroot/index.html: Blazor заменяет один другим без мигания. *@
12 |         <section class="loading-shell" role="status" aria-live="polite" aria-busy="true" aria-label="Запускаем приложение">
13 |             <span class="loading-bar" aria-hidden="true"></span>
14 |             <div class="loading-side" aria-hidden="true"><i></i><i></i><i></i><i></i><i></i><i></i></div>
15 |             <div class="loading-main" aria-hidden="true">
16 |                 <div class="loading-head"><i></i><i></i></div>
17 |                 <div class="loading-feed"><i></i><i></i><i></i></div>
18 |                 <div class="loading-composer"><i></i></div>
19 |             </div>
20 |         </section>
21 |     }
22 |     else if (_workspaceMissing)
23 |     {
24 |         <section class="state-shell">
25 |             <div class="state-card">
26 |                 <p class="eyebrow">Пространство не найдено</p>
27 |                 <h1>Не удалось найти это пространство</h1>
28 |                 <p>@(_bootstrapError ?? "Код ссылки может быть неверным или адрес еще не развернут.")</p>
29 | 
30 |                 <div class="button-row">
31 |                     <button type="button" class="button button--primary" @onclick="RefreshDashboardAsync">Повторить</button>
32 |                 </div>
33 |             </div>
34 |         </section>
35 |     }
36 |     else if (!string.IsNullOrWhiteSpace(_bootstrapError))
37 |     {
38 |         <section class="state-shell">
39 |             <div class="state-card">
40 |                 <p class="eyebrow">Проблема подключения</p>
41 |                 <h1>Не удалось завершить загрузку</h1>
42 |                 <p>@_bootstrapError</p>
43 | 
44 |                 <div class="button-row">
45 |                     <button type="button" class="button button--primary" @onclick="RefreshDashboardAsync">Повторить</button>
46 |                 </div>
47 |             </div>
48 |         </section>
49 |     }
50 |     else if (CurrentWorkspace is not null)
51 |     {
52 |         @if (!IsAuthenticated)
53 |         {
54 |             <section class="state-shell state-shell--guest">
55 |                 <div class="state-card state-card--guest">
56 |                     <div>
57 |                         <p class="eyebrow">@GetGuestAccessEyebrow()</p>
58 |                         <h2>@GetGuestAccessTitle()</h2>
59 |                         <p>@GetGuestAccessDescription()</p>
60 |                     </div>
61 | 
62 |                     <div class="button-row">
63 |                         @if (!string.IsNullOrWhiteSpace(WorkspaceAccessUrl))
64 |                         {
65 |                             <a class="button button--primary" href="@WorkspaceAccessUrl">@GetGuestAccessButtonLabel()</a>
66 |                         }
67 |                         else
68 |                         {
69 |                             <button type="button" class="button button--primary" @onclick="RefreshDashboardAsync">Повторить</button>
70 |                         }
71 |                     </div>
72 | 
73 |                     <p>@GetGuestAccessHint()</p>
74 | 
75 |                     @if (_bootstrap?.Channels.Any(channel => channel.IsEnabled) == true)
76 |                     {
77 |                         <div class="guest-preview-grid">
78 |                             @foreach (var previewChannel in _bootstrap.Channels.Where(channel => channel.IsEnabled))
79 |                             {
80 |                                 <article class="preview-card">
81 |                                     <span class="status-pill status-pill--neutral">@GetBootstrapChannelDisplayName(previewChannel)</span>
82 |                                     <p>@(string.IsNullOrWhiteSpace(previewChannel.Status) ? "Доступен в этом пространстве" : FormatChannelStatus(previewChannel.Status))</p>
83 |                                 </article>
84 |                             }
85 |                         </div>
86 |                     }
87 |                 </div>
88 |             </section>
89 |         }
90 |         else
91 |         {
92 |             <section class="workspace-console @(_sidebarCollapsed ? "workspace-console--nav-collapsed" : null) @(IsGuestTrial ? "workspace-console--guest" : null)" aria-label="Рабочее пространство Нано">
93 |                 @if (!IsGuestTrial)
94 |                 {
95 |                 <HermesWorkspaceNav
96 |                     SearchRequest="_sessionSearchRequest"
97 |                     WorkspaceName="@CurrentWorkspace.Name"
98 |                     ProfileHeadline="@GetActiveProfileHeadline()"
99 |                     AccountDetail="@AccountDetail"
100 |                     CreditMeter="@(DemoFreeModeActive ? null : HermesCreditMeter.Build(_bootstrap?.Subscription, DateTime.UtcNow))"
101 |                     CanOpenPayments="CanOpenPayments"
102 |                     PaymentActionLabel="@PaymentActionLabel"
103 |                     OnOpenPayments="OpenPaymentsAsync"
104 |                     MobileNavigationOpen="@_mobileNavigationOpen"
105 |                     NewChatDisabled="@(NewConversationTurnRunning || !HasActiveProfile)"
106 |                     ActiveTab="@_activeWorkspaceTab"
107 |                     Busy="@HasBusyState"
108 |                     ShowSessions="@HistoryAvailable"
109 |                     Sessions="@ProjectFilteredSessions"
110 |                     Agents="@(ShowAgents ? _agentList?.Agents : null)"
111 |                     CompactSessions="@CompactSessions"
112 |                     ActiveSessionId="@_activeSessionId"
113 |                     SessionParents="@SessionParents"
114 |                     WorkingSessionIds="@WorkingSessionIds"
115 |                     UnseenSessionIds="@UnseenSessionIds"
116 |                     Projects="@_projects"
117 |                     ProjectIdOf="ProjectIdOfSession"
118 |                     ActiveProjectId="@_activeProjectFilterId"
119 |                     CanManageProjects="@CanManageProjects"
120 |                     ProjectsBusy="@_projectBusy"
121 |                     OnSelectProject="SelectProjectFilter"
122 |                     OnCreateProject="OpenCreateProjectDialog"
123 |                     OnEditProject="OpenEditProjectDialog"
124 |                     OnDeleteProject="DeleteProjectAsync"
125 |                     OnNewChatInProject="StartNewChatInProjectAsync"
126 |                     OnMoveSessionToProject="MoveSessionToProjectAsync"
127 |                     WorkspaceOptions="@WorkspaceSwitchOptions"
128 |                     LogoutLabel="@LogoutButtonLabel"
129 |                     OnCloseMobileNavigation="CloseMobileNavigation"
130 |                     OnStartNewConversation="StartNewConversation"
131 |                     OnToggleSidebar="ToggleSidebarAsync"
132 |                     OnSelectTab="SelectWorkspaceTabAsync"
133 |                     ActivityAttentionCount="@_activityBadgeCount"
134 |                     OnSelectSession="SelectSessionAsync"
135 |                     CanManageSessions="@CanManageSessions"
136 |                     SearchSessions="@(CanManageSessions ? SearchSessionsAsync : null)"
137 |                     BusySessionId="@_sessionMutationId"
138 |                     LockedSessionIds="@LockedSessionIds"
139 |                     OnRenameSession="RenameSessionAsync"
140 |                     OnPinSession="SetSessionPinnedAsync"
141 |                     OnDeleteSession="DeleteSessionAsync"
142 |                     OnOpenWorkspace="OpenWorkspaceAsync"
143 |                     OnOpenSettings="OpenSettingsAsync"
144 |                     OnOpenWhatsNew="@OpenWhatsNewCallback"
145 |                     WhatsNewUnseen="@(WhatsNewAvailable ? _whatsNewUnseen : 0)"
```

## D:/Projects/NanoAgentProject/NanoAgentProject.HermesWebApp/wwwroot/css/app.css:1–62

```text
1 | /*
2 |  * Нано использует две палитры «Свет» с одной изумрудной лампой: ночь (по умолчанию, графит) и день (светлая бумага с зелёным отливом).
3 |  * Тёмно-синяя гамма «Полночь» — у кабинета ИИ-сотрудников; её цвета сюда не переносить.
4 |  * Тема выбирается атрибутом data-hermes-theme на <html>; все цвета интерфейса
5 |  * обязаны браться из токенов ниже, иначе вторая тема их не увидит. Свет лампы и карточки — hermes-svet.css.
6 |  */
7 | :root,
8 | :root[data-hermes-theme="dark"] {
9 |     color-scheme: dark;
10 | 
11 |     /* поверхности */
12 |     --hermes-bg: #101513;
13 |     --hermes-bg-2: #151c19;
14 |     --hermes-panel: #1c2220;
15 |     --hermes-panel-soft: #1f2624;
16 |     --hermes-panel-strong: #232b28;
17 |     --hermes-panel-raised: #29332f;
18 |     --hermes-panel-hi: #303c37;
19 |     --hermes-panel-deep: #1e2925;
20 |     --hermes-bubble-user: #263731;
21 |     --hermes-bg-2-rgb: 21 28 25;
22 |     --hermes-panel-rgb: 28 34 32;
23 |     --hermes-panel-raised-rgb: 41 51 47;
24 | 
25 |     /* поверхности мобильной раскладки — намеренно нейтрально-серые */
26 |     --hermes-m-bg: #0c100f;
27 |     --hermes-m-rail: #121816;
28 |     --hermes-m-raise: #1f2724;
29 |     --hermes-m-active: #263731;
30 |     --hermes-m-hover: #2d3834;
31 |     --hermes-inverse-bg: #ebf0ee;
32 |     --hermes-inverse-bg-hi: #ffffff;
33 |     --hermes-inverse-ink: #121715;
34 |     --hermes-disabled-bg: #374741;
35 |     --hermes-disabled-ink: #9eafa9;
36 | 
37 |     /* текст */
38 |     --hermes-text: #eef2f1;
39 |     --hermes-muted: #ccd7d3;
40 |     --hermes-dim: #b6c6c0;
41 |     --hermes-soft: #97a9a2;
42 |     --hermes-ink-rgb: 238 242 241;
43 | 
44 |     /* акцент */
45 |     --hermes-accent: #10845e;
46 |     --hermes-accent-2: #6fd9b0;
47 |     --hermes-accent-hi: #85dfbc;
48 |     --hermes-accent-ink: #ffffff;
49 |     --hermes-accent-rgb: 52 192 143;
50 |     --hermes-warm: #34c08f;
51 | 
52 |     /* линии; альфа множится на --hermes-line-a, потому что на светлых
53 |        поверхностях та же прозрачность даёт заметно меньший контраст */
54 |     --hermes-line-a: 1;
55 |     --hermes-line: rgb(var(--hermes-ink-rgb) / calc(0.1 * var(--hermes-line-a)));
56 |     --hermes-line-strong: rgb(var(--hermes-accent-rgb) / 0.38);
57 | 
58 |     /* статусы */
59 |     --hermes-success: #9caf82;
60 |     --hermes-success-ink: #cfddb7;
61 |     --hermes-success-bg: #1c2118;
62 |     --hermes-success-rgb: 183 216 137;
```

## D:/Projects/NanoAgentProject/NanoAgentProject.HermesWebApp/wwwroot/css/app.css:132–173

```text
132 | :root[data-hermes-theme="light"] {
133 |     color-scheme: light;
134 | 
135 |     --hermes-bg: #ebefee;
136 |     --hermes-bg-2: #e4eae8;
137 |     --hermes-panel: #fbfcfc;
138 |     --hermes-panel-soft: #f6f9f8;
139 |     --hermes-panel-strong: #f1f4f3;
140 |     --hermes-panel-raised: #e8edeb;
141 |     --hermes-panel-hi: #dee6e3;
142 |     --hermes-panel-deep: #f0f6f4;
143 |     --hermes-bubble-user: #dcefe7;
144 |     --hermes-bg-2-rgb: 228 234 232;
145 |     --hermes-panel-rgb: 251 252 252;
146 |     --hermes-panel-raised-rgb: 232 237 235;
147 | 
148 |     --hermes-m-bg: #ebefee;
149 |     --hermes-m-rail: #fbfcfc;
150 |     --hermes-m-raise: #e9eeec;
151 |     --hermes-m-active: #e1e8e6;
152 |     --hermes-m-hover: #e5ebe9;
153 |     --hermes-inverse-bg: #202825;
154 |     --hermes-inverse-bg-hi: #303a36;
155 |     --hermes-inverse-ink: #ffffff;
156 |     --hermes-disabled-bg: #dbe2e0;
157 |     --hermes-disabled-ink: #65736e;
158 | 
159 |     --hermes-text: #1b211f;
160 |     --hermes-muted: #353d3a;
161 |     --hermes-dim: #4e5a55;
162 |     --hermes-soft: #5e6965;
163 |     --hermes-ink-rgb: 31 45 40;
164 |     --hermes-line-a: 1.75;
165 | 
166 |     --hermes-accent: #107150;
167 |     --hermes-accent-2: #0f6a4b;
168 |     --hermes-accent-hi: #0d5d42;
169 |     --hermes-accent-ink: #ffffff;
170 |     --hermes-accent-rgb: 16 132 94;
171 |     --hermes-warm: #2fae84;
172 | 
173 |     --hermes-success: #4f7a35;
```

## D:/Projects/NanoAgentProject/NanoAgentProject/Services/NanoDesktop/NanoDesktopAccountService.cs:269–318

```text
269 |     internal static NanoDesktopEntitlementsDto BuildEntitlements(NanoDesktopWorkspaceState state, string language, NanoDesktopOptions options)
270 |     {
271 |         var russian = !string.Equals(language, NanoDesktopLocale.English, StringComparison.Ordinal);
272 |         var credential = state.Credential;
273 |         var planCode = credential?.PlanCode is { Length: > 0 } code ? code : state.Subscription?.Plan?.Code ?? string.Empty;
274 |         HermesLiteLlmPlans.TryGet(planCode, out var plan);
275 |         var planName = plan?.Name ?? state.Subscription?.Plan?.Name ?? (russian ? "Без тарифа" : "No plan");
276 |         var kind = PlanKind(plan, state.FreeOnly);
277 |         var renewsAt = state.Subscription is { AutoRenewEnabled: true, ExpiresAtUtc: { } expires } && kind == NanoDesktopValues.PlanPaid
278 |             ? NanoDesktopValues.Rfc3339(expires)
279 |             : null;
280 | 
281 |         var balance = Math.Max(credential?.RemainingCredits ?? 0, 0);
282 |         var periodic = plan is { Credits: > 0 } && !state.FreeOnly;
283 |         var credits = new NanoDesktopCreditsDto(
284 |             balance,
285 |             periodic ? HermesCreditDisplay.Scale(credential) : null,
286 |             periodic ? NanoDesktopValues.Rfc3339(credential?.LiteLlmBudgetResetAtUtc) : null);
287 | 
288 |         var modes = state.Modes.Select(mode => new NanoDesktopModeDto(
289 |             mode.Id,
290 |             ModeName(mode.Id, russian),
291 |             NanoDesktopValues.Tier(mode.Id),
292 |             mode.Available,
293 |             mode.Available ? null : mode.LockedReason,
294 |             mode.Available ? CostHint(mode.Id, state.FreeOnly, russian) : null,
295 |             mode.Available ? mode.Promise.ContextWindow : null,
296 |             mode.Available ? mode.Promise.MaxOutputTokens : null,
297 |             mode.Images ? [NanoDesktopValues.InputText, NanoDesktopValues.InputImage] : [NanoDesktopValues.InputText],
298 |             mode.Reasoning)).ToList();
299 | 
300 |         // Те же права ключа, что открыли режимы: возможности не обещают того, что не работает.
301 |         var models = KeyModels(credential);
302 |         var paidExtras = !state.FreeOnly && state.Decision.Allowed;
303 |         var features = new NanoDesktopFeaturesDto(
304 |             LocalAgent: !state.LocalDisabled,
305 |             Cloud: state.Cloud,
306 |             Dictation: state.Dictation,
307 |             ImageGeneration: paidExtras && models.Contains(HermesLiteLlmPlans.ImageModel, StringComparer.OrdinalIgnoreCase),
308 |             Voice: paidExtras && models.Contains(HermesLiteLlmPlans.VoiceLiveModel, StringComparer.OrdinalIgnoreCase),
309 |             Avatars: paidExtras && models.Contains(HermesLiteLlmPlans.AvatarMoodModel, StringComparer.OrdinalIgnoreCase));
310 | 
311 |         return new NanoDesktopEntitlementsDto(
312 |             state.Workspace.PublicId,
313 |             new NanoDesktopPlanDto(string.IsNullOrEmpty(planCode) ? "none" : planCode, planName, kind, renewsAt),
314 |             credits,
315 |             modes,
316 |             features,
317 |             new NanoDesktopLimitsDto(
318 |                 state.MaxConcurrentRequests,
```

## D:/Projects/NanoAgentProject/docs/nano-desktop/NANO_DESKTOP_SERVER.md:1–40

```text
1 | # Nano Desktop: серверная часть
2 | 
3 | Реализация контракта Nano Desktop API v1 (источник истины — `contracts/nano-server-v1.ts` и
4 | `docs/NANO_DESKTOP_API.md` в репозитории Nano Desktop; копия golden-ответов —
5 | `nano-server-v1.fixture.json` (`nano-server-v1.fixture.json`)). Расхождения и предложения к контракту —
6 | `NANO_DESKTOP_API_PROPOSED_CHANGES.md` (`NANO_DESKTOP_API_PROPOSED_CHANGES.md`).
7 | 
8 | ## Что на какой сервис опирается
9 | 
10 | | Часть контракта | Код | На чём стоит |
11 | |---|---|---|
12 | | Discovery, `/connect/token`, `/connect/revoke` | `Controllers/NanoDesktopOAuthController.cs` | свой сервер авторизации `Services/NanoDesktop/NanoDesktopAuthorizationService.cs` (OpenIddict не подключался: один публичный клиент, всё нужное — 700 строк с тестами) |
13 | | Страница согласия `/connect/authorize`, устройства `/account/devices` | `NanoAgentProject.WebApp/Pages/Account/NanoDesktopAuthorize.razor`, `NanoDesktopDevices.razor`, API `Controllers/NanoDesktopAccountController.cs` | обычный вход сайта. JWT аккаунта живёт в `localStorage`, поэтому серверного `[Authorize]` на страницах нет (сервер отправлял бы на вход раньше, чем WASM прочтёт токен, — петля): страница сама проверяет вход и уводит на `/login?returnUrl=…`, `Login.razor` возвращает полной загрузкой; API согласия под `[Authorize]` |
14 | | Токены устройства | таблицы `NanoDesktop*` (миграция `2026/november/305`, baseline) | непрозрачные ссылки `nda_`/`ndr_`, в базе только SHA-256; отзыв аккаунта — общий порог `IJwtBlacklistService` (смена пароля, блокировка, админ) на каждом запросе |
15 | | Схема `NanoDesktop` для `/api/desktop/**` | `Services/NanoDesktop/NanoDesktopAuthentication.cs`, правило в `Startup/IdentityStartup.cs` перед правилом Bearer | JWT аккаунта не проходит (не та форма), токен устройства не проходит JwtBearer (не JWT) |
16 | | `meta`, `me`, `devices`, `entitlements`, `usage` | `Controllers/NanoDesktopApiController.cs`, `Services/NanoDesktop/NanoDesktopAccountService.cs` | членство `HermesWorkspaceMembers`, решение `HermesRuntimeAccessService`, ключ и кредиты `HermesWorkspaceLlmCredentials` / `HermesCreditDisplay`, тарифы `HermesLiteLlmPlans`, подписка `HermesWorkspaceSubscriptions`, ярлыки режимов `HermesModelModes` |
17 | | Шлюз `.../gateway/v1/chat/completions`, `/models` | `Services/NanoDesktop/NanoDesktopGatewayService.cs`, `NanoDesktopGatewayProtocol.cs` | ключ пространства (`IHermesSecretProtector`), адрес LiteLLM (`HermesVoiceTranscriptionService.TryGetSecureLiteLlmBaseUri`), группы `free/cheap/premium/auto`, синхронизация трат `IHermesUsageSyncScheduler`, события `HermesUsageEvents` типа `desktop_llm` |
18 | | Доступ шлюза | `HermesRuntimeAccessService.CheckWorkspaceGatewayAccessAsync` | та же проверка, что у веб-агента, но без требования запущенного агента: остановленное пространство тратит свой ключ |
19 | | Диктовка | `NanoDesktopApiController.Dictation` → `HermesVoiceTranscriptionService.TranscribeForWorkspaceAsync` | тот же маршрут speech-to-text и ключ пространства, без профиля и без агента |
20 | | Облачное окно `cloud/launch` | `NanoDesktopApiController.CloudLaunch`, `HermesSsoService` (`DesktopDeviceLaunch`), `Controllers/HermesSubdomainController.NanoDesktop.cs` (`GET`/`POST /api/hermes/sso/desktop`), `NanoDesktopCloudLaunchConfirmation`, `NanoDesktopCloudLaunchPage` | одноразовый код SSO на 60 с с JTI `nanodesktop:<deviceId>`; без сессии участника GET показывает «Открыть Нано как <email>?», код гасит только POST страницы с nonce этого браузера (cookie `SameSite=Strict`) и своим `Origin`/`Sec-Fetch-Site`; сессия того же участника входит сразу; погашение проверяет живую запись устройства; отзыв устройства гасит открытые им веб-сессии и кладёт JTI в чёрный список; чужая сессия участника в браузере → `409` без траты кода |
21 | | Ограничения | `Services/NanoDesktop/NanoDesktopDeviceLimiter.cs` | одновременные запросы и запросы в минуту на устройство, в памяти процесса |
22 | | Письма о входе и отзыве | `Services/NanoDesktop/NanoDesktopNotifier.cs` | существующая почта аккаунта |
23 | | Чистка | `Services/NanoDesktop/NanoDesktopMaintenanceWorker.cs` | раз в час, только на ведущем развёртывании; итерация под lease развёртывания (`IBackendDeploymentCooperativeWorker`), переключению версии не мешает |
24 | 
25 | ## Настройки (`NanoDesktop` в appsettings)
26 | 
27 | | Ключ | По умолчанию | Смысл |
28 | |---|---|---|
29 | | `Issuer` | источник запроса | **в проде задать** `https://nanoagents.ru`: клиент сверяет издателя с адресом discovery и `iss` |
30 | | `MinClientVersion` | `0.3.0` | рычаг отключения клиента (`426`) |
31 | | `AccessTokenLifetimeSeconds` | 600 | токен доступа |
32 | | `RefreshTokenSlidingDays` / `RefreshTokenAbsoluteDays` | 30 / 180 | скользящий и абсолютный срок устройства |
33 | | `MaxDevicesPerUser` | 10 | предел устройств |
34 | | `MaxConcurrentRequestsPerDevice` / `RequestsPerMinutePerDevice` | 4 / 60 | ограничения шлюза и диктовки |
35 | | `MaxRequestBytes` / `DictationMaxBytes` | 8 МиБ / 20 МиБ | тела запросов |
36 | | `CloudLaunch`, `CloudLaunchCodeLifetimeSeconds` | `true`, 60 | облачное окно |
37 | | `DisabledWorkspaceIds` | пусто | операторское выключение локального агента (`desktop_local_disabled`) |
38 | | `Modes:<id>` | см. `NanoDesktopModeOptions.Default` | обещание режима: контекст, предел ответа, картинки, рассуждения |
39 | | `BillingUrl`, `DevicesUrl`, `SignupUrl`, `CloudUrl` | от издателя | ссылки `meta.links` |
40 | 
```

## D:/Projects/NanoAgentProject/CONTEXT.md:1–108

```text
1 | # NanoAgent Hermes Runtime Context
2 | 
3 | This context defines the product language for Hermes runtime capabilities that
4 | are delivered by NanoAgent but owned and executed inside Hermes profiles.
5 | 
6 | **Nano** is the user-facing name of the personal agent product ("Nano — ваш ИИ-агент от
7 | NanoAgents", formerly «Гермес»). It is also the default name of a workspace's main agent; the
8 | owner can rename that agent, and persona agents carry their own names. **Hermes** remains the
9 | internal code name (`Hermes*` types, tables, `/api/hermes/**`, product code `hermes`) and the
10 | name of the upstream Hermes Agent engine by Nous Research. User-visible text says Nano or the
11 | agent's name, never «Гермес».
12 | 
13 | ## Language
14 | 
15 | **Pipeline Engine**:
16 | A portable Hermes-owned workflow mechanism that executes pipeline templates and owns pipeline run state.
17 | _Avoid_: NanoAgent pipeline service, onboarding service
18 | 
19 | **Pipeline Template**:
20 | A versioned installable workflow definition for a repeatable job such as activation, presentation, research, or repository audit.
21 | _Avoid_: script, prompt, scenario
22 | 
23 | **Pipeline Template Package**:
24 | A pipeline artifact folder that is as easy to create and install as a skill but is not a Hermes skill.
25 | _Avoid_: database template, admin form, skill
26 | 
27 | **Pipeline Template Version**:
28 | A concrete immutable version of a pipeline template that active runs remain pinned to.
29 | _Avoid_: mutable latest template
30 | 
31 | **Pipeline Run**:
32 | One durable execution of a pipeline template with its own current step, branch, collected state, and event history.
33 | _Avoid_: session, task, onboarding row
34 | 
35 | **Profile-local Pipeline Run**:
36 | A pipeline run whose state and history belong to one Hermes profile and are private to that profile by default.
37 | _Avoid_: workspace run, shared session
38 | 
39 | **Workspace-shared Pipeline Template**:
40 | A pipeline template installed once for a Hermes workspace so multiple profiles can discover and start their own runs from it.
41 | _Avoid_: workspace pipeline run
42 | 
43 | **Pipeline Template Scope**:
44 | The visibility and approval boundary for a pipeline template package: bundled, workspace-shared, profile-local, or draft.
45 | _Avoid_: run scope
46 | 
47 | **Workspace Template Policy**:
48 | A workspace-level rule set that can enable, disable, or restrict pipeline template packages and their required tools.
49 | _Avoid_: run state, template content
50 | 
51 | **Bundled Pipeline Template**:
52 | A pipeline template delivered by a trusted runtime bundle and identified by its managed source and content hash.
53 | _Avoid_: system prompt, built-in script
54 | 
55 | **Draft Pipeline Template**:
56 | A pipeline template proposed by a user or agent that is not executable until validation and approval.
57 | _Avoid_: active generated workflow
58 | 
59 | **Intent-triggered Pipeline Run**:
60 | A pipeline run started because Hermes matched a user request to an installed pipeline template.
61 | _Avoid_: automatic background workflow
62 | 
63 | **Resumable Pipeline Exit**:
64 | A non-terminal exit from an active pipeline run that preserves state so Hermes can continue the run later.
65 | _Avoid_: cancellation, completion, failure
66 | 
67 | **Hermes-native Pipeline Follow-up**:
68 | A proactive pipeline continuation delivered through Hermes scheduling or messaging mechanisms rather than NanoAgent-owned pipeline state.
69 | _Avoid_: NanoAgent scheduler, backend reminder
70 | 
71 | **Pipeline Run History**:
72 | The durable event trail explaining how a pipeline run moved through templates, branches, steps, exits, resumes, tools, and follow-ups.
73 | _Avoid_: debug log, chat transcript
74 | 
75 | **Pipeline Explanation**:
76 | A human-readable summary of why a pipeline run is in its current state and what should happen next.
77 | _Avoid_: raw event dump
78 | 
79 | **Guided Pipeline Step**:
80 | A pipeline step that gives Hermes a goal, prompt, recommendations, and suggested tools while leaving execution judgment to the agent.
81 | _Avoid_: hard tool call, backend task
82 | 
83 | **Constrained Pipeline Step**:
84 | A pipeline step that restricts Hermes to declared actions, tools, schemas, or approval rules.
85 | _Avoid_: open-ended prompt
86 | 
87 | **Hermes Agent Adapter**:
88 | The agent-facing integration that lets Hermes discover and operate the Pipeline Engine.
89 | _Avoid_: pipeline itself, backend adapter, pipeline skill
90 | 
91 | **NanoAgent Runtime Bundle**:
92 | A NanoAgent-delivered artifact set that installs or updates Hermes runtime files without owning Hermes profile state.
93 | _Avoid_: pipeline owner, database owner
94 | 
95 | ## Relationships
96 | 
97 | - A **Pipeline Engine** executes zero or more **Pipeline Templates**.
98 | - A **Pipeline Template Package** installs one primary **Pipeline Template** and may include supporting examples or assets.
99 | - A **Pipeline Template** has one or more **Pipeline Template Versions**.
100 | - A **Pipeline Template** can produce zero or more **Pipeline Runs**.
101 | - A **Pipeline Run** belongs to exactly one **Pipeline Template** version.
102 | - A running **Pipeline Run** stays pinned to its starting **Pipeline Template Version** unless an explicit migration is applied.
103 | - A **Pipeline Run** is profile-local by default.
104 | - A **Workspace-shared Pipeline Template** can produce separate **Profile-local Pipeline Runs** for different Hermes profiles.
105 | - A **Pipeline Template Scope** controls who can discover and start a template, not where a run is stored.
106 | - A **Workspace Template Policy** can restrict a **Workspace-shared Pipeline Template** or its required tools.
107 | - An installed **Pipeline Template Package** is discoverable and usable by Hermes immediately.
108 | - An **Intent-triggered Pipeline Run** starts from an installed **Pipeline Template** when the user request matches its trigger hints.
```

## D:/Projects/NanoAgentProject/ops/hermes/runtime/pipeline-engine/AGENT.md:1–69

```text
1 | # Hermes Pipeline Plugin
2 | 
3 | Pipeline packages are reusable workflow artifacts, not Hermes skills. The
4 | native `tool/pipeline` plugin owns their lifecycle and keeps profile-local state
5 | in SQLite. Do not expose engine internals to the user.
6 | 
7 | ## Native tools
8 | 
9 | Use `pipeline` for onboarding and installed workflows:
10 | 
11 | - `status` reads the current profile onboarding run.
12 | - `continue` advances one guided step with named capture values.
13 | - `pause_for_task` preserves onboarding while you solve a concrete user task
14 |   (old-style runs only; the activation run 1.3.0 does the task in the same turn
15 |   and never needs a pause). The plugin never resumes a paused run by itself.
16 | - `pause`, `skip`, and `resume` follow natural user intent.
17 | - `activation_offer` asks the runtime whether one capability may be offered now
18 |   (limits and refusals are counted in code, not by the model); `activation_outcome`
19 |   reports the answer; `activation_result` records the first accepted result and
20 |   advances the run; `tips_off` / `tips_on` are the permanent switch for
21 |   suggestions.
22 | - `list` and `match` discover reusable workflows.
23 | - `install_draft` validates and stores a user-created package as inactive.
24 | 
25 | `on_session_start` marks a new session fail-closed but does not mutate profile
26 | state, because Hermes also creates internal sessions. The control plane marks a
27 | new profile with `NANOAGENT_ONBOARDING_ACTIVATION_REVISION=hermes-activation-v2`
28 | (`hermes-activation-v1` profiles keep working).
29 | On its first real inbound user message, `pre_llm_call` creates the
30 | profile-scoped onboarding run exactly once and supplies its current step.
31 | Profiles without that marker are established profiles: do not infer onboarding
32 | from session history and do not start it unless the user explicitly asks. Do
33 | not invoke `pipeline_engine.py`, `pipeline-engine`, or a nonexistent `hermes
34 | pipeline` command through the terminal.
35 | 
36 | Draft activation is intentionally unavailable to model tool calls. Ask the user
37 | to type `/pipeline approve <template_key> <version>` after reviewing the draft.
38 | 
39 | Use `proactive_assistance` only after answering the current request and only for
40 | one strong, allowlisted next-step hypothesis. Its deterministic policy owns
41 | confidence, privacy, cooldown, consent, and budget gates. A prediction never
42 | authorizes external research or a side effect.
43 | 
44 | ## Activation state for the web app
45 | 
46 | The patch `activation_bridge.py` serves `GET /api/nanoagent/activation` and
47 | `POST /api/nanoagent/activation/actions` (`skip`, `resume`, `accept-result`,
48 | `dismiss-offer`, `accept-offer`, `tips-off`, `tips-on`) from the profile run, so
49 | the web app can show the "Подсказки Nano" switch and record clicks without a
50 | model turn. Actions are idempotent.
51 | 
52 | ## Interaction rules
53 | 
54 | - The user's concrete task always wins over onboarding.
55 | - Do not merely acknowledge an actionable request: execute it, ask one necessary
56 |   clarification, or state the required confirmation or concrete blocker.
57 | - Ask at most one short onboarding question per response, in the user's language.
58 | - `skip` is a durable opt-out; do not revive onboarding until the user asks.
59 | - `pause` and `pause_for_task` preserve state; `resume` continues from that state.
60 | - Save memory only after the user reviews and approves the proposed stable facts.
61 | - Never turn a draft or proactive suggestion into an external action without the
62 |   normal explicit confirmation for that action.
63 | 
64 | ## Operator fallback
65 | 
66 | The CLI wrapper remains available for diagnostics, migrations, and automated
67 | tests. It is not an agent interaction path. Operators can use `status`,
68 | `history`, and `explain` when investigating a run without reconstructing state
69 | from chat history.
```

## Additional frontend inventory (paths, not claims of runtime correctness)

```text
NanoAgentProject.HermesWebApp/Components/HermesAccessModePanel.razor
NanoAgentProject.HermesWebApp/Components/HermesActivityPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesActivityPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesAgentDialog.razor
NanoAgentProject.HermesWebApp/Components/HermesAgentDialogResult.cs
NanoAgentProject.HermesWebApp/Components/HermesAgentFace.razor
NanoAgentProject.HermesWebApp/Components/HermesAgentPets.cs
NanoAgentProject.HermesWebApp/Components/HermesAgentPicker.razor
NanoAgentProject.HermesWebApp/Components/HermesAgentScreen.razor
NanoAgentProject.HermesWebApp/Components/HermesAgentScreen.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesAgentShareSheet.razor
NanoAgentProject.HermesWebApp/Components/HermesAgentSwitcher.razor
NanoAgentProject.HermesWebApp/Components/HermesAgentText.cs
NanoAgentProject.HermesWebApp/Components/HermesAgentsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesApprovalCard.razor
NanoAgentProject.HermesWebApp/Components/HermesApprovalText.cs
NanoAgentProject.HermesWebApp/Components/HermesAutomationsBar.razor
NanoAgentProject.HermesWebApp/Components/HermesAvatarMods.razor
NanoAgentProject.HermesWebApp/Components/HermesCameraSheet.razor
NanoAgentProject.HermesWebApp/Components/HermesChannelFormat.cs
NanoAgentProject.HermesWebApp/Components/HermesChannelsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesChannelsPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesChatExport.cs
NanoAgentProject.HermesWebApp/Components/HermesChatFormat.cs
NanoAgentProject.HermesWebApp/Components/HermesChatPanel.DemoOffer.cs
NanoAgentProject.HermesWebApp/Components/HermesChatPanel.GuestTrial.cs
NanoAgentProject.HermesWebApp/Components/HermesChatPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesChatPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesCreditMeterBar.razor
NanoAgentProject.HermesWebApp/Components/HermesCustomPets.razor
NanoAgentProject.HermesWebApp/Components/HermesDemoOfferCard.razor
NanoAgentProject.HermesWebApp/Components/HermesEmojiPopover.razor
NanoAgentProject.HermesWebApp/Components/HermesEventTriggersPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesEventTriggersPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesFilePreview.razor
NanoAgentProject.HermesWebApp/Components/HermesFilePreview.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesFilesPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesFilesPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesFilesPanel.razor.css
NanoAgentProject.HermesWebApp/Components/HermesGoalsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesGoalsPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesGroupChatCreateDialog.razor
NanoAgentProject.HermesWebApp/Components/HermesGroupChatPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesGroupChatPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesGuestHero.razor
NanoAgentProject.HermesWebApp/Components/HermesGuestStatus.razor
NanoAgentProject.HermesWebApp/Components/HermesGuestTrialCard.razor
NanoAgentProject.HermesWebApp/Components/HermesHomeComponents.cs
NanoAgentProject.HermesWebApp/Components/HermesInstallAppDialog.razor
NanoAgentProject.HermesWebApp/Components/HermesInstallAppMenuItem.razor
NanoAgentProject.HermesWebApp/Components/HermesIntake.razor
NanoAgentProject.HermesWebApp/Components/HermesIntakeDraft.cs
NanoAgentProject.HermesWebApp/Components/HermesIntegrationFormat.cs
NanoAgentProject.HermesWebApp/Components/HermesIntegrationsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesIntelligentUiReply.cs
NanoAgentProject.HermesWebApp/Components/HermesLinkCommand.razor
NanoAgentProject.HermesWebApp/Components/HermesLiveReply.cs
NanoAgentProject.HermesWebApp/Components/HermesManageError.cs
NanoAgentProject.HermesWebApp/Components/HermesMemoryPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesMemoryPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesMessengerGroupsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesMicrophoneError.cs
NanoAgentProject.HermesWebApp/Components/HermesModelModePicker.razor
NanoAgentProject.HermesWebApp/Components/HermesModelModePicker.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesNotificationCenter.razor
NanoAgentProject.HermesWebApp/Components/HermesNotificationFeed.cs
NanoAgentProject.HermesWebApp/Components/HermesOfficeView.razor
NanoAgentProject.HermesWebApp/Components/HermesOfficeView.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesPendingVoice.cs
NanoAgentProject.HermesWebApp/Components/HermesPreviewBrowser.razor
NanoAgentProject.HermesWebApp/Components/HermesPreviewBrowser.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesProfilePanel.razor
NanoAgentProject.HermesWebApp/Components/HermesProfilePanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesProjectDialog.razor
NanoAgentProject.HermesWebApp/Components/HermesProjectDialog.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesProjectFilter.cs
NanoAgentProject.HermesWebApp/Components/HermesProjectsNav.razor
NanoAgentProject.HermesWebApp/Components/HermesProjectsNav.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesResultFiles.cs
NanoAgentProject.HermesWebApp/Components/HermesResultsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesResultsPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesScheduleFormat.cs
NanoAgentProject.HermesWebApp/Components/HermesSchedulePanel.History.cs
NanoAgentProject.HermesWebApp/Components/HermesSchedulePanel.razor
NanoAgentProject.HermesWebApp/Components/HermesSchedulePanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSecretsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesSessionProjectMenu.razor
NanoAgentProject.HermesWebApp/Components/HermesSessionProjectMenu.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSessionTree.cs
NanoAgentProject.HermesWebApp/Components/HermesSettingsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesShareDialog.razor
NanoAgentProject.HermesWebApp/Components/HermesSitesPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesSitesPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSkillRecorder.razor
NanoAgentProject.HermesWebApp/Components/HermesSkillRecorder.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSkillsPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesSkillsPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSlashController.cs
NanoAgentProject.HermesWebApp/Components/HermesSlashLibrary.cs
NanoAgentProject.HermesWebApp/Components/HermesSlashMenu.razor
NanoAgentProject.HermesWebApp/Components/HermesSlashMenu.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSoundPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesSoundPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSpendFormat.cs
NanoAgentProject.HermesWebApp/Components/HermesSpendPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesSpendPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesSubSessionStrip.razor
NanoAgentProject.HermesWebApp/Components/HermesTasksPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesTasksPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesTeamPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesTeamPanel.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesTelegramConnectionProgress.razor
NanoAgentProject.HermesWebApp/Components/HermesTemplateInstallDialog.razor
NanoAgentProject.HermesWebApp/Components/HermesTemplateShare.cs
NanoAgentProject.HermesWebApp/Components/HermesTemplatesPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesTerminalPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesTerminalPanel.razor.css
NanoAgentProject.HermesWebApp/Components/HermesThemeLamp.razor
NanoAgentProject.HermesWebApp/Components/HermesToolNames.cs
NanoAgentProject.HermesWebApp/Components/HermesTopbar.razor
NanoAgentProject.HermesWebApp/Components/HermesTopbar.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesTranscriptContinuity.cs
NanoAgentProject.HermesWebApp/Components/HermesTurnCosts.cs
NanoAgentProject.HermesWebApp/Components/HermesVoiceMode.razor
NanoAgentProject.HermesWebApp/Components/HermesVoiceRetryBar.razor
NanoAgentProject.HermesWebApp/Components/HermesWhatsNewPanel.razor
NanoAgentProject.HermesWebApp/Components/HermesWhatsNewText.cs
NanoAgentProject.HermesWebApp/Components/HermesWorkComposer.razor
NanoAgentProject.HermesWebApp/Components/HermesWorkComposer.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesWorkFormat.cs
NanoAgentProject.HermesWebApp/Components/HermesWorkSubtasks.razor
NanoAgentProject.HermesWebApp/Components/HermesWorkingSessions.cs
NanoAgentProject.HermesWebApp/Components/HermesWorkspaceNav.razor
NanoAgentProject.HermesWebApp/Components/HermesWorkspaceNav.razor.cs
NanoAgentProject.HermesWebApp/Components/HermesWorkspaceText.cs
NanoAgentProject.HermesWebApp/Pages/HermesWorkAgentTree.razor
NanoAgentProject.HermesWebApp/Pages/HermesWorkAgentTree.razor.css
NanoAgentProject.HermesWebApp/Pages/Home.AccessMode.cs
NanoAgentProject.HermesWebApp/Pages/Home.Activity.cs
NanoAgentProject.HermesWebApp/Pages/Home.Agents.cs
NanoAgentProject.HermesWebApp/Pages/Home.AppActions.cs
NanoAgentProject.HermesWebApp/Pages/Home.Back.cs
NanoAgentProject.HermesWebApp/Pages/Home.Branch.cs
NanoAgentProject.HermesWebApp/Pages/Home.Channels.cs
NanoAgentProject.HermesWebApp/Pages/Home.Chat.cs
NanoAgentProject.HermesWebApp/Pages/Home.CheckIn.cs
NanoAgentProject.HermesWebApp/Pages/Home.ComposerDrafts.cs
NanoAgentProject.HermesWebApp/Pages/Home.DemoOffer.cs
NanoAgentProject.HermesWebApp/Pages/Home.GroupChats.cs
NanoAgentProject.HermesWebApp/Pages/Home.GuestTrial.cs
NanoAgentProject.HermesWebApp/Pages/Home.Memory.cs
NanoAgentProject.HermesWebApp/Pages/Home.ModelModes.cs
NanoAgentProject.HermesWebApp/Pages/Home.NoticeDismissal.cs
NanoAgentProject.HermesWebApp/Pages/Home.Notifications.cs
NanoAgentProject.HermesWebApp/Pages/Home.Onboarding.cs
NanoAgentProject.HermesWebApp/Pages/Home.Payments.cs
NanoAgentProject.HermesWebApp/Pages/Home.Pets.cs
NanoAgentProject.HermesWebApp/Pages/Home.Projects.cs
NanoAgentProject.HermesWebApp/Pages/Home.RecordedSkills.cs
NanoAgentProject.HermesWebApp/Pages/Home.Results.cs
NanoAgentProject.HermesWebApp/Pages/Home.Schedule.cs
NanoAgentProject.HermesWebApp/Pages/Home.SessionAgents.cs
NanoAgentProject.HermesWebApp/Pages/Home.SessionListView.cs
NanoAgentProject.HermesWebApp/Pages/Home.SessionRecovery.cs
NanoAgentProject.HermesWebApp/Pages/Home.Sessions.cs
NanoAgentProject.HermesWebApp/Pages/Home.Settings.cs
NanoAgentProject.HermesWebApp/Pages/Home.Share.cs
NanoAgentProject.HermesWebApp/Pages/Home.Sites.cs
NanoAgentProject.HermesWebApp/Pages/Home.Skills.cs
NanoAgentProject.HermesWebApp/Pages/Home.Slash.cs
NanoAgentProject.HermesWebApp/Pages/Home.Startup.cs
NanoAgentProject.HermesWebApp/Pages/Home.SubSessions.cs
NanoAgentProject.HermesWebApp/Pages/Home.Templates.cs
NanoAgentProject.HermesWebApp/Pages/Home.Temporary.cs
NanoAgentProject.HermesWebApp/Pages/Home.Triggers.cs
NanoAgentProject.HermesWebApp/Pages/Home.Turns.cs
NanoAgentProject.HermesWebApp/Pages/Home.Update.cs
NanoAgentProject.HermesWebApp/Pages/Home.Usage.cs
NanoAgentProject.HermesWebApp/Pages/Home.Voice.cs
NanoAgentProject.HermesWebApp/Pages/Home.WhatsNew.cs
NanoAgentProject.HermesWebApp/Pages/Home.Work.cs
NanoAgentProject.HermesWebApp/Pages/Home.WorkingSessions.cs
NanoAgentProject.HermesWebApp/Pages/Home.razor
NanoAgentProject.HermesWebApp/Pages/Home.razor.cs
NanoAgentProject.HermesWebApp/Pages/NotFound.razor
NanoAgentProject.HermesWebApp/Pages/NotFound.razor.css
```

## External primary references checked 2026-11-12

- https://v2.tauri.app/start/frontend/ — Tauri supports HTML/CSS/JavaScript frontend stacks and static assets; its Rust host does not require a Rust UI.
- https://v2.tauri.app/security/capabilities/ — capabilities scope native access to windows/webviews; remote content access is a deliberate separate security decision. Existing project rules are stricter: cloud window has no IPC.
- https://svelte.dev/docs/svelte/custom-elements — Svelte can compile custom elements for use in other frontend environments, with lifecycle/context/shadow-DOM limitations. This makes an island an option to investigate, not a drop-in portability guarantee for Svelte Flow.
- https://learn.microsoft.com/en-us/aspnet/core/blazor/javascript-interoperability/?view=aspnetcore-10.0 — Blazor supports .NET/JS interoperability; ownership of DOM and render trees must be respected. This supports evaluating staged integration without requiring backend rewrite.

# 10. Architecture Decision Records

Baseline adoption date: July 23, 2026. All decisions have **Accepted** status unless explicitly stated otherwise. A change requires a new ADR, not a silent deviation in code.

---

## ADR-001 — PiUI is a shell over Pi, not a new harness

**Context:** Pi already owns providers, agent loop, tools, extensions, compaction, and sessions.

**Decision:** PiUI delegates all agent behavior to Pi and adds GUI/process/data adapters.

**Rejected:** its own model/provider layer; importing Pi sessions into a new format; forking Pi core within the UI.

**Consequences:** dependency on RPC/SDK capabilities and a need for honest fallbacks. In return, CLI/PiUI use one history and ecosystem.

**Reconsideration:** only if Pi stops providing a usable embedding/API and upstream collaboration is impossible.

---

## ADR-002 — Tauri 2 + Rust + Svelte 5

**Context:** Windows/Linux, a low footprint, TypeScript-friendly extension UI, and reliable process management are required.

**Decision:** Tauri host in Rust, Svelte 5 frontend, Vite static build.

**Rejected:** Electron (bundled Chromium/Node footprint), Flutter/Qt (worse web-extension fit), browser-only localhost app (lifecycle/security/distribution), native per-platform UIs (cost of parity).

**Consequences:** platform WebView differences become part of the test matrix; the Rust boundary requires typed contracts.

**Reconsideration:** if SPIKE-08 shows a hard budget/platform blocker that cannot be resolved.

---

## ADR-003 — Pi RPC is the primary runtime adapter

**Context:** RPC is officially intended for custom UIs and provides process isolation.

**Decision:** launch `pi --mode rpc`, read/write JSONL through the Rust supervisor.

**Rejected:** embed SDK in desktop host by default; screen-scraping TUI; pseudo-terminal automation.

**Consequences:** several TUI APIs are unavailable; PiUI SDK/bridge gaps are needed. A Pi crash does not have to crash the shell with it.

**Reconsideration:** if G0 discovers unresolvable startup/shutdown/session-selection problems. An SDK adapter is permitted behind the same interface after a separate ADR.

---

## ADR-004 — One process per live session, dormant history without a process

**Context:** a project can have hundreds of sessions; parallel turns require independent state.

**Decision:** a process slot only for active/running sessions, capped pool, and idle eviction.

**Rejected:** one global Pi process for the entire app; one process for every session in the sidebar; process per turn.

**Consequences:** supervisor complexity and resource budgets; good fault isolation and multi-session readiness.

**Reconsideration:** if Pi offers an official multi-session server with equivalent isolation/semantics.

---

## ADR-005 — Pi JSONL is the source of truth

**Context:** CLI and PiUI must continue the same sessions.

**Decision:** read JSONL for discovery/indexing, change active state only through Pi.

**Rejected:** import/export into a PiUI chat DB; direct editing of entries; copies of sessions as authoritative.

**Consequences:** the scanner must withstand external writes/format evolution. Deleting the PiUI DB is safe for history.

**Reconsideration:** not planned without changing the product philosophy.

---

## ADR-006 — SQLite only for registry/UI metadata/rebuildable index

**Context:** fast sidebar/search/drafts must not require starting Pi or fully parsing everything each time.

**Decision:** local SQLite, FTS optional; session projection rebuildable.

**Rejected:** JSON settings-only for all indexes; storing the full authoritative conversation; remote DB.

**Consequences:** migrations and a reindex flow, but fast queries and corruption isolation.

**Reconsideration:** if measurements show that the scanner without a DB satisfies every scale; the metadata DB will likely remain anyway.

---

## ADR-007 — Managed, system, and custom Pi runtime profiles

**Context:** the public app needs reproducibility; developers need current/forked Pi.

**Decision:** one adapter with three runtime modes; managed is recommended for public release. The managed runtime primarily uses an official standalone Pi release artifact with a verified checksum, or a reproducible build from versioned upstream source; the application does not run npm install/update.

**Rejected:** bundled runtime only; PATH only; npm install mutation by PiUI.

**Consequences:** compatibility probe, separate update/rollback, clear diagnostics.

**Reconsideration:** if Pi is distributed as a stable embeddable library/server with better lifecycle.

---

## ADR-008 — Frontend receives no direct shell/filesystem access

**Context:** WebView displays untrusted model/tool/extension content.

**Decision:** only allowlisted typed Tauri IPC; Rust validates paths/permissions.

**Rejected:** Tauri shell plugin exposed to UI; generic read/write/exec commands; Node integration.

**Consequences:** more host API work, substantially smaller attack surface.

**Reconsideration:** not planned; new capabilities are added through narrow APIs.

---

## ADR-009 — Four tiers of extensibility

**Context:** existing Pi extensions, a simple GUI extension path, and full interface replacement must all be supported simultaneously.

**Decision:** Tier 0 backend-only; Tier 1 declarative; Tier 2 sandboxed rich views; Tier 3 trusted global shell.

**Rejected:** arbitrary JS in the core DOM; requiring a UI manifest from every Pi extension; prohibiting full customization.

**Consequences:** a capability broker, schema/versioning, and safe mode are mandatory.

**Reconsideration:** tiers may be extended in a major SDK version, but isolation principles remain.

---

## ADR-010 — Semantic slots instead of coordinates/DOM selectors

**Context:** extensions must survive responsive layout and redesign.

**Decision:** the manifest specifies semantic contribution slot/order/when.

**Rejected:** CSS selectors, pixel coordinates, React/Svelte component injection into the core tree.

**Consequences:** not every experimental layout is possible in Tier 1; Tier 2/3 cover complex cases.

**Reconsideration:** slots are added compatibly based on usage, without exposing the internal DOM.

---

## ADR-011 — Generic fallback and raw inspectability are mandatory

**Context:** a session may contain entries from a disabled/incompatible extension.

**Decision:** every custom tool/message/view renderer falls back to a safe generic card; raw payload is available by action.

**Rejected:** hide unknown entries; error the whole timeline; hard dependency on renderer package.

**Consequences:** the session remains readable; the raw inspector must be protected and sensitive content redacted.

**Reconsideration:** not planned.

---

## ADR-012 — Generic files are passed as references, images through RPC

**Context:** Pi RPC directly supports image input, but has no general binary attachment abstraction.

**Decision:** images encoded through Pi RPC; project/external docs represented as explicit path/resource references, optional managed copy.

**Rejected:** read every file into the prompt; promise native PDF understanding; automatically copy into the repository.

**Consequences:** honest UX and small payloads; tools/extensions are responsible for reading/processing documents.

**Reconsideration:** when Pi provides a typed general attachment API.

---

## ADR-013 — Capability negotiation is more important than version checks

**Context:** Pi RPC evolves; forks/custom builds may have different features.

**Decision:** probe the runtime and expose named capabilities; version is used for diagnostics/known compatibility, not as the sole branch logic.

**Rejected:** `if version >= x` everywhere; optimistic UI with runtime errors.

**Consequences:** initial probe complexity, but forward/fork compatibility.

**Reconsideration:** if Pi introduces a stable formal capability endpoint — the adapter is simplified, while the principle remains.

---

## ADR-014 — Svelte/Vite without SvelteKit and without Tailwind in the core

**Context:** there are no SSR/web routes; a small, controlled design system is required.

**Decision:** Svelte 5 + Vite, CSS custom properties/scoped CSS, selective headless primitives.

**Rejected:** SvelteKit adapter-static without need; full component kit; utility DSL as a public extension contract.

**Consequences:** more custom component styles, less framework surface, and stable semantic tokens.

**Reconsideration:** only if an actual routing/build need justifies a framework layer.

---

## ADR-015 — Git, terminal, worktrees, and IDE features are outside the 1.0 core

**Context:** Codex App inspiration can easily turn PiUI into a heavy IDE.

**Decision:** the core is limited to projects/sessions/chat/runtime/extensions. Everything else is packages.

**Rejected:** embed diff/file explorer/terminal “immediately, since this is a coding app.”

**Consequences:** a minimal product; the Extension SDK must have enough slots/APIs for future features.

**Reconsideration:** after 1.0 based on usage, through a separate ADR and performance budget.

---

## ADR-016 — Safe mode and immutable recovery layer

**Context:** a trusted shell can completely alter the UI and can fail/be malicious.

**Decision:** host-owned startup shortcut/menu, core shell fallback, permission/integrity dialogs outside extension control.

**Rejected:** shell extension replaces the entire trusted app; recovery only through settings inside the shell.

**Consequences:** a small immutable host surface is mandatory even with “complete” UI replacement.

**Reconsideration:** not planned.

---

## ADR-017 — No remote telemetry/account/cloud backend in 1.0

**Context:** local-first tool, sensitive prompts/code/secrets, minimalism.

**Decision:** local structured logs and a user-exported diagnostic bundle; no automatic telemetry.

**Rejected:** default analytics/crash upload; required PiUI account; cloud sync.

**Consequences:** less production observability; high-quality local diagnostics and an opt-in future ADR are important.

**Reconsideration:** only with an explicit privacy model, user control, and a separate product decision.

---

## ADR-018 — Signed UI/runtime updates are separate

**Context:** PiUI and Pi can update at different cadences; runtime compatibility is critical.

**Decision:** signed desktop updater and separate signed managed Pi manifest/artifact with rollback; the manifest records upstream origin/version/hash, target, and compatibility range.

**Rejected:** silently run the latest PATH Pi; bundle runtime forever with the app; npm update on startup.

**Consequences:** release infrastructure is more complex, but reproducibility and rollback are better.

**Reconsideration:** if upstream provides a signed stable runtime channel/API that can be safely delegated.

---

## ADR-019 — Performance budgets are release gates

**Context:** “lightweight” cannot be guaranteed by an architectural slogan.

**Decision:** measure packaged builds on fixed hardware; hard budgets block release; PiUI and Pi memory are separated and totaled.

**Rejected:** bundle size only; dev-mode impressions; hide child processes.

**Consequences:** the performance harness evolves from early phases; dependency additions require cost awareness.

**Reconsideration:** budgets are calibrated only using documented evidence/reference hardware, not to make the current build pass.

---

## ADR-020 — Do not directly fork an existing desktop agent UI

**Context:** OpenCovibe/Hermes provide useful patterns, but have different session/runtime semantics and feature scope.

**Decision:** a clean PiUI repository; selectively port small licensed patterns/components with attribution and tests.

**Rejected:** fork Electron Hermes; relabel Codex UI; reuse another app’s session DB/protocol as the core.

**Consequences:** more initial work, less inherited complexity and semantic mismatch.

**Reconsideration:** if a project is found that already uses Pi RPC, has a compatible license/architecture, and confirmed quality budgets.

---

## ADR-021 — External ecosystem evidence is observational until PiUI-signed release policy is selected

**Context:** the public npm registry may provide SRI, registry signature, and SLSA source facts, but those facts apply to a specific upstream tarball and do not determine the PiUI runtime/channel policy.

**Decision:** PiUI may retain a limited, exact-byte, locally authored observed summary and verify its internal consistency offline. Until raw registry signature/key, Sigstore DSSE/certificate, and Rekor inclusion material are retained, this verification is structural rather than cryptographic upstream verification. Such a packet is always non-authorizing: the npm identity/key is not added to the production keyring and is not converted into a bundle, supervisor, or launch capability. Only a future PiUI-signed policy with signer roles, key roll/revocation, channel/sequence, acquisition, SBOM, and rollback can select independently authenticated external evidence as one of its inputs.

**Rejected:** use the npm key as a PiUI production key; treat `npm audit signatures` as a trust root; authorize a global install, archive, or executable by version/SRI/attestation; run npm from the runtime.

**Consequences:** the packet is useful as durable review input and a regression fixture, but does not close any Phase 0 or managed-runtime activation gate.

**Reconsideration:** only together with an approved signed release policy and handle-bound installation/launch design.

---

## ADR-022 — Cache-first catalog with incremental JSONL reconciliation

**Context:** synchronous full discovery blocked the sidebar for tens of seconds and repeatedly created parser/tree/timeline allocations for already known sessions. At the same time, Pi JSONL must remain the source of truth, and a stale catalog must not authorize mutation.

**Decision:** the sidebar receives the last-indexed SQLite catalog immediately through a versioned v7 snapshot. The host starts bounded per-project reconciliation separately: no-follow identity and metadata/prefix-tail evidence allow an unchanged source to be skipped; a changed source undergoes streaming LF metadata parsing and a strong full revision hash. The scanner commits one generation-stamped batch; deletion is permitted only after a complete sweep. The watcher sends the UI only an opaque lossy hint, not a path/event payload. The selected timeline and runtime admission use a separate strong identity-bound observation, not catalog freshness.

**Rejected:** block the list API on a full scan; treat mtime/tail hash as revision proof; store the authoritative transcript in SQLite; expose raw filesystem watcher events to the WebView; global refresh lock for all projects.

**Consequences:** the SQLite migration stores host-private fingerprint evidence; legacy rows are shown cache-first and backfilled during the next reconciliation. Cold rebuild remains read-only and bounded; a same-stat rewrite requires full integrity reconciliation/strong observation. IPC v7 has a snapshot watermark for recovery after missed/reordered events.

**Reconsideration:** if Pi provides official session-change/revision/lock capabilities with equivalent cross-platform semantics.


---

## ADR-023 — Native multi-harness workspaces and optional orchestration

**Status:** Accepted product direction on September 6, 2026; runtime activation remains conditional on version-specific evidence.

**Context:** The user explicitly requested Prime Agent and Codex as distinct native harnesses in normal project/session flows, configurable mixed-harness teams and pipelines, reusable commands, and a redesigned desktop UX. A model-provider switch is not a harness adapter. The previous Pi-only product scope cannot express that request.

**Decision:** Keep Tauri/Svelte and the thin-shell rule. Generalize workspace identity independently of immutable native session/member harness identity. Add explicit versioned native adapters for Prime Agent and Codex; preserve the existing Pi adapter and history. Native runtimes own model/provider clients, agent/tool loops, authentication, compaction, branching and transcripts. Any SDK bridge runs in an owned host-side process, never the WebView, and must pass lifecycle tests before activation. Do not assume shared Prime daemon ownership; an isolated non-default endpoint or a proven in-process SDK execution boundary is required.

Agent definitions, team topology, pipeline definitions, reusable launch commands and durable run state belong to a separate harness-neutral orchestration module. It schedules native work and checks spawn/send/read authority; it does not execute model tools or reproduce a harness agent loop. The optional desktop contribution is lazy-loaded and retains a plain session mode. Until generic rich extension views ship, the first-party contribution uses the same narrow host contract, with safe mode and immutable approval/recovery UI outside its control.

Native histories remain authoritative in their native formats. PiUI's index stays rebuildable. User-authored definitions, immutable run snapshots, delivery state and task journals are separately persisted application data, not cache and not a second chat transcript. A native session reference is opaque to the UI. Credentials, native paths and process handles stay host-private.

Permissions distinguish native-enforced, coordinator-enforced, advisory and unsupported. Unsupported mandatory requests fail before execution; prompt text/tool visibility is not an OS sandbox. Spawn hierarchy, messaging edges and observation permissions are separate policies. Delegation cannot widen authority. Recovery marks uncertain side effects for reconciliation rather than blindly replaying them. Closing a window, stopping a turn, stopping a run and stopping an owned runtime are separate operations.

**Supersedes narrowly:** the Pi-only routing wording of ADR-001/003/005, the exclusion of first-party optional team/pipeline surfaces in ADR-015, and the assumption in ADR-006 that every PiUI-owned datum is rebuildable. All no-loop/no-provider, trust, source-of-truth, containment and extension-isolation invariants remain in force. Existing v1-v10 wire formats remain frozen; new contracts require compatibility fixtures.

**Rejected:** putting an agent loop in Svelte/Rust; a privileged mandatory Prime/DSH parent for all harnesses; treating Codex-in-Prime model selection as Codex execution; converting Codex history to Pi JSONL; enabling Prime by removing its guard before evidence; shell strings or credentials in frontend contracts; advertising advisory file/message policies as hard isolation.

**Proof required:** isolated native Prime and Codex lifecycle/protocol evidence; normal create/send/stop/reopen/approval flows; independently active sessions; mixed-harness delegation and denied routing; persisted definition/run recovery; keyboard/safe-mode/generic fallbacks; Windows native E2E plus Linux platform evidence where available; startup/rendering/RSS smoke without invented performance claims.


**Implemented lifecycle semantics (workspace v11):** A native ID or reserved path is not persistence proof. Only a known-absent, never-materialized empty draft may reopen through a fresh native session while keeping its opaque PiUI identity. Existing, corrupt, inaccessible or previously materialized history must not become an empty replacement. Materialization truth is monotonic; native history remains authoritative. Cached observed model metadata is display state, not an ordinary-open override; explicit create/profile configuration stays explicit. Graceful close requires both the native disposal acknowledgement and owned containment cleanup. UI error recovery reconciles host state while retaining the failure warning, never fabricating a successful acknowledgement.


## ADR-024 — Shared native Codex transport and orchestration v2

**Status:** Accepted and implemented September 6, 2026, following the user's
explicit request for Rust-backed multi-agent execution and customizable prompts.

**Decision:** Managed Codex sessions in the same canonical workspace and Codex
home share an owned Rust app-server. Native threads retain separate adapters,
request IDs, event streams and approvals. Control admission is serialized after
an observed native overload response; model turns remain concurrent. Normal
session retirement interrupts its active turn, unsubscribes its thread and
leaves other sessions alive. A shared native failure invalidates all owners;
emergency trust/protocol retirement terminates the contained workspace process.
Prime remains a separate native SDK adapter. No global CLI installation changes.

Profiles may replace the Codex base prompt, including empty text, independently
of additive instructions. This does not remove project/tool/permission context.
Dynamic spawning may only select an already authorized snapshotted profile.
The original launch graph is retained separately from its evolving effective
graph. New agents get parent messaging by default; team-wide messaging requires
an explicit saved option. Event-driven wait requires observation permission and
returns the child's native result. No new provider client or agent loop is added.

Orchestration commands/events and run schema are v2. Version-one runs migrate
on read; absent options preserve native prompts and parent-only communication.
The existing storage directory/envelope remain stable. Historical native
transcripts are neither deleted nor converted. The Legacy history navigation
and alternate page are removed at the user's request; the classic development
compatibility entry remains outside normal navigation.

**Evidence and limits:** See [research and runtime evidence](AGENT_SYSTEM_REVIEW.md).
The local 200-request test is transport evidence, not a production throughput
or model-quality guarantee. No public fork was verified as the author's paid
fork. Arbitrary channels and model-authored security profiles are outside the
implemented surface; Linux lifecycle remains unverified.

## ADR-025 — One graph, adapter-owned capabilities and monotonic delegation

Accepted 2026-09-06. The Systems view edits profiles, a team, a dependency DAG and
its saved launch reference in one place. Result edges order tasks and deliver
native result references. Messaging, observation and delegation are separate
permissions; a message cycle does not imply an execution cycle. Profiles retain
native harness selection, so a result edge can connect Codex and Prime.

Orchestration IPC/run schema is v3. The host saves graph definitions in one
revision-checked durable transaction. v1/v2 recorded runs migrate in memory to
v3 without rewriting native histories. Existing advanced definitions remain
editable using their original editors; the graph refuses shapes it cannot
round-trip rather than losing assignments or external child templates.

Reasoning, explicit Standard/Fast and resource overrides are snapshotted per
profile and forwarded to the native launch adapter. Codex Standard sends native
`default`, avoiding inheritance of a global Fast setting. Codex skills use native
`skills.config`; MCP overrides use the configured server's `enabled` field.
Prime skill filtering uses the SDK resource loader. Prime MCP isolation and
Codex arbitrary strict tool allowlists remain unsupported and fail closed.
Resource availability is not OS confinement.

The coordinator rejects children with higher file privileges, removed denials,
wider native tool allowlists, removed disabled resources, or wider child-profile
grants. Same-harness native defaults are comparable; cross-harness defaults are
not. This applies to dynamic profile spawns and predefined controlled spawns.

Sources and represented patterns:
- AutoGen Teams: https://microsoft.github.io/autogen/stable/user-guide/agentchat-user-guide/tutorial/teams.html
  Round-robin, selector and handoff teams differ in who selects the next speaker.
- LangGraph Swarm: https://github.com/langchain-ai/langgraph-swarm-py
  Handoff is an explicit transfer of control, not just a dependency edge.
- Codex speed: https://learn.chatgpt.com/docs/agent-configuration/speed
- Codex configuration schema: https://github.com/openai/codex/blob/main/codex-rs/core/config.schema.json
- Video analysis and timestamps remain in AGENT_SYSTEM_REVIEW.md.

The implemented presets are sequential tasks, parallel independent tasks,
workers followed by a supervisor, and peer messaging. They configure actual
edges, not labels that change hidden scheduler behavior. Autonomous selector
loops, dynamic channels/groups, durable handoff and persistent round-robin teams
are not represented as completed features. Implementing them requires explicit
native event/lifecycle contracts and termination semantics, not another LLM loop
inside PiUI. No arbitrary round or agent cap is introduced.

English/Russian selection is local UI metadata, defaults to English and survives
restart. User text and native outputs retain their original language. Layout
positions are also rebuildable local UI metadata, separate from durable tasks.

---

## ADR-026 — PiUI is a workbench for agent harnesses and multi-agent pipelines

**Status:** Accepted 2026-09-26 (owner delegated product decisions; see
`docs/PLAN_2026-09-26_RU.md`).

**Decision:** PiUI is the everyday desktop workbench for native agent harnesses
(Codex, Claude Code, Pi, Hermes, Prime Agent and ACP agents) and the place to
design, run and observe multi-agent pipelines. It is no longer "a minimal shell on
top of Pi". The core invariants stay: harnesses own inference, tools,
credentials and history; PiUI never adds a provider client or its own agent
loop; no general shell/filesystem API in the WebView; explicit project trust;
safe mode; generic fallbacks.

**Consequences:** product docs, README and AGENTS.md describe the multi-harness
workbench. Features are still evaluated as "could this be a plugin?", but the
chat workbench (diff review, worktrees, inbox) and the pipeline editor are core.

## ADR-027 — UI stack: Svelte 5 runes, headless primitives, Svelte Flow

**Decision:** new UI code uses Svelte 5 runes, the shared design tokens and the
primitives in `src/lib/ui` (built on bits-ui, MIT), Lucide icons (ISC) bundled
locally, and Svelte Flow (MIT) with dagre for graph editing. No Tailwind or
utility-class DSL (ADR-014 stands). The first-paint asset budget is measured in
gzip (the WebView loads local files); raw bytes are still reported.

**Consequences:** legacy components migrate as screens are rebuilt; the previous
shell stayed reachable at `?view=legacy` until parity and was removed after the
0.2.2 test release ([CLASSIC_PARITY.md](CLASSIC_PARITY.md)).

## ADR-028 — Open harness registry and version ranges

**Decision:** a harness id is a string validated by a host-side registry of
descriptors (transport, discovery, version range, capability manifest, policy
table, history format). Closed enums across Rust/TS contracts are replaced by
registry lookups. Harness versions are accepted by tested ranges with capability
checks at start and explicit degradation instead of exact pins. A generic ACP
adapter covers ACP agents; richer native adapters remain for Pi, Codex, Prime,
Hermes and Claude Code. *(ADR-045, 2026-11-11: only the minimum of a tested
range is enforced; its ceiling is advisory and the handshake decides.)*

## ADR-029 — Claude Code runs only on the user's Claude subscription

**Decision (owner requirement):** the Claude Code adapter drives the user's own
installed, unmodified `claude` executable in headless stream-json mode with the
control protocol. PiUI scrubs API-key and cloud-provider variables from the
child environment, never passes `--bare`, and refuses sessions whose reported
auth is not the first-party subscription login. Sign-in happens only in Claude
Code's own flow; PiUI never reads, copies or stores credentials. Pipeline agents
on Claude Code run under the same subscription.

**Consequences (2026-09-26):** paid extra usage is never used either: fast mode
is unsupported (refused before launch, pinned off per session with
`CLAUDE_CODE_DISABLE_FAST_MODE=1` and an inline `--settings` layer) and a session
that reports extra-usage billing is stopped. A refused login is the typed
`SIGN_IN_REQUIRED` status with fixed guidance to run `claude` and `/login`. The
host accepts Claude Code by version range (`>=2.1.0 <3.0.0`) and adds
`claude-code` as an additive harness identity (ADR-028). *(ADR-045: the
`<3.0.0` ceiling is advisory, so a 3.x release launches as "Newer than tested";
the minimum, the `(Claude Code)` identity and the subscription checks stay
enforced.)*

## ADR-030 — Pipeline document v5 (planned)

**Decision:** the pipeline becomes a first-class stored document (nodes, edges,
inputs, triggers, positions, limits) with migration from system-file v1–v4.
The node catalog adds one-shot LLM calls through the harness, scripts, loops
with explicit limits, map/fan-out, merge, sub-pipelines and human input. Data
mapping uses a small expression language evaluated in Rust without `eval`.
Until then the Svelte Flow editor edits the existing agent-graph model.

**Status (orchestration v6.2):** the first two node kinds ship ahead of the
document as an additive step `executor` on the existing graph. An `llm` step is
exactly one native turn of its profile through the harness adapter (no PiUI
provider client): no follow-up, no messages, observation or delegation, a
read-only, network-denied profile without allowed tools or enabled resources,
and an empty native tool allowlist where the adapter enforces one. Where it
cannot (Codex), the read-only sandbox is the only boundary and the manifest
says so; harnesses without a read-only mode refuse the step. Scripts: ADR-033.
An existing node changes between agent, model call and script in the editor
(one undo step): it keeps its id, name, position, result/route connections,
result fields, condition, review and approval; what the new type cannot keep
(messages, observation, delegation, on-call mode, input mappings for a script,
least-authority profile changes) and data it discards (code, task/prompt,
instructions, harness and model) are listed and confirmed first.

## ADR-031 — Transactional orchestration storage (planned)

**Decision:** orchestration definitions and runs move from whole-document JSON
rewrites under one mutex to a transactional store (SQLite WAL) with per-run
locking, run archival/deletion and incremental run events. This data is
authoritative, not cache (ADR-006/023 distinction kept).

**Status:** run archival and deletion ship ahead of the new store on the
existing journal (run debugging v1, ADR-035); each is one journal generation.

## ADR-032 — Plugins run outside the WebView with explicit trust

**Status:** Accepted and implemented as plugins v1 on 2026-09-27 (plan phase
8); plugin node steps are orchestration v6.5.

**Decision:** third-party plugins may contribute harnesses, node types, MCP
tools, commands, settings, renderers, panels, themes and templates. Backend
code runs in a host-owned contained process (like harness bridges); UI runs
only in sandboxed iframes or as declarative forms rendered by PiUI. Install is
an explicit trust decision with a permission list; safe mode disables plugins;
every renderer has a generic fallback. This supersedes the earlier "arbitrary
runtime-loaded JS is not a plugin API" rule for harnesses, not the isolation
principles of ADR-009/010/016.

**Implemented as (v1):**

- **Package format.** A folder or `.zip` with `piui-plugin.json` at its top
  (`contracts/piui-plugin-v1.schema.json`, `contracts/piui-plugin-v1.ts`).
  `crates/piui-plugins` is the authority; the UI mirror
  (`host-api/pluginManifest.ts`), the SDK check (`pnpm plugin:check`) and
  both test suites share `contracts/fixtures/plugins/`. Unknown fields and
  permissions are rejected, never dropped, and validation never runs plugin
  code. Limits: 20 MiB, 8 MiB per file, 2000 files, depth 16; no links,
  junctions, reserved Windows names or case-only duplicates; a `.zip` is read
  by PiUI's own reader (stored/deflate, CRC-checked, no ZIP64, encryption or
  symlinks). The code hash is SHA-256 over every file (path, NUL, length,
  content hash, sorted), shown in the review and re-checked at every start.
- **Trust and install.** The WebView never sends a path: `plugins_v1` `pick`
  opens the host's native picker, the host validates and stages the package
  under application data and returns a review — publisher, version, every
  permission in plain words, the exact backend command line, contributions
  and, for an update, added/removed permissions and whether the code changed.
  `install` names the reviewed staging id and code hash; the host copies
  exactly that package to `plugins-v1/packages/<uuid>` (never into a
  project) and records the hash, permissions and backend entry in a
  create-only registry generation with revision checks. An update is a new
  review. "Load unpacked…" runs a development folder in place: code changes
  load with Reload, a permission or backend change needs a new review. At
  start-up every package is verified off the first-paint path; a changed
  installed package, a changed development trust or an incompatible
  `engines.piui` leaves the plugin listed with its problem and inactive.
  Safe mode lists plugins read-only: nothing is active and every change is
  refused.
- **Backend.** An optional Node.js entry that the supervisor starts lazily
  (`node <entry>` from the package folder, Node resolved like the bridges),
  contained like scripts (Windows Job Object assigned before resume, or a
  process group), with an allowlisted environment (no API keys, tokens,
  `NODE_OPTIONS` or PiUI variables) and a private data folder. JSON-RPC 2.0
  over stdio with LF-only framing and 1 MiB frames
  (`contracts/plugin-backend-v1.ts`): `initialize` (15 s), `command/execute`
  (30 s), `node/run` (the node type's timeout), `settings/changed`,
  `shutdown` (2 s grace, then the tree is killed). A backend never sends
  requests in v1; any other frame is a protocol violation that stops it. A
  timeout stops it; a crash restarts on next use after 1, 2, 4 … 60 s, and
  five crashes in ten minutes stop it until the user restarts it. Disable,
  remove, reload and quit stop the whole tree. Logs are metadata only. In v1
  a backend had the user's file and network access; plugins v2 limits it
  with Node's permission model (below).
- **Panels and the CSP change.** A panel is the plugin's static `ui.entry`
  page served by the `piui-plugin` custom protocol
  (`http://piui-plugin.localhost/<id>/…` on Windows,
  `piui-plugin://localhost/<id>/…` elsewhere) from the entry's folder only,
  and framed with `sandbox="allow-scripts"`, so it has an opaque origin, no
  same-origin access, navigation, forms or popups. It has no Tauri API
  either: Tauri treats an app-registered protocol as a local origin, but it
  injects its IPC script and invoke key into the main frame only, and the
  panel policy forbids every connection (including `ipc.localhost`). The main
  frame must therefore never show the plugin origin: panels cannot navigate
  the top window and PiUI renders links as text. On Windows the host also
  refuses every main-frame navigation to that origin (WebView2 reports
  top-level navigations only); WebKit reports frame navigations to the
  same hook, so macOS and Linux need their own guard (plugins v2, below).
  The response
  carries a per-plugin policy (`default-src 'none'`; scripts, styles, images
  and fonts only from the plugin's UI folder; no connections, frames,
  workers, forms or base URI; `sandbox allow-scripts`), shared with the UI
  and E2E stand-ins through `contracts/fixtures/plugin-panel-csp.json`. The
  app policy changes only from `frame-src 'none'` to
  `frame-src http://piui-plugin.localhost piui-plugin:` — the two spellings of
  that one origin (WebView2 maps custom schemes to `http://<scheme>.localhost`)
  — so PiUI can frame plugin panels and nothing else; `script-src`,
  `connect-src` and `style-src` are unchanged. The frame talks to PiUI only
  through the bridge (`contracts/plugin-panel-v1.ts`): a `ready`/`init`
  handshake with a per-mount channel, messages checked for source window,
  channel, 64 KiB size, 20 requests per second, method, parameters and
  permission (`context.get` needs `chat.read`, `commands.run` `commands`,
  `settings.*` `ui.settings`, `notice.show` `notifications`). A panel that
  does not say `ready` within 10 s is replaced with a generic fallback.
- **Declarative contributions.** Commands (palette and composer; declared
  text or a backend command) prepare text in the chat's message box for
  review and never send it; the same registry projects the Tier 1A
  `piui.manifest.json` commands and composer actions of Pi packages in Pi
  chats. Settings are forms PiUI renders and validates like the host.
  Themes override only the documented color tokens with checked colors and
  WCAG contrast pairs, applied through the CSSOM while PiUI shows their
  appearance. Templates are portable system files (v4) checked at install
  and opened through the normal import as a new unsaved draft.
- **Node types (orchestration v6.5).** A `plugin` step executor
  (`pluginId`, `nodeType`, flat `config`) is host work like a script: no team
  member, no input mappings, the coordinator's lease and dispatch, admitted
  only in trusted, live projects outside safe mode while the plugin is
  active with `node.run` and the configuration passes the node type's
  fields. The backend receives the script stdin document plus the
  configuration and returns text or one JSON object, recorded exactly like a
  script's stdout. Codes: `plugin-unavailable`, `plugin-config-invalid`,
  `plugin-input-unavailable`, `plugin-start-failed` (nothing ran),
  `plugin-node-failed` (plugin message as detail), `plugin-node-timeout`; a
  backend lost mid-run leaves the step uncertain and it is never replayed.
- **ACP agents.** A plugin's ACP descriptors join Settings → Harnesses as
  `source: plugin` (`harness-registry-v1`, additive) and still need the
  user's exact command-line trust (ADR-034) before they run; an id another
  agent uses is not added, and the agent leaves with its plugin
  (`PLUGIN_OWNED`).

**Contracts:** new `plugins_v1`, `plugin_command_v1`, `plugin_template_v1`
and the `piui://plugins-v1` event (`contracts/plugins-v1.ts`); the backend
and panel protocols above; additive `harness-registry-v1` fields; the
orchestration v6.5 `plugin` executor, also accepted by system file v4.

**Not in v1:** MCP tool, renderer, status-item, keybinding and sidebar or
right-panel contributions; harness adapters other than ACP descriptors;
project-local plugins; backend requests to the host; signed packages or a
catalog; any enforcement of `network` or project-folder permissions.

**Plugins v2 (2026-09-27):**

- **Backends under Node's permission model.** Every backend starts as
  `node --permission --allow-fs-read=<package> --allow-fs-read=<data folder>
  --allow-fs-write=<data folder> [--allow-net] <entry>`. `project.read` adds
  `--allow-fs-read` and `project.write` also `--allow-fs-write` for the
  project folder of a request, exactly as the request spells it; a backend
  started for other projects restarts with the new folder added only while
  it is idle, and a busy one refuses the request before anything is sent.
  `--allow-child-process`, `--allow-worker`, `--allow-addons`,
  `--allow-wasi` and the inspector are never passed. `--allow-net` exists
  only in newer Node.js: PiUI probes the flags the Node.js in use accepts
  (`process.allowedNodeEnvironmentFlags`, cached per executable, never on
  the first-paint path) and, without `--allow-net`, the review says that an
  undeclared network access cannot be blocked. A Node.js without the
  permission model (older than 22.13) does not start backends at all
  (backend state `unsupported`). The review and Settings show the exact
  flags (the data folder is named before the review) and what is enforced;
  they also say that Node documents its model as a guard against mistakes,
  not against deliberately malicious code — plugins remain trusted code and
  PiUI still does not call this a sandbox. Verified with real Node.js
  22.17, 22.23 and 24.13 (reads, writes and `child_process` denied;
  `--allow-net` was not available to test). `plugins-v1` v1.1 (additive):
  `limits` on the backend and the review, state `unsupported`.
- **Manifest version 2.** `piui-plugin-v2.schema.json` / `piui-plugin-v2.ts`
  add `statusItems`, `keybindings` and `renderers` and the permissions
  `ui.status` and `ui.renderer`; the host validates each manifest with the
  schema of its declared version, so a v1 manifest keeps its exact meaning
  and cannot use v2 fields. One typed manifest serves both (v2 fields are
  empty for v1). New problem code `unknown-command`. `create-plugin` writes
  version 2.
- **Status items and keybindings.** Declarative only: static text (1–24
  characters) with an optional command, and `Mod(+Alt)?(+Shift)?+key`
  bindings for the plugin's own commands. `plugin_command_v1` accepts the
  origins `status` and `keybinding` only for a command a status item (with
  `ui.status`) or keybinding names. PiUI's own shortcuts
  (`PLUGIN_RESERVED_SHORTCUTS`, kept in step with the app by a test that
  scans its handlers) always win and a key two active plugins share runs
  neither; Settings shows every conflict instead of resolving it silently.
  A binding is not a manifest error even on a reserved key, because PiUI's
  shortcuts change between versions and must not deactivate an installed
  plugin. The status bar and the key handler load after first paint and
  appear only while an active plugin contributes something.
- **Chat renderers.** A renderer is the plugin's `ui.entry` page in the same
  sandboxed frame, policy and bridge as a panel (`plugin-panel-v1` v1.1,
  additive: `init.renderer`, the `activity` event and `frame.resize` with
  `ui.renderer`), shown inside an opened tool row whose native tool name it
  declares. The activity is bounded plain data (48 KiB of text, marked when
  cut), never markup; the frame gets no chat context. The generic view is
  always one click away and replaces the frame when the plugin is inactive,
  in safe mode, or when the frame is not ready within 10 s, so a chat stays
  readable without the plugin (AGENTS.md generic-fallback rule). The host
  serves the UI folder to `ui.renderer` as it does to `ui.panel`; the frame
  code is its own chunk, loaded only for an open matching row.
- **MCP tool servers.** `mcpServers` (permission `mcp.tools`) are Node.js
  stdio servers in the package. The person offers each one to new chats in
  Settings → Plugins (`plugins_v1` `setMcpOffered`, stored per plugin; off
  by default). At a runtime start the workspace host asks the plugin host
  only for an ordinary chat — no run, coordinator, tool allowlist or
  resource rules — of a harness that takes an MCP server for one session
  (`HarnessKind::accepts_session_mcp`: Claude Code via its session
  `--mcp-config`, Hermes and ACP agents via `mcpServers` of `session/new` and
  `session/load`). `NativeRuntimeConfig.plugin_mcp_servers` carries them;
  the runtime refuses them for any other harness, with the coordinator or an
  allowlist, and the Codex, Pi and Prime bridges refuse them too (Codex's
  dotted `mcp_servers.*` overrides were not verified to stay per thread in
  its shared app-server pool). The command line is Node with the backend's
  permission flags (the chat's folder only with a project permission in a
  trusted project) plus the entry and its arguments; without the permission
  model nothing is offered. Pipeline profiles are untouched, so delegation
  authority checks stay exact. Verified with the bridge fixtures and a real
  Node run of the example server under `--permission`; not verified against
  a real Claude Code, Hermes or ACP agent session (that needs a signed-in
  harness and model turns).
- **Downgrade.** A registry that stores a v2-only permission or an MCP offer
  cannot be read by PiUI 0.2.2 and earlier (they refuse unknown values);
  such a version starts with an empty plugin list and the installed copies
  stay on disk.
- **Plugin origin guard on every platform** (`navigation_guard.rs`). wry
  0.55 hands the navigation hook only a URL, and on WebKit it calls the hook
  for sub-frame navigations too (`decidePolicyForNavigationAction` and
  WebKitGTK `decide-policy` never look at the target frame), so the
  Windows-only refusal cannot move to macOS and Linux without breaking every
  panel. Instead, on all platforms: (1) a page load of the main document on
  the plugin origin is sent back to the last app page — wry reports page
  loads for the main frame only (WebView2 `NavigationCompleted`, WKWebView
  `didCommitNavigation`/`didFinishNavigation`, WebKitGTK `load-changed`), so
  frames are never touched, but it acts after the load started; (2) every
  app command refuses a call from a webview whose URL is on the plugin
  origin, which closes that window for PiUI's own commands; (3) every file
  the plugin protocol serves other than a panel page carries
  `Content-Security-Policy: sandbox`, so a file opened as a document of its
  own (an SVG, say) runs no script. Residual on macOS and Linux: during the
  moment before the redirect a top-level plugin page could still use the
  core event listener the default capability grants; closing it needs wry
  to report whether a navigation is for the main frame (or a native
  navigation delegate), and no path to such a navigation is known (links
  are text, panel frames cannot navigate the top window). Only the Windows
  build was compiled and run here; macOS and Linux need a build and a manual
  check that panels still load.

## ADR-033 — Script nodes are trusted user code (orchestration v6.2)

**Decision:** script nodes (Node/TS, Python, shell) run in the project folder
under process containment with timeouts, only after an explicit trust decision
for the pipeline. Importing a pipeline never runs code. Script nodes are not a
sandbox and the UI says so.

**Implemented as** the `script` step executor (runtimes `node`, `python`,
`powershell`; source at most 64 KiB, frozen in the run snapshot; timeout
1–3600 s). The trust decision is the project's trust plus an explicit Save and
Run: the host admits scripts only for trusted, live projects outside safe mode
and re-checks while one runs. The host — never a harness or the WebView —
resolves the interpreter (Node as the bridges do, honouring `PIUI_NODE`;
`py -3`/`python3`; Windows PowerShell/`pwsh`), writes the source to a fresh
private folder under application data, runs it with the project as working
directory, a minimal allowlisted environment and one JSON document on stdin,
and contains the tree (Job Object assigned before resume, or a process group)
so the end, a timeout, a cancellation, shutdown or lost trust kills it.
Outputs are bounded (stdout 256 KiB, stderr tail 64 KiB, failure detail 2 KiB)
and never logged. Scripts use the coordinator's lease/dispatch machinery;
restart marks a started script uncertain and never replays it.

**Test script (script test v1).** The editor can run one script node's current
draft once, without a pipeline run, when the person clicks Test: an explicit
action with the same admission (trusted, live project outside safe mode,
re-checked every 500 ms), the same runner, containment, environment, timeout,
bounds and result checks, and a user-editable sample stdin (default: the run
inputs' defaults, each direct dependency's pinned data (ADR-035) or
`{text: null, data: null}`, and the step). The result shows exactly what a run would record. Nothing is
recorded in a run, cancellation stops the tree, and the command can only name a
script runtime, so it never starts an agent or a paid model call. This grants
no authority a saved script step lacks: whoever can edit a trusted project's
pipeline can already save and run it.

**Code editor.** Script code is edited with CodeMirror 6, loaded only when a
script is shown (never in the main bundle). The desktop CSP allows
`style-src 'self'` only; CodeMirror's style-mod writes a `<style>` element into
a document, which that policy refuses, but uses constructable stylesheets in a
shadow root, so the editor always mounts in its own shadow root. If it cannot
load, the plain text field remains.

## ADR-034 — ACP agents from descriptors, trusted by exact command line

**Context:** ADR-028 opened the harness registry and promised a generic Agent
Client Protocol adapter. Agents such as Gemini CLI speak ACP over stdio, so one
bridge can drive all of them without code in core, but a descriptor is a
command PiUI will execute, and agents keep their own tools and credentials.

**Decision:** an ACP agent is data: a versioned JSON descriptor
(`contracts/acp-agent-descriptor-v1.schema.json`) with a slug `id`, a display
name, the `program` (a file name on PATH or an absolute path) with fixed `args`
(never a shell string), version `args` with an optional pattern and tested
range (`minimum <= v < ceiling`), environment variable **names**, a sign-in
hint, a docs link and restriction-only capability overrides. Its harness
identity is `acp:<id>` (identity grammar v2, additive in workspace v15,
orchestration v6.3 and system files v4; v1–v3 files stay closed). PiUI ships a
Gemini CLI descriptor (ADR-045 adds six more); users add theirs in Settings →
Harnesses. One bridge
(`bridge/acp.mjs`) speaks ACP v1 for every agent.

- **Trust:** a user descriptor never runs, not even `--version`, until the user
  trusts the exact resolved command line (program and each argument after PATH
  and npm/pnpm shim resolution) in a review that says trust is not a sandbox.
  Trust, version confirmations and secret choices bind to the descriptor
  fingerprint (SHA-256 of the canonical JSON); any change needs a new review.
  Shipped descriptors are trusted by PiUI. *(Version confirmations no longer
  exist: ADR-045.)*
- **No shell:** absolute PATH entries only; Windows `.exe`/`.com`, npm/pnpm
  `.cmd` shims parsed to `node <script>`, `.js`/`.mjs`/`.cjs` through Node; any
  other batch or PowerShell launcher is refused.
- **Versions:** the probe runs contained (Job Object before resume or a
  process group) with the base environment, bounded output and a 20 s timeout;
  results are cached per program identity. ~~Older than the tested range is
  unsupported; newer or without a range needs an explicit confirmation of that
  exact version.~~ **Superseded by ADR-045 (2026-11-11):** only an older
  release is refused; a newer one, one without a tested range or an
  unrecognized or unprobeable version launches with an advisory status and
  needs no confirmation (`initialize` is the gate). Trust and secret consent
  below are unchanged.
- **Environment:** bridge and agent start from a cleared environment: fixed
  locations, locale and PATH plus the descriptor's names. Secret-like names
  (KEY, TOKEN, SECRET, PASSWORD, CREDENTIAL, AUTH, COOKIE, SESSION, PRIVATE)
  pass only after a per-name confirmation; loader, Node and `PIUI_*` variables
  are refused. Values are never read, stored or shown by PiUI.
- **Sign-in:** PiUI never authenticates. `auth_required` becomes the typed
  `ACP_SIGN_IN_REQUIRED` status with the agent's advertised method names.
- **Storage and discovery:** the registry is create-only generations under app
  data with revision checks; a failed validation stores nothing. Discovery runs
  once in the background after start-up (never in safe mode, never on the
  first-paint path) and on "Check again"; `harness_registry_v1` and its event
  carry the result to the UI.
- **Protocol mapping:** `initialize` with fs/terminal client capabilities off;
  `session/new` (cwd, no MCP servers except PiUI's coordinator as a loopback
  HTTP MCP server when the agent supports it; otherwise coordinated runs are
  refused); `session/load` only when advertised; updates map to timeline blocks
  with a generic fallback; permission requests become approvals with the
  agent's own options; `session/cancel`; model, mode and reasoning from config
  options before the legacy `set_model`/`set_mode`. Instructions go with the
  first prompt. A crash mid-turn leaves the outcome uncertain.

**Consequences:** ACP agents keep their own tools, permissions and MCP
servers: PiUI offers native permissions only and no tool, resource, speed or
network settings, and delegation across different harnesses stays rejected
because native defaults are incomparable. Dependency results of a closed ACP
chat come from its own `session/load` replay, verified by content hash. Model
pickers offer "Agent default" plus the models an earlier session advertised;
no probe conversation is started. Gemini CLI has no tested range until a
release is verified with real turns, so ~~every version needs the user's
confirmation~~ (superseded by ADR-045: no confirmation; the agent launches
with an advisory status).

## ADR-035 — Run debugging: pinned data, debug in editor, archive and delete (orchestration v6.4)

**Decision:** pinned data is saved definition data, not a run cache. A
pipeline step may hold a person's pinned output (text and/or a result, 256 KiB
each, 1 MiB per pipeline), usually pinned from a finished run by the host,
which reads the recorded output itself (hash-verified native history or the run
record) and writes it at the pipeline revision the person saw. A run uses pins
only when the person starts it with the explicit *Use pinned data* option; the
coordinator then admits each ready pinned step as succeeded with its pinned
output, checked against its result contract, before any launch, and marks the
task `pinned`. Downstream steps receive it through the recorded-output
dependency path. Without the option a run freezes no pins; asking for pinned
data on a pipeline without pins is refused rather than running every step.
Pins never apply to callable roles, program routers or reviewing steps, and a
review whose correction step is pinned waits for a person instead of looping.
Portable system files never carry pins (they are copies of run results).

*Debug in editor* opens a run's original definitions as a new unsaved draft
with new ids (saving creates a copy; the saved pipeline is never changed) and
the outputs the person checks as pins. Archiving a finished run is UI metadata
beside the runs. Deleting a finished run removes only PiUI's records — its
journal entry and script working copies verified as plain direct children of
PiUI's script folder, never following links or reparse points — never native
sessions or project files; running and uncertain runs are refused and safe
mode is read-only. Additive within orchestration v6 (v6.4) plus the
independent run debugging v1 commands. See [RUN_DEBUGGING.md](RUN_DEBUGGING.md).

## ADR-036 — Session tools run git on the host with exact, confirmed changes

**Context:** ADR-026 made diff review and worktrees core chat features. They
need git in the user's project, which is a program PiUI executes in a trusted
folder, and they change user files: staging, reverting and deleting worktrees
must never lose more than the person saw.

**Decision:**

- **Git on the host, never in the WebView.** Three allowlisted, versioned
  commands (`workspace_review_v1`, `workspace_placement_v1`,
  `workspace_adopt_v1`) run git through one contained runner: PATH resolution
  without a shell, fixed argument vectors, literal pathspecs, repository hooks
  and fsmonitor off, no `GIT_*` redirection, bounded output and timeouts, the
  process tree in a Job Object or process group. Reads need the project's
  trust and work in safe mode; every change is refused in safe mode.
- **Exact changes.** A diff carries the SHA-256 of git's exact output; an
  action repeats it and replays exactly those bytes (or one hunk of them)
  through `git apply`. A change in between is refused, never merged.
- **Nothing is deleted without its preview.** Reverts show the lines that will
  be lost; untracked files go to the system trash through the platform layer
  (never a permanent delete; unsupported platforms refuse). Removing a
  worktree lists its uncommitted changes and needs an explicit acknowledgement
  of exactly those changes; its branch is never deleted.
- **Worktrees outside the project.** PiUI-managed worktrees live under app
  data on a new branch the person confirms (branch, folder and base commit);
  nothing is copied from the project folder. A worktree chat inherits the
  project's trust only while git confirms the same common git directory.
- **Placement beside the registry.** Worktree bindings, handoff links and
  adopted sessions are per-session sidecar files; the v11 session registry
  keeps its format. A damaged placement fails that chat's start closed.
- **Terminal sessions are adopted, not converted.** Continuing a terminal Pi
  session registers the same file with the classic admission checks, refuses
  recent writes and never passes a title Pi would write into the file.
  Handoffs between harnesses are a new chat with an editable draft built from
  visible text; no history is translated.

- **Parts and renames stay exact (v1.1).** A split hunk part is rebuilt by
  the host from the fingerprinted diff and applied with exact positions; a
  staged rename is one change applied as a whole. Orphan worktrees (all
  chats deleted) are removed from Settings → Worktrees under the same dirty
  confirmation; a worktree a chat still uses is removed from that chat.

**Consequences:** repository filters configured by the user still run during
reads. macOS cannot trash files yet. Concurrent terminal and PiUI writers
remain risk R-06; the adoption check catches active turns only. Worktrees
without a readable placement file are not managed. See
`docs/SESSION_TOOLS.md`.

## ADR-038 — Composer attachments stay host-owned and native-only

**Decision:** the chat composers send images to a harness only through its
own image input, keep attachment bytes in PiUI's application data, and never
copy a file into a project. Any other file is a path reference the person
confirms. The WebView never names a path for the host to read.

**Implemented as** composer inputs v1 (`workspace_composer_inputs_v1`) and
additive composer v19 fields. The host reads a file only when the person
picked it in the native dialog or dropped it on the window; for a drop the
host keeps the paths and gives the WebView a single-use id. Pasted bytes come
from the clipboard. Image type is sniffed from the bytes (PNG, JPEG, GIF,
WebP), bounded (5 MB, 6 per message), stored under `composer-attachments-v1`
until the message is delivered or removed, and deleted at startup when no
queued message needs it. A harness takes images only where its protocol does
(Codex input items, Claude Code content blocks, Pi RPC `images`, ACP
`promptCapabilities.image`) and the current model accepts them; otherwise the
send is refused before anything is queued and the paperclip explains why. A
bridge refuses an image it cannot deliver (`unsupported-input`) instead of
dropping it. Previews are decoded in memory and drawn on a canvas, so the
desktop CSP (`img-src 'self' asset:`) needs no `blob:`/`data:` source and the
asset protocol stays off. `@` lists names of a trusted project's files only
(no contents, `.gitignore` respected, links not followed). Native `/` commands
and `$` skills are text the harness interprets; PiUI never runs them.

## ADR-039 — Signed updates are compiled in but off until a release configures them

**Status:** Accepted 2026-09-27 (release 0.2.0; decisions delegated by the owner).

**Decision:** every build contains `tauri-plugin-updater`, but the host registers
it only when the build's Tauri configuration carries `plugins.updater` with a
minisign public key and one to eight HTTPS endpoints and no insecure or
downgrade switch. Release tooling adds that section (`scripts/release-config.mjs`)
only when the updater private key, public key and endpoint are all provided;
local and CI builds never have it. The WebView gets typed host commands
(app update v1) and no `updater:*` permission. Automatic checks are opt-in in
Settings → About (off by default), wait well past first paint, skip safe mode
and never install; an install names the exact version the person confirmed,
the plugin verifies its signature, and native runtimes stop as on quit first.
Releases stay GitHub pre-releases until Windows builds are code-signed, so the
feed (`latest.json`) lives on a rolling `updater` release instead of
`releases/latest`.

**Consequences:** a local-first build makes no update request unless the person
asks or opts in. A release without the key cannot update itself later. The feed
is unsigned; until the Tauri CLI records signed versions, `requireSignedVersion`
stays off and a tampered feed could replay an older signed build under a newer
number. Key handling, rotation and compromise response: `docs/RELEASING.md`.

## ADR-040 — Chat pipelines: a chat's message can start a saved pipeline

An ordinary trusted desktop chat offers **Agent chooses a pipeline** for one message. Its current native agent chooses among this project's saved pipelines that accept the message without additional required inputs. The desktop launches one valid selection through the ordinary chat-run action and attaches that run to the same chat. Other messages carry no such authorization. An invalid choice, failed or interrupted turn, or a command removed from the catalog cannot launch a run.

**Status:** Accepted 2026-09-28 (decisions delegated by the owner).

**Context:** runs started only from the editor, an automation or `/run`, and a
chat never showed them. The owner wants a chat to act as a pipeline's start,
per chat or by project default, and pipeline templates in and outside a
project, without crowding the composer further.

**Decision:**

- *Who answers* is one composer chip: a harness directly, a saved pipeline of
  the project, or (new chats) a template. Choosing a pipeline hides the model
  chip; project, permissions and worktree share one context chip.
  The Direct tab lists available agents by name. Versions and connection
  details are shown under Settings → Harnesses.
- A pipeline accepts chat messages when it declares a text input named
  `message`, or has exactly one text input (templates' `task`). The message
  fills it; the run has the `chat` trigger with the chat's session id. Every
  step already receives run inputs as labelled, untrusted task data. The
  editor's Start block offers "Accept chat messages" (adds `message`) and
  "Start new chats of this project with this pipeline". New chats talk
  directly unless the project sets that default. Amended: a new chat starts
  like the project's last one (the saved pipeline, or the harness), as
  remembered with the composer's other picks in `piui.shell.newchat.v1`. A
  pipeline the picker would refuse (deleted, no message input, teammate turned
  off, answering harness unavailable), a project default set after that chat,
  safe mode or a restricted project fall back to the default, else direct.
  Sending waits until the remembered executor is restored; a choice in the
  picker ends the wait.
- The chat is an ordinary workspace session on the harness and model of the
  pipeline's answering step (the last final agent step), so follow-ups talk
  to that agent directly (owner's choice "b"). Run sessions stay closed to
  user messages. Only the first message goes through the pipeline; picking a
  pipeline again (or "Run again" on a run card) starts another run.
- A finished run's answer reaches the chat's agent only inside the person's
  next message, as a labelled `[PiUI pipeline result …]` block that the
  transcript shows collapsed. No native history is written or converted.
- Pipeline library v1 (`pipeline_library_v1`, `contracts/pipeline-library-v1.ts`)
  stores templates (`piui-system` documents, global or per project), the
  project chat default and each chat's run list, in generation files under
  app data. It is UI metadata: runs keep `trigger.sessionId`. Using a
  template opens it in the editor as a new draft; nothing is saved silently.

**Consequences:** orchestration v6, the system file format and workspace v15
are unchanged. The answering agent sees upstream results only through the
handed-on text, not as a verified native history reference; a pipeline whose
final step is a script continues on the composer's harness. Chat entries of
deleted chats stay in the library until a cleanup exists. Images cannot be
sent through a pipeline (run inputs are text).

## ADR-041 — Project board and teammates

**Status:** Accepted 2026-09-28 (owner approved the plan; details in
`docs/BOARD.md`).

**Context:** work could be handed to agents only through a chat or a pipeline
run. The owner wants a per-project board (in the spirit of Multica and
Paperclip) where people and agents create, move and comment cards, chats keep
updating the same card instead of creating duplicates, and named "employees"
can be assigned cards, whether a single agent or a large pipeline.

**Decision:**

- A per-project board (`board_command_v1`, `contracts/board-v1.ts`) stored as
  authoritative user data in create-only generation files under
  `boards-v1/`, never in the project folder. It can be enabled or disabled per
  project; disabling keeps data and removes the agent tool.
- Cards are durable intent; runs stay orchestration runs and are only linked.
  Statuses `backlog/todo/inProgress/inReview/blocked/done/cancelled` grouped
  in categories that drive automation; backlog never starts a run.
- A teammate (`teammates_command_v1`, `contracts/teammates-v1.ts`) is a
  project address `@handle` resolving to one launch command. A simple
  teammate generates an ordinary one-step graph in the same atomic save; a
  pipeline teammate wraps any existing launch command. No new run path and no
  system-file v5.
- Agents use a host tool `board` (next to the coordinator `workspace` tool,
  independent of `coordination`). Actor and project come from the session
  binding. Auto mode with undo is the default for chats; closing a card is
  always a person decision. Host-side lexical dedup returns candidates;
  agents decide; the chat's active card is in the instructions.
- Board-driven runs use `RunTrigger::Board` (orchestration v6.5, additive),
  wake on assignment, mention, unblock or move to todo (never polling), with
  claims, per-teammate and per-board concurrency and chain-depth limits.

**Extension test:** a board cannot be a plugin today (no main-view or sidebar
slot, no plugin storage API) and its authority checks sit beside the
coordinator. Core owns store, tool and views; tracker sync and exports are
left to plugins.

**Consequences:** Pi sessions and resumed Codex threads get no board tool
until a CLI fallback lands; the UI says so. Whole-document board writes are
bounded by caps and will move with ADR-031. Card text written by one agent is
untrusted input for another.

## ADR-042 — Sub-pipelines: a saved pipeline as one step of another (orchestration v6.7)

**Status:** Accepted 2026-09-28 (owner delegated decisions; reviewed with a
second model). Implements the "sub-pipelines" node of ADR-030 ahead of the v5
document, like the executors of v6.2 and v6.5.

**Context:** people build a large pipeline once (for example "testing") and
want to reuse it as one stage of another ("development"), with the inner
pipeline's inputs as the stage's parameters and its results as the stage's
output. Templates only copy nodes; `run-finished` automations chain runs
without data; board and chat each guess a run's result from its last step.

**Decision:**

- A new step executor `{type: 'pipeline', launchCommandId, inputs}` names a
  saved launch command of the same project. It is host work like a script or
  plugin node: no profile, not a team member, never callable, never a router,
  no input bindings. `inputs` maps each child input name to a literal value, a
  parent run input or a direct dependency's result (a field of its data, or
  its whole text).
- Running the step starts an ordinary **child run** of that launch command
  through the normal run path, with `RunTrigger::Pipeline {parentRunId,
  parentStepId, launchCommandId, depth}`. The child freezes its own snapshot
  of the definitions current at that moment (the parent does not embed it)
  and keeps its own team, profiles, approvals, review loops and history. The
  parent task is running with the child run id as its execution id.
- A pipeline declares its results with the additive
  `PipelineDefinition.outputs` (`name`, `kind`, `sourceStepId`, optional
  `field`). When the child succeeds its outputs become the parent task's
  result data, checked against the step's declared result fields like a
  script's JSON; without declared outputs the parent records the child's last
  succeeded step text. In the editor outputs are an "Output" block, not a
  step.
- Failure is certain and recorded on the parent task: `subpipeline-unavailable`,
  `subpipeline-cycle`, `subpipeline-depth`, `subpipeline-input-invalid`,
  `subpipeline-input-unavailable` (nothing started), `subpipeline-failed`,
  `subpipeline-cancelled`, `subpipeline-output-unavailable`. Cancelling the
  parent (run or task) cancels the child first. A restart keeps a dispatched
  parent task running and it completes when the child ends; a leased but not
  yet dispatched one becomes uncertain as today, and its possible orphan child
  run stays an ordinary visible run.
- Saves reject a reference to a launch command of another project or one that
  does not exist, unknown or type-incompatible child input names, missing
  required child inputs and any reference cycle through launch commands.
  Admission re-checks reference, cycle and depth (at most
  `MAX_SUBPIPELINE_DEPTH` = 4 nested runs) because the child can change after
  the parent was saved. Deleting a referenced launch command is refused.
- A child never uses pinned data; the parent step itself can be pinned, which
  skips the whole child during debugging.
- Authority: the reference is a static, user-authored save in a trusted
  project; the child runs its own saved profiles, which the person already
  could run directly (ADR-033). Model-caused delegation rules are unchanged
  and do not apply. Admission requires a trusted, live project outside safe
  mode, like every step.
- System files v4 have no sub-pipeline executor or outputs: export refuses a
  graph that uses them with a clear message instead of dropping them; import
  is unchanged. A portable format is left to system-file v5.

**Extension test:** a plugin cannot start runs or observe their ends, and the
cancellation cascade and cycle checks sit in the coordinator; core owns it.

**Consequences:** one more observer of committed generations (like the board
engine). A later v5 may freeze the child definition at parent launch, add
fan-out over a list and let board/chat prefer declared outputs.

**Update (2026-09-28, save rules and board results):** save and delete
refusals now return specific, additive command codes instead of `invalid` /
`conflict`: `subpipeline-unknown-pipeline`, `subpipeline-input-mismatch`,
`subpipeline-cycle`, `subpipeline-in-use` (deleting a referenced launch
command, or its pipeline or team) and `subpipeline-breaks-parent`. Parents are
protected when a child changes: saving a pipeline (also through a graph
save) or retargeting a launch command is refused atomically when another
saved pipeline's sub-pipeline step that fitted the old child would no longer
fit the new one — its input mapping (same rules as a save) or a declared
result field the child no longer outputs by name and kind (checked when the
child declares outputs). A board run of a pipeline with declared outputs
reports them as its result text (one output: its value; several:
`name: value` lines), falling back to the last succeeded step.

**Update (2026-09-29, system-file v5):** portable system files gain version 5
(`contracts/system-file-v5.schema.json`); versions 1–4 import unchanged and
every export writes version 5, so the export refusal above is gone. A
sub-pipeline node is `{"type": "pipeline", "pipeline": "<launch command
name>", "inputs": {…}}` with `step` sources naming a direct upstream agent by
its local id, and top-level `outputs` use `agent` instead of `sourceStepId`.
Names, not ids, cross projects: import resolves the name against the
project's saved pipelines (exact, else a unique case-insensitive match) into
the new draft; a missing or ambiguous name stays on the node as an unresolved
reference that the editor reports and that blocks saving until the person
picks a pipeline. Import never creates, saves or runs a pipeline.
`pnpm system:check` reports names as resolved at import; the agent API
`prepare` refuses such files. Pipeline-library templates may use v5;
plugin-shipped templates stay v4 (the plugin package validator checks the v4
schema). The editor warns before a save that `subpipeline-breaks-parent`
would refuse, naming the affected saved pipelines, and a chat pipeline with
declared outputs answers with them like a board run.

## ADR-043 — Fusion: a lead session delegates to a persistent sidekick session

**Status:** Accepted 2026-10-22 (phase Ф1 of `docs/PLAN_FUSION_2026-10-21_RU.md`;
spike results in `docs/FUSION_EVIDENCE.md`). Specification: `docs/FUSION.md`.

**Context:** Cognition's Fusion pairs a frontier lead with a cheaper sidekick
that keeps its own persistent, cached context; they exchange only briefs,
results and feedback, and the lead reviews and can take work back. The owner
wants this in PiUI on the harnesses and subscriptions the person already uses.
Open implementations show the mechanism (some block on every brief, some
deliver reports asynchronously), but none provides PiUI's native-adapter
integration, durable delivery, delegation authority checks and desktop
approvals.

**Decision:** a Fusion chat is an ordinary chat of the lead's harness plus a
host tool `sidekick` (`brief`, `wait`, `status`, `message`, `steer`, `stop`,
`diff`, `report`, `close`, `reset`). The host owns a sidekick broker
(`src-tauri/src/fusion/`):

- It creates and reopens one persistent sidekick session under a frozen,
  host-private membership policy decided from the session id alone: no board,
  no plugin MCP servers, no native subagents, fixed sidekick instructions.
  The lead gets fixed lead instructions that never name the sidekick's
  harness or model; the briefing policy travels in tool results instead.
- Admission (`check_pair`) keeps the sidekick's authority at or below the
  lead's: permission ranks read-only < workspace-write < full-access; native
  modes of different harnesses are incomparable, so a cross-harness pair
  needs explicit modes; a read-only lead is refused (its sidekick could not
  write either). v1 roles: lead Claude Code or a fresh Codex thread; sidekick
  Claude Code (full access or native), Codex (workspace-write only with the
  Windows sandbox configured) or Pi (both roles full access).
- A round is one admitted sidekick turn. Its report is the sidekick's last
  assistant answer after the round's baseline (none: `no-answer`) as escaped,
  untrusted text with a strict `STATUS:` first line, plus host facts in a
  separate field: working-tree files from the session review (git), approvals
  the host saw. Command and token receipts stay `unknown` until adapters
  report typed receipts; nothing unknown is shown as measured.
- One writer: a brief or message is refused while another round is open or
  uncertain. Stop marks `stopping`, interrupts and waits for the turn's end;
  without that proof the round becomes `uncertain` and blocks new work until
  the person reconciles (reads the native history) or abandons it; abandon
  releases admission only when the turn is proven over or the session was
  closed (runtime gone) and retired, and a repeated stop of an uncertain
  round is refused unless the turn's end is now proven. Prompt
  admission and stop share a gate: a stop before the send cancels the round
  unrun. A send that the harness accepted holds admission even if PiUI's
  catalog update fails afterwards. An admitted round starts in a
  broker-owned task, so a cancelled tool call never strands it. Reset passes
  the same barrier and holds admission until the retired session is closed;
  abandon and reconcile hold it too.
- A tool call waits a bounded portion (default 240 s, at most 540 s; the
  Claude Code adapter raises `MCP_TOOL_TIMEOUT` for the lead). A report that
  no call collected gets one durable delivery record
  (`queued → sending → sent | uncertain | withdrawn`) and reaches the idle
  lead as one follow-up. A tool handoff is `tool/sending` until the answer
  was written back, then `sent`; one the bridge rejected before consuming it
  puts the report back in the queue, and a replay of that call takes it back;
  an acknowledgement timeout or transport failure leaves the delivery
  `uncertain` (never handed over twice). A
  withdrawn report is never handed to a tool call, and no later write (a
  reconcile included) replaces a withdrawal. A finished report's pending
  record (`tool/queued` while a call waits, else `followUp/queued`) is part
  of the write that finishes the round; folding keeps briefs with pending
  deliveries; a deleted pair's journal is never written again.
- Calls carry a bridge identity `{epoch, seq, callRef, opHash}`: a retry gets
  the same answer, a reused call id with another operation is refused, and a
  call recorded before a restart is never run again; evicted call records
  leave compact tombstones for the pair's lifetime.
- A restart marks every open round and every `sending` delivery `uncertain`;
  they are reconciled, never replayed. Reconcile compares against the
  baseline (block id and text hash, since reloaded histories may renumber
  blocks) journaled before the send (a round without one stays unprovable);
  a queued report is read back by its answer block and hash, or the newest
  answer with that hash, or its delivery becomes `uncertain`. The journal is PiUI application data
  under `fusion-v1/` (create-only generations, newest three kept), never in
  the project folder; native histories stay the source of truth.
- People approve the sidekick's actions in its own chat; the lead model never
  does. The WebView cannot message or reconfigure a sidekick (ADR-044 guard);
  it can stop, reset, reconcile and abandon through `fusion_command_v1`.

PiUI adds no provider client and no agent loop and translates no history.

**Extension test:** a plugin cannot create, drive or contain native sessions,
route their approvals or check delegation authority; core owns the broker and
the tool.

**Consequences:** additive host-private bridge events (`sidekickRequest`,
`sidekickResponse`, notices `unsupported-sidekick-tool[-resume]`); workspace
v15 gains two notice codes (old UIs ignore them); `contracts/fusion-v1.ts` is
the new, independently versioned WebView command. Hermes, ACP and Prime join
only when their adapters enforce the whole role policy. Pipelines get
sidekicks later (orchestration v6.8, system files v6) with a step completion
rule that waits for outstanding rounds. A Codex lead resumed from a thread
that was not started as a Fusion lead has no `sidekick` tool and shows a
notice. Known v1 gap: if Codex cancels a pending dynamic tool call after the
host already handed it a report, the host counts the report as delivered; the
person sees it in the sidekick's chat and the lead can `wait` again.

## ADR-044 — Run members follow their frozen snapshot; the WebView cannot steer them

**Status:** Accepted 2026-10-21. ADR-043 is reserved for Fusion.

**Context:** a live session started by a managed run carries its run, member
and task ids. ADR-040 already says run sessions "stay closed to user
messages", ADR-025 snapshots model, reasoning and permissions per profile and
forbids widening delegated authority, and ADR-023 keeps the approval and
recovery UI in the person's hands. The composer, composer inputs, delete and
ordinary reopen refused run sessions, but `workspace_command_v15` `Send` and
`SetModel`, `workspace_settings_v16` `Set` and `workspace_session_mode_v1`
checked only workspace trust, so a WebView command could message a run member
or change its model, reasoning, speed or mode mid-run. Manual intervention in
run members is not an intended feature: a person changes a run by cancelling,
retrying or reconciling it, or by editing the pipeline and starting another.

**Decision:** one host guard (`authorize_ordinary_live_session`) refuses, with
`NOT_SUPPORTED`, every WebView verb that would change what a run member does:

- `Send` in every prompt mode (prompt, steer, follow-up);
- `SetModel`, `workspace_settings_v16` `Set` and `workspace_session_mode_v1`;
- `Respond` with `approve-session`, which would grant standing permission
  beyond the frozen profile.

A person keeps control that only narrows or observes: `Interrupt`, `Respond`
with approve-once, deny or cancel (a run member's approvals stay answerable),
`CloseSession`, `RenameSession` (a display title, not policy), settings `Get`
and every read path. The chat view shows a notice and a link to the run
instead of a composer for a run member, and its approval card hides "Allow for
this chat". The scheduler's own delivery (`deliver_managed_message`) calls the
host directly and is not affected.

Any future session family with a frozen policy (for example a Fusion sidekick)
uses the same rule: the WebView may stop it and answer its requests once, and
everything that would steer or reconfigure it goes through its owner.

**Consequences:** no contract or IPC version changes; a refused command
returns the existing `NOT_SUPPORTED` error. Host tests prove the refusals,
that the member's native model, mode and pending approval are unchanged, and
that an ordinary chat keeps every verb.
## ADR-045 — Forward-compatible native versions: the tested ceiling is advisory, the handshake decides

**Status:** Accepted 2026-11-11 (owner delegated decisions; plan reviewed with
a second model). Supersedes the "Versions" bullet of ADR-034 and the closed
ceilings of the native adapters. Applies ADR-013 and ADR-028 (capability
negotiation instead of version checks) to the version gate itself. Generalizes
the 0.2.10 change that first admitted newer Codex and ACP releases
(commit 79790b4) to every native harness.

**Context:** every native adapter used its tested versions as an allow-list.
Codex 0.158 and later (until 0.2.10), any Prime Agent other than 0.9.2/0.9.3,
any Hermes other than 0.21.0 and Claude Code 3.x were refused, and every ACP
agent needed the user to confirm each installed version, so a routine CLI
update disabled a working harness until the next PiUI release. On 2026-11-11
the installed Codex 0.165.0 (unchanged for everything the bridge uses) was
audited and Prime Agent 0.9.5 was refused, and OpenCode 1.19.4 could not start
at all because its npm shim points to a native executable. A version number records what was tested; the protocol
handshake and the effective state record what works.

**Decision:**

- **One rule for every harness.** The *minimum* is enforced: an older release
  is refused with the minimum named. The *tested ceiling* is advisory: a newer
  release is admitted (`Available`) with `versionStatus: "newer"`, and
  Settings shows "Newer than tested" beside an enabled launch action. The
  badge never disables a launch. Tested ranges (`minimum <= v < ceiling`,
  `crates/piui-runtime/src/native_version.rs`): Codex 0.147.0–0.166.0, Claude
  Code 2.1.0–3.0.0, Prime Agent 0.9.2–0.9.4, Hermes 0.21.0–0.22.0. Pi has no
  version gate (its RPC answers and requested settings are validated). An ACP
  descriptor enforces a minimum only when it declares a tested range.
- **The real gate is identity, protocol and effective state, and it stays
  fail-closed.** These fail whatever the version:
  - not installed, or reachable only through a shell launcher PiUI will not
    run;
  - an unrecognized identity: `claude --version` without `(Claude Code)`, a
    Prime package manifest with another name or without the SDK exports PiUI
    imports, a Codex `initialize` answer without `codexHome` or without the
    product token in its `userAgent`;
  - a release older than the minimum;
  - an ACP or Hermes `initialize` that negotiates a `protocolVersion` other
    than 1;
  - a startup request the agent rejects, or an answer without the fields the
    bridge needs: the typed bridge failure `native-protocol-mismatch` (host
    `BridgeFailureCode::Incompatible`, like `unsupported-native-version`,
    `unsupported-version` and `unsupported-protocol`);
  - malformed or oversized frames;
  - a mandatory setting the harness cannot apply (never dropped silently);
  - a runtime policy breach, such as Claude Code reporting a non-subscription
    login (ADR-029).

  Unrecognized version text with an established identity still refuses for
  Codex and Claude Code, where the version line is part of the identity proof.
  An ACP agent whose version is unrecognized, unprobeable, without a tested
  range or newer launches with an advisory status and `initialize` decides;
  only an older release refuses.
- **Additions are tolerated, control messages are not.** A well-formed
  notification, item or content block a bridge does not know becomes one
  sanitized fallback block per type, deduplicated, with no raw payload.
  Documented housekeeping notifications (Codex `configWarning`,
  `remoteControl/status/changed`, `account/updated`) are ignored. A server
  request a bridge does not know is answered with an error and never approved
  or left pending. A malformed frame is fatal; an exception while handling a
  well-formed one marks that message unknown and does not fail the transport.
  PiUI's own IPC schemas stay strict.
- **Codex feature switches follow the installed CLI.** The fixed `--disable`
  names break the CLI before `initialize` when upstream removes a feature. The
  bridge reads `codex features list` and drops only the names the CLI no longer
  registers; when a name that enforces a requested policy is absent (for
  example the `multi_agent` switches behind `nativeSubagents:false`) the start
  fails closed. A requested restriction is never removed to make a start
  succeed.
- **ACP: command-line trust stays, version confirmation goes.** A user or
  plugin descriptor still never runs, not even `--version`, until the user
  trusts the exact resolved command line, and secret-like environment names
  still need a per-name consent. A newer, unrecognized or unprobeable version
  needs no confirmation, and a version string never invalidates trust: only a
  changed command line or descriptor does. A stored decision's
  `confirmedVersion` is ignored and never becomes execution trust. Built-in
  descriptors are trusted by shipping; their secret names still need consent.
- **Built-in ACP catalog.** One generic `acp:<id>` adapter, no scheduler
  branches and no registry-provided `npx` download. PiUI ships reviewed
  descriptors (each probes `--version`; none has a tested range yet):

  | Id | Command | Agent |
  | --- | --- | --- |
  | `gemini-cli` | `gemini --acp` (`--experimental-acp` is deprecated) | Gemini CLI |
  | `antigravity` | `agy acp` | Antigravity |
  | `opencode` | `opencode acp` | OpenCode |
  | `qwen-code` | `qwen --acp` | Qwen Code |
  | `github-copilot` | `copilot --acp` | GitHub Copilot CLI |
  | `goose` | `goose acp` | Goose |
  | `kimi` | `kimi acp` | Kimi Code |
  | `cursor` | `cursor-agent acp` | Cursor |

  Not bundled, on purpose: `codex-acp` and `claude-agent-acp` (Codex and Claude
  Code have native adapters; `claude-agent-acp` would run Claude outside the
  subscription, environment and login checks of ADR-029); Aider (no ACP
  interface: it needs a separate adapter spike that preserves approvals,
  cancellation and native history, never terminal scraping);
  Droid, Cline, Auggie, Kilo and Vibe (descriptors that users or plugins add
  until each has lifecycle fixtures; the shipped plugin example adds Auggie).
  A new user descriptor cannot take a built-in's id and a plugin's is not
  registered. A user descriptor stored before PiUI shipped that id keeps
  precedence with its own command, restrictions and trust; the built-in stays
  hidden until the user removes the stored one, so an upgrade never changes an
  existing agent's command or authority.
- **Version probe.** It runs the resolved program, any shim script, the
  descriptor arguments up to the last script entrypoint (`node agent.mjs`) and
  then the version arguments; launch subcommands or flags such as `acp` or
  `--acp` are not passed.
- **Windows shims.** An npm `.cmd` shim whose target is a native executable
  (`opencode.cmd` runs `node_modules\opencode-ai\bin\opencode.exe`) resolves to
  that validated package-bin executable, never through `cmd.exe`, only when the
  target is followed by nothing but `%*` (fixed wrapper arguments would be
  lost, so such a wrapper is refused and the PATH search continues). Node-script
  shims resolve as before and any other batch or PowerShell launcher is still
  refused. Trust binds to the resolved target.

**Extension test:** the catalog is descriptor data and users and plugins can
add agents; the version policy and the gate sit in the host and the bridges,
so core owns them.

**Consequences:** a CLI update keeps working until its protocol really breaks,
and then fails with a typed, visible code while native history stays
untouched. "Tested" keeps its meaning: fixtures and a real-CLI handshake are
reported separately from real-provider turns, and a built-in added without
lifecycle evidence claims nothing. A future breaking protocol under the same
identity still needs adapter work. Contracts change additively without a
version bump: `HarnessSummary.versionStatus` is optional (`verified` or
`newer`, workspace v15); the ACP `confirm_version` command stays as a no-op,
and the `unverified-version` state and `VersionUnconfirmed` refusal stay in the
types and are never produced.

---

## ADR-046 — PiUI becomes Nano Desktop; persisted identifiers stay

**Status:** Accepted 2026-11-11.

**Context:** the application becomes the desktop client of the NanoAgent
product ("Nano"). Without a Nano account it must remain exactly today's
workbench over native harnesses. Existing users have data under the identifier
`dev.piui.desktop`, saved graphs in the `piui-system` format, installed plugins
that read `--piui-*` tokens, native histories that contain
`mcp__piui-workspace__*` tool names and environment variables named `PIUI_*`.

**Decision:** rename what people see: product name, window title, binary name
(`nano-desktop`), installer and portable file names, sidebar mark, About,
tray, update prompts, release notes, README and the visible strings with their
Russian catalog keys. Keep every persisted or external identifier unchanged:
the bundle identifier `dev.piui.desktop` (so the application data and WebView
profile stay where they are and no migration exists), `piui-foundation.sqlite`
and its state keys, `piui-system` / `*.piui.json`, `piui-plugin.json`,
`piui.manifest.json`, `engines.piui`, the `piui-plugin` scheme, `piui://`
event names, `--piui-*` CSS tokens, `PIUI_*` environment variables, `.piui/`
project folders, the MCP server name `piui-workspace`, bridge `clientInfo`,
crate and npm package names. Version 0.3.0 is the first Nano Desktop build.

**Rejected:** a new identifier with a copy migration (risk to user data for no
user-visible gain; AGENTS.md priority 1); renaming formats (breaks import
compatibility and plugins); keeping the PiUI name.

**Consequences:** internal names keep the `piui` prefix and are documented as
historical. A later identifier change needs its own ADR and a tested,
non-destructive copy.

---

## ADR-047 — An optional Nano account, with a written privacy model

**Status:** Accepted 2026-11-11. Supersedes ADR-017 for the Nano account only.

**Context:** ADR-017 rejected accounts and cloud backends for 1.0 until a
privacy model and a product decision existed. The product decision is now
made: Nano Desktop signs into a Nano account to use Nano models, limits and
media, and to open the user's server agent.

**Decision:**
- Signing in is optional and off by default. A signed-out application makes no
  request to Nano servers. Every harness, Fusion, pipeline and plugin feature
  that worked without an account still does.
- Sign-in is OAuth 2.0 authorization code with PKCE (S256) in the system
  browser and a `127.0.0.1` loopback redirect (RFC 8252). The application has
  no password field and registers no URL scheme.
- Only the Rust host holds Nano credentials. The refresh token lives in the OS
  credential store (Windows Credential Manager); the access token lives in host
  memory. Neither reaches the WebView, a bridge, a native runtime, a file, an
  IPC payload or a log. If the OS store fails, the session is memory-only and
  the UI says so; there is no plaintext fallback.
- What leaves the machine while signed in: account, entitlement and usage
  requests; prompts, tool output and attachments inside the model requests of
  Nano sessions; audio the user dictates. Local Nano histories stay on disk
  and are never uploaded or synced. No telemetry.
- Safe mode makes no Nano network call; local sign-out still works.

**Rejected:** a password form in the app; a custom URL scheme callback
(claimable by other applications on Windows); vending the workspace gateway
key; storing tokens in the WebView.

**Consequences:** the server needs an authorization server, a device list and
a desktop API (`docs/NANO_DESKTOP_API.md`). Until it exists the client shows
`NANO_SERVER_UNSUPPORTED`; there is no fake success path outside the clearly
synthetic development server.

---

## ADR-048 — The Nano harness: upstream Pi, a private agent directory and a host relay

**Status:** Accepted 2026-11-11.

**Context:** the owner wants Nano to run locally on the user's computer under
Nano limits, as either a local copy of the server's Hermes runtime or a
modernized Pi. Hermes on the server is upstream `hermes-agent` plus a
version-coupled monkey-patch bundle, Linux containers and backend-only
callbacks; a local Windows install needs Python, Git Bash and gigabytes. Pi is
Node, already a supported harness, Pi JSONL is the history PiUI was built on,
and its provider and extension hooks cover the Nano additions.

**Decision:**
- `nano` is a built-in harness identity (identity grammar v3, additive). Its
  native runtime is upstream Pi (at least 1.4.0) driven by the shared Pi bridge
  in a Nano lane. Windows x64 releases embed the pinned Node.js and Pi runtime
  and the Windows search utilities required by Pi offline. The host publishes
  the verified runtime atomically on first use. Its history is Pi JSONL in
  the host session directory (`WorkspaceHistoryFormat::Pi`).
- The Nano lane starts Pi with a private agent directory owned by the host
  (`PI_CODING_AGENT_DIR`), a host-written `models.json` with one provider
  `nano`, `--no-approve` (project `.pi` resources never load), telemetry off,
  version checks off and a cleared environment. The user's own `~/.pi`, its
  credentials and extensions are never read or changed.
- The provider points at a host relay on `127.0.0.1:<ephemeral>` that accepts
  only `POST /s/<session>/v1/chat/completions` and `GET /s/<session>/v1/models`
  with a per-session 256-bit key, rejects browser-originated requests, enforces
  entitled modes and a concurrency cap, and forwards to the Nano gateway façade
  with the host's access token. The relay builds no prompt and runs no agent
  loop: it forwards bytes and enforces policy. The key is worthless off this
  machine and dies with the session.
- Models are the server's four modes (`auto`, `free`, `fast`, `smart`), shown
  with their tier, cost hint and lock reason. Concrete provider models are a
  server decision and are never named or promised.
- A small Nano Pi extension asks before shell commands, `write` and `edit` in
  the default `native` permission mode (approval cards); `read-only` passes Pi's
  read tools only; `full-access` drops the prompts; `workspace-write` is
  refused. The agent runs as the user: not a sandbox.
- The host supplies the BES Deep Mode skill and `/skill-paths` explicitly.
  The Nano runtime disables discovery of other extensions and skills.
  On Windows, Nano binds Pi's shell operations to the system PowerShell's
  absolute path. The Node preload removes the relay key from the environment
  before tool subprocesses can inherit it.
- Fusion: Nano may be the sidekick (executor) of a Claude Code or Codex lead
  under Pi's rule. See the Nano Fusion amendment to ADR-076 for lead support.
  Nano refuses the managed-run coordinator and board grants.

**Rejected:** local Hermes as the default (footprint, Windows packaging, patch
coupling); `acp:nano` (no tool policy, no Fusion roles); a provider inside the
user's own Pi (touches their configuration); a Pi fork; a server-minted agent
token in the agent environment (exfiltratable and spendable elsewhere).

**Consequences:** Windows x64 users can start the Nano lane without separately
installing Pi or Node.js. Existing Pi installations keep their own launcher and
configuration. The runtime is verified against the manifest embedded in the
executable before spawn. This detects corruption and unexpected files in the
runtime cache. The relay is covered by tests for key, host, origin, path and
streaming behaviour.

---

## ADR-049 — Remote mode is an isolated window that hosts the Nano web app

**Status:** Accepted 2026-11-11.

**Context:** in remote mode the user talks to their agent on Nano servers, as
in the web app. The web client already offers chat with resumable server-owned
turns, files, tasks, voice, avatars and settings, over a cookie-authenticated
protocol that is not versioned for third parties.

**Decision:** "Nano Cloud" opens a separate window (label `nano-cloud`) on the
Nano web origin. It has no IPC (no capability lists it and the command guard
accepts only the main window), and a navigation allowlist of Nano origins; any
other link opens in the system browser. The user signs in there as on the
website until the server offers a device-bound one-time launch code. Local and
cloud sessions stay separate: switching never moves files, history or
credentials.

**Rejected:** a native rewrite of the web client now (about 45 page partials
over 35 API partials, no public contract); an iframe in the main window (the
server forbids framing, and it would share the app origin).

**Consequences:** cloud parity follows server releases with no client work.
Realtime voice and the talking portrait are available through the cloud
window; a native chat-only client may follow once `/api/desktop/v1` offers a
versioned session API.

---

## ADR-050 — Nano connector leases: the Nano account as a model group in other harnesses

**Status:** Proposed 2026-11-12. Additive to ADR-048: the Pi-lane relay
session, its `/v1` and `/s/<id>/v1` paths and the `PIUI_NANO_RELAY_KEY` ->
`NANO_RELAY_KEY` key path are unchanged. Pilot scope: the OpenCode ACP
harness, one lease per harness session.

**Context:** a signed-in user wants the Nano modes offered as a separate model
group inside each compatible harness, not only in the Nano lane. OpenCode
over ACP can use an OpenAI Chat Completions provider at a configurable base
URL with a bearer key. Handing it the Pi-lane relay key would widen the one
documented exception for that key (AGENTS.md) and let one key serve two
paths; handing it the access token or a gateway key is the token export that
ADR-047 and ADR-048 reject.

**Decision:**
- The relay gains a second, separate key kind, the *connector lease*
  (`ConnectorLease`, key type `ConnectorKey`). The host issues it with
  `Relay::register_connector(harness, session_id, dialect, generation)`. It is
  bound to a typed harness (`ConnectorHarness::OpenCodeAcp`, the only value),
  the harness session id (one live lease per harness session), a typed
  dialect (`ConnectorDialect::ChatCompletions`, the only value) and the
  account generation the launch was gated on. An ended generation, a session
  that already holds a live lease or an empty session id (or one with a
  control character) registers nothing, with a typed `ConnectorLeaseError`.
- Same listener, separate namespace: `POST /c/<id>/v1/chat/completions` and
  `GET /c/<id>/v1/models`, the fixed allowlist of the Chat Completions dialect.
  The relay adds no other route, dialect or protocol translation.
- The namespaces share no key. A lease key is refused (a bare 401) on the
  shared `/v1`, on every `/s/<id>/v1` and on every other lease's
  `/c/<id>/v1`; a relay-session key is refused on every `/c/<id>/v1`. The key
  is compared in constant time with the one lease of the requested namespace
  before the body is read. A retired lease key answers
  `nano_sign_in_required` only on its own `/c/<id>/v1`.
- After the key check a lease request takes the existing relay path
  unchanged: `Host`, `Origin` and `Sec-Fetch-*` checks, account
  availability, entitled modes (`/models` lists only available modes; any
  other model, including a provider model name, answers `nano_mode_locked`
  before anything goes upstream), the entitlement size and concurrency caps
  shared with relay sessions (no new caps), the upload deadline, the upstream
  URL built only from the pinned issuer (`.../gateway/v1/chat/completions`)
  with the host's access token and the existing diagnostics headers (the
  device id and an opaque per-lease `ses_` tag), and the unbuffered native
  SSE answer.
- Revocation: dropping the lease or calling `revoke()` removes its key and
  cuts its upload, upstream request and stream. The end of its generation
  (sign-out, expiry, device revocation, a new sign-in) and
  `Relay::close_all_sessions` retire it the same way. A relay session and a
  lease end independently, and a later generation can lease the same harness
  session again under a new number and key.
- Secrets: the lease gives the host only its base URL
  (`http://127.0.0.1:<port>/c/<id>/v1`) and a typed `ConnectorKey` (redacted
  `Debug`, no `Display`, `Clone` or serialization). No new upstream credential
  exists; the access and refresh tokens never leave the host. The key has no
  value off this machine and no authority beyond its namespace of the relay.
- Delivery is fixed only by the amendment below (the OpenCode pilot) and by
  AGENTS.md beside the relay-key exception. No other code may pass a
  `ConnectorKey` anywhere. It never reaches the WebView, an IPC payload or
  event, a bridge frame, a file, a log, a test snapshot, the Lab or an
  exported system file.

**Rejected:** reusing the relay-session key (it widens the Pi-only key path
and its namespaces); accepting lease keys on the shared `/v1` (a key would
then serve every session); a second listener (another port to police, for no
gain); giving the harness an access token or gateway key (exportable and
spendable elsewhere); translating other protocols (Responses, Anthropic
Messages) in the relay (that is prompt shaping, not forwarding); caps per
connector (the account's entitlement caps already bound the relay).

**Consequences:** the first part of this ADR is the foundational capability:
`crates/piui-nano/src/relay.rs` and its synthetic tests (cross-namespace use,
model scope, revoke/drop/sign-out/new generation, the shared cap, the fixed
upstream request and streaming). The evidence is synthetic (`FakeNano`), not
real-provider evidence.

### Amendment 2026-11-12: host wiring for OpenCode (still Proposed)

**Source and identity.** Nano catalog rows use `WorkspaceModel.provider = nano`
and bare mode IDs. Native OpenCode IDs stay provider-qualified, so a native
provider named `nano` retains its own models. The host records the selected
source in its session registry with a backward-compatible default for existing
records. The wire contracts stay unchanged. Only the shipped, trusted
`opencode` entry has an ACP Nano source
(`AcpAgents::supports_nano_source`: its id and `AgentSource::BuiltIn`); a stored
or plugin descriptor with that id is refused (`NanoSourceUnavailable`) and never
receives a key. There is no custom descriptor.

**Delivery path (the exception recorded in AGENTS.md).** host
(`NanoHost::launch_acp_source`: one connector lease per PiUI session, gated on
the account generation and the Nano launch gate) -> `OPENCODE_CONFIG_CONTENT` in
the environment of that session's own ACP bridge process -> the OpenCode child
(the bridge removes the variable from its own environment after spawning). It is
never in the `initialize` frame or another bridge frame, argv, a file, an IPC
payload, a log or a catalog cache. The descriptor's pass-through names (API
keys, proxies, a configuration path) are not passed on this source, and the
agent's `XDG_*` folders are a host-owned private folder, so the user's own
OpenCode configuration, credentials and history are neither read nor written
and no global file is modified. The configuration enables only the `nano`
provider with the entitled modes at read time, keeps OpenCode asking before
shell commands and edits, and the bridge exposes only those modes.

**Reach of the key.** The pilot requires the verified Windows OpenCode 1.19.4
shell hook. The host supplies one bundled plugin and checks its startup
marker before the session can accept a prompt. Its `shell.env` hook clears the
provider configuration variable for shell subprocesses. The host disables
project configuration, other plugins, MCP, LSP and formatters on this source.
The local lease is scoped to its namespace and the account's entitled modes.
It ends when the session ends, the account signs out, or a new sign-in starts.

**Lifecycle.** A start or reopen on the Nano source passes the Nano launch gate
or fails with `NANO_SIGN_IN_REQUIRED`; it never starts natively. A reopened
session is started with its recorded Nano mode and fails if OpenCode does not
report it (`invalid-model`). Changing between the sources inside a session is
refused (`INVALID_ARGUMENT`); the other source needs a new session. Sign-out
retires the lease, which cuts its streams, and drops the group from the next
catalog. The catalog adds the account's current modes as a group only while a
Nano session could start; those rows are never kept in the agent's remembered
models or in the WebView's catalog snapshots.

**Verification.** OpenCode 1.19.4 completed the native ACP test against a
synthetic streaming server, including the credential-free shell environment.
The installed Windows build then showed native models alongside all four
entitled Nano modes and completed a real Nano turn in Free mode.
Evidence: `evidence/nano-runtime-windows-20261112.json`.

### Amendment 2026-11-12: Prime Agent connector (Proposed)

Prime Agent's Windows 0.9.5 SDK can register an OpenAI Chat Completions provider
in memory. The Nano source uses that SDK in the contained session bridge with
host-owned paths and no connection to the shared Prime daemon. An ordinary
Prime session keeps its native model catalog and launch path. A Nano-source
session records the chosen source, gets only entitled modes through a
generation-bound connector lease and keeps Prime native history. The catalog
requires the verified SDK and launcher. Configuration that would introduce an
unverified tool, plugin or external resource fails before native execution.

The short-lived loopback lease is injected into the session bridge only and
removed before the bridge imports the SDK or starts any native tool. The SDK's
in-memory authentication entry supplies the lease to its model transport. The
upstream Nano credential stays in the Rust host. A connected Prime session
cannot change sources, and its lease retires with the session or Nano account
generation.

## ADR-051 — External API sources in Nano Pi (Proposed)

Settings can connect a user-selected OpenAI Chat Completions model without a
Nano sign-in. The Windows host asks for its API key in an app-owned masked
native dialog. The WebView submits the name, HTTPS API base URL and model ID
through `nano_providers_v1`. It never receives a credential or a loopback
lease. The vault entry binds the key to the original endpoint and model, so a
modified metadata file cannot redirect the credential. There is no file or
process environment fallback for the API key.

The existing loopback listener serves `/p/<lease>/v1` with a separate session
lease. It forwards Chat Completions only to the pinned endpoint, with redirects
disabled, after verifying the local credential and exact model. Its upload and
stream are cancelled when the connection or the session ends. Signing out of
Nano leaves external connections available. Safe mode starts neither source.

Pi gets the same per-session key handoff as the Nano lane and the same guard,
bundled skills and native JSONL. An external session gets its own host-owned
agent directory, one model source, and no external API key. The model source
stays fixed on resume. The provider ID in model metadata identifies a local
connection and carries no credential. The feature does not add any authentication
method to Pi's user-wide config. OAuth and API dialects other than Chat
Completions require their own verified integration.

## ADR-052 — Sign in with ChatGPT in Nano Pi (Proposed)

The MIT-licensed, locally hosted Windows desktop supports one ChatGPT plan
connection per app profile. The host opens the fixed OpenAI authorization URL
in the system browser and reuses the existing one-shot loopback callback code
with the ChatGPT redirect path. Each attempt binds state, nonce and PKCE to the
same redirect. The Rust host exchanges the code with the issued client ID,
validates the ID token with OpenAI's published keys, verifies issuer, audience,
expiry and nonce, and requires the ChatGPT direct-plan scope before loading the
account's visible model catalog. The stable host identifier and the issued
account registration survive sign-out for reconnecting the same account.

The host holds access tokens in memory and stores the rotating refresh token in
Windows Credential Manager, with a reported memory-only fallback. OAuth codes,
tokens and provider lease keys are absent from the settings contract. The
WebView can ask the host to open only the fixed browser actions. The private
Pi agent directory and the native JSONL journal keep no OpenAI credential.
Catalog reads from the desktop use cached account metadata without network I/O.
After restart the first request refreshes and checks the model catalog before
using the selected model. Disconnect retires local leases and attempts remote
revocation. Safe mode refuses the connection and never makes its requests.

The existing external relay lease admits the selected model and stateless
streamed requests only. It forwards to OpenAI's public `/v1/responses` endpoint.
Native Pi builds prompts and calls local function tools via `additional_tools`.
No Cloud or Nano subscription access is needed. This route follows the
[official public integration](https://developers.openai.com/siwc/token-sharing-open-source)
and its [Responses preview requirements](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations).

## ADR-053 — A composer template is saved on its first send

**Status:** Accepted 2026-11-13 (the owner asked for templates that run on send). Amends ADR-040.

**Context:** ADR-040 opened a template in the editor as an unsaved draft. The
owner wants a template picked in the new-chat composer to behave like any other
executor: the message is the input of the first element and the pipeline runs
without leaving the chat. Runs need a saved team and pipeline; there is no
ephemeral run API.

**Decision:**

- Picking a template in the Pipelines tab makes it the executor. Nothing is
  saved and nothing navigates. A line under the composer states that sending
  saves the template as a pipeline of this project.
- On send, the draft gets default models (the composer's model when its harness
  matches, otherwise the first catalog model; none available is an error and
  nothing is saved), is validated, receives a unique name, and is saved through
  `orchestration_save_graph_v6` with fresh ids and no `expectedRevision`, so it
  can create but never overwrite. A toast confirms the save. The executor then
  becomes the saved pipeline and the existing chat pipeline start runs it.
- A failed save keeps the text and the selection and leaves nothing behind. A
  failed run start leaves the saved pipeline selected, so a retry never saves
  twice. A remembered template-to-pipeline mapping hides the template row while
  its saved copy exists.
- The editor path is unchanged: using a template there still opens an unsaved
  draft. Existing chats offer no templates. Safe mode and untrusted projects
  show no pipelines or templates.

**Consequences:** sending can create a pipeline in the project (visible in its
list and removable there). The default model may be costly; it can be changed
in the editor afterwards. Orchestration v6 and the system file format are
unchanged. Images cannot be sent through a pipeline.

## ADR-054 — Host-opened terminal for native sign-in

**Status:** Accepted 2026-11-13 (the owner asked for per-harness Connect).

**Context:** Codex, Claude Code and Pi sign in with their own tools. Nano
Desktop must never handle their credentials, yet asking people to find a
terminal by hand is a poor first run.

**Decision:** the host command `harness_connect_v1`
(`contracts/harness-connect-v1.ts`) has two operations. `describe` returns, for
Pi, Codex and Claude Code only, the display command (`pi`, `codex login`,
`claude`), the text to type once it runs (`/login`) and whether a terminal can
be opened now. `openTerminal` takes a harness enum and opens a terminal that
runs the resolved harness program with fixed arguments.

- The WebView sends only an enum. The host owns the program and the arguments;
  no string from the request reaches a command line, and there is no shell.
- Windows: `CreateProcessW` with `lpApplicationName` = the resolved program,
  a command line of the quoted program plus quoted arguments, the home
  directory as the working directory and `CREATE_NEW_CONSOLE |
  CREATE_UNICODE_ENVIRONMENT` (no standard-handle redirection, so the console
  program uses its own new console in dev and packaged runs); no `cmd.exe`, no
  `wt.exe`, no `ShellExecuteW`. Linux: a fixed list of terminal emulators
  resolved from absolute PATH directories and started with argv only; none
  found answers `NO_TERMINAL`. Other platforms answer `NOT_SUPPORTED` and the
  dialog falls back to the copyable command.
- The terminal does not inherit the host environment. The host passes
  `std::env::vars_os()` through `piui_runtime::native_sign_in_environment`,
  which removes what a managed harness process never inherits: the operator
  variables (`PIUI_AGENT_API_*`), the Prime and Codex Nano lease sources and,
  for Claude Code, every name of `CLAUDE_SCRUBBED_ENVIRONMENT` (API keys,
  provider switches, `CLAUDECODE` and other parent-session markers), so
  Claude's subscription-only policy (ADR-029) holds for sign-in too. Names are
  compared case-insensitively on Windows. Windows builds an explicit sorted,
  double-NUL-terminated UTF-16 block from the result; Linux uses `env_clear()`
  plus the result.
- Safe mode: `describe` still answers but with `terminal: false`;
  `openTerminal` answers `SAFE_MODE`.
- Nano, Prime Agent, Hermes and ACP agents have no terminal entry (Nano shares
  Pi's resolution but signs in through its account). The app does not read,
  write or verify the resulting credentials; only Claude Code and Nano report
  `sign-in-required`, so the UI never claims "Connected" for the others. After
  signing in, **Check again** re-reads the harness.

**Consequences:** a new typed host command and Rust module; the capability file
is unchanged. The sign-in program runs outside any Nano Desktop containment, as
it would if the user started it. Linux terminal launch is unverified on real
distributions.

## ADR-055 — Linux agent containment through the bridge's process group

**Status:** Accepted 2026-11-14 (the owner asked for a Linux build that works).

**Context:** native harness discovery reported every harness on Linux as
unverified ("Native lifecycle containment is not yet verified on this
platform"), so the Linux packages started but could run no agent. Every Unix
spawner already starts the bridge as the leader of its own process group
(`process_group(0)`) and retires it with `SIGKILL` to the group; what was
missing was evidence and the case where the host itself dies.

**Decision:**

- Linux counts as a verified containment platform for harness discovery;
  macOS stays unverified.
- The host retires the bridge's group on every stop (dispose and emergency
  termination), as before.
- When the host is gone (stdin EOF), the bridge disposes its adapter, waits up
  to 5 s for its own child processes to exit (a harness flushing its history),
  then sends `SIGKILL` to its own group. It does so only when a group with its
  pid exists, which POSIX ties to it being the leader; Windows is unchanged
  (job object).
- Evidence: `linux_session_stop_ends_tool_processes_left_in_the_bridge_group`
  (a shell's background job survives only in the group and ends on dispose and
  on termination) and the bridge test for the host-gone path; both run on Linux
  in CI.

**Consequences:** a descendant that starts its own session (`setsid`, a
daemonizing tool) leaves the group and is not retired; Windows job objects do
not have this gap. This is containment of the process tree, not a sandbox: it
restricts no file, network or tool access.

## ADR-056 — Shared Nano interface with explicit work locations

Accepted for isolated implementation on 2026-11-13. See
[the decision](adr/056-shared-nano-interface.md) and
[the stage contract and evidence](NANO_UNIFICATION.md).

## ADR-060 — Composer macros

A macro is a saved prompt, a list of skills, or both. It is typed as `//name`
in a message and replaced by its text when the message is sent. Macros are a
local preference and nothing is executed. See
[the decision](adr/060-composer-macros.md).

## ADR-061 — Dictation sources: Nano, a preset provider or a custom endpoint

Settings → Dictation chooses what transcribes composer dictation: the Nano
subscription, OpenAI, Groq or a custom OpenAI-compatible endpoint. The host
makes the upload, API keys are typed in the native dialog and stay in the OS
credential store, and safe mode sends no audio. See
[the decision](adr/061-dictation-sources.md).

## ADR-062 — Remote access from Nano Web

A signed-in Nano Desktop may, only while the person's toggle is on, hold an
outbound WebSocket to the Nano server so that a browser the person approved at
the computer can continue chats from Nano Web. The browser proves a stored key,
reaches a fixed allowlist of chat commands and is not sandboxed from the
keyboard's powers in chats. See [the decision](adr/062-remote-access.md).
## ADR-063 — Login-shell search path on Unix

**Status:** Accepted 2026-11-15.

**Context:** an application started from a desktop entry or an AppImage gets
the session `PATH`, not what `~/.bashrc` or `~/.zshrc` add. nvm, fnm, volta,
bun, pnpm and the OpenCode installer set their folders there, so on Linux Node.js
and the agents installed through them were not found ("Node is unavailable",
"not found on PATH"). Every session and catalog probe starts a Node.js bridge, yet
discovery looked for Node.js only for the harnesses packaged with it, so Claude
Code, Hermes and native ACP agents showed as ready and then failed to load
their models, and every failure read "Could not load models".

**Decision:**

- One source of the executable search path, `piui_runtime::search_path`. On
  Windows it is the process `PATH`, unchanged. On Unix it is the process `PATH`,
  the `PATH` printed by the user's login shell and the usual install folders
  that exist, in that order: the process `PATH` keeps its order and wins a
  conflict (a system that lists its own Node.js is not shadowed by a profile's
  other one), the shell's entries it lacks follow, then the install folders.
- The shell is `$SHELL` (else bash, else sh) run as `-ilc` (bash, zsh, fish) or
  `-lc` (sh, dash, ksh, ash), once after start in the background, in the home
  folder and its own process group, with stdin closed, stderr dropped, a 5 s
  bound and a 64 KiB output bound. The group is killed afterwards, whether the
  shell answered or not. A startup file can recognise this run by
  `PIUI_RESOLVING_ENVIRONMENT=1`. Only a value between two fixed markers that
  starts with `/` is accepted. Other shells (nu, xonsh, tcsh) are not run; the
  install folders still apply.
- Safe mode never runs the shell (it would run the user's startup files). A
  signed-out or offline application is unaffected; nothing here touches the
  network.
- Discovery never waits for the shell. A session start, a sign-in terminal and
  an agent check wait for it (bounded, once). **Check again** runs it again.
- Every resolver reads this path instead of the process `PATH`, and every child
  process gets it as `PATH`. The process environment itself is never changed.
  The value is never logged: only the outcome, the number of entries and the
  time.
- npm packages are also found through the launcher on the path (`codex`,
  `prime-agent`; a symlink names the real prefix), through every `<prefix>/bin`
  on the path, `PNPM_HOME` and bun's global folder. Discovery, the model catalog
  and a launch resolve a package through the same folders. A package runs on a
  valid `PIUI_NODE`, else on the Node.js of its own prefix, else on the one on
  the search path.
- On Unix, discovery reports an installed harness without Node.js as
  unavailable, with a reason that names the fix; this includes a native ACP
  agent (Goose, OpenCode), which also starts behind a Node.js bridge. A missing harness or Node.js
  answers a catalog request with `UNAVAILABLE`, not `RUNTIME_FAILED`, and a
  catalog without models shows a hint in the composer.

**Consequences:** the user's own startup files run once per start outside safe
mode, as they do in any terminal the user opens. Only `PATH` is taken from the
shell: variables exported only in a profile (provider API keys) are still not
passed to agents started from a desktop launcher. Passing them is a separate
decision, since it widens what a desktop launch gives agents. asdf and mise
shims are directories on the path, not symlinks, so `PIUI_PI_CLI` and
`PIUI_NODE` stay the override there.

## ADR-064 — Chat and project marks, and a chat menu in the sidebar

**Status:** Accepted 2026-11-16.

Chats get the same three-dots menu in the sidebar as projects: rename, mark, delete. A chat or a
project can carry a mark, an emoji or a coloured shape, kept as local interface metadata on this
device and never sent to a harness. See [the decision](adr/064-chat-and-project-marks.md).

## ADR-065 — Attention: a sound and a taskbar badge when a chat needs you

**Status:** Accepted 2026-11-16.

When a chat finishes a turn, fails or asks for a decision while the person is not looking at it,
the application plays a short synthesized sound and shows the number of waiting chats as a red
badge on the taskbar button. The sound is chosen in Settings; nothing is sent anywhere. See [the decision](adr/065-attention-sound-and-taskbar-badge.md).

## ADR-066 — Unsent dictation recordings are kept locally until sent, saved or deleted

**Status:** Accepted 2026-11-16.

A dictation recording that could not be sent (a failed or empty transcription,
a too large clip, a cut-short recording) stays in the WebView's local storage for
at most 24 hours until the person retries, saves or deletes it; the limit is ten
minutes. See [the decision](adr/066-unsent-dictation-recordings.md).

## ADR-067 — Interactive answers in desktop chats

**Status:** Accepted 2026-11-16.

A desktop chat renders a fenced `hermes-ui` block of an assistant answer as an interactive form,
table or chart with the renderer ported from Nano Web, without media, raw HTML or network access.
A setting adds the instruction that teaches agents the format; rendering does not depend on it,
and safe mode shows the plain block. See [the decision](adr/067-interactive-answers.md).

## ADR-068 — Chat tabs, split panes and a collapsible sidebar

**Status:** Accepted 2026-11-16.

Open chats are tabs above the chat area, and up to four chats can be on screen at once in
resizable split panes. The sidebar can be hidden. The layout is local interface state; no host
contract changes. See [the decision](adr/068-chat-tabs-and-split-panes.md).

## ADR-069 — Linked chats and the sessions host tool

**Status:** Accepted 2026-11-16.

A chat can have linked chats: children an agent starts with the `sessions` host tool, branches
and peers a person links. Text that crosses chats is framed as information from another agent, a
child never has more authority than its parent, and automatic wake-ups are bounded. See [the decision](adr/069-linked-chats.md).

## ADR-070 — Chat branches through native forks and linked-chat metadata

**Status:** Accepted 2026-11-16.

A chat can be branched at its end or before one of its user messages. Claude Code and Codex fork their own native history; every other harness gets a linked branch, an ordinary chat that records where it came from. Branch origins live in the linked-chat store, so the placement file format is unchanged. A branch on its source's harness inherits the source's permission mode.

See [the decision](adr/070-chat-branches.md).

## ADR-071 — A turn's work folds behind one control

**Status:** Accepted 2026-11-16.

Reasoning no longer splits tool calls into separate rows: one group holds a whole stretch of work and, while it runs, names the current action. A finished turn with several groups folds them behind one control; replies stay visible.

See [the decision](adr/071-turn-work-folding.md).

## ADR-072 — The chat inspector shows what the session is running

**Status:** Accepted 2026-11-17.

The chat details panel now leads with the subagents and shell commands the live agent runs, including background ones, with elapsed time and a stop control. Claude Code reports them through an additive `SessionSnapshot.tasks` field and `tasks` event (bounded to 32 one-line entries, no native ids, prompts, output or file paths); harnesses that report nothing still show the tool calls that are running in the timeline. `workspace_task_stop_v1` stops one running task through Claude Code's `stop_task` control request; it is refused in safe mode, for run members and for a Fusion sidekick, and is not in the remote allowlist. Tasks belong to the live native process and are not persisted. The panel has no block of session facts or capabilities: the first version kept one behind "About this chat" and it was removed the same day.

See [the decision](adr/072-session-activity.md).

## ADR-073 — A calm chat feed: one process control per answer

**Status:** Accepted 2026-11-17. Revises the fold rules of ADR-071.

Every turn's tool and reasoning groups, and the replies written between them, now fold behind one quiet control; only the answer after the last group stays in the chat. A working turn is one line that names the current action, and a turn that ended badly opens its control. A finished turn never folds its last reply. The time and actions of a message appear on hover or focus and stay on the last answer. The shared transcript is the same component as the Nano web feed.

See [the decision](adr/073-calm-feed.md).

## ADR-074 — Chat files: previews, cards and file actions for what the agent produces

**Status:** Accepted 2026-11-18. Amends ADR-038 (the window's policy now allows `blob:` for images and media). Contract: `contracts/chat-files-v1.ts`.

Files the agent writes, reads, generates or returns now show in the chat: an image or a player inline, any other file as a card, with Open, "Save as…" and "Open containing folder". One host command, `workspace_chat_files_v1` (`list`, `preview`, `save`, `reveal`, `open`, `resolve`), takes a session id and an opaque file id; the WebView never names a path. The host keeps a registry per session (at most 200 files) filled from native history and events, and decides the kind from the bytes, not the name (SVG is a card). A file is served only while its final path is inside the chat's working directory (its worktree when it has one), the host's inline store, a harness's known output folder (Codex generated images) or it was written or generated by that chat's agent; what the agent only read elsewhere is never kept or served. Every call re-checks the file on the opened handle (its final path, not a path checked earlier) and reads, saves, opens and reveals through it. Previews are base64 (image up to 20 MiB, audio or video up to 64 MiB) turned into `blob:` URLs under one memory budget and transfer queue per chat (released when scrolled far away, revoked when the chat closes); the policy gains `img-src ... blob:` and `media-src 'self' blob:`. Open is an allowlist of document and media types whose bytes match the extension (images, audio, video, PDF, text); everything else, installers and Office files included, gets Save as and Open containing folder only. The listing follows the additive event `piui://chat-files-v1`. Save as copies through the host's save dialog and a temporary file; Open containing folder uses Explorer, `open -R` or the file manager. Safe mode refuses every command; the remote-access allowlist does not list it. A turn's files show with its final answer, because the work folds behind one control (ADR-073). `resolve` turns a file name an answer mentions into a file (registry first, then a path inside the project folder), for the Intelligent UI (ADR-077).

The Code section in Chat Details previews scoped UTF-8 project files or text files registered by that chat. The host uses the same opened-handle checks and the limit for a recorded step result. It serves source as literal `text/plain` and refuses the harness `auth.json` file. The user selects each preview, and safe mode and remote access still have no local file route.

See [the decision](adr/074-chat-files.md).

## ADR-076 — Fusion: pair stop barrier, unknown sends and provable sidekick limits

**Status:** Accepted 2026-11-18. Amends ADR-043 and ADR-044 (the person may steer a running sidekick round through the broker). Specification: `docs/FUSION.md`.

**Context:** six reviews of Fusion found that Stop pair could wake the stopped lead with a queued follow-up, that a send timeout after the prompt was written failed the round and freed the writer lock while the sidekick might be running it, that a tool handoff was given out without a journaled claim, that a report with an unknown delivery had no recovery, that a sidekick could keep working (background Bash, background terminals) or delegate (`spawn_agent`) after the broker considered its round over, and that equal permission ranks of different harnesses were taken as equal authority.

**Decision:** Stop pair pauses the pair (journaled) before it interrupts anything; deliveries hold a gate across their pause check and send; the pair resumes only by the person (`resumePair` or a new lead turn). Workspace sends distinguish a refusal before the write from `acceptance-unknown`; the latter makes a round `uncertain` (writer lock kept) and a follow-up `uncertain` (no blind resend). A tool handoff needs a durable `tool/sending`. An uncertain delivery is checked against the lead's native history by the report's stable id, or delivered again or dismissed by the person. Sidekicks launch with `backgroundTasks: false` (a new `NativeRuntimeConfig` field): Claude Code `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1` plus an init tool-list check for `Agent`/`Task`; Codex `--disable` of the subagent features, proven by a second feature listing that reads them `false`, else the launch is refused; `--disable unified_exec` where registered (Codex 0.169.0 keeps it on, which is tolerated and documented). Admission compares a per-adapter effective-capability snapshot (writes, reads, shell, network, MCP) derived from the bridges, narrows the sidekick to the strongest preset of its harness that fits the lead, and refuses only when no preset fits, naming the dimension; a read-only lead gets a read-only sidekick. Reads are a deliberate exception to same-or-less, by the owner's decision of 2026-11-18 ("Разрешить чтение вне проекта"): a sidekick may read outside the project folder even when the lead cannot, because restricting Codex reads on Windows needs the elevated sandbox backend and the Claude Code + Codex pair is the main use case; the picker still shows it. A sandboxed command is covered by a lead that may make the sandbox's writes; a sandboxed Codex sidekick runs with every configured MCP server switched off. Briefs outside the project folder are refused; file facts come from the sidekick's folder. Lead instructions apply the person's delegation limits to the sidekick and scale brief detail to the task; tool results never tell an auto-delivering lead to wait again. Sidekick approvals and failures raise attention; only a normal finish stays quiet.

**Amendment 2026-11-18 (second review round):** the pair resumes only by `resumePair` or by a message the person wrote that the lead's harness confirmed with no stop after its admission (a pause epoch changed under the pause lock); a late lead tool call, the stopped turn's end and an auto-delivered report never resume it, and a pause that cannot be journaled still holds in memory and is reported. A bridge answers a request that reached the native harness without a confirmed outcome with the typed code `native-outcome-unknown` (`BridgeFailureCode::OutcomeUnknown`), which the host maps to `acceptance-unknown`, never to a refusal; Codex uses it for a `turn/start` or `turn/steer` cut off by an exit and for a `turn/start` answer without the turn. A Codex turn still starting reports `starting`, and an interrupt waits for the start and stops the started turn before confirming. A Codex workspace-write sidekick asks for and must prove a folder-only sandbox (no extra roots, no temporary directories, no network); a Codex sidekick turn ends only when its background terminals exited or were cleaned (`thread/backgroundTerminals/*`, at most 10 minutes, at once on Stop). A shell-less Claude Code sidekick runs with an enforced `--tools` set, no MCP and `--setting-sources project`, checked against its init tool list. A steer is sent only while the sidekick is in its round's turn, under the round-start gate. Check delivery reads the lead's persisted native history (closed chats too) for the report id in a user message or tool result. Codex CLI 0.169.0 ignores the overrides with `permissions: ":workspace"`. The bridge uses `sandbox: "workspace-write"` for the folder-only profile and requires the effective sandbox in the response. The real CLI handshake is recorded in `docs/FUSION_EVIDENCE.md`.

**Consequences:** additive `fusion-v1` fields (`paused`, `personSteers`, `deliveryUnknown`, `pairCheck` `sidekickMode`, `capabilities` and `dimension`) and commands; the Lab fake mirrors them. A Claude Code workspace-write sidekick is now admitted (edits in the project, no commands) and full-access requests are narrowed instead of refused; a Claude Code read-only or workspace-write lead now admits a Codex sidekick (read-only / workspace-write, MCP off) and a Nano read-only sidekick; Pi still needs a full-access lead. Not done in this change: per-op tool schemas generated from the validator's definition (close now accepts the advertised `reason`), per-round token usage and live `latest activity` for the Tauri host.

**Nano Fusion amendment 2026-11-28:** A locally registered Nano lead receives
only `HostTool::Sidekick`. The host-owned extension uses Nano's private native
RPC pipe. The bridge matches an admitted `sidekick` tool start and a one-use
extension request, and acknowledges a report to the broker only after the matching
native tool result echoes its delivery receipt. Ordinary Nano and Nano sidekicks
have no Fusion tool grant. Pair authority comparison and the account lease still
use the existing host paths. Standalone Nano Harness does not yet host the broker.

### Changing the sidekick

The person may change the sidekick's model (with supported reasoning and Fast)
while no round or report is unsettled. Use native session settings when the
adapter supports the selected source. A fresh session requires confirmation
because it has no earlier context. A stopped, detached or retired sidekick
can be replaced under the same capability narrowing and launch policy as a
new pair. A revision-checked journal generation commits the effective role
and any retirement together. The lead chat and the predecessor's history stay
readable. Safe mode refuses both changes.

## ADR-077 — Intelligent UI parity: chat-file media, regions, formulas and honest buttons

**Status:** Accepted 2026-11-18. Amends ADR-067 (its "no media, no links, no formulas" subset) and builds on ADR-074 (chat files).

**Context:** the desktop renderer was a subset of Nano Web's: images, gallery, players, regions, crop frames, formulas and links were notes or inert text, a half-streamed node printed `=item.title`, a Send button stayed clickable while the agent answered and then said "Not sent", and a language switch left mounted widgets in the old language. The web instruction also advertised media the desktop could not show.

**Decision:**

- **Media comes only from chat files.** `image`, `gallery`, `video`, `audio` (players, markers, playlists, segments, player state in the widget state, `seek`/`play`/`pause` buttons), `region` and the `overlay`/`selection` stage, and `range` with a `player` (playhead, frame preview, click to seek) are ported. A node names a file (`file`: a name or a path inside the project). The host operation `resolveFile(name)` asks the chat-files command (`resolve`, then `preview`), the frontend turns the proven image, audio or video bytes into a `blob:` URL (`app/interactive/files.ts`), keeps one per file and size for the life of the message and revokes them on dispose; one message holds at most 192 MB of previews. While the file is not there the place says so and looks again (every second for ten tries, then every three seconds, about three minutes), then says it is missing; a host refusal (bad name, too large, not media) stops at once. A media element receives an address from one guarded place only, and only a `blob:` URL; a contract test counts and pins it.
- **No network.** `src` addresses and embedded players (YouTube and the like, the web's `embedUrl`) stay unsupported: the place shows the existing "Not shown in this app" note with Copy link, and Open link where the host provides it. The instruction tells the model to download web media into the project and reference it by name.
- **Custom HTML and canvas stay off.** Decision: not enabled. The window's policy is `script-src 'self'` with no `unsafe-inline` for scripts or styles, and a `srcdoc` or `blob:` frame inherits the embedding page's policy, so a frame that runs the agent's script would need that policy loosened for the whole application; the other route, a separate origin served by the host like plugin frames, is a new protocol with its own size limits and review. AGENTS.md also forbids rendering raw HTML from a message payload. `html` and the web's `canvas` alias show a note (and the previously dropped `canvas` alias now shows it too); `frame-src`, `iframe`, `srcdoc` and message listeners stay banned in `contract.test.ts`. Revisit only through a host-served sandbox origin.
- **Formulas.** `formula` is typeset by KaTeX 0.16.21 (`apps/desktop/src/components/formula.ts`), loaded on first use. It builds DOM nodes through `katex.render` (library-generated structure, styles set through the CSSOM, so the style policy is untouched; fonts load from the app origin), with `trust: false`, `throwOnError: false`, `output: 'htmlAndMathml'`, `strict: 'ignore'`, `maxSize` and `maxExpand` bounds, a 2,000 character limit and the TeX source left readable on any failure. TeX is literal; only a leading `=` makes it an expression. The chat Markdown can reuse `renderFormula(element, tex, display)`.
- **Links.** Markdown links and `link` nodes accept only absolute `https` addresses and become buttons with `role="link"` and the address as tooltip. They call the host operation `openLink(url)`; the desktop provides none, because no host command opens an address the WebView supplied (AGENTS.md: links are enums resolved in the host). Without it a click copies the address and says so. Adding a host command is a separate decision.
- **Application actions** are a closed list with a desktop meaning: `open_settings`, `new_chat`, `open_schedule`, `open_agents`. The web's other targets are not advertised and a button that names one is disabled with a reason. Remote browsers have none.
- **Buttons say why they are off.** The host reads, live, why a reply cannot be posted (safe mode, closed chat, a turn running, no prompt capability, a view without sending) and the button is disabled with that reason as its tooltip; after a refused send it shows the reason instead of "Not sent". The view tells mounted widgets when it changes.
- **Half-streamed nodes wait.** `image`, `gallery`, `video`, `audio` and `html` are drawn only after their object closed.
- **Language switch** rebuilds mounted widgets with their state kept.
- **Summaries.** Outside the transcript a `hermes-ui` block is one line, "Interactive block: <title>" (port of the web's `ReplaceWithSummaries`): copied answers, in-chat search and the copy of a turn's final answer use it. The desktop has no OS notification body or sidebar preview built from answer text.
- **Instruction.** `interactive_answers_instruction.md` advertises exactly what the renderer supports (files, gallery, players, regions and crop, formula, the four app targets) and `contract.test.ts` checks it against the renderer in both directions. Hermes stays excluded from the instruction: its bridge repeats the chat's instructions on every turn.

**Consequences:** `katex` is a dependency and `jsdom` a dev dependency (DOM tests of the renderer). The window's policy needs `img-src` and `media-src` to allow `blob:` (ADR-074 adds them); without it files resolve but do not paint. Rendering needs no account, adds no network call and keeps native history. Synthetic tests cover each node, the resolve states, the guards and the contract; real-provider output is not exercised.

## ADR-075 — Chat feed Markdown, streaming, links and reading position

**Status:** Accepted 2026-11-18. Amends ADR-073 (what folds) and ADR-067 (the `hermes-ui` fence shape).

`marked` 18.0.3 replaces the hand-written Markdown grammar (tokens only, no HTML output; raw HTML is shown as text; math stays opaque). One incremental parser per message re-parses only the unfinished tail, holds back a half-typed `**` and shows an open fence as code. Links go to the host through an `onOpenLink` callback and fall back to copy plus a toast; relative and `file:` destinations are copy-only. Service data is recognised by protocol origin, and the Codex memory citation is removed where an answer is shown or copied. A pending steer no longer ends a turn, completed empty reasoning leaves the grouping, a failed compaction says so, and the reading position is a row anchor. A tab-indented `hermes-ui` opener is no longer a widget.

**Opening links.** The page cannot open an address by itself. `chat_open_link_v1 { url }` is a host command (`contracts/chat-link-v1.ts`): the host parses the address again, accepts only `http` and `https` with a host, no user name or password, at most 2048 bytes and no whitespace or control character, and refuses safe mode. It then asks the person in a native dialog ("Open this link in your browser?", Yes and No) that shows the exact address the browser would receive, with an international host name in its ASCII form. Only Yes opens it, through the same launcher Nano's own links use (`ShellExecuteW`, `open`, `xdg-open`, never a shell string). The dialog is the host's, not WebView content, so a page cannot answer it or open anything silently; one dialog is open at a time, and the address is not logged. No answers the call with `opened: false` and nothing is copied. When the host cannot ask (safe mode, a refused address, a dialog already open, no browser) the address is copied and a toast says so. Intelligent UI link nodes use the same route (ADR-077), and the Lab shows a toast "Would open <site>" instead of a dialog.

See [the decision](adr/075-feed-markdown.md).

## ADR-078 — Finding a pipeline from a chat, and continuing a finished run in one

**Status:** Accepted 2026-11-19. Amends ADR-040 (chat pipelines) and ADR-044 (a pipeline participant has no composer).

**Context:** a tester ran a pipeline and could not tell where to write to the agent: the new chat showed only the harness name, with pipelines on the second tab of the picker; the run screen had no input, and its "Open chat" opened a participant history that has no composer by design (ADR-044); once a result came back nothing invited a correction. The pipeline assistant beside the editor is a separate mini-transcript, not a chat.

**Decision:** the chat stays the place where the person works; a run is something a chat holds. (1) The new chat lists the project saved pipelines in a "Start with a pipeline" row under the composer (the first three that the picker itself would let the person choose: they take a message, their teammate is on and the answering agent is installed; and "More…", which opens the picker on its Pipelines tab); choosing one is the same choice as in the picker. The row reads the project pipeline names and the definitions of the first six when the page opens (not every definition and not the library), again on each visit because the editor saves without telling the chat store. (2) A finished run shows "Continue in a chat" under its graph: an ordinary chat with the agent that answers the run (read from the run frozen definition, so a later edit of the saved pipeline changes nothing), holding the run as the existing card; the result reaches that agent inside the person next message, once (ADR-040). Nothing is started and no history is copied. The chat is created without being opened, the run is filed under it, only then is the pair remembered and the chat opened: nobody can write to it before the run is filed, and one continuation per run is under way at a time. If filing fails the chat is opened anyway, with an error that says to paste the result. (3) The chat gets the permission the person last picked for new chats of the project, never the pipeline step rights, and the model of the answering agent only for a succeeded run (a failed run model may be why it failed). (4) A run started from a chat, or continued from the screen, offers "Back to the chat" instead; the screen remembers the pair in local UI metadata (`piui.run.chat.v1`, at most 200 pairs), which may be lost and then costs only a new chat. (5) The participant "Open chat" button is renamed "Open agent history". In safe mode "Continue in a chat" is disabled with its reason (going back to an existing chat still works); a remote browser does not show the bar or the row.

**Consequences:** no contract or host change: the library already files any run under any chat of the same project (`recordChatRun`). Later steps, not decided here: the run graph as a right-hand panel of the chat, and the pipeline assistant on the shared transcript. Synthetic Lab tests cover both entries; the native window and a real provider were not exercised.

## ADR-079 — Pi chats branch natively

**Status:** Accepted 2026-11-20. Amends ADR-070 (chat branches).

**Context:** a tester saw that branching a Claude Code or Codex chat opens a copy that shows the whole earlier conversation, while a Pi chat opened an empty chat with a text digest in its composer (the linked branch of ADR-070). Pi can fork its own session, so the digest was a fallback taken where a copy was possible.

**Decision:** Pi joins Claude Code and Codex in native branches. A whole chat runs `pi --fork <source file> --session-id <new id>` into the child's own session directory; a cut before a user message opens the source with `--session` (no writing flag), finds the message on the active branch and sends Pi's RPC `fork`, then names the copy afterwards. The host refuses a native Pi branch when the source has no recorded session file and the interface falls back to the linked branch. Nano keeps linked branches. Errors and the placement contract are ADR-070's.

**Consequences:** a Pi branch shows the earlier messages and the person carries on, as on the other two agents. Pi keeps a full copy of the history per branch. Verified on Pi 1.4.0 with hand-built sessions and no model turn.

See [the decision](adr/079-pi-native-branches.md).

## ADR-059 — Shared graph compiler and kernel extension boundary

Stage 0 defines the portable-document compiler and its compatibility vectors.
Stage 5A adds opt-in protocol 2, shared admission, frozen location bindings and
typed host intents while preserving the default protocol 1. Actual cloud
execution and its runtime authority remain the server integration stage.
See [the decision](adr/059-graph-kernel-v2.md).

## ADR-080 — Connected execution hosts: the security core

The standalone crate `piui-remote-host` and the contracts `nano-host-v1` and `nano-hosts-v1` fix the
security properties of running work on another Nano Desktop of the same account: pairing at both
computers, a host identity, an end-to-end channel through an untrusted relay, a permission policy that
can only narrow, and a durable journal with guarded custody and recovery. Nothing in the application
uses it yet: no listener, no UI and no network call are added, and signed-out and safe-mode behavior is
unchanged. Ported from the unified-shell branch, where it was ADR-064.
See [the decision](adr/080-connected-execution-hosts.md).

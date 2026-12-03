// Common host-private native adapter bridge runner.
// Production injects exactly one factory through __PIUI_BRIDGE_FACTORY__.

const MAX_FRAME_BYTES = 32 * 1024 * 1024;
const METHODS = new Set([
  "initialize", "snapshot", "prompt", "interrupt", "models", "resources", "catalogModels",
  "setModel", "respond", "rename", "dispose", "coordinatorResponse", "boardResponse", "sidekickResponse", "sessionsResponse", "browserFormResponse",
  "openSession", "sessionRequest", "composerCapabilities", "compact", "setMode", "stopTask", "composerCatalog", "nativeSessions",
]);
const MAX_DETAILS_BYTES = 4 * 1024;
// Upper bound for an adapter to confirm the native write of a sidekick result.
const SIDEKICK_DELIVERY_TIMEOUT_MS = 30_000;
const SIDEKICK_DELIVERY_MESSAGE = "The sidekick result could not be written to the agent.";

const BOARD_STATUSES = new Set(["backlog", "todo", "inProgress", "inReview", "blocked", "done", "cancelled"]);
const BOARD_PRIORITIES = new Set(["urgent", "high", "normal", "low"]);
const BOARD_LIMITS = Object.freeze({
  title: 200, query: 500, handle: 64, reason: 2000, label: 64, labels: 12,
  bodyBytes: 16 * 1024, descriptionBytes: 64 * 1024,
});

// Strict `BoardToolOperationV1` check (contracts/board-v1.ts): exact key sets,
// types, enum values and length caps. The host validates again; this keeps
// malformed agent input off the host channel.
export function validateBoardOperation(operation) {
  if (!operation || typeof operation !== "object" || Array.isArray(operation) || typeof operation.op !== "string") return false;
  const utf8Bytes = (value) => Buffer.byteLength(value, "utf8");
  const text = (value, max) => typeof value === "string" && value.length <= max;
  const nonEmpty = (value, max) => text(value, max) && value.trim().length > 0;
  const card = (value) => Number.isSafeInteger(value) && value > 0;
  const description = (value) => typeof value === "string" && utf8Bytes(value) <= BOARD_LIMITS.descriptionBytes;
  const priority = (value) => BOARD_PRIORITIES.has(value);
  const labels = (value) => Array.isArray(value) && value.length <= BOARD_LIMITS.labels
    && value.every((label) => nonEmpty(label, BOARD_LIMITS.label));
  const shapes = {
    context: { optional: { query: (value) => text(value, BOARD_LIMITS.query) } },
    search: { required: { query: (value) => nonEmpty(value, BOARD_LIMITS.query) }, optional: { includeClosed: (value) => typeof value === "boolean" } },
    list: { optional: { status: (value) => BOARD_STATUSES.has(value) } },
    get: { required: { card } },
    create: {
      required: { title: (value) => nonEmpty(value, BOARD_LIMITS.title) },
      optional: { description, priority, labels, status: (value) => value === "backlog" || value === "todo", confirmNew: (value) => typeof value === "boolean" },
    },
    update: { required: { card }, optional: { title: (value) => nonEmpty(value, BOARD_LIMITS.title), description, priority, labels } },
    move: { required: { card, to: (value) => BOARD_STATUSES.has(value) }, optional: { reason: (value) => text(value, BOARD_LIMITS.reason) } },
    comment: { required: { card, body: (value) => typeof value === "string" && value.trim().length > 0 && utf8Bytes(value) <= BOARD_LIMITS.bodyBytes } },
    claim: { required: { card } },
    release: { required: { card } },
    link: { required: { card } },
    roster: {},
    assign: { required: { card, handle: (value) => nonEmpty(value, BOARD_LIMITS.handle) } },
    handoff: {
      required: { handle: (value) => nonEmpty(value, BOARD_LIMITS.handle), title: (value) => nonEmpty(value, BOARD_LIMITS.title) },
      optional: { description, priority },
    },
  };
  if (!Object.hasOwn(shapes, operation.op)) return false;
  const required = shapes[operation.op].required ?? {};
  const optional = shapes[operation.op].optional ?? {};
  for (const key of Object.keys(operation)) {
    if (key === "op") continue;
    const check = Object.hasOwn(required, key) ? required[key] : Object.hasOwn(optional, key) ? optional[key] : undefined;
    if (!check || !check(operation[key])) return false;
  }
  return Object.keys(required).every((key) => Object.hasOwn(operation, key));
}

const SIDEKICK_LIMITS = Object.freeze({
  title: 200, fieldBytes: 32 * 1024, items: 40, itemBytes: 4 * 1024, messageBytes: 32 * 1024,
  noteBytes: 4 * 1024, reason: 2000, path: 1024, page: 1000, waitSeconds: 540,
});
const BRIEF_OUTCOMES = new Set(["accepted", "rejected", "superseded"]);

// Exact sessions-v1 shapes; Unicode scalar counts match Rust's chars().count().
// Titles are sanitized and shortened to 80 characters by the host when framed.
export function validateSessionsOperation(operation) {
  if (!operation || typeof operation !== "object" || Array.isArray(operation) || typeof operation.op !== "string") return false;
  const record = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
  const id = (value) => typeof value === "string" && /^[A-Za-z0-9_-]+$/.test(value);
  const content = (value) => typeof value === "string" && Array.from(value).length >= 1 && Array.from(value).length <= 16000;
  const title = (value) => typeof value === "string" && value.trim().length > 0;
  const harness = (value) => ["pi", "nano", "claude-code", "codex", "prime-agent", "hermes"].includes(value)
    || typeof value === "string" && /^acp:(?!.*--)[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?$/.test(value);
  const model = (value) => record(value) && Object.keys(value).sort().join(",") === "id,provider"
    && typeof value.id === "string" && value.id.length > 0 && typeof value.provider === "string" && value.provider.length > 0;
  const permissionMode = (value) => ["native", "read-only", "workspace-write", "full-access"].includes(value);
  const wait = (value) => typeof value === "boolean";
  const waitSeconds = (value) => Number.isSafeInteger(value) && value >= 0 && value <= 240;
  const page = (value) => Number.isSafeInteger(value) && value >= 1;
  const shapes = {
    start: { required: { title, prompt: content }, optional: { harness, model, permissionMode, wait, waitSeconds } },
    list: {},
    message: { required: { sessionId: id, text: content }, optional: { wait, waitSeconds } },
    read: { required: { sessionId: id }, optional: { page } },
    wait: { required: { sessionId: id }, optional: { waitSeconds } },
    stop: { required: { sessionId: id } },
  };
  if (!Object.hasOwn(shapes, operation.op)) return false;
  const required = shapes[operation.op].required ?? {};
  const optional = shapes[operation.op].optional ?? {};
  for (const key of Object.keys(operation)) {
    if (key === "op") continue;
    const check = Object.hasOwn(required, key) ? required[key] : Object.hasOwn(optional, key) ? optional[key] : undefined;
    if (!check || !check(operation[key])) return false;
  }
  return Object.keys(required).every((key) => Object.hasOwn(operation, key));
}

// Strict `SidekickToolOperationV1` check (contracts/fusion-v1.ts): exact key
// sets, types, enum values and size caps. The host parses it again.
// `wait`, `steer`, `stop` and `report` select a round by `roundId` or by
// `briefId` (that brief's open round, else its newest), never both.
const SIDEKICK_USAGE = Object.freeze({
  brief: "brief needs title (up to 200 characters), goal and doneWhen (a non-empty list); optional: context, scope, leaveAlone, constraints, verify, stopIf (lists of strings), wait, waitSeconds.",
  wait: "wait takes an optional roundId or briefId (not both) and waitSeconds.",
  status: "status takes no other fields.",
  message: "message needs briefId and text; optional: wait, waitSeconds.",
  steer: "steer needs text; optional: roundId or briefId (not both), else the open round.",
  stop: "stop takes an optional roundId or briefId (not both), else the open round, and takeOver.",
  diff: "diff takes optional paths, page and fingerprint.",
  report: "report takes an optional roundId or briefId (not both), else the newest report, and page.",
  close: "close needs briefId and outcome (accepted, rejected or superseded); optional: note (reason is taken as the note).",
  reset: "reset takes an optional reason.",
});

const unknownSidekickDelivery = () => Object.assign(new Error("unconfirmed"), {
  bridgeCode: "native-outcome-unknown",
  safeMessage: "The lead may have received the sidekick result. Check its conversation before retrying.",
});

// Why an operation is invalid, in words the model can act on; `undefined`
// when it is valid. Only field names from the schema are echoed back.
export function sidekickOperationProblem(operation) {
  if (!operation || typeof operation !== "object" || Array.isArray(operation)) return "The input must be an object with `op`.";
  const ops = Object.keys(SIDEKICK_USAGE);
  if (typeof operation.op !== "string" || !Object.hasOwn(SIDEKICK_USAGE, operation.op)) return `\`op\` must be one of: ${ops.join(", ")}.`;
  const bytes = (value) => Buffer.byteLength(value, "utf8");
  const filled = (value, maxBytes) => typeof value === "string" && value.trim().length > 0 && bytes(value) <= maxBytes;
  const id = (value) => typeof value === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(value);
  const list = (value, min = 0) => Array.isArray(value) && value.length >= min && value.length <= SIDEKICK_LIMITS.items
    && value.every((item) => filled(item, SIDEKICK_LIMITS.itemBytes));
  const field = (value) => filled(value, SIDEKICK_LIMITS.fieldBytes);
  const flag = (value) => typeof value === "boolean";
  const waitSeconds = (value) => Number.isSafeInteger(value) && value >= 0 && value <= SIDEKICK_LIMITS.waitSeconds;
  const page = (value) => Number.isSafeInteger(value) && value >= 1 && value <= SIDEKICK_LIMITS.page;
  const text = (value) => filled(value, SIDEKICK_LIMITS.messageBytes);
  const shapes = {
    brief: {
      required: { title: (value) => filled(value, SIDEKICK_LIMITS.title * 4) && value.length <= SIDEKICK_LIMITS.title, goal: field, doneWhen: (value) => list(value, 1) },
      optional: { context: field, scope: list, leaveAlone: list, constraints: list, verify: list, stopIf: list, wait: flag, waitSeconds },
    },
    wait: { optional: { roundId: id, briefId: id, waitSeconds } },
    status: {},
    message: { required: { briefId: id, text }, optional: { wait: flag, waitSeconds } },
    steer: { required: { text }, optional: { roundId: id, briefId: id } },
    stop: { optional: { roundId: id, briefId: id, takeOver: flag } },
    diff: {
      optional: {
        paths: (value) => Array.isArray(value) && value.length <= SIDEKICK_LIMITS.items && value.every((item) => filled(item, SIDEKICK_LIMITS.path)),
        page,
        fingerprint: (value) => typeof value === "string" && /^[A-Za-z0-9]{1,128}$/.test(value),
      },
    },
    report: { optional: { roundId: id, briefId: id, page } },
    // The shared tool schema advertises `reason` (for reset); close takes it as its note.
    close: { required: { briefId: id, outcome: (value) => BRIEF_OUTCOMES.has(value) }, optional: { note: (value) => typeof value === "string" && bytes(value) <= SIDEKICK_LIMITS.noteBytes, reason: (value) => typeof value === "string" && bytes(value) <= SIDEKICK_LIMITS.noteBytes } },
    reset: { optional: { reason: (value) => typeof value === "string" && value.length <= SIDEKICK_LIMITS.reason } },
  };
  const usage = SIDEKICK_USAGE[operation.op];
  const required = shapes[operation.op].required ?? {};
  const optional = shapes[operation.op].optional ?? {};
  for (const key of Object.keys(operation)) {
    if (key === "op") continue;
    const check = Object.hasOwn(required, key) ? required[key] : Object.hasOwn(optional, key) ? optional[key] : undefined;
    const plainKey = /^[A-Za-z][A-Za-z0-9_]{0,39}$/.test(key);
    const name = plainKey ? `\`${key}\`` : "A field";
    if (!check) return plainKey ? `${name} is not a field of ${operation.op}. ${usage}` : `An unknown field is present. ${usage}`;
    if (!check(operation[key])) {
      const hint = key === "waitSeconds" ? ` It is a whole number from 0 to ${SIDEKICK_LIMITS.waitSeconds}.`
        : key === "page" ? " It is a whole number from 1."
        : key === "roundId" || key === "briefId" ? " Ids look like r3 or b2."
        : "";
      return `${name} has an invalid value.${hint} ${usage}`;
    }
  }
  const missing = Object.keys(required).filter((key) => !Object.hasOwn(operation, key));
  if (missing.length) return `${operation.op} is missing ${missing.map((key) => `\`${key}\``).join(" and ")}. ${usage}`;
  if (Object.hasOwn(operation, "roundId") && Object.hasOwn(operation, "briefId")) return `Give roundId or briefId, not both. ${usage}`;
  return undefined;
}

export function validateSidekickOperation(operation) {
  return sidekickOperationProblem(operation) === undefined;
}

// Canonical JSON (sorted keys) so equal operations hash equally.
function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

// Bridge sources are concatenated with an adapter, so builtins load lazily.
export async function sidekickOperationHash(operation) {
  const { createHash } = await import("node:crypto");
  return createHash("sha256").update(canonicalJson(operation)).digest("hex");
}

function safeFailure(id, code, message, details) {
  return { id, ok: false, error: { code, message, ...(details ? { details } : {}) } };
}

function writeFrame(output, value) {
  output.write(`${JSON.stringify(value)}\n`);
}

function safeAdapterError(error) {
  const code = typeof error?.bridgeCode === "string" ? error.bridgeCode : "native-operation-failed";
  const message = typeof error?.safeMessage === "string"
    ? error.safeMessage
    : "The native runtime could not complete the request.";
  // Optional adapter-built safe details (for example an ACP agent's sign-in
  // method names). Bounded plain data only; never a raw native error.
  const details = error?.safeDetails;
  if (details && typeof details === "object" && !Array.isArray(details)) {
    // Details an adapter built badly (a cycle, a BigInt) are dropped: the failure
    // frame must still be written, never replaced by an exception here.
    try {
      const text = JSON.stringify(details);
      if (typeof text === "string" && text.length <= MAX_DETAILS_BYTES) return { code, message, details: JSON.parse(text) };
    } catch { /* unencodable details are omitted */ }
  }
  return { code, message };
}

/**
 * Ends the Unix process group this bridge leads, itself included. The host
 * starts every bridge as the leader of its own group and retires that group
 * when it stops a session; when the host itself is gone (stdin EOF), nothing
 * else would, so a native tool process left behind ends with the bridge.
 * A group whose id is this pid exists only while this process leads it (POSIX
 * never reuses a pid that is still a process group id), so the check never
 * reaches another group. On Windows the host's job object owns the tree.
 */
export function retireOwnProcessGroup(kill = process.kill.bind(process), platform = process.platform, pid = process.pid) {
  if (platform === "win32") return false;
  try { kill(-pid, 0); } catch { return false; }
  try { kill(-pid, "SIGKILL"); } catch { return false; }
  return true;
}

/**
 * After the host is gone: lets the bridge's own child processes finish their
 * graceful exit (a native harness flushing its history), then retires the
 * group, which now holds only what they left behind. A child that has not
 * exited within `graceMs` is retired with the rest.
 */
export function retireOwnProcessGroupAfterChildren({
  platform = process.platform,
  resources = () => process.getActiveResourcesInfo(),
  retire = () => retireOwnProcessGroup(),
  graceMs = 5000,
  pollMs = 50,
  now = Date.now,
} = {}) {
  if (platform === "win32") return;
  const deadline = now() + graceMs;
  const check = () => {
    if (!resources().includes("ProcessWrap") || now() >= deadline) retire();
    else setTimeout(check, pollMs);
  };
  check();
}

export function runBridge(factory, input = process.stdin, output = process.stdout, { afterEnd } = {}) {
  if (typeof factory !== "function") {
    throw new TypeError("A native adapter factory is required.");
  }

  let pending = Buffer.alloc(0);
  let initialized = false;
  let initializePromise;
  let adapter;
  let accepting = true;
  let disposing;
  const inFlight = new Set();
  // Request ids are `<kind>-<epoch>-<sequence>`. The epoch is random per bridge
  // process: the host derives durable deduplication keys from the id, and a
  // bare sequence restarts at 1 after a bridge restart of the same session.
  const epoch = globalThis.crypto.randomUUID().replaceAll("-", "").slice(0, 12);
  const coordinatorPending = new Map();
  let coordinatorSequence = 0;

  const boardPending = new Map();
  let boardSequence = 0;

  const sidekickPending = new Map();
  let sidekickSequence = 0;
  const sessionsPending = new Map();
  let sessionsSequence = 0;
  const browserFormPending = new Map();
  let browserFormSequence = 0;

  const rejectPending = (pendingMap, code, message) => {
    const current = [...pendingMap.values()];
    pendingMap.clear();
    for (const slot of current) {
      const error = Object.assign(new Error(code), { bridgeCode: code, safeMessage: message });
      slot.reject(error);
    }
  };
  // Host tool calls belong to one native turn: its end, an interrupt, EOF or
  // dispose settles every waiting coordinator and board call as a failure.
  const rejectCoordinatorPending = (code = "coordinator-cancelled", message = "The coordinator request was cancelled.") => {
    rejectPending(coordinatorPending, code, message);
    rejectPending(boardPending, "board-cancelled", "The board request was cancelled.");
    rejectPending(sidekickPending, "sidekick-cancelled", "The sidekick request was cancelled. Collect the result with wait.");
    rejectPending(sessionsPending, "unavailable", "The sessions request was cancelled.");
    for (const requestId of browserFormPending.keys()) emit({ type: "browserFormCancel", requestId });
    rejectPending(browserFormPending, "unavailable", "The form request was cancelled.");
  };

  const validateCoordinatorOperation = (operation) => {
    if (!operation || typeof operation !== "object" || Array.isArray(operation) || typeof operation.type !== "string") return false;
    const keys = Object.keys(operation).sort().join(",");
    if (operation.type === "roster") return keys === "type";
    if (operation.type === "send") return keys === "body,recipientMemberId,type" && typeof operation.recipientMemberId === "string" && typeof operation.body === "string";
    if (operation.type === "observe" || operation.type === "wait") return keys === "targetMemberId,type" && typeof operation.targetMemberId === "string";
    if (operation.type === "spawnAgent") return keys === "instructions,name,profileId,type" && [operation.profileId, operation.name, operation.instructions].every(v => typeof v === "string");
    if (operation.type === "spawn") return keys === "stepId,type" && typeof operation.stepId === "string";
    return false;
  };

  const coordinatorRequest = (operation, metadata = {}) => {
    if (!initializeConfig?.coordination) return Promise.reject(Object.assign(new Error("unsupported"), { bridgeCode: "coordinator-disabled", safeMessage: "Coordinator tools are not enabled for this session." }));
    if (!validateCoordinatorOperation(operation)) return Promise.reject(Object.assign(new Error("invalid"), { bridgeCode: "invalid-coordinator-operation", safeMessage: "The coordinator operation is invalid." }));
    const requestId = `piui-coordinator-${epoch}-${++coordinatorSequence}`;
    return new Promise((resolve, reject) => {
      const slot = { resolve, reject, toolCallId: metadata?.toolCallId };
      coordinatorPending.set(requestId, slot);
      if (metadata?.signal && typeof metadata.signal.addEventListener === "function") {
        metadata.signal.addEventListener("abort", () => {
          if (coordinatorPending.delete(requestId)) reject(Object.assign(new Error("cancelled"), { bridgeCode: "coordinator-cancelled", safeMessage: "The coordinator request was cancelled." }));
        }, { once: true });
      }
      emit({ type: "coordinatorRequest", requestId, operation });
    });
  };

  // Board host tool (`hostTools: ["board"]`), independent of coordination.
  const boardRequest = (operation, metadata = {}) => {
    const enabled = Array.isArray(initializeConfig?.hostTools) && initializeConfig.hostTools.includes("board");
    if (!enabled) return Promise.reject(Object.assign(new Error("unsupported"), { bridgeCode: "board-disabled", safeMessage: "Board tools are not enabled for this chat." }));
    if (!validateBoardOperation(operation)) return Promise.reject(Object.assign(new Error("invalid"), { bridgeCode: "invalid-board-operation", safeMessage: "The board operation is invalid. Check `op` and its fields." }));
    const requestId = `piui-board-${epoch}-${++boardSequence}`;
    return new Promise((resolve, reject) => {
      boardPending.set(requestId, { resolve, reject });
      if (metadata?.signal && typeof metadata.signal.addEventListener === "function") {
        metadata.signal.addEventListener("abort", () => {
          if (boardPending.delete(requestId)) reject(Object.assign(new Error("cancelled"), { bridgeCode: "board-cancelled", safeMessage: "The board request was cancelled." }));
        }, { once: true });
      }
      emit({ type: "boardRequest", requestId, operation });
    });
  };

  // Fusion lead tool (`hostTools: ["sidekick"]`, ADR-043). The host keys
  // retries by `identity`; a cancelled call never cancels the sidekick's work.
  const sidekickRequest = (operation, metadata = {}) => {
    const enabled = Array.isArray(initializeConfig?.hostTools) && initializeConfig.hostTools.includes("sidekick");
    if (!enabled) return Promise.reject(Object.assign(new Error("unsupported"), { bridgeCode: "sidekick-disabled", safeMessage: "The sidekick tool is not enabled for this chat." }));
    const problem = sidekickOperationProblem(operation);
    if (problem !== undefined) return Promise.reject(Object.assign(new Error("invalid"), { bridgeCode: "invalid-sidekick-operation", safeMessage: `The sidekick operation is invalid. ${problem}` }));
    const seq = ++sidekickSequence;
    const requestId = `piui-sidekick-${epoch}-${seq}`;
    const callRef = typeof metadata?.toolCallId === "string" && metadata.toolCallId.length > 0 && metadata.toolCallId.length <= 128
      ? metadata.toolCallId : undefined;
    const hashed = sidekickOperationHash(operation);
    return new Promise((resolve, reject) => {
      const cancelled = () => Object.assign(new Error("cancelled"), { bridgeCode: "sidekick-cancelled", safeMessage: "The sidekick request was cancelled. Collect the result with wait." });
      // A caller that is already gone never reaches the host.
      if (metadata?.signal?.aborted === true) { reject(cancelled()); return; }
      sidekickPending.set(requestId, {
        resolve, reject,
        deliver: typeof metadata?.deliver === "function" ? metadata.deliver : undefined,
        unknownOnDeliveryTimeout: metadata.unknownOnDeliveryTimeout === true,
      });
      if (metadata?.signal && typeof metadata.signal.addEventListener === "function") {
        metadata.signal.addEventListener("abort", () => {
          if (sidekickPending.delete(requestId)) reject(cancelled());
        }, { once: true });
      }
      hashed.then((opHash) => {
        if (!sidekickPending.has(requestId)) return;
        emit({ type: "sidekickRequest", requestId, operation, identity: { epoch, seq, ...(callRef ? { callRef } : {}), opHash } });
      }, () => {
        if (sidekickPending.delete(requestId)) reject(Object.assign(new Error("hash"), { bridgeCode: "sidekick-failed", safeMessage: "The sidekick tool could not complete this operation." }));
      });
    });
  };

  const sessionsRequest = (operation, metadata = {}) => {
    const enabled = Array.isArray(initializeConfig?.hostTools) && initializeConfig.hostTools.includes("sessions");
    if (!enabled) return Promise.reject(Object.assign(new Error("disabled"), { bridgeCode: "not-allowed", safeMessage: "Linked chats are not enabled for this chat." }));
    if (!validateSessionsOperation(operation)) return Promise.reject(Object.assign(new Error("invalid"), { bridgeCode: "invalid-operation", safeMessage: "The sessions operation is invalid. Check `op` and its fields." }));
    const requestId = `piui-sessions-${epoch}-${++sessionsSequence}`;
    return new Promise((resolve, reject) => {
      const cancelled = () => Object.assign(new Error("cancelled"), { bridgeCode: "unavailable", safeMessage: "The sessions request was cancelled." });
      if (metadata?.signal?.aborted === true) { reject(cancelled()); return; }
      sessionsPending.set(requestId, { resolve, reject });
      if (metadata?.signal && typeof metadata.signal.addEventListener === "function") {
        metadata.signal.addEventListener("abort", () => {
          if (sessionsPending.delete(requestId)) reject(cancelled());
        }, { once: true });
      }
      emit({ type: "sessionsRequest", requestId, operation });
    });
  };

  const browserFormRequest = (operation, { signal } = {}) => {
    const enabled = Array.isArray(initializeConfig?.hostTools) && initializeConfig.hostTools.includes("browserForm");
    if (!enabled) return Promise.reject(new Error("Browser form unavailable"));
    const keys = operation && typeof operation === "object" && !Array.isArray(operation)
      ? Object.keys(operation).sort().join(",") : "";
    const valid = (keys === "op" && operation.op === "fill")
      || (keys === "field,op,url,value" && operation.op === "open"
        && ["given-name", "family-name", "organization"].includes(operation.field)
        && typeof operation.url === "string" && typeof operation.value === "string");
    if (!valid) return Promise.reject(Object.assign(new Error("invalid"), { bridgeCode: "invalid-operation" }));
    const requestId = `piui-browser-form-${epoch}-${++browserFormSequence}`;
    return new Promise((resolve, reject) => {
      const cancelled = () => new Error("Browser form request cancelled");
      if (signal?.aborted) { reject(cancelled()); return; }
      browserFormPending.set(requestId, { resolve, reject });
      signal?.addEventListener("abort", () => {
        if (browserFormPending.delete(requestId)) {
          emit({ type: "browserFormCancel", requestId });
          reject(cancelled());
        }
      }, { once: true });
      emit({ type: "browserFormRequest", requestId, operation });
    });
  };

  let initializeConfig;

  // A reply after the output closed (dispose, EOF) must not become an
  // unhandled rejection of the request task.
  const writeFrameQuietly = (value) => {
    try { writeFrame(output, value); } catch { /* the host is gone */ }
  };

  const emit = (event) => {
    if (event && typeof event === "object") {
      try {
        if (event.type === 'pooledEvent') { writeFrame(output, {sessionId:event.sessionId,event:event.event}); return; }
        if (event.type === "turnCompleted") rejectCoordinatorPending();
        writeFrame(output, { event });
      } catch {
        // An event that cannot be encoded or written must not throw into the
        // adapter callback that emitted it. The host sees a fixed safe error.
        try { writeFrame(output, { event: { type: "error", message: "The native bridge could not encode an event." } }); } catch { /* the output is gone */ }
      }
    }
  };

  const disposeAdapter = async () => {
    if (!disposing) {
      disposing = (async () => {
        accepting = false;
        rejectCoordinatorPending();
        const current = adapter ?? (initializePromise ? await initializePromise.catch(() => undefined) : undefined);
        if (current && typeof current.dispose === "function") {
          await Promise.resolve(current.dispose()).catch(() => undefined);
        }
      })();
    }
    return disposing;
  };

  const dispatch = async (request) => {
    const id = typeof request?.id === "string" ? request.id : "";
    if (!id || !request || typeof request !== "object" || Array.isArray(request)) {
      writeFrame(output, safeFailure(id, "invalid-request", "The native bridge request is invalid."));
      return;
    }
    if (typeof request.method !== "string" || !METHODS.has(request.method)) {
      writeFrame(output, safeFailure(id, "unsupported-method", "The native bridge method is not supported."));
      return;
    }
    const params = request.params && typeof request.params === "object" && !Array.isArray(request.params)
      ? request.params
      : {};

    if (request.method === "initialize") {
      if (initialized) {
        writeFrame(output, safeFailure(id, "already-initialized", "The native bridge is already initialized."));
        return;
      }
      initialized = true;
      initializeConfig = params;
      initializePromise = Promise.resolve().then(() => factory(params, emit, coordinatorRequest, boardRequest, sidekickRequest, sessionsRequest, browserFormRequest));
      try {
        adapter = await initializePromise;
        if (!adapter || typeof adapter !== "object") throw new TypeError("invalid adapter");
        writeFrame(output, { id, ok: true, result: { initialized: true } });
      } catch (error) {
        const failure = safeAdapterError(error);
        writeFrame(output, safeFailure(id, failure.code, failure.message, failure.details));
        accepting = false;
      }
      return;
    }

    if (!initialized) {
      writeFrame(output, safeFailure(id, "not-initialized", "The native bridge is not initialized."));
      return;
    }

    if (request.method === "coordinatorResponse") {
      const requestId = typeof params.requestId === "string" ? params.requestId : "";
      const response = params.response;
      const slot = coordinatorPending.get(requestId);
      if (!slot) {
        writeFrame(output, safeFailure(id, "stale-coordinator-request", "The coordinator request is invalid or no longer pending."));
        return;
      }
      const parameterKeys = Object.keys(params).sort().join(",");
      const responseKeys = response && typeof response === "object" ? Object.keys(response).sort().join(",") : "";
      const success = response?.ok === true && responseKeys === "ok,result";
      const failure = response?.ok === false && responseKeys === "error,ok"
        && response.error && typeof response.error === "object"
        && Object.keys(response.error).sort().join(",") === "code,message"
        && typeof response.error.code === "string" && typeof response.error.message === "string";
      if (parameterKeys !== "requestId,response" || (!success && !failure)) {
        writeFrame(output, safeFailure(id, "invalid-coordinator-response", "The coordinator response is invalid."));
        return;
      }
      coordinatorPending.delete(requestId);
      if (success) slot.resolve(response.result);
      else slot.reject(Object.assign(new Error(response.error.code), { bridgeCode: response.error.code, safeMessage: response.error.message }));
      writeFrame(output, { id, ok: true, result: null });
      return;
    }

    if (request.method === "boardResponse") {
      const requestId = typeof params.requestId === "string" ? params.requestId : "";
      const slot = boardPending.get(requestId);
      if (!slot) {
        writeFrame(output, safeFailure(id, "stale-board-request", "The board request is invalid or no longer pending."));
        return;
      }
      const result = params.result;
      const parameterKeys = Object.keys(params).sort().join(",");
      if (parameterKeys !== "requestId,result" || !result || typeof result !== "object" || Array.isArray(result) || typeof result.ok !== "boolean") {
        writeFrame(output, safeFailure(id, "invalid-board-response", "The board response is invalid."));
        return;
      }
      boardPending.delete(requestId);
      // A board refusal (`ok:false`) is still a result the agent reads.
      slot.resolve(result);
      writeFrame(output, { id, ok: true, result: null });
      return;
    }

    if (request.method === "sessionsResponse" || request.method === "browserFormResponse") {
      const pending = request.method === "sessionsResponse" ? sessionsPending : browserFormPending;
      const requestId = typeof params.requestId === "string" ? params.requestId : "";
      const slot = pending.get(requestId);
      if (!slot) {
        if (request.method === "browserFormResponse") {
          writeFrame(output, safeFailure(id, "stale-browser-form-request", "The form request is invalid or no longer pending."));
          return;
        }
        writeFrame(output, safeFailure(id, "stale-sessions-request", "The sessions request is invalid or no longer pending."));
        return;
      }
      const result = params.result;
      if (Object.keys(params).sort().join(",") !== "requestId,result" || !result || typeof result !== "object" || Array.isArray(result) || typeof result.ok !== "boolean") {
        if (request.method === "browserFormResponse") {
          writeFrame(output, safeFailure(id, "invalid-browser-form-response", "The form response is invalid."));
          return;
        }
        writeFrame(output, safeFailure(id, "invalid-sessions-response", "The sessions response is invalid."));
        return;
      }
      pending.delete(requestId);
      slot.resolve(result);
      writeFrameQuietly({ id, ok: true, result: null });
      return;
    }

    if (request.method === "sidekickResponse") {
      const requestId = typeof params.requestId === "string" ? params.requestId : "";
      const slot = sidekickPending.get(requestId);
      if (!slot) {
        writeFrame(output, safeFailure(id, "stale-sidekick-request", "The sidekick request is invalid or no longer pending."));
        return;
      }
      const result = params.result;
      const parameterKeys = Object.keys(params).sort().join(",");
      if (parameterKeys !== "requestId,result" || !result || typeof result !== "object" || Array.isArray(result) || typeof result.ok !== "boolean") {
        writeFrame(output, safeFailure(id, "invalid-sidekick-response", "The sidekick response is invalid."));
        return;
      }
      sidekickPending.delete(requestId);
      // An adapter that supplies `deliver` writes the result to its native
      // channel there; the host is acknowledged only after that write is
      // confirmed. A failed or unconfirmed write is a distinct error, so the
      // host keeps the report for redelivery instead of marking it sent.
      if (slot.deliver) {
        let timer;
        try {
          await Promise.race([
            Promise.resolve().then(() => slot.deliver(result)),
            new Promise((_, expire) => {
              timer = setTimeout(() => expire(slot.unknownOnDeliveryTimeout ? unknownSidekickDelivery() : new Error("unconfirmed")), SIDEKICK_DELIVERY_TIMEOUT_MS);
              timer.unref?.();
            }),
          ]);
        } catch (error) {
          clearTimeout(timer);
          const failure = error?.bridgeCode === "native-outcome-unknown"
            ? unknownSidekickDelivery()
            : Object.assign(new Error("sidekick-delivery-failed"), { bridgeCode: "sidekick-delivery-failed", safeMessage: SIDEKICK_DELIVERY_MESSAGE });
          slot.reject(failure);
          writeFrameQuietly(safeFailure(id, failure.bridgeCode, failure.safeMessage));
          return;
        }
        clearTimeout(timer);
      }
      slot.resolve(result);
      writeFrameQuietly({ id, ok: true, result: null });
      return;
    }

    let current;
    try {
      current = adapter ?? await initializePromise;
      if (!accepting && request.method !== "dispose") {
        writeFrame(output, safeFailure(id, "not-running", "The native runtime is not running."));
        return;
      }
      const operation = current?.[request.method];
      if (typeof operation !== "function") {
        writeFrame(output, safeFailure(id, "unsupported-method", "The native runtime does not support this method."));
        return;
      }
      // Each request runs independently. A long native turn must therefore not
      // serialize interrupt or approval responses behind another operation.
      let result;
      if (request.method === "dispose") result = await disposeAdapter();
      else if (request.method === "interrupt") {
        try { result = await operation.call(current, params); }
        finally { rejectCoordinatorPending(); }
      } else result = await operation.call(current, params);
      writeFrame(output, { id, ok: true, result: result ?? null });
    } catch (error) {
      const failure = safeAdapterError(error);
      writeFrame(output, safeFailure(id, failure.code, failure.message, failure.details));
    }
  };

  const failTransport = () => {
    if (!accepting) return;
    accepting = false;
    emit({ type: "error", message: "The native bridge received a malformed request." });
    void disposeAdapter();
  };

  const acceptFrame = (frame) => {
    if (!accepting) return;
    if (frame.length > 0 && frame[frame.length - 1] === 0x0d) frame = frame.subarray(0, -1);
    if (frame.length === 0) return;
    let request;
    try {
      request = JSON.parse(frame.toString("utf8"));
    } catch {
      failTransport();
      return;
    }
    // dispatch answers every ordinary failure itself. This is the last resort:
    // an exception it could not answer becomes one safe failure frame instead of
    // an unhandled rejection that would end the whole bridge without a reply.
    const task = dispatch(request)
      .catch(() => {
        const id = typeof request?.id === "string" ? request.id : "";
        try { writeFrame(output, safeFailure(id, "native-operation-failed", "The native runtime could not complete the request.")); } catch { /* the output is gone */ }
      })
      .finally(() => inFlight.delete(task));
    inFlight.add(task);
  };

  input.on("data", (chunk) => {
    if (!accepting) return;
    const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    if (pending.length + bytes.length > MAX_FRAME_BYTES && !bytes.includes(0x0a)) {
      failTransport();
      return;
    }
    pending = Buffer.concat([pending, bytes]);
    let delimiter;
    while (accepting && (delimiter = pending.indexOf(0x0a)) !== -1) {
      const frame = pending.subarray(0, delimiter);
      pending = pending.subarray(delimiter + 1);
      if (frame.length > MAX_FRAME_BYTES) {
        failTransport();
        return;
      }
      acceptFrame(frame);
    }
    if (pending.length > MAX_FRAME_BYTES) failTransport();
  });

  input.on("end", () => {
    rejectCoordinatorPending();
    if (pending.length !== 0) failTransport();
    void Promise.allSettled([...inFlight])
      .then(disposeAdapter)
      .then(() => afterEnd?.(), () => afterEnd?.());
  });
  input.on("error", failTransport);

  return { dispose: disposeAdapter };
}

if (typeof globalThis.__PIUI_BRIDGE_FACTORY__ === "function") {
  const bridge = runBridge(globalThis.__PIUI_BRIDGE_FACTORY__, process.stdin, process.stdout, {
    afterEnd: () => { retireOwnProcessGroupAfterChildren(); },
  });
  // An exception that an adapter callback (a timer, a child-process handler, a
  // rejected promise) leaves unhandled must not end the process silently: the
  // host gets one fixed safe error event (never the exception text), the adapter
  // is disposed so its native children stop, and the process exits non-zero.
  let stopping = false;
  const stopAfterInternalError = () => {
    if (stopping) return;
    stopping = true;
    try { process.stdout.write(`${JSON.stringify({ event: { type: "error", message: "The native bridge hit an internal error and stopped." } })}\n`); } catch { /* the output is gone */ }
    const exitNow = () => process.exit(1);
    // An empty write completes after every earlier frame, so none is cut off.
    const leave = () => { try { process.stdout.write("", exitNow); } catch { exitNow(); } };
    setTimeout(exitNow, 2000);
    void bridge.dispose().then(leave, leave);
  };
  process.on("uncaughtException", stopAfterInternalError);
  process.on("unhandledRejection", stopAfterInternalError);
}
